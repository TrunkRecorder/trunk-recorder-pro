//! The dashboard's measurements, kept apart from the session that feeds them.
//!
//! ```text
//! engine / DSP parts ── Instrumented::report ──┐
//! SampleMeter (headroom, clipping, quiet) ─────┤
//! engine: each site's and channel's copies ─────┤
//! Tally (calls, airtime, audio)────────────────┴─► Aggregator ─► `stats` (1 s)
//!                                                       ├──────► Rollup (1 min) ─► History / stats files
//!                                                       └──────► totals since start ─► plugins' `totals`
//! session events ─► Stats::observe ─► Registry (talkgroups, radios, frequencies)
//!                                  └─► Monitor (notable events ─► watchers, the feed)
//! ```
//!
//! The [`Session`](crate::Session) owns a [`Stats`] and calls three things:
//! [`Stats::observe`] for each event, the meters as samples arrive, and
//! [`Stats::tick`] when it polls. What outlives a session — the registry and
//! the monitor — is [`Shared`], held by the platform too (its queries).

pub mod aggregate;
pub mod events;
pub mod history;
pub mod meter;
pub mod radio;
pub mod ring;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use trunk_core::metrics::{key_part, system_key, Scoped, Sink};
use trunk_core::dsp::inband::signal::{Heard, Signal};
use trunk_core::trunk::{CallId, Engine, Event, MessageType, NotSaved, SystemId};

use crate::config::Config;
use crate::protocol::ToClient;
use crate::session::Output;
pub use aggregate::{Aggregator, Rollup};
pub use events::{Monitor, MonitorEvent, Watcher};
pub use history::{Bucket, Buckets, History, HourRow, Span};
pub use meter::SampleMeter;
pub use radio::{Names, Registry, TgInfo};

/// The `stats` message and the rollups come this often, ms of wall clock.
const TICK_MS: f64 = 1000.0;
/// A source clipping more than this share of samples, %, is an event (and a
/// gain the tuner tries that clips so is refused, [`crate::tune`]).
pub const CLIP_PCT: f64 = 0.5;

/// What outlives a session: the radio registry, the names it answers with,
/// and the event monitor (shared with the platform, which answers queries
/// and adds its own events).
#[derive(Default)]
pub struct Shared {
    pub radio: Mutex<Registry>,
    pub names: Mutex<NameBook>,
    pub monitor: Mutex<Monitor>,
}

impl Shared {
    pub fn new() -> Arc<Shared> {
        Arc::new(Shared::default())
    }

    /// The config is now `cfg`, each system's talkgroups `talkgroups`: the
    /// names the registry and calls answer with, and how much of what it
    /// heard the registry keeps ([`radio::Caps::of`] `cfg.storage`).
    pub fn set_config(&self, cfg: &crate::Config, names: &crate::config::NameLists) {
        self.names.lock().unwrap().set_config(cfg, names);
        self.radio.lock().unwrap().set_caps(radio::Caps::of(&cfg.storage));
    }

    /// Hand an event to the watchers; its `monitorEvent` message when it's one for the feed.
    pub fn emit(&self, t: f64, e: MonitorEvent) -> Option<Value> {
        self.monitor.lock().unwrap().emit(t, e)
    }

    pub fn recent_events(&self) -> Vec<Value> {
        self.monitor.lock().unwrap().recent()
    }

    /// A `radioQuery`: the registry, with talkgroups and radios named from
    /// the [`NameBook`] (`now`: Unix s). The desktop app's server and the
    /// browser build's worker both answer this way.
    pub fn radio_query(&self, q: &Value, now: i64) -> ToClient {
        let book = self.names.lock().unwrap();
        let mut out = book.lookups(|names| self.radio.lock().unwrap().query(q, now, names));
        out["id"] = q["id"].clone();
        ToClient::RadioResult(crate::protocol::body(out))
    }
}

/// The one place a talkgroup or a radio is named by its number, by system
/// id (and a system by its short name, as the config has it now): the radio registry's answers ([`Shared::radio_query`]), and
/// the session's events, status and plugins' events where there's no call to
/// name it ([`Self::tg`], [`Self::unit`]). It holds each system's talkgroups
/// (as loaded from the store), what its conventional rows name, its talker
/// aliases and its unit tags. A running session keeps them as its engine has
/// them; the desktop app fills them when it starts and when they change.
#[derive(Default)]
pub struct NameBook {
    talkgroups: HashMap<SystemId, trunk_core::trunk::Talkgroups>,
    /// Conventional rows' names for the numbers they file under ([`Config::row_talkgroups`]).
    rows: HashMap<SystemId, trunk_core::trunk::Talkgroups>,
    units: HashMap<SystemId, trunk_core::trunk::UnitAliases>,
    /// Each system's unit tags (its own names for its radios, and whose name comes first).
    unit_tags: HashMap<SystemId, trunk_core::trunk::UnitTags>,
    signals: HashMap<SystemId, Vec<Signal>>,
    /// Each system's short name, as the config has it now.
    short_names: HashMap<SystemId, String>,
}

impl NameBook {
    /// Each system's talkgroups and radio names, as an engine built from `cfg` and these names has them.
    pub fn set_config(&mut self, cfg: &Config, names: &crate::config::NameLists) {
        self.set_systems(&cfg.engine_config(0.0, names).systems);
        self.set_rows(cfg);
        self.short_names = cfg.system_ids().map(|(id, n)| (id, n.to_string())).collect();
    }

    /// System `system`'s short name ("": not one of the config's).
    pub fn name(&self, system: SystemId) -> String {
        self.short_names.get(&system).cloned().unwrap_or_default()
    }

    /// `f` given this book's lookups, as the registry's answers take them.
    pub fn lookups<T>(&self, f: impl FnOnce(&radio::Names) -> T) -> T {
        let tg = |sys: SystemId, t: u32| self.tg(sys, t);
        let unit = |sys: SystemId, u: u32| self.unit(sys, u);
        let signals = |sys: SystemId, h: &Heard, tg: u32| self.signals(sys, h, tg);
        let name = |sys: SystemId| self.name(sys);
        let id = |n: &str| self.id(n);
        f(&radio::Names { tg: &tg, unit: &unit, signals: &signals, name: &name, id: &id })
    }

    /// The system named `short_name` now.
    pub fn id(&self, short_name: &str) -> Option<SystemId> {
        self.short_names.iter().find(|(_, n)| *n == short_name).map(|(id, _)| *id)
    }

    /// The names `cfg`'s conventional rows give.
    pub fn set_rows(&mut self, cfg: &Config) {
        self.rows = cfg.row_talkgroups();
    }

    /// Talkgroup `tg` of `system`: named as its calls are — by a row, else
    /// by the system's talkgroups (whose Ignore flag it keeps either way).
    pub fn tg(&self, system: SystemId, tg: u32) -> Option<TgInfo> {
        match self.rows.get(&system).and_then(|r| r.get(&tg)) {
            Some(row) => {
                let t = trunk_core::trunk::Talkgroup::named_by_row(row, tg, self.talkgroups.get(&system).and_then(|f| f.get(&tg)));
                Some(TgInfo { alpha_tag: t.alpha_tag, ignore: t.ignore })
            }
            None => tg_info(&self.talkgroups, system, tg),
        }
    }

    /// [`Self::tg`]'s name ("": none).
    pub fn alpha_tag(&self, system: SystemId, tg: u32) -> String {
        self.tg(system, tg).map_or(String::new(), |t| t.alpha_tag)
    }

    /// Radio `unit` of `system`, named as its calls' talkers are
    /// ([`trunk_core::trunk::UnitTags::name`]: its unit tags and the aliases heard).
    pub fn unit(&self, system: SystemId, unit: u32) -> Option<String> {
        trunk_core::trunk::UnitTags::name(self.unit_tags.get(&system), self.units.get(&system), unit)
    }

    /// One talkgroup of `system`, as it is now (none: not one of its talkgroups).
    pub fn set_talkgroup(&mut self, system: SystemId, number: u32, row: Option<trunk_core::trunk::Talkgroup>) {
        let table = self.talkgroups.entry(system).or_default();
        match row {
            Some(t) => table.insert(number, t),
            None => table.remove(&number),
        };
    }

    /// Each system's talkgroups, unit tags and signals, from an engine's
    /// systems (and the short name of one the config hasn't named here).
    pub fn set_systems(&mut self, systems: &[trunk_core::trunk::SystemConfig]) {
        self.talkgroups = systems.iter().map(|s| (s.id, s.talkgroups.clone())).collect();
        self.unit_tags = systems.iter().map(|s| (s.id, s.unit_tags.clone())).collect();
        self.signals = systems.iter().map(|s| (s.id, s.signals.clone())).collect();
        for s in systems {
            self.short_names.entry(s.id).or_insert_with(|| s.short_name.clone());
        }
    }

    /// The signals of `system` a pattern heard on talkgroup `tg` is (their ids).
    pub fn signals(&self, system: SystemId, h: &Heard, tg: u32) -> Vec<String> {
        self.signals.get(&system).map_or_else(Vec::new, |v| v.iter().filter(|s| s.matches_heard(h, tg)).map(|s| s.id.clone()).collect())
    }

    /// System `system`'s talker aliases, from their CSV (as saved).
    pub fn set_units(&mut self, system: SystemId, csv: &str) {
        self.units.insert(system, trunk_core::trunk::UnitAliases::parse_csv(csv));
    }
}

/// What someone is watching (the union of every connected dashboard's
/// `subscribe`). Costly outputs are only made for these:
/// `spectrum:<source>` (the waterfall), `log` (every control message as a
/// line), `rf:<source>` (`rfDetail`), `decode:<shortName>` (`decodeDetail`),
/// `unit` (`unitEvent`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Topics(BTreeSet<String>);

impl Topics {
    pub fn new(t: impl IntoIterator<Item = String>) -> Topics {
        Topics(t.into_iter().collect())
    }
    pub fn has(&self, t: &str) -> bool {
        self.0.contains(t)
    }
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

/// Running totals of what calls did, per system, by name. (What became of
/// each site's and channel's copies of calls, and their frames, the engine
/// counts: [`trunk_core::trunk::tally`].)
#[derive(Default)]
struct Tally {
    counts: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, key: String, n: u64) {
        *self.counts.entry(key).or_default() += n;
    }
    fn report(&mut self, agg: &mut Aggregator) {
        for (k, v) in &self.counts {
            agg.counter(k, *v);
        }
    }
}

/// Each call in progress's air time (id, system key, ms so far) not yet
/// counted, by `air` (which it updates). A call gone from them whose end
/// hasn't come in a few ticks is forgotten.
fn air_since(air: &mut HashMap<CallId, (u64, u8)>, on: impl Iterator<Item = (CallId, String, u64)>) -> Vec<(String, u64)> {
    for (_, missed) in air.values_mut() {
        *missed += 1;
    }
    let mut out = Vec::new();
    for (id, sys, ms) in on {
        let (counted, _) = air.get(&id).copied().unwrap_or_default();
        out.push((sys, ms.saturating_sub(counted)));
        air.insert(id, (ms.max(counted), 0));
    }
    air.retain(|_, (_, missed)| *missed <= 5);
    out
}

/// Today's totals (local day), for the big numbers.
#[derive(Default, Clone, Copy)]
struct Day {
    index: i64,
    calls: u64,
    air_s: f64,
    audio_bytes: u64,
}

pub struct Stats {
    agg: Aggregator,
    /// (Each behind a lock: a source's feeder thread meters it.)
    meters: Vec<Arc<Mutex<SampleMeter>>>,
    /// Each source's series name (its label).
    names: Vec<String>,
    /// What each source is called (Source::title), for its events.
    titles: Vec<String>,
    tally: Tally,
    day: Day,
    shared: Arc<Shared>,
    pub topics: Topics,
    /// Unix seconds now (set each poll).
    now: f64,
    last_tick_ms: Option<f64>,
    busy_mark: f64,
    /// Control channels decoding at the last tick, by system.
    locked: HashMap<String, bool>,
    /// Per source: dropping, clipping, quiet at the last tick.
    trouble: Vec<[bool; 3]>,
    /// Per source: released while recording ([`Stats::released`]).
    released: Vec<bool>,
    /// Per source: voice channels opened on it so far, and when the count last rose (unix s).
    voice: Vec<(u64, Option<f64>)>,
    /// Calls this minute, per system (CallVolume for watchers).
    minute_calls: BTreeMap<String, u32>,
    /// Air time counted so far of each call in progress, ms (counted as it
    /// goes, so a long call's minutes land in the minutes they were on the
    /// air, not all in the minute it ended), and the ticks since it was last
    /// seen in progress.
    air: HashMap<CallId, (u64, u8)>,
    local_offset: crate::session::LocalOffset,
}

impl Stats {
    pub fn new(cfg: &Config, shared: Arc<Shared>, local_offset: crate::session::LocalOffset) -> Stats {
        let names: Vec<String> = cfg.sources.iter().map(|s| key_part(&s.label())).collect();
        let titles = cfg.sources.iter().enumerate().map(|(i, s)| s.title(i)).collect();
        Stats {
            agg: Aggregator::default(),
            meters: names.iter().map(|_| Default::default()).collect(),
            trouble: vec![[false; 3]; names.len()],
            released: vec![false; names.len()],
            voice: vec![(0, None); names.len()],
            names,
            titles,
            tally: Tally::default(),
            day: Day::default(),
            shared,
            topics: Topics::default(),
            now: 0.0,
            last_tick_ms: None,
            busy_mark: 0.0,
            locked: HashMap::new(),
            minute_calls: BTreeMap::new(),
            air: HashMap::new(),
            local_offset,
        }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Source `i`'s sample meter (the session feeds it).
    pub fn meter(&self, i: usize) -> std::sync::MutexGuard<'_, SampleMeter> {
        self.meters[i].lock().unwrap()
    }

    /// Source `i`'s sample meter, for a thread that feeds it ([`crate::session::Feeder`]).
    pub fn meter_handle(&self, i: usize) -> Arc<Mutex<SampleMeter>> {
        self.meters[i].clone()
    }

    /// Unix seconds, as last set.
    pub fn now(&self) -> f64 {
        self.now
    }

    /// The wall clock, Unix seconds (the session sets it as it polls).
    pub fn set_now(&mut self, unix_s: f64) {
        self.now = unix_s;
    }

    fn emit(&mut self, e: MonitorEvent, out: &mut Vec<Output>) {
        if let Some(v) = self.shared.emit(self.now, e) {
            out.push(Output::Message(ToClient::MonitorEvent(crate::protocol::body(v))));
        }
    }

    fn roll_day(&mut self) {
        let t = self.now as i64;
        let d = (t + (self.local_offset)(t) as i64).div_euclid(86400);
        if d != self.day.index {
            self.day = Day { index: d, ..Default::default() };
        }
    }

    /// A recorded call of system `name` (its short name) not kept, for `why`:
    /// `notSaved`, the total, and `notSaved/why/<why>` beside it.
    pub fn call_not_saved(&mut self, name: &str, why: NotSaved) {
        self.not_saved(&system_key(name), why);
    }

    fn not_saved(&mut self, sys: &str, why: NotSaved) {
        self.tally.add(format!("{sys}/notSaved"), 1);
        self.tally.add(format!("{sys}/notSaved/why/{}", why.key()), 1);
    }

    /// One of the session's events. `id`, `name`: its system's id and short name.
    pub fn observe(&mut self, ev: &Event, id: SystemId, name: &str, engine: &Engine, out: &mut Vec<Output>) {
        let t = self.now as i64;
        let sys = system_key(name);
        match ev {
            Event::CallStart(c) => {
                let firsts = self.shared.radio.lock().unwrap().call_start(id, c, t);
                if firsts.tg {
                    let alpha_tag = c.talkgroup_info.as_ref().map_or(String::new(), |g| g.alpha_tag.clone());
                    self.emit(MonitorEvent::TgFirstSeen { system: name.to_string(), talkgroup: c.talkgroup, alpha_tag }, out);
                }
                for u in firsts.units {
                    let alias = engine.unit_alias(c.system, u).unwrap_or_default();
                    self.emit(MonitorEvent::UnitFirstSeen { system: name.to_string(), unit: u, alias }, out);
                }
                if self.shared.monitor.lock().unwrap().wants_frequent() {
                    let units = c.sources.iter().map(|s| s.src).collect();
                    self.emit(MonitorEvent::TgActive { system: name.to_string(), talkgroup: c.talkgroup, units }, out);
                }
            }
            Event::CallEnd(c) => {
                let secs = (c.last_update_s - c.start_s).max(0.0);
                self.tally.add(format!("{sys}/calls"), 1);
                self.tally.add("all/calls".into(), 1);
                let counted = self.air.remove(&c.id).map_or(0, |(ms, _)| ms);
                self.add_air(&sys, ((secs * 1000.0) as u64).saturating_sub(counted));
                *self.minute_calls.entry(name.to_string()).or_default() += 1;
                self.roll_day();
                self.day.calls += 1;
                self.day.air_s += secs;
                let firsts = self.shared.radio.lock().unwrap().call_end(id, c, t);
                for u in firsts {
                    let alias = engine.unit_alias(c.system, u).unwrap_or_default();
                    self.emit(MonitorEvent::UnitFirstSeen { system: name.to_string(), unit: u, alias }, out);
                }
                if self.shared.monitor.lock().unwrap().wants_frequent() {
                    for s in &c.sources {
                        self.emit(MonitorEvent::UnitActive { system: name.to_string(), unit: s.src, talkgroup: c.talkgroup }, out);
                    }
                }
            }
            Event::Message { msg, .. } => {
                if !matches!(
                    msg.kind,
                    MessageType::Affiliation | MessageType::Location | MessageType::Registration | MessageType::Deregistration | MessageType::UuVGrant | MessageType::UuAnsReq | MessageType::PhoneGrant | MessageType::Grant | MessageType::Update
                ) {
                    return;
                }
                let aff = self.shared.radio.lock().unwrap().message(id, msg, t);
                if let Some((unit, talkgroup)) = aff {
                    if self.shared.monitor.lock().unwrap().wants_frequent() {
                        self.emit(MonitorEvent::UnitAffiliated { system: name.to_string(), unit, talkgroup }, out);
                    }
                }
            }
            Event::TonePattern(h) => {
                let p = trunk_core::trunk::record::tone_pattern(&h.pattern, h.src, h.signals.clone());
                self.shared.radio.lock().unwrap().tone_pattern(id, h.talkgroup, &p, t);
                // One of the system's signals always; any other pattern only when a watcher wants it.
                if !h.signals.is_empty() || self.shared.monitor.lock().unwrap().wants_frequent() {
                    self.emit(MonitorEvent::TonePattern { system: name.to_string(), talkgroup: h.talkgroup, alpha_tag: h.alpha_tag.clone(), text: p.text, signals: h.signals.clone() }, out);
                }
            }
            Event::Concluded(k) => {
                let record = &k.record;
                let bytes = 44 + k.audio.len() as u64 * 2;
                self.tally.add(format!("{sys}/audioBytes"), bytes);
                self.tally.add("all/audioBytes".into(), bytes);
                self.roll_day();
                self.day.audio_bytes += bytes;
                self.shared.radio.lock().unwrap().concluded(id, record, t);
            }
            Event::NotSaved(u) => self.not_saved(&sys, u.why),
            Event::Duplicate { .. } => self.tally.add(format!("{sys}/dup"), 1),
            _ => {}
        }
    }

    /// Once a second of wall clock (`now_ms`, the session's clock): the
    /// `stats` message, a [`Rollup`] each new minute, the detail messages
    /// someone is watching, and the edge-triggered events. `busy_ms`: the
    /// session's decoding time so far (the load). `site_names`: a call's
    /// system's short name and (by its site's number) site name.
    /// `decode_sites`: a system's sites' and patches' detail (by short name).
    pub fn tick(&mut self, now_ms: f64, busy_ms: f64, engine: &Engine, site_names: &dyn Fn(u16, Option<u16>) -> (String, String), decode_sites: DecodeSites, out: &mut Vec<Output>) {
        if self.last_tick_ms.is_some_and(|t| now_ms - t < TICK_MS) {
            return;
        }
        let dt = self.last_tick_ms.map_or(0.0, |t| now_ms - t);
        self.last_tick_ms = Some(now_ms);
        if let Some(r) = self.agg.begin(self.now) {
            if self.shared.monitor.lock().unwrap().wants_frequent() {
                for (system, n) in std::mem::take(&mut self.minute_calls) {
                    self.emit(MonitorEvent::CallVolume { system, per_min: n }, out);
                }
            }
            self.minute_calls.clear();
            out.push(Output::Rollup(r));
        }
        engine.report(&self.names, &mut self.agg);
        let status = engine.status();
        for (i, m) in self.meters.iter().enumerate() {
            // A source that carried a call lately has gain enough for its calls, however small its samples (meter::VOICE_VOUCHES_S).
            let (n, at) = &mut self.voice[i];
            let opened = status.sources.get(i).map_or(0, |r| r.voice_channels);
            if opened > *n {
                (*n, *at) = (opened, Some(self.now));
            }
            let voiced = at.is_some_and(|t| self.now - t < meter::VOICE_VOUCHES_S);
            m.lock().unwrap().report(&mut Scoped::new(&mut self.agg, format!("src/{}", self.names[i])), voiced);
        }
        self.count_air(engine, site_names);
        self.tally.report(&mut self.agg);
        if dt > 0.0 {
            self.agg.gauge("eng/load", ((busy_ms - self.busy_mark) / dt).clamp(0.0, 64.0));
        }
        self.busy_mark = busy_ms;
        self.roll_day();
        self.agg.gauge("day/calls", self.day.calls as f64);
        self.agg.gauge("day/airS", self.day.air_s);
        self.agg.gauge("day/audioBytes", self.day.audio_bytes as f64);
        self.edges(engine, out);
        out.push(Output::Message(ToClient::Stats { t: (self.now * 10.0).round() / 10.0, values: self.agg.values_json() }));
        self.details(engine, site_names, decode_sites, out);
    }

    /// Every series' running total since recording started ([`Aggregator::totals`]).
    pub fn totals(&self) -> BTreeMap<String, trunk_recorder_plugin::Total> {
        self.agg.totals()
    }

    fn add_air(&mut self, sys: &str, ms: u64) {
        self.tally.add(format!("{sys}/airMs"), ms);
        self.tally.add("all/airMs".into(), ms);
    }

    /// The air time of the calls in progress since the last tick.
    fn count_air(&mut self, engine: &Engine, site_names: &dyn Fn(u16, Option<u16>) -> (String, String)) {
        let calls = engine.calls_in_progress();
        let on = calls.into_iter().map(|c| (c.id, system_key(&site_names(c.system, c.site).0), ((c.last_update_s - c.start_s).max(0.0) * 1000.0) as u64));
        for (sys, ms) in air_since(&mut self.air, on) {
            self.add_air(&sys, ms);
        }
    }

    /// Source `source`'s radio released while recording (or, `on` false, resumed): a site whose
    /// control channel is on it raises no controlLost while it is, and starts afresh after, as at
    /// Start (regained once it locks).
    pub fn released(&mut self, source: usize, on: bool) {
        if let Some(r) = self.released.get_mut(source) {
            *r = on;
        }
    }

    /// Events on a change of state: a control channel lost or regained, a
    /// source starting to drop samples, clip or go quiet (gain too low).
    fn edges(&mut self, engine: &Engine, out: &mut Vec<Output>) {
        let systems = engine.systems();
        let sites: Vec<_> = trunk_core::trunk::sites(&systems).collect();
        for y in engine.status().sites {
            let Some(&(system, cfg)) = sites.get(y.site as usize) else { continue };
            let key = systems[system as usize].site_key(cfg);
            // (Its radio released: losing it is what was asked for. Its state is forgotten, so the wait
            // to lock again after Resume isn't news either.)
            if y.source.is_some_and(|i| self.released.get(i) == Some(&true)) {
                self.locked.remove(&key.to_string());
                continue;
            }
            let Some(l) = self.agg.get(&format!("{}/cc/locked", key.stats_key())) else { continue };
            let now = l > 0.5;
            let (system, site, freq_hz) = (key.system.to_string(), key.own_name().map(str::to_string), y.control_channel_hz);
            match (self.locked.insert(key.to_string(), now), now) {
                (Some(true), false) => self.emit(MonitorEvent::ControlLost { system, site, freq_hz }, out),
                (Some(false), true) => self.emit(MonitorEvent::ControlRegained { system, site, freq_hz }, out),
                _ => {}
            }
        }
        for i in 0..self.names.len() {
            let n = &self.names[i];
            let drops = self.agg.get(&format!("src/{n}/dropped")).unwrap_or(0.0) as f64;
            let clip = self.agg.get(&format!("src/{n}/clipPct")).unwrap_or(0.0) as f64;
            let quiet = self.meters[i].lock().unwrap().quiet();
            let [was_d, was_c, was_q] = self.trouble[i];
            let (d, c, q) = (drops > 0.0, clip > CLIP_PCT, quiet.is_some());
            self.trouble[i] = [d, c, q];
            let (source, title) = (n.clone(), self.titles[i].clone());
            if d && !was_d {
                self.emit(MonitorEvent::SourceDrops { source, title, per_s: drops }, out);
            } else if c && !was_c {
                self.emit(MonitorEvent::SourceClipping { source, title, pct: (clip * 10.0).round() / 10.0 }, out);
            } else if let Some(db) = quiet.filter(|_| !was_q) {
                self.emit(MonitorEvent::SourceQuiet { source, title, peak_db: db.round() }, out);
            } else if (was_d || was_c || was_q) && !d && !c && !q {
                self.emit(MonitorEvent::SourceRecovered { source, title }, out);
            }
        }
    }

    /// `rfDetail` / `decodeDetail` for the topics someone watches.
    fn details(&self, engine: &Engine, site_names: &dyn Fn(u16, Option<u16>) -> (String, String), decode_sites: DecodeSites, out: &mut Vec<Output>) {
        let rf: Vec<usize> = (0..self.names.len()).filter(|i| self.topics.has(&format!("rf:{i}"))).collect();
        let decode: Vec<&str> = self.topics.iter().filter_map(|t| t.strip_prefix("decode:")).collect();
        if rf.is_empty() && decode.is_empty() {
            return;
        }
        let channels = engine.channels();
        let r1 = |v: f64| (v * 10.0).round() / 10.0;
        let ch_json = |c: &trunk_core::trunk::ChannelSnapshot| {
            let (system, site) = site_names(c.system, c.site);
            let mut v = json!({
                "system": system, "site": if site.is_empty() { None } else { Some(site) }, "freqHz": c.freq_hz, "source": c.source, "kind": c.kind.name(),
                "powerDb": r1(c.power_db), "noiseDb": r1(c.noise_db), "snrDb": r1(c.power_db - c.noise_db),
                "offsetHz": c.offset_hz.map(|v| v.round()), "quality": c.quality.sep.map(|v| r1(v as f64)),
                "phaseErrDeg": c.quality.phase_err_deg.map(|v| r1(v as f64)), "calls": c.calls,
            });
            // A conventional channel: its mode and its rows' names.
            if let trunk_core::trunk::ChannelKind::Conventional(m) = c.kind {
                v["mode"] = json!(m.as_str());
                v["names"] = json!(c.names);
                if let Some((db, auto)) = c.squelch {
                    (v["squelchDb"], v["squelchAuto"]) = (json!(r1(db)), json!(auto));
                }
            }
            v
        };
        for i in rf {
            let profile: Vec<f64> = engine.noise_profile(i, 64).into_iter().map(r1).collect();
            let chans: Vec<Value> = channels.iter().filter(|c| c.source == i).map(ch_json).collect();
            let topic = format!("rf:{i}");
            out.push(Output::Topic { msg: ToClient::RfDetail { source: i, profile, channels: chans }, topic });
        }
        for name in decode {
            let chans: Vec<Value> = channels.iter().filter(|c| site_names(c.system, c.site).0 == name).map(ch_json).collect();
            let (sites, patches) = decode_sites(engine, &self.shared.names.lock().unwrap(), name);
            out.push(Output::Topic { topic: format!("decode:{name}"), msg: ToClient::DecodeDetail { system: name.to_string(), channels: chans, sites, patches } });
        }
    }
}

/// A system's (by short name) `decodeDetail` sites and patches, their talkgroups named by the [`NameBook`].
pub type DecodeSites = fn(&Engine, &NameBook, &str) -> (Vec<Value>, Vec<Value>);

/// A talkgroup's name and Ignore flag from parsed tables.
pub fn tg_info(tables: &HashMap<SystemId, trunk_core::trunk::Talkgroups>, system: SystemId, tg: u32) -> Option<TgInfo> {
    tables.get(&system)?.get(&tg).map(|t| TgInfo { alpha_tag: t.alpha_tag.clone(), ignore: t.ignore })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A radio is named by its unit tags and the aliases heard, by the tags'
    /// mode, as its calls' talkers are (the Radio pages took the aliases alone).
    #[test]
    fn the_book_names_a_radio_as_its_calls_do() {
        use trunk_core::trunk::{SystemConfig, UnitTags, UnitTagsMode};
        let mut book = NameBook::default();
        let x = SystemId(1);
        let tags = |mode| UnitTags::new(&trunk_core::trunk::read_unit_names("1234,Engine 12\n").unit_names, mode);
        book.set_units(x, "1234,Heard 1234\n5678,Heard 5678\n");
        assert_eq!((book.unit(x, 1234), book.unit(x, 5678)), (Some("Heard 1234".into()), Some("Heard 5678".into())), "no tags: the aliases");
        book.set_systems(&[SystemConfig { unit_tags: tags(UnitTagsMode::UserFirst), id: x, ..SystemConfig::conventional("x") }]);
        assert_eq!((book.unit(x, 1234), book.unit(x, 5678)), (Some("Engine 12".into()), Some("Heard 5678".into())), "the user's first");
        book.set_systems(&[SystemConfig { unit_tags: tags(UnitTagsMode::UserOnly), id: x, ..SystemConfig::conventional("x") }]);
        assert_eq!((book.unit(x, 1234), book.unit(x, 5678)), (Some("Engine 12".into()), None), "the user's only");
    }

    /// A site on a released radio raises no controlLost, nor while it waits to lock again after
    /// Resume; it's regained as at Start, and a lock lost after that is news again.
    #[test]
    fn a_released_radios_site_raises_no_control_events() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [851012500] }] }]
        }))
        .unwrap();
        let engine = Engine::new(cfg.engine_config(0.0, &Default::default())).unwrap();
        assert_eq!(engine.status().sites[0].source, Some(0));
        let key = {
            let systems = engine.systems();
            let (system, site) = trunk_core::trunk::sites(&systems).next().unwrap();
            format!("{}/cc/locked", systems[system as usize].site_key(site).stats_key())
        };
        let mut st = Stats::new(&cfg, Shared::new(), |_| 0);
        let mut t = 0.0;
        let mut tick = |st: &mut Stats, locked: bool| {
            t += 1.0;
            st.agg.begin(t);
            st.agg.gauge(&key, if locked { 1.0 } else { 0.0 });
            let mut out = Vec::new();
            st.edges(&engine, &mut out);
            st.shared.recent_events().iter().map(|e| e["kind"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>()
        };
        assert!(tick(&mut st, true).is_empty());
        st.released(0, true);
        assert!(tick(&mut st, false).is_empty(), "released: losing it is no news");
        st.released(0, false);
        assert!(tick(&mut st, false).is_empty(), "resumed, still locking");
        assert_eq!(tick(&mut st, true), ["controlRegained"], "locked again, as at Start");
        assert_eq!(tick(&mut st, false), ["controlRegained", "controlLost"], "lost after that: news");
    }

    #[test]
    fn a_long_calls_air_counts_in_the_minutes_it_was_on() {
        let mut air = HashMap::new();
        let on = |ms| std::iter::once((7, "sys/a".to_string(), ms));
        assert_eq!(air_since(&mut air, on(1000)), [("sys/a".to_string(), 1000)]);
        assert_eq!(air_since(&mut air, on(61_000)), [("sys/a".to_string(), 60_000)]);
        // Its end counts only what's left.
        assert_eq!(air.remove(&7).map(|(ms, _)| ms), Some(61_000));
        // Gone without its end: kept a few ticks (the end may come late), then forgotten.
        air_since(&mut air, on(5000));
        for _ in 0..5 {
            air_since(&mut air, std::iter::empty());
        }
        assert!(air.contains_key(&7));
        air_since(&mut air, std::iter::empty());
        assert!(air.is_empty());
    }
}

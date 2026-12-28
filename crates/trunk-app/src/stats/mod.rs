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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use trunk_core::metrics::{system_key, Device, Scoped, Sink};
use trunk_core::dsp::inband::signal::{Heard, Signal};
use trunk_core::finder::{self, Want};
use trunk_core::identify::{same_signal, SAME_SIGNAL_HZ};
use trunk_core::trunk::{CallId, Engine, Event, NotRecorded, SiteId, SourceId, SystemId};
use trunk_recorder_plugin::{Topic, UnitEvent};

use crate::config::Config;
use crate::found::{FoundList, Reading};
use crate::heard::HeardCodes;
use crate::problems::{self, About, List, SiteFacts, SourceFacts};
use crate::protocol::ToClient;
use crate::saving::Saved;
use crate::session::Output;
pub use aggregate::{Aggregator, Rollup};
pub use events::{source_place, Monitor, MonitorEvent, Named, Watcher};
pub use history::{Bucket, Buckets, History, HourRow, Span};
pub use meter::SampleMeter;
pub use radio::{Names, Registry, TgInfo};
use ring::Ring;

/// The `stats` message and the rollups come this often, ms of wall clock.
const TICK_MS: f64 = 1000.0;

/// What outlives a session: the radio registry, the names it answers with,
/// the event monitor (shared with the platform, which answers queries
/// and adds its own events), the dashboard's history where the platform keeps one, and the
/// sequence calls are numbered from.
///
/// Anything here that keeps a run's own numbers keeps them past the run, so a run must not use one
/// again: calls are numbered from `calls` across every run attached to it (#406). The
/// `a_restarted_run_*` tests in `session.rs` hold every kept thing to that.
#[derive(Default)]
pub struct Shared {
    /// Every run's calls are numbered from this one sequence, so a call number isn't used twice while
    /// the app runs: a tone, a plugin or the web that kept a call by its number can't take a later
    /// run's call for it. (Restored from the store, a tone keeps no call number: 0, which none has.)
    pub calls: trunk_core::trunk::calls::CallIds,
    pub radio: Mutex<Registry>,
    pub names: Mutex<NameBook>,
    pub monitor: Mutex<Monitor>,
    /// The codes conventional frequencies carried, and the signals found: a recording's and a scan's
    /// go into the same ones. Loaded with [`Shared::load_lists`].
    pub heard: Mutex<HeardCodes>,
    pub found: Mutex<FoundList>,
    /// The recorder's own frequencies, so not to be found.
    ours: Mutex<Ours>,
    /// Finding signals while recording is on (`findSignals`); and the computer too busy to listen to one now.
    pub finding: AtomicBool,
    pub busy: AtomicBool,
    /// The dashboard's minutes, earlier runs' too (the desktop app's [`History`], read from its
    /// store at startup): each control channel's usual rate starts from them. None in the
    /// browser build, whose history is this session's only.
    pub history: std::sync::OnceLock<Arc<Mutex<History>>>,
}

/// The frequencies the recorder has a use for: those set up, and those its systems were heard to use.
#[derive(Default)]
struct Ours {
    listed: Vec<f64>,
    /// Voice channels granted and control channels announced (its sites', their neighbours').
    told: BTreeSet<u64>,
}

impl Ours {
    fn has(&self, hz: f64) -> bool {
        self.listed.iter().any(|&f| same_signal(f, hz)) || self.was_told(hz)
    }

    fn was_told(&self, hz: f64) -> bool {
        self.told.range((hz - SAME_SIGNAL_HZ).max(0.0) as u64..).take_while(|&&f| (f as f64) < hz + SAME_SIGNAL_HZ).any(|&f| same_signal(f as f64, hz))
    }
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
        self.set_finding(cfg);
    }

    /// The config is now `cfg`: whether signals are found while recording, and the frequencies set up.
    pub fn set_finding(&self, cfg: &crate::Config) {
        self.ours.lock().unwrap().listed = cfg.listed_hz();
        self.finding.store(cfg.find_signals, Ordering::Relaxed);
    }

    /// A recording of `cfg` starts: its systems' own frequencies are those they were heard to use before.
    pub fn start_finding(&self, cfg: &crate::Config) {
        self.set_finding(cfg);
        self.ours.lock().unwrap().told.clear();
        self.recall_own(cfg);
    }

    /// The frequencies `cfg` lists, and those its systems were heard to use, now or on an earlier run, are the
    /// recorder's own; those heard to be aren't found any more.
    pub fn recall_own(&self, cfg: &crate::Config) {
        let told: Vec<u64> = {
            let radio = self.radio.lock().unwrap();
            cfg.system_ids().filter_map(|(id, _)| radio.systems.get(&id)).flat_map(|s| s.freqs.keys().copied().collect::<Vec<_>>()).collect()
        };
        let mut ours = self.ours.lock().unwrap();
        ours.listed = cfg.listed_hz();
        ours.told.extend(told);
        self.found.lock().unwrap().owned(|hz| ours.was_told(hz));
    }

    /// A system said `hz` is a channel of its own (a grant) or of a neighbouring site: not to be found.
    pub fn told_of(&self, hz: u64) {
        if hz != 0 && self.ours.lock().unwrap().told.insert(hz) {
            self.found.lock().unwrap().owned(|f| same_signal(f, hz as f64));
        }
    }

    /// Whether `hz` is the recorder's own: set up, or one its systems were heard to use. Whatever finds signals, a
    /// scan or the recording, goes by this.
    fn is_own(&self, hz: f64) -> bool {
        self.ours.lock().unwrap().has(hz)
    }

    /// What is wanted of a transmission at `hz` ([`trunk_core::finder::Wants`]).
    pub fn want(&self, hz: f64) -> Want {
        if self.is_own(hz) {
            return Want::Nothing;
        }
        match self.found.lock().unwrap().want(hz) {
            Want::Listen(_) if self.busy.load(Ordering::Relaxed) => Want::Later,
            w => w,
        }
    }

    /// What a scan going over the bands once has found so far, at `at_ms` ([`FoundList::scan`]).
    pub fn scan_found(&self, found: impl IntoIterator<Item = Reading>, at_ms: f64) {
        let ours = self.ours.lock().unwrap();
        self.found.lock().unwrap().scan(found, |hz| ours.has(hz), at_ms);
    }

    /// That scan is over, or starts again: its finds join the list for good, and the codes of the conventional
    /// channels among them those heard (what one set up carries, its own calls count).
    pub fn end_scan(&self) {
        let (found, at_ms) = self.found.lock().unwrap().end_scan();
        for r in found.iter().filter(|r| !self.is_own(r.freq_hz)) {
            self.note_code(r, at_ms);
        }
    }

    /// A transmission was found, while recording or by a scan kept going, at `at_ms`.
    pub fn found_signal(&self, h: &finder::Heard, at_ms: f64) {
        // (Granted since it was asked about.)
        if self.is_own(h.freq_hz) {
            return;
        }
        let r = h.signal.as_ref().map(|s| Reading::new(s, h.snr_db, h.width_hz));
        let new_code = r.as_ref().is_some_and(|r| self.note_code(r, at_ms));
        self.found.lock().unwrap().hear(h.freq_hz, r, new_code, h.began, at_ms);
    }

    /// The code found signal `r` was sent with, if it's a conventional channel's, among those its channel
    /// carried, as the found list has it; whether it's a new one there.
    fn note_code(&self, r: &Reading, at_ms: f64) -> bool {
        let Some(code) = r.code() else { return false };
        let hz = self.found.lock().unwrap().channel(r.freq_hz);
        self.heard.lock().unwrap().note(hz as u64, &code, false, at_ms)
    }

    /// The heard codes and the signals found, as [`Shared::unsaved_lists`] gave them on an earlier run.
    pub fn load_lists(&self, heard: &str, found: &str) {
        *self.heard.lock().unwrap() = HeardCodes::load(heard);
        *self.found.lock().unwrap() = FoundList::load(found);
    }

    /// The messages the heard codes and the signals found are told in, whole.
    pub fn lists(&self) -> [ToClient; 2] {
        [ToClient::Heard { heard: self.heard.lock().unwrap().json() }, ToClient::Found { signals: self.found.lock().unwrap().json() }]
    }

    /// Those of [`Shared::lists`] with news since last asked.
    pub fn changed_lists(&self) -> impl Iterator<Item = ToClient> {
        let (heard, found) = (self.heard.lock().unwrap().take_unshown(), self.found.lock().unwrap().take_unshown());
        self.lists().into_iter().zip([heard, found]).filter_map(|(m, news)| news.then_some(m))
    }

    /// Those with news to save since last asked.
    pub fn unsaved_lists(&self) -> Vec<Saved> {
        let heard = self.heard.lock().unwrap().take_unsaved().map(Saved::Heard);
        let found = self.found.lock().unwrap().take_unsaved().map(Saved::Found);
        heard.into_iter().chain(found).collect()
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
    /// Each site's name, by its system and id.
    site_names: HashMap<(SystemId, trunk_core::trunk::SiteId), String>,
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
        let site = |sys: SystemId, x: trunk_core::trunk::SiteId| self.site_names.get(&(sys, x)).cloned().unwrap_or_else(|| format!("Site {x}"));
        f(&radio::Names { tg: &tg, unit: &unit, signals: &signals, name: &name, id: &id, site: &site })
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
        self.site_names = systems.iter().flat_map(|s| s.sites.iter().map(|x| ((s.id, x.id), x.name.clone()))).collect();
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
/// `unit` (`unitEvent`: [`Topic::Unit`]), `voice` ([`Topic::Voice`]), `product`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Topics(BTreeSet<String>);

impl Topics {
    pub fn new(t: impl IntoIterator<Item = String>) -> Topics {
        Topics(t.into_iter().collect())
    }
    pub fn has(&self, t: &str) -> bool {
        self.0.contains(t)
    }
    /// Whether `t`, a topic plugins have too, is watched.
    pub fn wants(&self, t: &Topic) -> bool {
        self.has(&t.name())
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

/// A site's control channel's last seconds: messages decoded, and its share of each on the air,
/// over [`problems::RATE_S`]; decoded and lost over [`problems::CONTROL_S`]; and its usual rate.
struct SiteWatch {
    /// Its series' key ([`trunk_core::trunk::SiteKey::stats_key`]).
    key: String,
    rate: Ring<f64>,
    air: Ring<f64>,
    good: Ring<f64>,
    bad: Ring<f64>,
    usual: problems::Usual,
    /// Its usual has started from the dashboard's history ([`Shared::history`]), or there's none.
    seeded: bool,
}

impl SiteWatch {
    fn new() -> SiteWatch {
        SiteWatch { key: String::new(), rate: Ring::new(problems::RATE_S), air: Ring::new(problems::RATE_S), good: Ring::new(problems::CONTROL_S), bad: Ring::new(problems::CONTROL_S), usual: Default::default(), seeded: false }
    }

    /// Start its usual from `history`'s minutes (earlier runs' and this one's so far), once it's
    /// read; with none, it starts from this run's.
    fn seed(&mut self, history: Option<&Arc<Mutex<History>>>, local_offset: crate::session::LocalOffset) {
        let Some(history) = history else {
            self.seeded = true;
            return;
        };
        let h = history.lock().unwrap();
        if h.loading {
            return;
        }
        let air: HashMap<i64, f32> = h.minutes(&format!("{}/cc/onAirMs", self.key)).collect();
        let mut usual = problems::Usual::default();
        for (t, good) in h.minutes(&format!("{}/cc/good", self.key)) {
            if let Some(rate) = minute_rate(Some(good), air.get(&t).copied()) {
                usual.minute(t + local_offset(t) as i64, rate);
            }
        }
        (self.usual, self.seeded) = (usual, true);
    }
}

/// A control channel's minute, toward its usual: messages decoded a second on the air, from the
/// minute's averages of `cc/good` and `cc/onAirMs` (none: nothing decoded, or hardly on the air).
fn minute_rate(good: Option<f32>, on_air_ms: Option<f32>) -> Option<f64> {
    problems::on_air_rate(f64::from(good?) * 60.0, air_share(on_air_ms.map(f64::from)) * 60.0)
}

/// A ring's average (none: empty).
fn avg(r: &Ring<f64>) -> Option<f64> {
    (!r.is_empty()).then(|| r.iter().sum::<f64>() / r.len() as f64)
}

/// A control channel's share of a second (or a minute's average second) on the air, from
/// `cc/onAirMs`'s rate (none: it isn't counted, so all of it).
fn air_share(on_air_ms: Option<f64>) -> f64 {
    on_air_ms.map_or(1.0, |ms| (ms / 1000.0).clamp(0.0, 1.0))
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
    /// Each source's number, and its series' key and its radio once known ([`Stats::key_sources`]).
    ids: Vec<SourceId>,
    keys: Vec<Option<String>>,
    devices: Vec<Option<Device>>,
    /// What each source is called (Source::title), for its events.
    titles: Vec<String>,
    tally: Tally,
    day: Day,
    shared: Arc<Shared>,
    pub topics: Topics,
    /// Unix seconds now (set each poll).
    now: f64,
    last_tick_ms: Option<f64>,
    /// Per source: its last seconds' drops and clipping ([`problems::RECENT_S`]).
    recent: Vec<[Ring<f64>; 2]>,
    /// Per site: its control channel's last seconds, and its usual rate.
    sites: HashMap<SiteId, SiteWatch>,
    /// Per system: when it last lost a call for want of a recorder, and outside every band (Unix s).
    missed: HashMap<SystemId, [Option<f64>; 2]>,
    /// The radio the gain tuner found no better gain for ([`crate::tune::TuneReport::vouches`]).
    tuned: Option<SourceId>,
    /// Its sources', sites' and systems' problems, as last judged.
    problems: List,
    /// Per source: released while recording ([`Stats::released`]).
    released: Vec<bool>,
    /// Per source: the voice it carried so far ([`trunk_core::trunk::SourceReport::voice_channels`]), and when its gain
    /// last showed it was enough: that count rose, or a control channel on it decoded well (unix s).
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
        let ids: Vec<SourceId> = cfg.sources.iter().map(|s| s.id).collect();
        let keys: Vec<Option<String>> = vec![None; ids.len()];
        let titles = cfg.sources.iter().enumerate().map(|(i, s)| s.title(i)).collect();
        Stats {
            agg: Aggregator::default(),
            meters: keys.iter().map(|_| Default::default()).collect(),
            recent: keys.iter().map(|_| [Ring::new(problems::RECENT_S), Ring::new(problems::RECENT_S)]).collect(),
            sites: HashMap::new(),
            missed: HashMap::new(),
            tuned: None,
            problems: List::default(),
            released: vec![false; keys.len()],
            voice: vec![(0, None); keys.len()],
            devices: vec![None; ids.len()],
            ids,
            keys,
            titles,
            tally: Tally::default(),
            day: Day::default(),
            shared,
            topics: Topics::default(),
            now: 0.0,
            last_tick_ms: None,
            minute_calls: BTreeMap::new(),
            air: HashMap::new(),
            local_offset,
        }
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Each source's series key and radio, as now known ([`crate::config::Source::device`],
    /// [`trunk_core::metrics::source_keys`]): a source whose key isn't known yet reports none. A source
    /// whose key changes (resumed onto another radio, or another opened with the same serial) starts
    /// its new key's series afresh: its meter's totals from 0, so the new key isn't given the old one's.
    pub fn key_sources(&mut self, keys: Vec<Option<String>>, devices: Vec<Option<Device>>) {
        for (i, k) in keys.iter().enumerate() {
            if self.keys.get(i).is_some_and(|old| old.is_some() && old != k) {
                *self.meters[i].lock().unwrap() = SampleMeter::default();
            }
        }
        (self.keys, self.devices) = (keys, devices);
    }

    /// Source `i`'s series key (none: its radio isn't known yet) and its radio, as [`Stats::key_sources`] has them.
    pub fn source_key(&self, i: usize) -> (Option<&str>, Option<&Device>) {
        (self.keys.get(i).and_then(|k| k.as_deref()), self.devices.get(i).and_then(Option::as_ref))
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

    /// Call `call` (its `call_num`) of system `name` (its short name; `id`) is saved, filed at
    /// `path`: its audio (`bytes`, as a WAV) is on disk, and the tones heard on it are filed with
    /// it ([`radio::Registry::call_saved`]). (Calls not kept are counted by the engine, by site
    /// and why: [`trunk_core::trunk::tally`].)
    pub fn call_saved(&mut self, name: &str, id: SystemId, call: u64, path: &str, bytes: u64) {
        self.shared.radio.lock().unwrap().call_saved(id, call, path);
        self.tally.add(format!("{}/audioBytes", system_key(name)), bytes);
        self.tally.add("all/audioBytes".into(), bytes);
        self.roll_day();
        self.day.audio_bytes += bytes;
    }

    /// What a radio did ([`UnitEvent`]: the one event the `unit` topic, the radio registry and
    /// the monitor's feed all have): the registry learns of it, and an affiliation it hadn't is a
    /// [`MonitorEvent::UnitAffiliated`] for watchers. `site`: the site that told it, when its system has several.
    pub fn unit(&mut self, e: &UnitEvent, site: Option<trunk_core::trunk::SiteId>, out: &mut Vec<Output>) {
        let aff = self.shared.radio.lock().unwrap().unit(SystemId(e.system_id), e, site, self.now as i64);
        if let Some((unit, talkgroup)) = aff {
            if self.shared.monitor.lock().unwrap().wants_frequent() {
                self.emit(MonitorEvent::UnitAffiliated { system: e.short_name.clone(), unit, talkgroup }, out);
            }
        }
    }

    /// One of the session's events. `id`, `name`: its system's id and short name. `site`: the site
    /// a call, a copy of one or a call's kept copy was on, when its system has several ([`crate::Session`]'s rule).
    pub fn observe(&mut self, ev: &Event, id: SystemId, name: &str, site: Option<trunk_core::trunk::SiteId>, engine: &Engine, out: &mut Vec<Output>) {
        let t = self.now as i64;
        let sys = system_key(name);
        match ev {
            Event::CallStart(c) => {
                let firsts = self.shared.radio.lock().unwrap().call_start(id, c, site, t);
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
            Event::CopyEnd(c) => {
                if let Some(site) = site {
                    self.shared.radio.lock().unwrap().copy_end(id, c, site, t);
                }
            }
            Event::CallEnd(c) => {
                // Not recorded for want of a recorder or a source: the system is missing calls ([`problems::system`]).
                let missed = c.reason.filter(|_| !c.recording).and_then(|r| match r {
                    NotRecorded::NoRecorder => Some(0),
                    NotRecorded::NoSource => Some(1),
                    _ => None,
                });
                if let Some(k) = missed {
                    self.missed.entry(id).or_default()[k] = Some(self.now);
                }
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
            Event::TonePattern(h) => {
                let p = trunk_core::trunk::record::tone_pattern(&h.pattern, h.src, h.signals.clone());
                self.shared.radio.lock().unwrap().tone_pattern(id, h.talkgroup, h.call_id as u64, &p, t);
                // One of the system's signals always; any other pattern only when a watcher wants it.
                if !h.signals.is_empty() || self.shared.monitor.lock().unwrap().wants_frequent() {
                    self.emit(MonitorEvent::TonePattern { system: name.to_string(), talkgroup: h.talkgroup, alpha_tag: h.alpha_tag.clone(), text: p.text, signals: h.signals.clone() }, out);
                }
            }
            Event::Concluded(k) => {
                self.shared.radio.lock().unwrap().concluded(id, &k.record, site, t);
            }
            Event::Duplicate { .. } => self.tally.add(format!("{sys}/dup"), 1),
            _ => {}
        }
    }

    /// Once a second of wall clock (`now_ms`, the session's clock): the
    /// `stats` message with the problems, a [`Rollup`] each new minute, the
    /// detail messages someone is watching, and the edge-triggered events.
    /// `load`: the busiest decoding thread's share of the time, 0–1 (the
    /// session's, as its status says it). `site_names`:
    /// a call's system's short name and (by its site's number) site name.
    /// `decode_sites`: a system's sites' and patches' detail (by short name).
    /// `sources`: what the session knows of each source ([`SourceFacts`], the
    /// meters' figures filled in here), and `updates`, the systems' background updates that keep
    /// failing ([`problems::update`]), each asked only when it ticks.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, now_ms: f64, load: f64, engine: &Engine, site_names: &dyn Fn(u16, Option<u16>) -> (String, String), decode_sites: DecodeSites, sources: &dyn Fn() -> Vec<SourceFacts>, updates: &dyn Fn() -> Vec<problems::Problem>, out: &mut Vec<Output>) {
        if self.last_tick_ms.is_some_and(|t| now_ms - t < TICK_MS) {
            return;
        }
        self.last_tick_ms = Some(now_ms);
        if let Some(r) = self.agg.begin(self.now) {
            if self.shared.monitor.lock().unwrap().wants_frequent() {
                for (system, n) in std::mem::take(&mut self.minute_calls) {
                    self.emit(MonitorEvent::CallVolume { system, per_min: n }, out);
                }
            }
            self.minute_calls.clear();
            // Each control channel's minute, toward its usual rate at that time of day; first, its
            // usual from the history kept, once that's read.
            for w in self.sites.values_mut().filter(|w| !w.key.is_empty()) {
                if !w.seeded {
                    w.seed(self.shared.history.get(), self.local_offset);
                }
                let get = |n: &str| r.values.get(&format!("{}/cc/{n}", w.key)).map(|v| v[0]);
                if let Some(rate) = minute_rate(get("good"), get("onAirMs")) {
                    w.usual.minute(r.t + (self.local_offset)(r.t) as i64, rate);
                }
            }
            out.push(Output::Rollup(r));
        }
        engine.report(&self.keys, &mut self.agg);
        let status = engine.status();
        for (i, m) in self.meters.iter().enumerate() {
            // A source that carried a call lately, or a control channel well, has gain enough for them, however small its samples (meter::VOUCHES_S).
            let (n, at) = &mut self.voice[i];
            let opened = status.sources.get(i).map_or(0, |r| r.voice_channels);
            if opened > *n {
                (*n, *at) = (opened, Some(self.now));
            }
            let vouched = at.is_some_and(|t| self.now - t < meter::VOUCHES_S);
            if let Some(k) = &self.keys[i] {
                m.lock().unwrap().report(&mut Scoped::new(&mut self.agg, k.clone()), vouched);
            }
        }
        self.count_air(engine, site_names);
        self.tally.report(&mut self.agg);
        self.agg.gauge("eng/load", load);
        self.roll_day();
        self.agg.gauge("day/calls", self.day.calls as f64);
        self.agg.gauge("day/airS", self.day.air_s);
        self.agg.gauge("day/audioBytes", self.day.audio_bytes as f64);
        self.coverage(&status);
        self.judge(engine, &status, sources(), updates(), out);
        out.push(Output::Message(ToClient::Stats { t: (self.now * 10.0).round() / 10.0, values: self.agg.values_json(), problems: self.problems.problems().to_vec() }));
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

    /// Source `source`'s radio released while recording (or, `on` false, resumed): it and a site
    /// whose control channel is on it have no problems while it is, and start afresh after, as at
    /// Start.
    pub fn released(&mut self, source: usize, on: bool) {
        if let Some(r) = self.released.get_mut(source) {
            *r = on;
        }
    }

    /// Each control channel that counts the air its blocks account for (P25): the share of it
    /// decoded this second, % (`cc/coverage`: the dashboard's figure and the gain tuner's score).
    fn coverage(&mut self, status: &trunk_core::trunk::Status) {
        for y in &status.sites {
            if let (Some(rate), Some(air)) = (y.symbol_rate, self.agg.get(&format!("{}/cc/airSym", y.key))) {
                self.agg.gauge(&format!("{}/cc/coverage", y.key), (f64::from(air) / f64::from(rate) * 100.0).min(100.0));
            }
        }
    }

    /// Its sources', sites' and systems' problems, as last judged.
    pub fn problems(&self) -> &[problems::Problem] {
        self.problems.problems()
    }

    /// The radio the gain tuner found no better gain for (none: no tuning vouches for one): its
    /// samples being small isn't its gain being low.
    pub fn set_tuned(&mut self, source: Option<SourceId>) {
        self.tuned = source;
    }

    /// This second's problems ([`crate::problems`]): each source's (`sources`, the meters'
    /// figures filled in), each site's and each system's (`updates` with them); and the events the list's edges are.
    fn judge(&mut self, engine: &Engine, status: &trunk_core::trunk::Status, mut sources: Vec<SourceFacts>, updates: Vec<problems::Problem>, out: &mut Vec<Output>) {
        let mut list = Vec::new();
        for (i, f) in sources.iter_mut().enumerate().take(self.keys.len()) {
            let get = |n: &str| self.keys[i].as_ref().and_then(|k| self.agg.get(&format!("{k}/{n}")));
            let (dropped, clip_pct, peak) = (get("dropped"), get("clipPct"), get("peak"));
            let [drops, clips] = &mut self.recent[i];
            drops.push(dropped.unwrap_or(0.0) as f64);
            clips.push(clip_pct.unwrap_or(0.0) as f64);
            (f.drops, f.clip_pct) = (avg(drops).unwrap_or(0.0), avg(clips).unwrap_or(0.0));
            f.peak_db = peak.map(f64::from);
            f.quiet_db = self.meters[i].lock().unwrap().quiet();
            f.tuned = self.tuned == Some(self.ids[i]);
            list.extend(problems::source(f));
        }
        let systems = engine.systems();
        // The sites with nothing they should be doing, as asked while recording: their radio
        // released, or their system switched off. They have no problems (what they had goes, and
        // its event says so), so locking again after Resume, or once the system is on again, isn't
        // news either.
        let mut off = std::collections::HashSet::new();
        // Local time, for each site's usual at this time of day.
        let local_s = self.now as i64 + (self.local_offset)(self.now as i64) as i64;
        for (system, cfg) in trunk_core::trunk::sites(&systems) {
            let key = systems[system as usize].site_key(cfg).stats_key();
            let y = status.sites.iter().find(|y| y.site_id == cfg.id);
            if !engine.system_enabled(system as u16) || y.and_then(|y| y.source).is_some_and(|i| self.released.get(i) == Some(&true)) {
                off.insert(cfg.id);
            }
            let w = self.sites.entry(cfg.id).or_insert_with(SiteWatch::new);
            w.key = key.clone();
            let get = |n: &str| self.agg.get(&format!("{key}/cc/{n}")).map(f64::from);
            let (good, bad) = (get("good"), get("bad"));
            if let (Some(_), Some(v)) = (y, good) {
                w.rate.push(v);
                w.air.push(air_share(get("onAirMs")));
                w.good.push(v);
                w.bad.push(bad.unwrap_or(0.0));
            }
            let f = SiteFacts {
                id: cfg.id,
                running: y.is_some(),
                left_off: status.left_off.contains(&trunk_core::trunk::LeftOff::Site(cfg.id)),
                off: off.contains(&cfg.id),
                mismatch: y.and_then(|y| y.mismatch.clone()),
                control_elsewhere_hz: y.and_then(|y| y.control_elsewhere_hz),
                locked: get("locked").map(|l| l > 0.5),
                control_hz: y.and_then(|y| y.control_channel_hz),
                rate: problems::on_air_rate(w.rate.iter().sum(), w.air.iter().sum()),
                good: avg(&w.good).unwrap_or(0.0),
                bad: avg(&w.bad).unwrap_or(0.0),
                usual: w.usual.rate(local_s),
            };
            if let Some((_, at)) = y.and_then(|y| y.source).filter(|_| problems::decodes_well(&f)).and_then(|i| self.voice.get_mut(i)) {
                *at = Some(self.now);
            }
            list.extend(problems::site(&f));
        }
        for (i, s) in systems.iter().enumerate() {
            let [no_recorder, no_source] = self.missed.get(&s.id).copied().unwrap_or_default();
            let stopped_hz = status.left_off.iter().filter_map(|l| match l {
                trunk_core::trunk::LeftOff::Channel { system, freq_hz } if usize::from(*system) == i => Some(*freq_hz),
                _ => None,
            });
            list.extend(problems::system(s.id, stopped_hz.collect(), no_recorder, no_source, self.now));
        }
        list.extend(updates);
        let edges = self.problems.set(list, self.now);
        self.tell(edges, &systems, out);
    }

    /// The events `edges` of its problems list are, each with what its thing is called now.
    fn tell(&mut self, edges: Vec<problems::Edge>, systems: &[trunk_core::trunk::SystemConfig], out: &mut Vec<Output>) {
        for e in edges {
            let named = self.named(&e.problem().about, systems);
            self.emit(MonitorEvent::edge(e, named), out);
        }
    }

    /// What `about` is called now: a source's title and radio; a site's system and its own name;
    /// a system's short name.
    fn named(&self, about: &About, systems: &[trunk_core::trunk::SystemConfig]) -> Named {
        match about {
            About::Source(id) => match self.ids.iter().position(|x| x.0 == *id) {
                Some(i) => Named { title: Some(self.titles[i].clone()), device: self.devices[i].clone(), ..Default::default() },
                None => Named::default(),
            },
            About::Site(id) => match trunk_core::trunk::sites(systems).find(|(_, c)| c.id.0 == *id) {
                Some((system, c)) => {
                    let short = &systems[system as usize].short_name;
                    Named { system: Some(short.clone()), site: Some(c.name.clone()).filter(|n| !n.is_empty() && n != short), ..Default::default() }
                }
                None => Named::default(),
            },
            About::System(id) => Named { system: systems.iter().find(|s| s.id.0 == *id).map(|s| s.short_name.clone()), ..Default::default() },
            _ => Named::default(),
        }
    }

    /// Recording stops: its problems end (the lights go out), and those told end in the feed too.
    pub fn stop(&mut self, engine: &Engine, out: &mut Vec<Output>) {
        let edges = self.problems.set(Vec::new(), self.now);
        self.tell(edges, &engine.systems(), out);
    }

    /// `rfDetail` / `decodeDetail` for the topics someone watches.
    fn details(&self, engine: &Engine, site_names: &dyn Fn(u16, Option<u16>) -> (String, String), decode_sites: DecodeSites, out: &mut Vec<Output>) {
        let rf: Vec<usize> = (0..self.keys.len()).filter(|i| self.topics.has(&format!("rf:{i}"))).collect();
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
            let profile: Vec<f64> = engine.noise_profile(i).into_iter().map(r1).collect();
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

    /// What's found while recording leaves alone: what's set up, on or off, what a system was heard to use,
    /// before or now, and what was dismissed; and a busy computer listens later.
    #[test]
    fn the_recorders_own_arent_wanted() {
        use crate::config::{Channel, Conventional, Site, System};
        use trunk_core::identify::{Kind, Signal};
        let sys = System { enabled: false, ..System::one_site("metro", Site { control_channels_hz: vec![851_012_500.0], voice_channels_hz: vec![852_012_500.0], ..Default::default() }) };
        let conv = Conventional { channels: vec![serde_json::from_str::<Channel>(r#"{ "freqHz": 460100000, "mode": "fm" }"#).unwrap()], ..Default::default() };
        let mut cfg = Config { systems: vec![sys], conventional: vec![conv], find_signals: true, ..Default::default() };
        cfg.assign_system_ids();
        let shared = Shared::new();
        for id in [cfg.systems[0].id, SystemId(99)] {
            let hz = if id == SystemId(99) { 855_000_000 } else { 853_012_500 };
            shared.radio.lock().unwrap().systems.entry(id).or_default().freqs.insert(hz, Default::default());
        }
        shared.start_finding(&cfg);
        assert!(shared.finding.load(Ordering::Relaxed));
        for hz in [851_012_500.0, 852_012_500.0, 460_100_000.0, 460_102_000.0, 853_012_500.0, 853_010_000.0] {
            assert_eq!(shared.want(hz), Want::Nothing, "{hz}");
        }
        assert!(matches!(shared.want(855_000_000.0), Want::Listen(_)), "a removed system's");
        // Found, then granted: it was a system's, and leaves the list.
        let heard = |hz: f64, kind| finder::Heard { freq_hz: hz, snr_db: 20.0, width_hz: 12_500.0, began: true, signal: Some(Signal { kind, ..Signal::unknown(hz) }) };
        shared.found_signal(&heard(854_012_600.0, Kind::P25), 1.0);
        assert_eq!(shared.found.lock().unwrap().items().len(), 1);
        shared.told_of(854_012_500);
        assert_eq!((shared.want(854_012_500.0), shared.found.lock().unwrap().items().len()), (Want::Nothing, 0));
        // An FM channel's code goes with those heard on it; busy, the next listen waits, a count doesn't.
        shared.found_signal(&heard(461_100_000.0, Kind::Fm), 1.0);
        assert_eq!(shared.heard.lock().unwrap().json()["461100000"][0]["code"], "");
        shared.found_signal(&heard(851_500_000.0, Kind::Control), 1.0);
        shared.busy.store(true, Ordering::Relaxed);
        assert_eq!([461_100_000.0, 470_000_000.0, 851_500_000.0].map(|hz| shared.want(hz)), [Want::Later, Want::Later, Want::Count]);
        // Heard a little off next time: its code goes with the one on the list, by the same number.
        shared.busy.store(false, Ordering::Relaxed);
        shared.found_signal(&heard(155_752_400.0, Kind::P25), 1.0);
        shared.found_signal(&heard(155_754_000.0, Kind::P25), 2.0);
        shared.found_signal(&heard(118_008_000.0, Kind::Am), 2.0);
        let (codes, list) = (shared.heard.lock().unwrap().json(), shared.found.lock().unwrap().json());
        for x in list.as_array().unwrap().iter().filter(|x| !x["code"].is_null()) {
            assert!(codes[x["freqHz"].to_string().trim_end_matches(".0")].is_array(), "{} has no codes in {codes}", x["freqHz"]);
        }
        // The config's rows changed while recording: they are.
        cfg.conventional[0].channels.clear();
        shared.set_finding(&cfg);
        assert_ne!(shared.want(460_100_000.0), Want::Nothing);
    }

    /// However a signal is found, by a scan going over the bands once, one kept going, or while recording, whose its
    /// frequency is has one answer; and what a system is recalled or heard to use leaves the list, wherever on it (B1).
    #[test]
    fn every_way_of_finding_leaves_the_recorders_own_alone() {
        use crate::config::{Channel, Conventional, Site, System, SystemKind};
        use trunk_core::identify::{Kind, Signal};
        let sys = System::one_site("metro", Site { control_channels_hz: vec![851_012_500.0], ..Default::default() });
        let table = System { kind: SystemKind::Dmr, ..System::one_site("dmr", Site { control_channels_hz: vec![452e6], lcn_table_hz: [("1".to_string(), 453e6)].into(), ..Default::default() }) };
        let conv = Conventional { channels: vec![serde_json::from_str::<Channel>(r#"{ "freqHz": 460100000, "mode": "fm" }"#).unwrap()], ..Default::default() };
        let mut cfg = Config { systems: vec![sys, table], conventional: vec![conv], ..Default::default() };
        cfg.assign_system_ids();
        let reading = |hz: f64, kind| Reading::new(&Signal { kind, ..Signal::unknown(hz) }, 20.0, 12_500.0);
        let listed = |s: &Shared| s.found.lock().unwrap().items().iter().map(|x| x.reading.freq_hz).collect::<Vec<_>>();
        let used = |s: &Shared, hz: u64| drop(s.radio.lock().unwrap().systems.entry(cfg.systems[0].id).or_default().freqs.insert(hz, Default::default()));
        // (Voice channels heard on an earlier run and granted now, a table's, a row's, a stranger's.)
        let air = [852_012_500.0, 853_012_500.0, 453e6, 460_100_000.0, 470e6];
        let scan = Shared::new();
        used(&scan, 852_012_500);
        scan.recall_own(&cfg);
        scan.told_of(853_012_500);
        let (kept_going, alone) = (Shared::new(), Shared::new());
        for s in [&kept_going, &alone] {
            used(s, 852_012_500);
            s.start_finding(&cfg);
            s.told_of(853_012_500);
            for hz in air.into_iter().filter(|&hz| s.want(hz) != Want::Nothing) {
                s.found_signal(&finder::Heard { freq_hz: hz, snr_db: 20.0, width_hz: 12_500.0, began: true, signal: Some(Signal { kind: Kind::P25, ..Signal::unknown(hz) }) }, 1.0);
            }
        }
        scan.scan_found(air.map(|hz| reading(hz, Kind::P25)), 1.0);
        assert_eq!(listed(&scan), [470e6]);
        scan.end_scan();
        assert_eq!((listed(&scan), listed(&kept_going), listed(&alone)), (vec![470e6], vec![470e6], vec![470e6]));
        assert!(scan.heard.lock().unwrap().json()["460100000"].is_null(), "a row's own calls count its codes");
        // Control channels show, whosever: its own ("set up"), and a neighbour's, which may be added.
        scan.told_of(854_012_500);
        scan.scan_found([851_012_500.0, 854_012_500.0, 855_012_500.0].map(|hz| reading(hz, Kind::Control)).into_iter().chain([reading(856_012_500.0, Kind::P25), reading(857_012_500.0, Kind::P25)]), 2.0);
        assert_eq!(listed(&scan), [470e6, 851_012_500.0, 854_012_500.0, 855_012_500.0, 856_012_500.0, 857_012_500.0]);
        // Granted while the scan goes on; and found before it was known whose it is, then recalled.
        scan.told_of(856_012_500);
        assert!(!listed(&scan).contains(&856_012_500.0));
        scan.end_scan();
        used(&scan, 857_012_500);
        scan.recall_own(&cfg);
        assert_eq!(listed(&scan), [470e6, 851_012_500.0, 854_012_500.0, 855_012_500.0]);
        // Set up from the list: it stays there, as set up, though a scan hears it again.
        cfg.conventional[0].channels.push(serde_json::from_str(r#"{ "freqHz": 470000000, "mode": "p25" }"#).unwrap());
        scan.recall_own(&cfg);
        scan.scan_found([reading(470e6, Kind::P25)], 3.0);
        assert!(listed(&scan).contains(&470e6));
    }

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

    /// A one-site system on one source, and its site's `locked` series key.
    fn one_site() -> (Config, Engine, String) {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [851012500] }] }]
        }))
        .unwrap();
        let engine = Engine::new(cfg.engine_config(0.0, &Default::default())).unwrap();
        let key = {
            let systems = engine.systems();
            let (system, site) = trunk_core::trunk::sites(&systems).next().unwrap();
            format!("{}/cc/locked", systems[system as usize].site_key(site).stats_key())
        };
        (cfg, engine, key)
    }

    /// `n` seconds of a site decoding or not: the feed's events after, "kind:what".
    fn seconds(st: &mut Stats, engine: &Engine, key: &str, locked: bool, n: usize) -> Vec<String> {
        for _ in 0..n {
            let t = st.now + 1.0;
            st.set_now(t);
            st.agg.begin(t);
            st.agg.gauge(key, if locked { 1.0 } else { 0.0 });
            st.judge(engine, &engine.status(), Vec::new(), Vec::new(), &mut Vec::new());
        }
        feed(st)
    }

    fn feed(st: &Stats) -> Vec<String> {
        st.shared.recent_events().iter().map(|e| format!("{}:{}", e["kind"].as_str().unwrap_or(""), e["problem"]["what"]["kind"].as_str().unwrap_or(""))).collect()
    }

    /// A control channel lost is news once it has been lost [`problems::NEWS_S`] (a lock lost for a
    /// moment isn't), told as its problem, named by its system; a site on a radio released then has
    /// none, so it ends in the feed too, and losing it meanwhile or while it locks again after
    /// Resume is no news. Lost again after that, its episode goes on; recording stopped, it ends.
    #[test]
    fn a_released_radios_site_ends_its_problem_and_raises_none() {
        let (cfg, engine, key) = one_site();
        assert_eq!(engine.status().sites[0].source, Some(0));
        let mut st = Stats::new(&cfg, Shared::new(), |_| 0);
        assert!(seconds(&mut st, &engine, &key, true, 1).is_empty());
        assert!(seconds(&mut st, &engine, &key, false, 5).is_empty(), "lost a moment: no news");
        assert_eq!(st.problems().len(), 1, "on the lights at once");
        assert!(seconds(&mut st, &engine, &key, true, 1).is_empty());
        assert_eq!(seconds(&mut st, &engine, &key, false, 11), ["problem:controlLost"]);
        let lost = st.shared.recent_events()[0].clone();
        assert_eq!((&lost["system"], &lost["problem"]["about"]["of"], &lost["level"]), (&json!("a"), &json!("site"), &json!("error")));
        st.released(0, true);
        assert_eq!(seconds(&mut st, &engine, &key, false, 1), ["problem:controlLost", "problemGone:controlLost"], "released: its problem ends, in the feed too");
        assert_eq!(seconds(&mut st, &engine, &key, false, 20).len(), 2, "released: losing it is no news");
        st.released(0, false);
        assert_eq!(seconds(&mut st, &engine, &key, false, 5).len(), 2, "resumed, still locking");
        assert_eq!(seconds(&mut st, &engine, &key, true, 1).len(), 2, "locked again, as at Start");
        assert_eq!(seconds(&mut st, &engine, &key, false, 11), ["problem:controlLost"], "lost after that: news, its episode going on");
        st.stop(&engine, &mut Vec::new());
        assert_eq!(feed(&st), ["problem:controlLost", "problemGone:controlLost"], "recording stopped: it ends");
        assert!(st.problems().is_empty());
    }

    /// A system switched off while recording: its sites have no problems (their control channels
    /// closed, as asked), what they had ends in the feed, and locking again once it's on is no news.
    #[test]
    fn a_switched_off_systems_sites_end_their_problems_and_raise_none() {
        let (cfg, engine, key) = one_site();
        let mut st = Stats::new(&cfg, Shared::new(), |_| 0);
        assert_eq!(seconds(&mut st, &engine, &key, false, 11), ["problem:controlLost"]);
        engine.set_system_enabled(0, false).unwrap();
        assert_eq!(seconds(&mut st, &engine, &key, false, 1), ["problem:controlLost", "problemGone:controlLost"], "off: what was going on ends");
        assert!(st.problems().is_empty(), "off: no red light either: {:?}", st.problems());
        assert_eq!(seconds(&mut st, &engine, &key, false, 20).len(), 2, "off: losing it is no news");
        engine.set_system_enabled(0, true).unwrap();
        assert_eq!(seconds(&mut st, &engine, &key, false, 5).len(), 2, "on again, still locking");
        assert_eq!(seconds(&mut st, &engine, &key, true, 1).len(), 2);
    }

    /// A control channel's rate is per second on the air: a Capacity Plus site that keyed 10 s of
    /// the last 30 at 20 a second decodes 20 a second, not 6.7 (under its usual: a false alarm);
    /// one hardly on the air isn't judged; one that sends all the time, as ever.
    #[test]
    fn the_rate_is_a_second_on_the_air() {
        let rate = |secs: &[(f64, Option<f64>)]| problems::on_air_rate(secs.iter().map(|s| s.0).sum(), secs.iter().map(|s| air_share(s.1)).sum());
        let keyed: Vec<_> = (0..30).map(|i| if i < 10 { (20.0, Some(1000.0)) } else { (0.0, Some(0.0)) }).collect();
        assert_eq!(rate(&keyed), Some(20.0));
        assert_eq!(rate(&[(20.0, Some(1000.0)), (0.0, Some(0.0))]), None, "1 s on the air: not judged");
        assert_eq!(rate(&vec![(30.0, Some(1003.0)); 30]), Some(30.0), "always on (the count's timing a little over a second)");
        assert_eq!(rate(&vec![(30.0, None); 30]), Some(30.0), "not counted: all of it");
    }

    /// A site's usual starts from the history kept (earlier runs'), once it's read: yesterday's
    /// 15:00 is today's usual then, per second on the air.
    #[test]
    fn the_usual_starts_from_the_history_kept() {
        let (day, t) = (86_400, 20_000 * 86_400 + 15 * 3600);
        let history = Arc::new(Mutex::new(History::default()));
        for m in 0..15 {
            let values = [("s/cc/good".to_string(), [20.0, 0.0, 0.0]), ("s/cc/onAirMs".to_string(), [500.0, 0.0, 0.0])];
            history.lock().unwrap().insert(&Rollup { t: t + m * 60, values: values.into() });
        }
        history.lock().unwrap().insert(&Rollup { t: t + 900, values: [("s/cc/good".to_string(), [1.0, 0.0, 0.0])].into() });
        let mut w = SiteWatch::new();
        w.key = "s".into();
        history.lock().unwrap().loading = true;
        w.seed(Some(&history), |_| 0);
        assert!(!w.seeded, "not while it's still being read");
        history.lock().unwrap().loading = false;
        w.seed(Some(&history), |_| 0);
        assert!(w.seeded);
        assert_eq!(w.usual.rate(t + day), Some(40.0), "20 a second, half of each second on the air");
        assert_eq!(w.usual.rate(t + day + 3600), None);
        let mut none = SiteWatch::new();
        none.seed(None, |_| 0);
        assert!(none.seeded, "no history (the browser build): this run's minutes only");
    }

    /// A P25 control channel's coverage is the air it decoded over its symbol rate, as the engine says it.
    #[test]
    fn coverage_is_the_air_decoded_over_the_symbol_rate() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [851012500] }] }]
        }))
        .unwrap();
        let engine = Engine::new(cfg.engine_config(0.0, &Default::default())).unwrap();
        let status = engine.status();
        assert_eq!(status.sites[0].symbol_rate, Some(4800));
        let key = format!("{}/cc/airSym", status.sites[0].key);
        let mut st = Stats::new(&cfg, Shared::new(), |_| 0);
        for (t, total) in [(1.0, 0), (2.0, 3600)] {
            st.agg.begin(t);
            st.agg.counter(&key, total);
        }
        st.coverage(&status);
        assert_eq!(st.agg.get(&format!("{}/cc/coverage", status.sites[0].key)), Some(75.0));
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

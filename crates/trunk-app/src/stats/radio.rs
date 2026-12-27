//! The radio system as heard: talkgroups (first and last heard, calls and
//! airtime by hour), radios (when they transmitted, what they're affiliated
//! with, which talkgroups they use, who they talk with), and each frequency:
//! how well its voice decodes, and the calls on it no source covered. Fed by the session's events ([`Registry`]'s
//! `call_*` / `message` / `concluded`); kept per system across runs (saved as
//! JSON); asked by the dashboard ([`Registry::query`]).
//!
//! Every table is bounded: past its cap the least recently heard go.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use trunk_core::p25::crypt::algid_name;
use trunk_core::trunk::{SiteId, SystemId};
use trunk_core::dsp::inband::signal::Heard;
use trunk_core::trunk::calls::NotRecorded;
use trunk_core::trunk::Call;
use trunk_recorder_plugin::{UnitEvent, UnitWhat};

/// Caps per system: the least talkgroups kept ([`Caps`] sets the rest), and frequencies and logs.
const MAX_TGS: usize = 5000;
const MAX_FREQS: usize = 512;
pub const MAX_AFFILIATIONS: usize = 2000;
pub const MAX_LENGTHS: usize = 5000;
pub const MAX_TONES: usize = 5000;
const MAX_RECENT_TX: usize = 30;
const TOP_TGS: usize = 8;
/// Ciphers (ALGID, key ID) kept per talkgroup.
const MAX_CIPHERS: usize = 16;

/// How much of what a system's radio registry heard it keeps
/// (`storage.registryRadios` and `storage.registryDays`: [`Caps::of`]):
/// past a cap, the least recently heard talkgroups, radios and pairs go,
/// and those not heard for `days` go too. Talkgroups are a quarter of the
/// radios (5,000 at least) and pairs two and a half times them, as the
/// defaults are. What goes is told to the store as it goes (gone rows in
/// [`RegistryChanges`]), as anything else that changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub tgs: usize,
    pub units: usize,
    pub pairs: usize,
    /// Rows not heard for this long go (none: kept however old).
    pub days: Option<u32>,
}

impl Default for Caps {
    fn default() -> Self {
        Caps::of(&crate::config::StorageSettings::default())
    }
}

impl Caps {
    /// The caps `storage` sets: `registryRadios` radios a system (0: no
    /// cap, the days alone bounding it), `registryDays` (0: none).
    pub fn of(storage: &crate::config::StorageSettings) -> Caps {
        let days = (storage.registry_days > 0).then_some(storage.registry_days);
        match storage.registry_radios as usize {
            0 => Caps { tgs: usize::MAX, units: usize::MAX, pairs: usize::MAX, days },
            units => Caps { tgs: (units / 4).max(MAX_TGS), units, pairs: units.saturating_mul(5) / 2, days },
        }
    }
}

/// Hours of per-hour activity kept (a week).
const HOURS: i64 = 168;
/// A registry this young has no baseline: everything in it is "new".
const BASELINE_S: i64 = 3600;
/// "New": first heard within this long.
const NEW_S: i64 = 24 * 3600;
/// Smoothing for per-frequency averages (per call).
const EWMA: f32 = 0.1;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tg {
    pub first: i64,
    pub last: i64,
    /// The alpha tag its last named call carried: what it's called when
    /// neither a row nor the system's talkgroups name its number (a conventional
    /// row that files under the air's talkgroup names every one it hears).
    pub name: String,
    pub calls: u32,
    pub secs: f32,
    /// Calls that were encrypted.
    pub enc: u32,
    /// The ciphers its calls' encryption sync named: (ALGID, key ID, calls,
    /// last heard), most recent first.
    pub ciphers: Vec<(u8, u16, u32, i64)>,
    /// (hour = Unix s / 3600, its activity), oldest first, last week only:
    /// what a query of some hours counts (`calls`, `encPct`, `ciphers`).
    pub hours: VecDeque<(i64, TgHour)>,
    /// Its hours hold their own encryption ([`Tg::enc_by_hour`]): false
    /// only for one kept before they did (v0.3.0), until it's loaded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enc_hourly: bool,
    /// Where it was heard, a system with several sites only: each site's grants of it
    /// ([`Registry::copy_end`]). Few: a system's sites.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<TgSite>,
}

/// The hours a [`TgSite`] keeps one by one; before them, by day.
const SITE_HOURS: i64 = 24;

/// One site's part of a talkgroup: the grants of it that site's control channel made, whether or
/// not each was recorded and whichever copy was kept (so, over its sites, more than the talkgroup's
/// calls: one call heard on two sites is a grant on each), and the air they held. Written with its
/// talkgroup's row each time that changes, so kept small: by hour for a day, then by day for the
/// week (a site's week by hour made a busy multi-site system's registry write half as much again).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TgSite {
    /// The site (its id: a rename keeps it).
    pub site: SiteId,
    pub last: i64,
    /// (hour, (grants that ended in it, seconds of air)), oldest first, the last [`SITE_HOURS`].
    pub hours: VecDeque<(i64, (u32, f32))>,
    /// (day = hour / 24, (grants, seconds)), oldest first: the hours before those, for a week.
    #[serde(skip_serializing_if = "VecDeque::is_empty")]
    pub days: VecDeque<(i64, (u32, f32))>,
}

impl TgSite {
    /// A grant of `secs` of air, from `start` to `end` (Unix s).
    fn add(&mut self, start: i64, end: i64, secs: f32) {
        let h = end.div_euclid(3600);
        self.last = self.last.max(end);
        for (hh, air) in air_by_hour(start, end, secs) {
            bump_hour(&mut self.hours, hh, |v: &mut (u32, f32)| {
                v.1 += air;
                v.0 += (hh == h) as u32;
            }, Default::default);
        }
        // Hours older than a day go into their day; days older than a week go.
        let newest = self.hours.back().map_or(h, |x| x.0);
        while let Some(&(hh, (n, air))) = self.hours.front().filter(|x| x.0 <= newest - SITE_HOURS) {
            self.hours.pop_front();
            bump_hour(&mut self.days, hh.div_euclid(24), |v: &mut (u32, f32)| {
                v.0 += n;
                v.1 += air;
            }, Default::default);
        }
        let week = newest.div_euclid(24) - HOURS / 24;
        while self.days.front().is_some_and(|x| x.0 < week) {
            self.days.pop_front();
        }
    }

    /// Its grants and seconds of air in the last `hours` to `now`. Past [`SITE_HOURS`], by day: a
    /// day counts whole once any of its hours is in them (at the far end of a week, up to a day more).
    fn in_last(&self, now: i64, hours: i64) -> (u32, f32) {
        let h0 = now.div_euclid(3600) - hours + 1;
        let by_hour = window(&self.hours, now, hours).map(|(_, v)| *v);
        let by_day = self.days.iter().filter(move |(d, _)| hours > SITE_HOURS && d * 24 + 23 >= h0).map(|(_, v)| *v);
        by_hour.chain(by_day).fold((0, 0.0), |a, v| (a.0 + v.0, a.1 + v.1))
    }
}

/// A talkgroup's hour: the calls that ended in it, its seconds of air, and
/// the calls that were encrypted with the ciphers they named ((ALGID, key ID,
/// calls)). Kept as `[calls, seconds]`, with `encrypted, ciphers` after once
/// the hour had an encrypted call: a clear talkgroup's as it always was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "HourRow", into = "HourRow")]
pub struct TgHour {
    pub calls: u32,
    pub secs: f32,
    pub enc: u32,
    pub ciphers: Vec<(u8, u16, u32)>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum HourRow {
    Enc(u32, f32, u32, Vec<(u8, u16, u32)>),
    Clear(u32, f32),
}

impl From<HourRow> for TgHour {
    fn from(r: HourRow) -> Self {
        match r {
            HourRow::Enc(calls, secs, enc, ciphers) => TgHour { calls, secs, enc, ciphers },
            HourRow::Clear(calls, secs) => TgHour { calls, secs, ..Default::default() },
        }
    }
}

impl From<TgHour> for HourRow {
    fn from(h: TgHour) -> Self {
        if h.enc == 0 && h.ciphers.is_empty() {
            HourRow::Clear(h.calls, h.secs)
        } else {
            HourRow::Enc(h.calls, h.secs, h.enc, h.ciphers)
        }
    }
}

impl Tg {
    /// One kept before its hours held their encryption (v0.3.0): each hour
    /// gets its share of the encrypted calls, as its calls overall were, and
    /// each cipher its calls in the hour it was last heard; once (it's
    /// marked after). Without it, a talkgroup's ENC% read as clear for the
    /// week its older hours were in the window. Temporary, as migrate.rs:
    /// to drop it, delete this, `enc_hourly`, its use in `Registry::put` and its test.
    fn enc_by_hour(&mut self) {
        if std::mem::replace(&mut self.enc_hourly, true) || self.enc == 0 {
            return;
        }
        let share = self.enc.min(self.calls) as f64 / self.calls.max(1) as f64;
        for (h, v) in self.hours.iter_mut() {
            v.enc = (v.calls as f64 * share).round() as u32;
            v.ciphers.extend(self.ciphers.iter().filter(|c| c.3.div_euclid(3600) == *h).map(|&(a, k, n, _)| (a, k, n)));
        }
    }

    /// A call of it began or ended: keep the name it carried, if any.
    fn note_name(&mut self, c: &Call) {
        if let Some(t) = c.talkgroup_info.as_ref().filter(|t| !t.alpha_tag.is_empty()) {
            if t.alpha_tag != self.name {
                self.name = t.alpha_tag.clone();
            }
        }
    }
}

/// What talkgroup `tg` of system `name` is called: by a conventional row or
/// the system's talkgroups ([`Names::tg`]), else as its last named call was.
fn tg_alpha(system: SystemId, s: &SystemRadio, tg: u32, names: &Names) -> String {
    (names.tg)(system, tg)
        .map(|i| i.alpha_tag)
        .filter(|a| !a.is_empty())
        .or_else(|| s.tgs.get(&tg).map(|g| g.name.clone()))
        .unwrap_or_default()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Unit {
    pub first: i64,
    pub last: i64,
    /// When it last transmitted (0: never heard to).
    pub last_tx: i64,
    pub tx: u32,
    pub tx_secs: f32,
    /// The talkgroup it last affiliated with, and when.
    pub aff: Option<u32>,
    pub aff_t: i64,
    /// The site that told it, a system with several sites only (none: one site's system, or not known).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aff_site: Option<SiteId>,
    /// Registered (true) / deregistered (false), when heard.
    pub reg: Option<bool>,
    /// Talkgroups it transmitted on: (talkgroup, transmissions), most first.
    pub tgs: Vec<(u32, u32)>,
    /// Its latest transmissions: (Unix s, talkgroup, seconds).
    pub recent: VecDeque<(i64, u32, f32)>,
    /// The analog signalling its ID last came in (`signal_system`: "MDC1200",
    /// "FLEETSYNC"; empty: the system's own).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub signal: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pair {
    pub n: u32,
    pub last: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Freq {
    pub calls: u32,
    pub frames: u64,
    pub errors: u64,
    pub bad: u64,
    /// Smoothed per call.
    pub snr: Option<f32>,
    pub ferr: Option<f32>,
    pub clean: Option<f32>,
    pub last: i64,
    /// (hour, (calls, frames, errors, bad frames)), last week.
    pub hours: VecDeque<(i64, (u32, u64, u64, u64))>,
    /// Calls granted on it that no source covered (out of band): how many,
    /// the last (Unix s), and by hour, last week.
    pub out_of_band: u32,
    pub out_of_band_last: i64,
    pub out_of_band_hours: VecDeque<(i64, u32)>,
    /// The sites those calls (decoded, or out of band) were on, a system with several sites only,
    /// and when each last had one (Unix s): those of the week before its latest call.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<(SiteId, i64)>,
}

impl Freq {
    /// When it was last heard: a call decoded, or one out of band.
    fn heard(&self) -> i64 {
        self.last.max(self.out_of_band_last)
    }

    /// A call on it at `t` (Unix s), on `site` (none: its system keeps no sites). A site with none
    /// for a week (removed from the config, or moved off the frequency) goes.
    fn on_site(&mut self, site: Option<SiteId>, t: i64) {
        self.sites.retain(|x| Some(x.0) != site && x.1 > t - HOURS * 3600);
        self.sites.extend(site.map(|x| (x, t)));
    }

    /// Its sites' names now, the latest heard first.
    fn site_names(&self, system: SystemId, names: &Names) -> Vec<String> {
        self.sites.iter().rev().map(|x| (names.site)(system, x.0)).collect()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemRadio {
    /// When this system was first heard (Unix s).
    pub created: i64,
    pub tgs: HashMap<u32, Tg>,
    pub units: HashMap<u32, Unit>,
    /// Radios heard on one call, or in a unit-to-unit call: key `a << 32 | b`, a < b.
    pub pairs: HashMap<u64, Pair>,
    pub freqs: HashMap<u64, Freq>,
    /// (Unix s, unit, talkgroup), newest last.
    pub affiliations: VecDeque<(i64, u32, u32)>,
    /// (Unix s, talkgroup, seconds) of recent calls, newest last.
    pub lengths: VecDeque<(i64, u32, f32)>,
    /// The tone patterns its calls carried (pages, alerts, digits), newest last.
    pub tones: VecDeque<PatternSeen>,
    /// What changed since [`Registry::take_changes`] last took it (not saved).
    #[serde(skip)]
    changed: Changed,
    /// The tables' caps (the registry's, [`Registry::set_caps`]; not saved).
    #[serde(skip)]
    pub caps: Caps,
}

/// What changed in a system's registry, by row: which talkgroups, radios,
/// pairs and frequencies changed or went, and how many of the latest
/// affiliations, call lengths and tone patterns are new: what a store keeps
/// (cheap: a key for each row that changed).
#[derive(Clone, Debug, Default)]
struct Changed {
    tgs: BTreeSet<u32>,
    units: BTreeSet<u32>,
    pairs: BTreeSet<u64>,
    freqs: BTreeSet<u64>,
    gone: Gone,
    affiliations: usize,
    lengths: usize,
    tones: usize,
    /// Tones heard on calls saved since ([`Registry::call_saved`]): (when, talkgroup, the call's path).
    tone_paths: Vec<(i64, u32, String)>,
}

impl Changed {
    fn tg(&mut self, k: u32) {
        self.tgs.insert(k);
    }
    fn unit(&mut self, k: u32) {
        self.units.insert(k);
    }
    fn pair(&mut self, k: u64) {
        self.pairs.insert(k);
    }
    fn freq(&mut self, k: u64) {
        self.freqs.insert(k);
    }
}

/// Rows that went (past a cap, the least recently heard).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gone {
    pub tgs: Vec<u32>,
    pub units: Vec<u32>,
    pub pairs: Vec<u64>,
    pub freqs: Vec<u64>,
}

/// A system's registry rows that changed since the last time they were
/// taken ([`Registry::take_changes`]), and those that went: what a store
/// writes to keep it a row at a time (rows of a database, lines appended to
/// a log), not all of it. [`SystemRadio::apply`] makes them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RegistryChanges {
    /// When the system was first heard (Unix s).
    pub created: i64,
    pub tgs: Vec<(u32, Tg)>,
    pub units: Vec<(u32, Unit)>,
    pub pairs: Vec<(u64, Pair)>,
    pub freqs: Vec<(u64, Freq)>,
    pub gone: Gone,
    /// The newest of each, appended since.
    pub affiliations: Vec<(i64, u32, u32)>,
    pub lengths: Vec<(i64, u32, f32)>,
    pub tones: Vec<PatternSeen>,
    /// The paths of calls saved since, for tones heard on them before (by when and talkgroup:
    /// [`PatternSeen::path`] of those with none yet).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tone_paths: Vec<(i64, u32, String)>,
}

/// A tone pattern heard on a call: when, on which talkgroup, the pattern as the call JSON and
/// plugins have it, and the call once it's saved.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PatternSeen {
    /// Unix s.
    pub t: i64,
    pub tg: u32,
    /// Where the call it was heard on is filed, once it's saved: what the call store,
    /// `callsQuery`'s `path` and `/api/v1/calls/{path}` know it by. "": not saved (yet, or at all).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The call it was heard on, this run (its `call_num`), until it's saved: not kept.
    #[serde(skip)]
    pub call: u64,
    #[serde(flatten)]
    pub pattern: trunk_recorder_plugin::TonePattern,
}

impl PatternSeen {
    fn frame(&self) -> bool {
        self.pattern.origin == "frame"
    }
    fn tones(&self) -> Vec<f32> {
        self.pattern.tones.iter().map(|&f| f as f32).collect()
    }
}

/// What the configuration says of a talkgroup.
#[derive(Clone, Debug, Default)]
pub struct TgInfo {
    pub alpha_tag: String,
    pub ignore: bool,
}

/// Lookups the queries need from outside ([`super::NameBook`]'s): a
/// talkgroup's name and Ignore flag, a radio's name, and a system's short
/// name (what a query asks by and an answer gives) and back.
pub struct Names<'a> {
    pub tg: &'a dyn Fn(SystemId, u32) -> Option<TgInfo>,
    pub unit: &'a dyn Fn(SystemId, u32) -> Option<String>,
    /// The system's signals a pattern heard on a talkgroup is (their ids).
    pub signals: &'a dyn Fn(SystemId, &Heard, u32) -> Vec<String>,
    pub name: &'a dyn Fn(SystemId) -> String,
    pub id: &'a dyn Fn(&str) -> Option<SystemId>,
    /// A site's name now (one no longer in the config: "Site <id>").
    pub site: &'a dyn Fn(SystemId, SiteId) -> String,
}

/// Each system's radios and talkgroups heard, by its id (a rename keeps them).
#[derive(Default)]
pub struct Registry {
    pub systems: BTreeMap<SystemId, SystemRadio>,
    /// Every system's caps ([`Registry::set_caps`]).
    caps: Caps,
}

fn pair_key(a: u32, b: u32) -> u64 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    (lo as u64) << 32 | hi as u64
}

/// A call's `secs` of air, ended at `end` (it began at `start`), by the hours it was on (those of the last
/// week; a channel held open past the hour isn't all the last one's): (hour, its seconds).
fn air_by_hour(start: i64, end: i64, secs: f32) -> impl Iterator<Item = (i64, f32)> {
    let last = end.div_euclid(3600);
    (start.div_euclid(3600).max(last - HOURS + 1)..=last).map(move |hh| {
        let on = (end.min((hh + 1) * 3600) - start.max(hh * 3600)).max(0) as f32;
        (hh, if end > start { secs * on / (end - start) as f32 } else { secs })
    })
}

fn bump_hour<T>(hours: &mut VecDeque<(i64, T)>, h: i64, f: impl FnOnce(&mut T), new: impl FnOnce() -> T) {
    // (Usually the last hour; a long call's air reaches back into earlier ones.)
    let at = hours.iter().rposition(|(hh, _)| *hh <= h);
    match at {
        Some(i) if hours[i].0 == h => f(&mut hours[i].1),
        _ => {
            let mut v = new();
            f(&mut v);
            hours.insert(at.map_or(0, |i| i + 1), (h, v));
        }
    }
    let last = hours.back().map_or(h, |(hh, _)| *hh);
    while hours.front().is_some_and(|(hh, _)| *hh <= last - HOURS) {
        hours.pop_front();
    }
}

/// Keep the `cap` most recently heard of `m` (when it's grown 10% past it); those that went.
fn evict<K: Copy + Eq + std::hash::Hash, V>(m: &mut HashMap<K, V>, cap: usize, last: impl Fn(&V) -> i64) -> Vec<K> {
    if m.len() <= cap.saturating_add(cap / 10) {
        return Vec::new();
    }
    let mut ts: Vec<i64> = m.values().map(&last).collect();
    let cut = ts.len() - cap;
    let (_, t, _) = ts.select_nth_unstable(cut);
    let t = *t;
    let gone: Vec<K> = m.iter().filter(|(_, v)| last(v) < t).map(|(k, _)| *k).collect();
    m.retain(|_, v| last(v) >= t);
    gone
}

/// Keys that went: no longer changed, gone instead.
fn went<K: Ord + Copy>(gone: Vec<K>, changed: &mut BTreeSet<K>, list: &mut Vec<K>) {
    for k in gone {
        changed.remove(&k);
        list.push(k);
    }
}

/// `v` with `new` appended, the oldest dropped past `cap`.
fn append<T: Clone>(v: &mut VecDeque<T>, new: &[T], cap: usize) {
    v.extend(new.iter().cloned());
    while v.len() > cap {
        v.pop_front();
    }
}

/// The newest `n` of `v` (those appended since), oldest first.
fn newest<T: Clone>(v: &VecDeque<T>, n: usize) -> Vec<T> {
    v.iter().skip(v.len().saturating_sub(n)).cloned().collect()
}

impl SystemRadio {
    fn new(t: i64) -> Self {
        SystemRadio { created: t, ..Default::default() }
    }

    fn has_baseline(&self, t: i64) -> bool {
        t - self.created >= BASELINE_S
    }

    fn unit(&mut self, unit: u32, t: i64) -> (&mut Unit, bool) {
        self.changed.unit(unit);
        let new = !self.units.contains_key(&unit);
        let u = self.units.entry(unit).or_insert_with(|| Unit { first: t, ..Default::default() });
        u.last = u.last.max(t);
        (u, new)
    }

    fn pair(&mut self, a: u32, b: u32, t: i64) {
        if a == b || a == 0 || b == 0 {
            return;
        }
        self.changed.pair(pair_key(a, b));
        let p = self.pairs.entry(pair_key(a, b)).or_default();
        p.n += 1;
        p.last = t;
    }

    fn evict(&mut self) {
        let c = &mut self.changed;
        let (tgs, units, pairs, freqs) = (evict(&mut self.tgs, self.caps.tgs, |v| v.last), evict(&mut self.units, self.caps.units, |v| v.last), evict(&mut self.pairs, self.caps.pairs, |v| v.last), evict(&mut self.freqs, MAX_FREQS, Freq::heard));
        went(tgs, &mut c.tgs, &mut c.gone.tgs);
        went(units, &mut c.units, &mut c.gone.units);
        went(pairs, &mut c.pairs, &mut c.gone.pairs);
        went(freqs, &mut c.freqs, &mut c.gone.freqs);
    }

    /// Let go of the rows not heard since `caps.days` before `now` (Unix
    /// s), as gone: what a store is told, as when a cap evicts them.
    fn expire(&mut self, now: i64) {
        let Some(days) = self.caps.days else { return };
        let before = now - i64::from(days) * 86_400;
        fn old<K: Copy, V>(m: &mut HashMap<K, V>, before: i64, last: impl Fn(&V) -> i64) -> Vec<K> {
            let gone: Vec<K> = m.iter().filter(|(_, v)| last(v) < before).map(|(k, _)| *k).collect();
            m.retain(|_, v| last(v) >= before);
            gone
        }
        let c = &mut self.changed;
        went(old(&mut self.tgs, before, |v| v.last), &mut c.tgs, &mut c.gone.tgs);
        went(old(&mut self.units, before, |v| v.last), &mut c.units, &mut c.gone.units);
        went(old(&mut self.pairs, before, |v| v.last), &mut c.pairs, &mut c.gone.pairs);
        went(old(&mut self.freqs, before, Freq::heard), &mut c.freqs, &mut c.gone.freqs);
    }

    /// Every row, as changes: the whole system, as it's stored (the one
    /// shape a registry is kept in: whole, or what changed).
    pub fn whole(&self) -> RegistryChanges {
        RegistryChanges {
            created: self.created,
            tgs: self.tgs.iter().map(|(k, v)| (*k, v.clone())).collect(),
            units: self.units.iter().map(|(k, v)| (*k, v.clone())).collect(),
            pairs: self.pairs.iter().map(|(k, v)| (*k, *v)).collect(),
            freqs: self.freqs.iter().map(|(k, v)| (*k, v.clone())).collect(),
            gone: Gone::default(),
            affiliations: self.affiliations.iter().copied().collect(),
            lengths: self.lengths.iter().copied().collect(),
            tones: self.tones.iter().cloned().collect(),
            tone_paths: Vec::new(),
        }
    }

    /// The system the stored rows `c` make (what a store loads).
    pub fn from_changes(c: &RegistryChanges) -> SystemRadio {
        let mut s = SystemRadio::new(c.created);
        s.apply(c);
        s
    }

    /// What changed since the last call, as rows (none: nothing did).
    fn take_changes(&mut self) -> Option<RegistryChanges> {
        let c = std::mem::take(&mut self.changed);
        let nothing = c.tgs.is_empty() && c.units.is_empty() && c.pairs.is_empty() && c.freqs.is_empty() && c.gone == Gone::default() && c.affiliations + c.lengths + c.tones == 0 && c.tone_paths.is_empty();
        if nothing {
            return None;
        }
        Some(RegistryChanges {
            created: self.created,
            tgs: c.tgs.iter().filter_map(|k| self.tgs.get(k).map(|v| (*k, v.clone()))).collect(),
            units: c.units.iter().filter_map(|k| self.units.get(k).map(|v| (*k, v.clone()))).collect(),
            pairs: c.pairs.iter().filter_map(|k| self.pairs.get(k).map(|v| (*k, *v))).collect(),
            freqs: c.freqs.iter().filter_map(|k| self.freqs.get(k).map(|v| (*k, v.clone()))).collect(),
            gone: c.gone,
            affiliations: newest(&self.affiliations, c.affiliations),
            lengths: newest(&self.lengths, c.lengths),
            tones: newest(&self.tones, c.tones),
            tone_paths: c.tone_paths,
        })
    }

    /// Make `c` (what [`Registry::take_changes`] gave) here: this system as
    /// it was then, from as it was when the changes before were taken.
    pub fn apply(&mut self, c: &RegistryChanges) {
        // (What went first: a row that went and was heard again since is among the changed.)
        for k in &c.gone.tgs {
            self.tgs.remove(k);
        }
        for k in &c.gone.units {
            self.units.remove(k);
        }
        for k in &c.gone.pairs {
            self.pairs.remove(k);
        }
        for k in &c.gone.freqs {
            self.freqs.remove(k);
        }
        self.tgs.extend(c.tgs.iter().cloned());
        self.units.extend(c.units.iter().cloned());
        self.pairs.extend(c.pairs.iter().cloned());
        self.freqs.extend(c.freqs.iter().cloned());
        append(&mut self.affiliations, &c.affiliations, MAX_AFFILIATIONS);
        append(&mut self.lengths, &c.lengths, MAX_LENGTHS);
        append(&mut self.tones, &c.tones, MAX_TONES);
        for (t, tg, path) in &c.tone_paths {
            self.tones.iter_mut().rev().filter(|h| h.t == *t && h.tg == *tg && h.path.is_empty()).for_each(|h| h.path = path.clone());
        }
    }
}

/// What a call's start told the registry: firsts, for the event feed.
#[derive(Default, Debug, PartialEq)]
pub struct Firsts {
    pub tg: bool,
    pub units: Vec<u32>,
}

impl Registry {
    fn sys(&mut self, system: SystemId, t: i64) -> &mut SystemRadio {
        let caps = self.caps;
        self.systems.entry(system).or_insert_with(|| SystemRadio { caps, ..SystemRadio::new(t) })
    }

    /// Put system `system` as a store gave it.
    pub fn put(&mut self, system: SystemId, mut s: SystemRadio) {
        s.caps = self.caps;
        // (Kept by an older version: its talkgroups' hours given their encryption.)
        s.tgs.values_mut().for_each(Tg::enc_by_hour);
        self.systems.insert(system, s);
    }

    /// Size every system's tables (now and as systems come); past a cap
    /// the least recently heard go on the next change.
    pub fn set_caps(&mut self, caps: Caps) {
        self.caps = caps;
        for s in self.systems.values_mut() {
            s.caps = caps;
        }
    }

    pub fn caps(&self) -> Caps {
        self.caps
    }

    /// System `system`'s radios whose IDs came in MDC1200, lowest first
    /// (shown in hex, as they're programmed).
    pub fn mdc_units(&self, system: SystemId) -> Vec<u32> {
        let Some(s) = self.systems.get(&system) else { return Vec::new() };
        let mut v: Vec<u32> = s.units.iter().filter(|(_, u)| u.signal == trunk_core::dsp::inband::units::Kind::Mdc1200.name()).map(|(k, _)| *k).collect();
        v.sort_unstable();
        v
    }

    /// How full it is: each system's talkgroups, radios and pairs against
    /// the caps (none: no cap), for the dashboard (Platform → Storage).
    pub fn fill(&self, names: &Names) -> Value {
        let cap = |n: usize| (n != usize::MAX).then_some(n);
        let systems: Vec<Value> = self.systems.iter().map(|(id, s)| json!({ "system": (names.name)(*id), "talkgroups": s.tgs.len(), "radios": s.units.len(), "pairs": s.pairs.len() })).collect();
        json!({ "caps": { "talkgroups": cap(self.caps.tgs), "radios": cap(self.caps.units), "pairs": cap(self.caps.pairs), "days": self.caps.days }, "systems": systems })
    }

    /// A call began (`t`: Unix s), on `site` (a system with several sites only). Returns what was
    /// heard for the first time (once the system has a baseline).
    pub fn call_start(&mut self, system: SystemId, c: &Call, site: Option<SiteId>, t: i64) -> Firsts {
        let s = self.sys(system, t);
        let base = s.has_baseline(t);
        let mut firsts = Firsts::default();
        if !c.unit_to_unit {
            s.changed.tg(c.talkgroup);
            let new = !s.tgs.contains_key(&c.talkgroup);
            let g = s.tgs.entry(c.talkgroup).or_insert_with(|| Tg { first: t, enc_hourly: true, ..Default::default() });
            g.last = t;
            g.note_name(c);
            firsts.tg = new && base;
        }
        if c.reason == Some(NotRecorded::NoSource) {
            s.changed.freq(c.freq_hz);
            let f = s.freqs.entry(c.freq_hz).or_default();
            f.out_of_band += 1;
            f.out_of_band_last = t;
            f.on_site(site, t);
            bump_hour(&mut f.out_of_band_hours, t.div_euclid(3600), |n: &mut u32| *n += 1, || 0);
            s.evict();
        }
        for src in &c.sources {
            if src.src != 0 && s.unit(src.src, t).1 && base {
                firsts.units.push(src.src);
            }
        }
        firsts
    }

    /// A call ended at `t` (Unix s): its airtime, its radios' transmissions
    /// and who they talked with. Returns radios heard for the first time.
    pub fn call_end(&mut self, system: SystemId, c: &Call, t: i64) -> Vec<u32> {
        let s = self.sys(system, t);
        let base = s.has_baseline(t);
        let secs = (c.last_update_s - c.start_s).max(0.0) as f32;
        let start = t - secs.round() as i64;
        let h = t.div_euclid(3600);
        if !c.unit_to_unit {
            s.changed.tg(c.talkgroup);
            let g = s.tgs.entry(c.talkgroup).or_insert_with(|| Tg { first: start, enc_hourly: true, ..Default::default() });
            g.last = t;
            g.note_name(c);
            g.calls += 1;
            g.secs += secs;
            // (A site not heard for a week, removed from the config or no longer kept, goes.)
            g.sites.retain(|x| x.last > t - HOURS * 3600);
            g.enc += c.encrypted as u32;
            if let Some(cp) = c.cipher {
                note_cipher(&mut g.ciphers, cp.algid, cp.keyid, t);
            }
            // Its air in the hours it was on; the call, its encryption and cipher in the last.
            for (hh, air) in air_by_hour(start, t, secs) {
                bump_hour(&mut g.hours, hh, |v: &mut TgHour| {
                    v.secs += air;
                    if hh == h {
                        v.calls += 1;
                        v.enc += c.encrypted as u32;
                        if let Some(cp) = c.cipher {
                            match v.ciphers.iter_mut().find(|x| (x.0, x.1) == (cp.algid, cp.keyid)) {
                                Some(x) => x.2 += 1,
                                None => v.ciphers.push((cp.algid, cp.keyid, 1)),
                            }
                        }
                    }
                }, TgHour::default);
            }
            append(&mut s.lengths, &[(t, c.talkgroup, secs)], MAX_LENGTHS);
            s.changed.lengths += 1;
        }
        let mut firsts = Vec::new();
        // Each talker's turn: from when it was first heard to the next's (or the end).
        let srcs: Vec<_> = c.sources.iter().filter(|x| x.src != 0).collect();
        for (i, x) in srcs.iter().enumerate() {
            let until = srcs.get(i + 1).map_or(c.last_update_s, |n| n.time_s);
            let turn = (until - x.time_s).max(0.0) as f32;
            let at = start + (x.time_s - c.start_s).max(0.0).round() as i64;
            let (u, new) = s.unit(x.src, at);
            if new && base {
                firsts.push(x.src);
            }
            u.last_tx = u.last_tx.max(at);
            if let Some(k) = x.signal {
                u.signal = k.name().into();
            }
            u.tx += 1;
            u.tx_secs += turn;
            match u.tgs.iter_mut().find(|(g, _)| *g == c.talkgroup) {
                Some((_, n)) => *n += 1,
                None => u.tgs.push((c.talkgroup, 1)),
            }
            u.tgs.sort_by_key(|x| std::cmp::Reverse(x.1));
            u.tgs.truncate(TOP_TGS);
            u.recent.push_back((at, c.talkgroup, turn));
            while u.recent.len() > MAX_RECENT_TX {
                u.recent.pop_front();
            }
        }
        for w in srcs.windows(2) {
            s.pair(w[0].src, w[1].src, t);
        }
        if c.unit_to_unit && srcs.len() == 1 {
            // A private call: the talkgroup field is the radio called.
            s.pair(srcs[0].src, c.talkgroup, t);
        }
        s.evict();
        firsts
    }

    /// Site `site`'s copy of a call ended at `t` (Unix s), a system with several sites: the
    /// talkgroup was active there for as long as its channel was held. Counted from each site's
    /// own grants, so a call dropped as a duplicate of another site's, and one nothing recorded,
    /// count where they were heard.
    pub fn copy_end(&mut self, system: SystemId, c: &Call, site: SiteId, t: i64) {
        if c.unit_to_unit {
            return;
        }
        let secs = (c.last_update_s - c.start_s).max(0.0) as f32;
        let start = t - secs.round() as i64;
        let s = self.sys(system, t);
        s.changed.tg(c.talkgroup);
        let g = s.tgs.entry(c.talkgroup).or_insert_with(|| Tg { first: start, enc_hourly: true, ..Default::default() });
        let i = g.sites.iter().position(|x| x.site == site).unwrap_or_else(|| {
            g.sites.push(TgSite { site, ..Default::default() });
            g.sites.len() - 1
        });
        g.sites[i].add(start, t, secs);
    }

    /// What a radio did ([`UnitEvent`]): affiliation, registration, a private call, … Returns the
    /// radio and talkgroup of an affiliation it hadn't.
    /// `site`: the site that told it, a system with several sites only.
    pub fn unit(&mut self, system: SystemId, e: &UnitEvent, site: Option<SiteId>, t: i64) -> Option<(u32, u32)> {
        let unit = e.unit;
        match &e.what {
            UnitWhat::Affiliation | UnitWhat::Location => {
                let talkgroup = e.talkgroup.unwrap_or(0);
                let s = self.sys(system, t);
                let (u, _) = s.unit(unit, t);
                let changed = u.aff != Some(talkgroup);
                u.aff = Some(talkgroup);
                u.aff_t = t;
                u.aff_site = site;
                if changed {
                    append(&mut s.affiliations, &[(t, unit, talkgroup)], MAX_AFFILIATIONS);
                    s.changed.affiliations += 1;
                }
                changed.then_some((unit, talkgroup))
            }
            UnitWhat::Registration | UnitWhat::Deregistration => {
                let s = self.sys(system, t);
                let (u, _) = s.unit(unit, t);
                u.reg = Some(e.what == UnitWhat::Registration);
                if e.what == UnitWhat::Deregistration {
                    u.aff = None;
                    u.aff_site = None;
                }
                None
            }
            // (The radio it called is one too.)
            UnitWhat::PrivateCall | UnitWhat::AnswerRequest => {
                let s = self.sys(system, t);
                s.unit(unit, t);
                if let Some(called) = e.talkgroup {
                    s.unit(called, t);
                }
                None
            }
            UnitWhat::Acknowledge | UnitWhat::DataGrant | UnitWhat::CallAlert | UnitWhat::EmergencyAlarm => {
                // Only when it's already known: these repeat.
                if let Some(s) = self.systems.get_mut(&system) {
                    if let Some(u) = s.units.get_mut(&unit) {
                        u.last = u.last.max(t);
                        s.changed.unit(unit);
                    }
                }
                None
            }
            // (Where it is, and what it's called, are the engine's and the call's.)
            UnitWhat::Position { .. } | UnitWhat::Alias { .. } | UnitWhat::Other => None,
        }
    }

    /// A recorded call's file (Trunk Recorder's call JSON): how its frequency decoded.
    /// `site`: the one its copy was kept from, a system with several sites only.
    pub fn concluded(&mut self, system: SystemId, record: &trunk_recorder_plugin::CallRecord, site: Option<SiteId>, t: i64) {
        let freq = record.freq;
        let (mut frames, mut errors, mut bad) = (0u64, 0u64, 0u64);
        for i in &record.error_list {
            frames += i.frames;
            errors += i.error_count;
            bad += i.bad_frames;
        }
        let s = self.sys(system, t);
        s.changed.freq(freq);
        let f = s.freqs.entry(freq).or_default();
        let ewma = |old: Option<f32>, new: Option<f64>| match (old, new) {
            (o, None) => o,
            (None, Some(n)) => Some(n as f32),
            (Some(o), Some(n)) => Some(o + EWMA * (n as f32 - o)),
        };
        f.calls += 1;
        f.frames += frames;
        f.errors += errors;
        f.bad += bad;
        f.snr = ewma(f.snr, record.snr);
        f.ferr = ewma(f.ferr, Some(record.freq_error as f64));
        f.clean = ewma(f.clean, record.clean_voice_pct);
        f.last = t;
        f.on_site(site, t);
        bump_hour(&mut f.hours, t.div_euclid(3600), |v: &mut (u32, u64, u64, u64)| {
            v.0 += 1;
            v.1 += frames;
            v.2 += errors;
            v.3 += bad;
        }, || (0, 0, 0, 0));
        s.evict();
    }

    /// A tone pattern heard on talkgroup `tg` of `system` at `t` (Unix s), as it was told, on the
    /// call numbered `call` this run ([`Registry::call_saved`] files it with that call).
    pub fn tone_pattern(&mut self, system: SystemId, tg: u32, call: u64, pattern: &trunk_recorder_plugin::TonePattern, t: i64) {
        let s = self.sys(system, t);
        append(&mut s.tones, &[PatternSeen { t, tg, path: String::new(), call, pattern: pattern.clone() }], MAX_TONES);
        s.changed.tones += 1;
    }

    /// Call `call` (its `call_num`, this run) of `system` is saved, filed at `path`: the tones heard
    /// on it are filed with it (what the tones log's ▶ plays).
    pub fn call_saved(&mut self, system: SystemId, call: u64, path: &str) {
        let Some(s) = self.systems.get_mut(&system) else { return };
        for h in s.tones.iter_mut().rev().filter(|h| h.call == call && h.path.is_empty()) {
            h.path = path.to_string();
            s.changed.tone_paths.push((h.t, h.tg, h.path.clone()));
        }
    }

    /// Let go of what each system hasn't heard for its caps' days (`now`:
    /// Unix s): the next [`Registry::take_changes`] has them as gone.
    pub fn expire(&mut self, now: i64) {
        for s in self.systems.values_mut() {
            s.expire(now);
        }
    }

    /// Each system's rows that changed since the last call ([`RegistryChanges`]):
    /// what's kept (a store appends them, and writes a system whole now and
    /// then; the browser writes the systems they name whole).
    pub fn take_changes(&mut self) -> Vec<(SystemId, RegistryChanges)> {
        self.systems.iter_mut().filter_map(|(id, s)| s.take_changes().map(|c| (*id, c))).collect()
    }

    /// Forget system `system` (none: every system), what it changed since
    /// it was last taken too; the radios and talkgroups it had heard.
    pub fn forget(&mut self, system: Option<SystemId>) -> (usize, usize) {
        let gone: Vec<SystemId> = self.systems.keys().filter(|id| system.is_none_or(|s| s == **id)).copied().collect();
        gone.iter().filter_map(|n| self.systems.remove(n)).fold((0, 0), |(u, t), s| (u + s.units.len(), t + s.tgs.len()))
    }

    /// Load a system kept whole ([`SystemRadio::whole`], as JSON; a bad one is ignored).
    pub fn load(&mut self, system: SystemId, json: &str) {
        if let Ok(c) = serde_json::from_str::<RegistryChanges>(json) {
            self.put(system, SystemRadio::from_changes(&c));
        }
    }

    /// `radioQuery {what, system, key?, hours?, limit?}` (what: summary, talkgroups, units, tg, sites, unit, freqs, tones, lengths) at `now` (Unix s):
    /// the reply's body (the caller adds `type` and `id`).
    pub fn query(&self, q: &Value, now: i64, names: &Names) -> Value {
        let what = q["what"].as_str().unwrap_or("summary");
        if what == "summary" {
            let systems: serde_json::Map<String, Value> = self.systems.iter().map(|(id, s)| ((names.name)(*id), summary(*id, s, now, names))).collect();
            let cap = |n: usize| (n != usize::MAX).then_some(n);
            return json!({ "what": what, "systems": systems, "caps": { "talkgroups": cap(self.caps.tgs), "radios": cap(self.caps.units), "days": self.caps.days } });
        }
        let Some(name) = q["system"].as_str() else { return json!({ "what": what, "error": "which system?" }) };
        let Some((system, s)) = (names.id)(name).and_then(|id| Some((id, self.systems.get(&id)?))) else { return json!({ "what": what, "system": name, "rows": [] }) };
        let hours = q["hours"].as_i64().unwrap_or(24).clamp(1, HOURS);
        // Up to the registry's own cap: a client may ask for every radio heard.
        let limit = q["limit"].as_u64().unwrap_or(500).min(self.caps.units as u64) as usize;
        let key = q["key"].as_u64().map(|k| k as u32);
        let mut out = match what {
            "talkgroups" => talkgroups(system, s, now, hours, limit, names),
            "units" => units(system, s, now, hours, limit, names),
            "tg" => match key {
                Some(k) => tg_detail(system, s, k, now, hours, names),
                None => json!({ "error": "which talkgroup?" }),
            },
            // Where a talkgroup is heard (null: it never was).
            "sites" => match key {
                Some(k) => json!({ "tg": k, "sites": s.tgs.get(&k).map(|g| tg_sites(system, s, k, g, now, hours, names)) }),
                None => json!({ "error": "which talkgroup?" }),
            },
            "unit" => match key {
                Some(k) => unit_detail(system, s, k, now, names),
                None => json!({ "error": "which radio?" }),
            },
            "freqs" => freqs(system, s, now, hours, names),
            "tones" => tones(system, s, now, hours, limit, names),
            "lengths" => json!({ "histogram": histogram(s.lengths.iter().filter(|l| l.0 > now - hours * 3600).map(|l| l.2)) }),
            _ => json!({ "error": format!("unknown query {what}") }),
        };
        out["what"] = json!(what);
        out["system"] = json!(name);
        out
    }
}

/// Call-length histogram: bins from 1 s, doubling (the last open-ended).
pub const LENGTH_BINS: [f32; 9] = [0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0];

fn histogram(lengths: impl Iterator<Item = f32>) -> Value {
    let mut h = [0u32; LENGTH_BINS.len()];
    for l in lengths {
        let i = LENGTH_BINS.iter().rposition(|&b| l >= b).unwrap_or(0);
        h[i] += 1;
    }
    json!({ "edges": LENGTH_BINS, "counts": h })
}

/// A call under (algid, keyid), at `t`: counted, moved to the front.
fn note_cipher(list: &mut Vec<(u8, u16, u32, i64)>, algid: u8, keyid: u16, t: i64) {
    let n = match list.iter().position(|x| x.0 == algid && x.1 == keyid) {
        Some(i) => list.remove(i).2,
        None => 0,
    };
    list.insert(0, (algid, keyid, n + 1, t));
    list.truncate(MAX_CIPHERS);
}

fn is_new(s: &SystemRadio, first: i64, now: i64) -> bool {
    first > now - NEW_S && first - s.created >= BASELINE_S
}

/// The hours of `per_hour` in the last `hours` to `now`, each with its place
/// among them (0: the oldest).
fn window<T>(per_hour: &VecDeque<(i64, T)>, now: i64, hours: i64) -> impl Iterator<Item = (usize, &T)> {
    let h1 = now.div_euclid(3600);
    let h0 = h1 - hours + 1;
    per_hour.iter().filter(move |(h, _)| *h >= h0 && *h <= h1).map(move |(h, v)| ((h - h0) as usize, v))
}

/// A talkgroup's per-hour activity over the last `hours`, oldest first: (calls, seconds).
fn hourly(g: &Tg, now: i64, hours: i64) -> (Vec<u32>, Vec<f32>) {
    let (mut c, mut sec) = (vec![0u32; hours as usize], vec![0f32; hours as usize]);
    for (i, x) in window(&g.hours, now, hours) {
        c[i] = x.calls;
        sec[i] = (x.secs * 10.0).round() / 10.0;
    }
    (c, sec)
}

/// A talkgroup's ciphers in the last `hours`: (ALGID, key ID, calls, last
/// heard), most recent first.
fn ciphers_in(g: &Tg, now: i64, hours: i64) -> Vec<(u8, u16, u32, i64)> {
    let mut out: Vec<(u8, u16, u32, i64)> = Vec::new();
    for (_, x) in window(&g.hours, now, hours) {
        for &(a, k, n) in &x.ciphers {
            match out.iter_mut().find(|x| (x.0, x.1) == (a, k)) {
                Some(x) => x.2 += n,
                None => out.push((a, k, n, g.ciphers.iter().find(|x| (x.0, x.1) == (a, k)).map_or(0, |x| x.3))),
            }
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.3));
    out
}

/// Each site `g` has, by its grants in the last `hours`, most active first: (site, grants, seconds, last heard ever).
fn site_air(g: &Tg, now: i64, hours: i64) -> Vec<(SiteId, u32, f32, i64)> {
    let mut v: Vec<_> = g
        .sites
        .iter()
        .map(|x| {
            let (calls, secs) = x.in_last(now, hours);
            (x.site, calls, secs, x.last)
        })
        .collect();
    v.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.1.cmp(&a.1)).then(b.3.cmp(&a.3)));
    v
}

/// Whether the first of `secs` (airtime, most first) is ahead of the second, as the dashboard shows
/// them (to 0.1 s): a site leads only if it has more than the next, not the same, or it is alone.
fn leads(secs: &[f32]) -> bool {
    let tenths = |x: f32| (x as f64 * 10.0).round();
    match secs {
        [] => false,
        [a] => *a > 0.0,
        [a, b, ..] => tenths(*a) > tenths(*b),
    }
}

/// Where a talkgroup was heard in the last `hours`, and where its radios are: a row for each site it
/// had grants on in them, or has radios affiliated at now, the most active first (airtime, then
/// grants): `{site, siteId, calls, secs, share (of the sites' airtime, %), last (ever), affiliated, top}`.
/// `top` marks the first, when it leads ([`leads`]: not on a tie). Empty for a talkgroup of a system with one site.
fn tg_sites(system: SystemId, s: &SystemRadio, tg: u32, g: &Tg, now: i64, hours: i64, names: &Names) -> Vec<Value> {
    if g.sites.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<(SiteId, u32, f32, i64, u32)> = site_air(g, now, hours).into_iter().map(|(site, calls, secs, last)| (site, calls, secs, last, 0)).collect();
    for site in s.units.values().filter(|u| u.aff == Some(tg)).filter_map(|u| u.aff_site) {
        match rows.iter_mut().find(|r| r.0 == site) {
            Some(r) => r.4 += 1,
            None => rows.push((site, 0, 0.0, 0, 1)),
        }
    }
    rows.retain(|r| r.1 > 0 || r.4 > 0);
    rows.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.1.cmp(&a.1)).then(b.4.cmp(&a.4)).then(b.3.cmp(&a.3)));
    let air: f32 = rows.iter().map(|r| r.2).sum();
    let lead = leads(&rows.iter().map(|r| r.2).collect::<Vec<_>>());
    rows.iter()
        .enumerate()
        .map(|(i, &(site, calls, secs, last, aff))| {
            json!({
                "site": (names.site)(system, site), "siteId": site, "calls": calls, "secs": (secs as f64 * 10.0).round() / 10.0,
                "share": if air > 0.0 { (secs as f64 * 1000.0 / air as f64).round() / 10.0 } else { 0.0 },
                "last": last, "affiliated": aff, "top": i == 0 && lead,
            })
        })
        .collect()
}

fn tg_row(system: SystemId, s: &SystemRadio, tg: u32, g: &Tg, now: i64, hours: i64, names: &Names) -> Value {
    let info = (names.tg)(system, tg);
    let (c, sec) = hourly(g, now, hours);
    let calls = c.iter().sum::<u32>();
    let mut sites = site_air(g, now, hours);
    sites.retain(|r| r.1 > 0);
    let enc: u32 = window(&g.hours, now, hours).map(|(_, x)| x.enc).sum();
    json!({
        "tg": tg,
        "alphaTag": tg_alpha(system, s, tg, names),
        "known": info.is_some(),
        "ignore": info.as_ref().is_some_and(|i| i.ignore),
        "first": g.first, "last": g.last,
        "calls": calls, "secs": (sec.iter().sum::<f32>() as f64 * 10.0).round() / 10.0,
        "totalCalls": g.calls,
        "encPct": if calls > 0 { (enc.min(calls) as f64 * 1000.0 / calls as f64).round() / 10.0 } else { 0.0 },
        "new": is_new(s, g.first, now),
        "ciphers": ciphers_in(g, now, hours).into_iter().map(|(a, k, n, t)| json!({ "algid": a, "keyId": k, "name": algid_name(a), "calls": n, "last": t })).collect::<Vec<_>>(),
        "hourly": c,
        "site": sites.first().filter(|_| leads(&sites.iter().map(|r| r.2).collect::<Vec<_>>())).map(|r| (names.site)(system, r.0)),
        "siteCount": sites.len(),
    })
}

fn talkgroups(system: SystemId, s: &SystemRadio, now: i64, hours: i64, limit: usize, names: &Names) -> Value {
    let since = now - hours * 3600;
    let mut rows: Vec<(u32, &Tg)> = s.tgs.iter().filter(|(_, g)| g.last >= since).map(|(k, g)| (*k, g)).collect();
    // Busiest first (airtime in the range), then most recent.
    let air = |g: &Tg| g.hours.iter().filter(|h| h.0 >= since.div_euclid(3600)).map(|h| h.1.secs).sum::<f32>();
    rows.sort_by(|a, b| air(b.1).total_cmp(&air(a.1)).then(b.1.last.cmp(&a.1.last)));
    let total = rows.len();
    let rows: Vec<Value> = rows.into_iter().take(limit).map(|(k, g)| tg_row(system, s, k, g, now, hours, names)).collect();
    json!({ "hours": hours, "total": total, "rows": rows })
}

fn partners(s: &SystemRadio, unit: u32, n: usize) -> Vec<(u32, u32)> {
    let mut p: Vec<(u32, u32)> = s
        .pairs
        .iter()
        .filter_map(|(k, v)| {
            let (a, b) = ((k >> 32) as u32, *k as u32);
            if a == unit {
                Some((b, v.n))
            } else if b == unit {
                Some((a, v.n))
            } else {
                None
            }
        })
        .collect();
    p.sort_by_key(|x| std::cmp::Reverse(x.1));
    p.truncate(n);
    p
}

fn unit_row(system: SystemId, s: &SystemRadio, id: u32, u: &Unit, now: i64, names: &Names, partners_n: usize) -> Value {
    json!({
        "unit": id,
        "alias": (names.unit)(system, id).unwrap_or_default(),
        "first": u.first, "last": u.last, "lastTx": if u.last_tx > 0 { Some(u.last_tx) } else { None },
        "tx": u.tx, "txSecs": (u.tx_secs as f64 * 10.0).round() / 10.0,
        "aff": u.aff, "affT": if u.aff.is_some() { Some(u.aff_t) } else { None }, "reg": u.reg,
        "tgs": u.tgs,
        "partners": if partners_n > 0 { partners(s, id, partners_n) } else { Vec::new() },
        "new": is_new(s, u.first, now),
    })
}

fn units(system: SystemId, s: &SystemRadio, now: i64, hours: i64, limit: usize, names: &Names) -> Value {
    let since = now - hours * 3600;
    let mut rows: Vec<(u32, &Unit)> = s.units.iter().filter(|(_, u)| u.last >= since).map(|(k, u)| (*k, u)).collect();
    rows.sort_by(|a, b| b.1.last_tx.cmp(&a.1.last_tx).then(b.1.last.cmp(&a.1.last)));
    let total = rows.len();
    // Partners only for the first rows (a scan of the pairs each).
    let rows: Vec<Value> = rows.into_iter().take(limit).enumerate().map(|(i, (k, u))| unit_row(system, s, k, u, now, names, if i < 100 { 3 } else { 0 })).collect();
    json!({ "hours": hours, "total": total, "rows": rows })
}

fn tg_detail(system: SystemId, s: &SystemRadio, tg: u32, now: i64, hours: i64, names: &Names) -> Value {
    let Some(g) = s.tgs.get(&tg) else { return json!({ "tg": tg, "row": null }) };
    // Who talks on it, and who is affiliated with it now.
    let mut talkers: Vec<(u32, u32, i64)> = s.units.iter().filter_map(|(k, u)| u.tgs.iter().find(|x| x.0 == tg).map(|x| (*k, x.1, u.last_tx))).collect();
    talkers.sort_by_key(|x| std::cmp::Reverse(x.1));
    talkers.truncate(60);
    let affiliated: Vec<u32> = s.units.iter().filter(|(_, u)| u.aff == Some(tg)).map(|(k, _)| *k).take(200).collect();
    let alias = |u: u32| (names.unit)(system, u).unwrap_or_default();
    json!({
        "tg": tg,
        "row": tg_row(system, s, tg, g, now, hours, names),
        "week": hourly(g, now, HOURS).0,
        "talkers": talkers.iter().map(|&(u, n, t)| json!({ "unit": u, "alias": alias(u), "n": n, "lastTx": t })).collect::<Vec<_>>(),
        "affiliated": affiliated.iter().map(|&u| json!({ "unit": u, "alias": alias(u) })).collect::<Vec<_>>(),
        "lengths": histogram(s.lengths.iter().filter(|l| l.1 == tg && l.0 > now - hours * 3600).map(|l| l.2)),
    })
}

fn unit_detail(system: SystemId, s: &SystemRadio, id: u32, now: i64, names: &Names) -> Value {
    let Some(u) = s.units.get(&id) else { return json!({ "unit": id, "row": null }) };
    let tg_name = |tg: u32| tg_alpha(system, s, tg, names);
    let partners = partners(s, id, 24);
    json!({
        "unit": id,
        "row": unit_row(system, s, id, u, now, names, 0),
        "recent": u.recent.iter().rev().map(|&(t, tg, secs)| json!({ "t": t, "tg": tg, "alphaTag": tg_name(tg), "secs": (secs as f64 * 10.0).round() / 10.0 })).collect::<Vec<_>>(),
        "affiliations": s.affiliations.iter().rev().filter(|a| a.1 == id).take(50).map(|&(t, _, tg)| json!({ "t": t, "tg": tg, "alphaTag": tg_name(tg) })).collect::<Vec<_>>(),
        "tgs": u.tgs.iter().map(|&(tg, n)| json!({ "tg": tg, "alphaTag": tg_name(tg), "n": n })).collect::<Vec<_>>(),
        "partners": partners.iter().map(|&(p, n)| json!({ "unit": p, "alias": (names.unit)(system, p).unwrap_or_default(), "n": n })).collect::<Vec<_>>(),
    })
}

/// Each frequency: how its voice decoded (`rows`: those with a call
/// recorded), and the calls on it out of band in the last `hours`
/// (`outOfBand`, the most first); each with its `sites`, by name (none: a system of one site).
fn freqs(system: SystemId, s: &SystemRadio, now: i64, hours: i64, names: &Names) -> Value {
    let mut rows: Vec<Value> = s
        .freqs
        .iter()
        .filter(|(_, f)| f.calls > 0)
        .map(|(hz, f)| {
            let (mut c, mut fr, mut er, mut bd) = (0u32, 0u64, 0u64, 0u64);
            // Each hour's share of voice frames that couldn't be decoded, %.
            let mut spark = vec![Value::Null; hours as usize];
            for (i, &(n, frames, errors, bad)) in window(&f.hours, now, hours) {
                c += n;
                fr += frames;
                er += errors;
                bd += bad;
                if frames > 0 {
                    spark[i] = json!((bad as f64 * 1000.0 / frames as f64).round() / 10.0);
                }
            }
            json!({
                "freqHz": hz, "sites": f.site_names(system, names), "calls": c, "frames": fr, "errors": er,
                "errPerFrame": if fr > 0 { Some((er as f64 / fr as f64 * 1000.0).round() / 1000.0) } else { None },
                "totalCalls": f.calls,
                "allErrPerFrame": if f.frames > 0 { Some((f.errors as f64 / f.frames as f64 * 1000.0).round() / 1000.0) } else { None },
                "badPct": if fr > 0 { Some((bd as f64 * 1000.0 / fr as f64).round() / 10.0) } else { None },
                "allBadPct": if f.frames > 0 { Some((f.bad as f64 * 1000.0 / f.frames as f64).round() / 10.0) } else { None },
                "snr": f.snr.map(|v| (v as f64 * 10.0).round() / 10.0),
                "freqError": f.ferr.map(|v| v.round()),
                "clean": f.clean.map(|v| (v as f64 * 10.0).round() / 10.0),
                "last": f.last,
                "hourly": spark,
            })
        })
        .collect();
    rows.sort_by_key(|r| r["freqHz"].as_u64());
    let mut out_of_band: Vec<(u32, Value)> = s
        .freqs
        .iter()
        .filter_map(|(hz, f)| {
            let mut spark = vec![0u32; hours as usize];
            for (i, &n) in window(&f.out_of_band_hours, now, hours) {
                spark[i] = n;
            }
            let n: u32 = spark.iter().sum();
            (n > 0).then(|| (n, json!({ "freqHz": hz, "sites": f.site_names(system, names), "calls": n, "totalCalls": f.out_of_band, "last": f.out_of_band_last, "hourly": spark })))
        })
        .collect();
    out_of_band.sort_by(|a, b| b.0.cmp(&a.0).then(a.1["freqHz"].as_u64().cmp(&b.1["freqHz"].as_u64())));
    json!({ "hours": hours, "rows": rows, "outOfBand": out_of_band.into_iter().map(|x| x.1).collect::<Vec<_>>() })
}

/// The tones log: the patterns heard over the last `hours`, alike ones
/// together (same talkgroup, pattern and digits, tones as close as a signal
/// matches them), most recently heard first, each named by the system's
/// signals as they are now.
fn tones(system: SystemId, s: &SystemRadio, now: i64, hours: i64, limit: usize, names: &Names) -> Value {
    use trunk_core::dsp::inband::pattern::{format_plan, PatternKind};
    use trunk_core::dsp::inband::tables::{identify_one, identify_pair, tolerance};
    let span = |t: &[f32]| (t.iter().copied().fold(f32::MAX, f32::min), t.iter().copied().fold(0.0, f32::max));
    let alike = |a: &PatternSeen, b: &PatternSeen| {
        let (pa, pb) = (&a.pattern, &b.pattern);
        let (ta, tb) = (a.tones(), b.tones());
        a.tg == b.tg
            && pa.pattern == pb.pattern
            && (pa.digits.as_str(), pa.knox) == (pb.digits.as_str(), pb.knox)
            && if pa.pattern == PatternKind::Sequence {
                // A chirp or a selective call heard with a tone more or less at
                // either end (the vocoder drops some): the same sweep.
                let ((alo, ahi), (blo, bhi)) = (span(&ta), span(&tb));
                (alo - blo).abs() <= 32.0 && (ahi - bhi).abs() <= 32.0
            } else {
                ta.len() == tb.len() && ta.iter().zip(&tb).all(|(&x, &y)| (x - y).abs() <= tolerance(x, a.frame() && b.frame()))
            }
    };
    let mut groups: Vec<Vec<&PatternSeen>> = Vec::new();
    for h in s.tones.iter().rev().filter(|h| h.t > now - hours * 3600) {
        match groups.iter_mut().find(|g| alike(g[0], h)) {
            Some(g) => g.push(h),
            None => groups.push(vec![h]),
        }
    }
    let total = groups.len();
    let rows: Vec<Value> = groups
        .iter()
        .take(limit)
        .map(|g| {
            let (h, p) = (g[0], &g[0].pattern);
            let lengths: Vec<f64> = (0..p.lengths.len())
                .map(|k| {
                    let mut v: Vec<f64> = g.iter().filter_map(|x| x.pattern.lengths.get(k).copied()).collect();
                    v.sort_by(f64::total_cmp);
                    v[v.len() / 2]
                })
                .collect();
            let mut formats: BTreeMap<&str, u32> = BTreeMap::new();
            let mut radios: BTreeMap<u32, u32> = BTreeMap::new();
            for x in g {
                if !x.pattern.format.is_empty() {
                    *formats.entry(x.pattern.format.as_str()).or_default() += 1;
                }
                if x.pattern.src > 0 {
                    *radios.entry(x.pattern.src as u32).or_default() += 1;
                }
            }
            let mut radios: Vec<(u32, u32)> = radios.into_iter().collect();
            radios.sort_by_key(|r| std::cmp::Reverse(r.1));
            let format = formats.iter().max_by_key(|f| f.1).map_or("", |f| *f.0);
            // Which paging codes it may be, likeliest first; none: custom tones.
            // One tone is a code only held like a group call (8 s): a shorter
            // one is an alert tone, a beep speech misread or a tone in the background.
            let tones = h.tones();
            let frame = g.iter().all(|x| x.frame());
            let mut ids: Vec<String> = match (p.pattern, tones.as_slice()) {
                (PatternKind::TwoTone, &[a, b]) => identify_pair(a, b, frame, format_plan(format)),
                (PatternKind::Long, &[f]) if lengths[0] >= 6.0 => identify_one(f, frame),
                _ => Vec::new(),
            };
            ids.truncate(4);
            let lens: Vec<f32> = lengths.iter().map(|&s| s as f32).collect();
            let heard = Heard { kind: p.pattern, hz: &tones, lengths: &lens, digits: &p.digits, knox: p.knox, frame };
            let info = (names.tg)(system, h.tg);
            json!({
                "tg": h.tg,
                "alphaTag": info.as_ref().map_or("", |i| i.alpha_tag.as_str()),
                "pattern": p.pattern,
                "tones": p.tones,
                "lengths": lengths,
                "digits": p.digits,
                "knox": p.knox,
                "cycles": p.cycles,
                "format": format,
                "text": p.text,
                "count": g.len(),
                "first": g.last().map_or(0, |x| x.t),
                "last": h.t,
                "radios": radios.iter().take(3).map(|&(u, n)| json!({ "unit": u, "name": (names.unit)(system, u), "n": n })).collect::<Vec<Value>>(),
                "frame": frame,
                "ids": ids,
                "signals": (names.signals)(system, &heard, g[0].tg),
                // The newest call it was heard on that was kept (▶ plays it).
                "callPath": g.iter().map(|x| x.path.as_str()).find(|p| !p.is_empty()),
            })
        })
        .collect();
    json!({ "hours": hours, "total": total, "rows": rows })
}

fn summary(system: SystemId, s: &SystemRadio, now: i64, names: &Names) -> Value {
    let day = now - NEW_S;
    let new_tgs: Vec<Value> = s
        .tgs
        .iter()
        .filter(|(_, g)| is_new(s, g.first, now))
        .map(|(k, g)| json!({ "tg": k, "first": g.first, "alphaTag": tg_alpha(system, s, *k, names) }))
        .collect();
    let unknown = s.tgs.iter().filter(|(k, g)| g.last >= day && (names.tg)(system, **k).is_none()).count();
    json!({
        "since": s.created,
        "talkgroups": s.tgs.len(),
        "tgs24h": s.tgs.values().filter(|g| g.last >= day).count(),
        "units": s.units.len(),
        "units1h": s.units.values().filter(|u| u.last >= now - 3600).count(),
        "units24h": s.units.values().filter(|u| u.last >= day).count(),
        "newUnits24h": s.units.values().filter(|u| is_new(s, u.first, now)).count(),
        "newTgs": new_tgs,
        "unknownTgs24h": unknown,
        "baseline": s.has_baseline(now),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use trunk_core::trunk::{CallSource, CipherId};

    fn call(tg: u32, units: &[(u32, f64)], start: f64, end: f64) -> Call {
        Call {
            talkgroup: tg,
            start_s: start,
            last_update_s: end,
            sources: units.iter().map(|&(src, t)| CallSource { src, time_s: t, ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    #[allow(clippy::type_complexity)]
    fn no_signals(_: SystemId, _: &Heard, _: u32) -> Vec<String> {
        Vec::new()
    }

    fn names() -> (impl Fn(SystemId, u32) -> Option<TgInfo>, impl Fn(SystemId, u32) -> Option<String>) {
        (|_: SystemId, tg: u32| (tg == 100).then(|| TgInfo { alpha_tag: "Fire Dispatch".into(), ignore: false }), |_: SystemId, u: u32| (u == 7).then(|| "E7".to_string()))
    }

    /// The tests' systems: a short name and its id.
    const SYSTEMS: [&str; 6] = ["x", "y", "z", "dcfd", "conv", "nowhere"];

    fn sid(name: &str) -> SystemId {
        SystemId(SYSTEMS.iter().position(|n| *n == name).unwrap_or_else(|| panic!("a test system: {name}")) as u32 + 1)
    }

    fn sidof(name: &str) -> Option<SystemId> {
        SYSTEMS.contains(&name).then(|| sid(name))
    }

    /// The tests' sites: 1 West, 2 East, 3 North.
    fn site_name(_: SystemId, x: SiteId) -> String {
        ["West", "East", "North"].get(x.0 as usize - 1).map_or_else(|| format!("Site {x}"), |n| n.to_string())
    }

    fn site_of(name: &str) -> SiteId {
        SiteId(["West", "East", "North"].iter().position(|n| *n == name).unwrap() as u32 + 1)
    }

    fn sname(id: SystemId) -> String {
        SYSTEMS[id.0 as usize - 1].to_string()
    }

    #[test]
    fn a_long_calls_air_is_in_the_hours_it_was_on() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000 / 3600 * 3600 + 1800;
        // 2½ hours held open, from half past: half an hour, an hour, an hour.
        r.call_end(sid("x"), &call(100, &[], 0.0, 9000.0), t0 + 9000);
        r.call_end(sid("x"), &call(100, &[], 0.0, 10.0), t0 + 9010);
        let (calls, secs) = hourly(&r.systems[&sid("x")].tgs[&100], t0 + 9010, 4);
        assert_eq!(calls, [0, 0, 0, 2], "a call counts in the hour it ended");
        assert_eq!(secs, [1800.0, 3600.0, 3600.0, 10.0]);
    }

    #[test]
    fn calls_make_talkgroups_units_and_pairs() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let c = call(100, &[(7, 0.0), (8, 4.0)], 0.0, 10.0);
        assert_eq!(r.call_start(sid("dcfd"), &c, None, t0), Firsts::default(), "no baseline yet: nothing is 'first'");
        r.call_end(sid("dcfd"), &c, t0 + 10);
        let s = &r.systems[&sid("dcfd")];
        assert_eq!(s.tgs[&100].calls, 1);
        assert_eq!(s.tgs[&100].secs, 10.0);
        assert_eq!(s.units[&7].tx, 1);
        assert_eq!(s.units[&7].tx_secs, 4.0);
        assert_eq!(s.units[&8].tx_secs, 6.0);
        assert_eq!(s.pairs[&pair_key(8, 7)].n, 1);
        // Two hours on, a new talkgroup is "first heard".
        let c2 = call(200, &[(9, 0.0)], 0.0, 3.0);
        let f = r.call_start(sid("dcfd"), &c2, None, t0 + 7200);
        assert!(f.tg);
        assert_eq!(f.units, vec![9]);
        r.call_end(sid("dcfd"), &c2, t0 + 7203);
        // Radios whose IDs came in MDC1200 (shown in hex), kept as it's saved.
        use trunk_core::dsp::inband::units::Kind;
        let mut c3 = call(300, &[(0x1c13, 0.0), (0x0703, 1.0), (1_011_270, 2.0)], 0.0, 3.0);
        c3.sources[0].signal = Some(Kind::Mdc1200);
        c3.sources[1].signal = Some(Kind::Mdc1200);
        c3.sources[2].signal = Some(Kind::FleetSync);
        r.call_end(sid("conv"), &c3, t0 + 7210);
        assert_eq!(r.mdc_units(sid("conv")), [0x0703, 0x1c13]);
        assert!(r.mdc_units(sid("nowhere")).is_empty());
        let saved: Unit = serde_json::from_value(serde_json::to_value(&r.systems[&sid("conv")].units[&0x1c13]).unwrap()).unwrap();
        assert_eq!(saved.signal, "MDC1200");
        assert!(serde_json::to_value(&r.systems[&sid("dcfd")].units[&7]).unwrap().get("signal").is_none(), "none: not saved");

        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let q = r.query(&json!({ "what": "talkgroups", "system": "dcfd", "hours": 24 }), t0 + 7300, &n);
        assert_eq!(q["total"], 2);
        assert_eq!(q["rows"][0]["tg"], 100, "busiest first");
        assert_eq!(q["rows"][0]["alphaTag"], "Fire Dispatch");
        assert_eq!(q["rows"][1]["known"], false);
        assert_eq!(q["rows"][1]["new"], true);
        let q = r.query(&json!({ "what": "unit", "system": "dcfd", "key": 7 }), t0 + 7300, &n);
        assert_eq!(q["row"]["alias"], "E7");
        assert_eq!(q["partners"][0]["unit"], 8);
        let q = r.query(&json!({ "what": "summary" }), t0 + 7300, &n);
        assert_eq!(q["systems"]["dcfd"]["unknownTgs24h"], 1);
        assert_eq!(q["systems"]["dcfd"]["newTgs"][0]["tg"], 200);
    }

    /// A site's copy of a call, `tg` from `start` to `end`.
    fn copy(tg: u32, site: u16, start: f64, end: f64) -> Call {
        Call { site: Some(site), ..call(tg, &[], start, end) }
    }

    fn affiliate(r: &mut Registry, unit: u32, tg: u32, site: &str, t: i64) {
        let e = UnitEvent { system_id: sid("dcfd").0, short_name: "dcfd".into(), site: site.into(), unit, talkgroup: Some(tg), what: UnitWhat::Affiliation, ..Default::default() };
        r.unit(sid("dcfd"), &e, Some(site_of(site)), t);
    }

    #[test]
    fn no_site_is_most_active_on_a_tie() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let d = sid("dcfd");
        r.copy_end(d, &copy(100, 0, 0.0, 2.0), site_of("West"), t0);
        r.copy_end(d, &copy(100, 1, 0.0, 2.0), site_of("East"), t0);
        // Within the 0.1 s the dashboard shows is level too; and a talkgroup of one site is its own leader.
        r.copy_end(d, &copy(101, 0, 0.0, 2.04), site_of("West"), t0);
        r.copy_end(d, &copy(101, 1, 0.0, 2.01), site_of("East"), t0);
        r.copy_end(d, &copy(102, 0, 0.0, 3.0), site_of("West"), t0);
        r.copy_end(d, &copy(102, 1, 0.0, 2.0), site_of("East"), t0);
        affiliate(&mut r, 1, 999, "West", t0); // (the system is asked for by name, which a radio's event tells)
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let now = t0 + 60;
        let tops = |key: u32| {
            let q = r.query(&json!({ "what": "sites", "system": "dcfd", "key": key, "hours": 24 }), now, &n);
            q["sites"].as_array().unwrap().iter().map(|x| x["top"] == true).collect::<Vec<_>>()
        };
        assert_eq!(tops(100), [false, false], "the same airtime: none leads");
        assert_eq!(tops(101), [false, false], "the same to the tenth of a second");
        assert_eq!(tops(102), [true, false], "one ahead leads");
        for tg in [100, 102] {
            r.call_end(d, &call(tg, &[], 0.0, 2.0), t0); // (the list is of the conversations' talkgroups)
        }
        let list = r.query(&json!({ "what": "talkgroups", "system": "dcfd", "hours": 24 }), now, &n);
        let row = |tg: u32| list["rows"].as_array().unwrap().iter().find(|x| x["tg"] == tg).unwrap().clone();
        assert_eq!((row(100)["site"].clone(), row(100)["siteCount"].clone()), (json!(null), json!(2)), "level: no site named, both counted");
        assert_eq!(row(102)["site"], "West");
    }

    #[test]
    fn a_talkgroup_is_counted_on_each_site_that_granted_it() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let d = sid("dcfd");
        // West held it 30 s and 20 s, East 10 s; the call is one (East's copy dropped): its own counts are the call's.
        r.copy_end(d, &copy(100, 0, 0.0, 30.0), site_of("West"), t0 + 30);
        r.copy_end(d, &copy(100, 1, 0.0, 10.0), site_of("East"), t0 + 30);
        r.copy_end(d, &copy(100, 0, 0.0, 20.0), site_of("West"), t0 + 3600 * 2);
        // A private call is no talkgroup's.
        r.copy_end(d, &Call { unit_to_unit: true, ..copy(300, 0, 0.0, 5.0) }, site_of("West"), t0);
        assert!(!r.systems[&d].tgs.contains_key(&300));
        affiliate(&mut r, 7, 100, "East", t0);
        affiliate(&mut r, 8, 100, "East", t0);
        affiliate(&mut r, 9, 100, "North", t0);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let ask = |r: &Registry, hours: i64| r.query(&json!({ "what": "sites", "system": "dcfd", "key": 100, "hours": hours }), t0 + 3600 * 2 + 60, &n);
        let q = ask(&r, 24);
        let rows = q["sites"].as_array().unwrap();
        assert_eq!(rows.iter().map(|x| x["site"].as_str().unwrap()).collect::<Vec<_>>(), ["West", "East", "North"], "most active first, then radios alone");
        assert_eq!((rows[0]["calls"].clone(), rows[0]["secs"].clone(), rows[0]["share"].clone()), (json!(2), json!(50.0), json!(83.3)));
        assert_eq!((rows[1]["calls"].clone(), rows[1]["affiliated"].clone()), (json!(1), json!(2)));
        assert_eq!((rows[2]["calls"].clone(), rows[2]["affiliated"].clone(), rows[2]["top"].clone()), (json!(0), json!(1), json!(false)));
        assert_eq!(rows.iter().map(|x| x["top"] == true).collect::<Vec<_>>(), [true, false, false]);
        // The last hour: West's later grant alone; East's last heard is still told.
        let q = ask(&r, 1);
        let rows = q["sites"].as_array().unwrap();
        assert_eq!((rows[0]["site"].clone(), rows[0]["calls"].clone(), rows[0]["secs"].clone()), (json!("West"), json!(1), json!(20.0)));
        assert_eq!(rows[1]["site"], "East");
        assert_eq!((rows[1]["calls"].clone(), rows[1]["last"].clone()), (json!(0), json!(t0 + 30)));
        // The list says the most active site and how many were heard (its calls are the conversation's, ended once).
        r.call_end(d, &call(100, &[], 0.0, 20.0), t0 + 3600 * 2);
        let list = r.query(&json!({ "what": "talkgroups", "system": "dcfd", "hours": 24 }), t0 + 3600 * 2 + 60, &n);
        assert_eq!((list["rows"][0]["site"].clone(), list["rows"][0]["siteCount"].clone()), (json!("West"), json!(2)));
        // Kept, and read back.
        let again: Tg = serde_json::from_value(serde_json::to_value(&r.systems[&d].tgs[&100]).unwrap()).unwrap();
        assert_eq!(again.sites.len(), 2);
        // A radio that deregisters is no longer at a site.
        let off = UnitEvent { system_id: d.0, site: "East".into(), unit: 7, what: UnitWhat::Deregistration, ..Default::default() };
        r.unit(d, &off, Some(site_of("East")), t0 + 60);
        let rows = ask(&r, 24)["sites"].clone();
        assert_eq!(rows[1]["affiliated"], 1);
    }

    #[test]
    fn a_sites_week_is_kept_by_day_past_its_last_day() {
        let mut r = Registry::default();
        let d = sid("dcfd");
        // A grant of 10 s each hour for four days, then one now.
        let t0 = 1_700_006_400; // (a day's start: 19676 × 86400)
        for h in 0..96 {
            r.copy_end(d, &copy(100, 0, 0.0, 10.0), site_of("West"), t0 + h * 3600 + 1800);
        }
        let now = t0 + 96 * 3600 + 1800;
        r.copy_end(d, &copy(100, 0, 0.0, 10.0), site_of("West"), now);
        let x = &r.systems[&d].tgs[&100].sites[0];
        assert!(x.hours.len() <= SITE_HOURS as usize + 1 && x.days.len() <= 4, "a day by hour, the rest by day: {} hours, {} days", x.hours.len(), x.days.len());
        assert_eq!(x.in_last(now, 1), (1, 10.0));
        assert_eq!(x.in_last(now, 24), (24, 240.0), "the last day, by hour");
        assert_eq!(x.in_last(now, 168), (97, 970.0), "the week: every grant");
        // Days older than a week go.
        let later = now + 8 * 86_400;
        r.copy_end(d, &copy(100, 0, 0.0, 10.0), site_of("West"), later);
        let x = &r.systems[&d].tgs[&100].sites[0];
        assert_eq!((x.in_last(later, 168), x.days.len()), ((1, 10.0), 0));
        // As saved: ids, no names.
        let row = serde_json::to_value(&r.systems[&d].tgs[&100]).unwrap();
        assert_eq!(row["sites"][0]["site"], 1);
        // A site not heard for a week (removed, or no longer kept) goes with the talkgroup's next call.
        r.call_end(d, &call(100, &[], 0.0, 5.0), later + 7 * 86_400 + 1);
        assert!(r.systems[&d].tgs[&100].sites.is_empty());
    }

    #[test]
    fn a_talkgroup_of_one_site_has_no_sites() {
        let mut r = Registry::default();
        let c = call(100, &[], 0.0, 10.0);
        r.call_end(sid("dcfd"), &c, 1_700_000_010);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let q = r.query(&json!({ "what": "sites", "system": "dcfd", "key": 100 }), 1_700_000_100, &n);
        assert_eq!(q["sites"], json!([]));
        let q = r.query(&json!({ "what": "sites", "system": "dcfd", "key": 101 }), 1_700_000_100, &n);
        assert_eq!(q["sites"], json!(null), "never heard");
        let q = r.query(&json!({ "what": "tg", "system": "dcfd", "key": 100 }), 1_700_000_100, &n);
        assert_eq!((q["row"]["site"].clone(), q["row"]["siteCount"].clone()), (json!(null), json!(0)));
        assert!(serde_json::to_value(&r.systems[&sid("dcfd")].tgs[&100]).unwrap().get("sites").is_none(), "none: not saved");
    }

    #[test]
    fn a_talkgroup_nothing_names_is_named_as_its_calls_were() {
        // A conventional catch-all that files under the air's talkgroup names every one it hears.
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let mut c = call(7, &[], 0.0, 2.0);
        c.talkgroup_info = Some(trunk_core::trunk::Talkgroup { number: 7, alpha_tag: "Townville (other)".into(), ..Default::default() });
        r.call_start(sid("conv"), &c, None, t0);
        r.call_end(sid("conv"), &c, t0 + 2);
        // A later call that carried no name keeps it.
        c.talkgroup_info = None;
        r.call_end(sid("conv"), &c, t0 + 5);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let q = r.query(&json!({ "what": "talkgroups", "system": "conv", "hours": 24 }), t0 + 10, &n);
        assert_eq!((q["rows"][0]["alphaTag"].as_str(), q["rows"][0]["known"].as_bool()), (Some("Townville (other)"), Some(false)));
    }

    /// A radio's emergency alarm, and the other things it does that repeat, refresh a radio the
    /// registry knows and never add one; a position and an alias are the engine's to keep.
    #[test]
    fn a_radios_emergency_refreshes_it() {
        let mut r = Registry::default();
        let did = |unit, what| UnitEvent { unit, talkgroup: Some(100), what, ..Default::default() };
        r.unit(sid("x"), &did(7, UnitWhat::Registration), None, 10);
        r.unit(sid("x"), &did(7, UnitWhat::EmergencyAlarm), None, 50);
        r.unit(sid("x"), &did(9, UnitWhat::EmergencyAlarm), None, 50);
        assert_eq!(r.unit(sid("x"), &did(7, UnitWhat::Position { lat: 38.9, lon: -77.0 }), None, 90), None);
        let x = &r.systems[&sid("x")];
        assert_eq!((x.units[&7].last, x.units.contains_key(&9)), (50, false), "a known radio is refreshed by its alarm, an unknown one isn't made");
    }

    #[test]
    fn affiliations_and_saving() {
        let mut r = Registry::default();
        let m = UnitEvent { unit: 42, talkgroup: Some(100), what: UnitWhat::Affiliation, ..Default::default() };
        assert_eq!(r.unit(sid("x"), &m, None, 10), Some((42, 100)));
        assert_eq!(r.unit(sid("x"), &m, None, 11), None, "the same again isn't news");
        let rec = trunk_recorder_plugin::CallRecord {
            freq: 851_000_000,
            snr: Some(20.0),
            freq_error: -30,
            clean_voice_pct: Some(98.0),
            error_list: vec![trunk_recorder_plugin::ErrorInterval { frames: 100, error_count: 5, bad_frames: 1, ..Default::default() }],
            ..Default::default()
        };
        r.concluded(sid("x"), &rec, None, 20);
        assert_eq!(r.take_changes().len(), 1);
        assert!(r.take_changes().is_empty());
        let mut back = Registry::default();
        back.load(sid("x"), &serde_json::to_string(&r.systems[&sid("x")].whole()).unwrap());
        assert_eq!(back.systems[&sid("x")].units[&42].aff, Some(100));
        assert_eq!(back.systems[&sid("x")].freqs[&851_000_000].errors, 5);
        let (tg, unit) = names();
        let q = back.query(&json!({ "what": "freqs", "system": "x" }), 30, &Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name });
        assert_eq!(q["rows"][0]["errPerFrame"], 0.05);
    }

    #[test]
    fn tones_log_groups_alike_pages() {
        use trunk_recorder_plugin::TonePattern;
        let page = |tones: [f64; 2], src| TonePattern { pattern: trunk_recorder_plugin::PatternKind::TwoTone, tones: tones.to_vec(), lengths: vec![0.98, 2.98], format: "Quick Call II".into(), src, origin: "frame".into(), ..Default::default() };
        let mut r = Registry::default();
        r.tone_pattern(sid("x"), 100, 1, &page([781.25, 875.0], 7), 1000);
        r.tone_pattern(sid("x"), 100, 2, &page([781.25, 875.0], 7), 2000);
        r.tone_pattern(sid("x"), 100, 3, &page([1593.75, 1468.75], 8), 3000);
        r.tone_pattern(sid("x"), 200, 4, &page([781.25, 875.0], 9), 4000);
        // Call 1 was kept, call 2 (the newer hearing of the same page) not.
        r.call_saved(sid("x"), 1, "x/2026/12/12/100-1000_851012500");
        let (tg, unit) = names();
        // Named by the system's signals as they are now.
        let signals = |_: SystemId, h: &Heard, tg: u32| if tg == 100 && h.hz.first().is_some_and(|&a| (a - 781.25).abs() < 1.0) { vec!["NORWALK_EMS".to_string()] } else { Vec::new() };
        let q = r.query(&json!({ "what": "tones", "system": "x", "hours": 24 }), 5000, &Names { tg: &tg, unit: &unit, signals: &signals, name: &sname, id: &sidof, site: &site_name });
        assert_eq!(q["total"], 3, "one page on two talkgroups is two rows");
        let rows = q["rows"].as_array().unwrap();
        assert_eq!((rows[0]["tg"].as_u64(), rows[0]["count"].as_u64()), (Some(200), Some(1)), "most recent first");
        let norwalk = &rows[2];
        assert_eq!((norwalk["count"].as_u64(), norwalk["first"].as_i64(), norwalk["last"].as_i64()), (Some(2), Some(1000), Some(2000)));
        assert_eq!(norwalk["alphaTag"], "Fire Dispatch");
        assert_eq!(norwalk["format"], "Quick Call II");
        assert_eq!(norwalk["radios"][0]["name"], "E7");
        assert_eq!(norwalk["ids"][0], "QC2 126/128 (268)");
        assert_eq!(norwalk["signals"][0], "NORWALK_EMS");
        assert_eq!(rows[1]["ids"][0], "QC2 173/170");
        assert_eq!(rows[0]["signals"].as_array().map(Vec::len), Some(0), "another talkgroup");
        assert_eq!(norwalk["callPath"], "x/2026/12/12/100-1000_851012500", "the newest call it was heard on that was kept");
        assert!(rows[0]["callPath"].is_null(), "none kept");
    }

    #[test]
    fn frequencies_no_source_covered_are_listed_apart_from_decoding() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let oob = |hz| Call { freq_hz: hz, reason: Some(NotRecorded::NoSource), ..call(100, &[], 0.0, 1.0) };
        for (hz, at) in [(860_000_000, t0), (860_000_000, t0 + 60), (861_000_000, t0 + 7200)] {
            r.call_start(sid("x"), &oob(hz), None, at);
        }
        // Another reason isn't out of band.
        r.call_start(sid("x"), &Call { freq_hz: 862_000_000, reason: Some(NotRecorded::NoRecorder), ..call(100, &[], 0.0, 1.0) }, None, t0);
        r.concluded(sid("x"), &trunk_recorder_plugin::CallRecord { freq: 851_000_000, ..Default::default() }, None, t0);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let q = r.query(&json!({ "what": "freqs", "system": "x", "hours": 24 }), t0 + 7300, &n);
        assert_eq!(q["rows"].as_array().unwrap().len(), 1, "decoding: only frequencies with a call recorded");
        assert_eq!(q["rows"][0]["freqHz"], 851_000_000u64);
        let o = &q["outOfBand"];
        assert_eq!((o[0]["freqHz"].as_u64(), o[0]["calls"].as_u64(), o[0]["last"].as_i64()), (Some(860_000_000), Some(2), Some(t0 + 60)), "the most first");
        assert_eq!(o[1]["freqHz"], 861_000_000u64);
        assert_eq!(o[0]["hourly"].as_array().unwrap().len(), 24);
        assert_eq!(o.as_array().unwrap().len(), 2);
        // Out of the range asked: not listed (all time still counted).
        let q = r.query(&json!({ "what": "freqs", "system": "x", "hours": 1 }), t0 + 7300, &n);
        assert_eq!(q["outOfBand"], json!([{ "freqHz": 861_000_000u64, "sites": [], "calls": 1, "totalCalls": 1, "last": t0 + 7200, "hourly": [1] }]));
        // Kept across runs.
        let mut back = Registry::default();
        back.load(sid("x"), &serde_json::to_string(&r.systems[&sid("x")].whole()).unwrap());
        assert_eq!(back.systems[&sid("x")].freqs[&860_000_000].out_of_band, 2);
    }

    #[test]
    fn a_frequency_names_the_sites_its_calls_were_on() {
        let mut r = Registry::default();
        let (d, t0) = (sid("dcfd"), 1_700_000_000);
        let rec = |freq| trunk_recorder_plugin::CallRecord { freq, ..Default::default() };
        let oob = |hz| Call { freq_hz: hz, reason: Some(NotRecorded::NoSource), ..call(100, &[], 0.0, 1.0) };
        // Two sites share 851.0; 852.0 is East's alone; no source covers North's 860.0.
        for (hz, site, at) in [(851_000_000, "West", 0), (851_000_000, "East", 5), (851_000_000, "West", 9), (852_000_000, "East", 9)] {
            r.concluded(d, &rec(hz), Some(site_of(site)), t0 + at);
        }
        r.call_start(d, &oob(860_000_000), Some(site_of("North")), t0);
        // A system of one site keeps none.
        r.concluded(sid("x"), &rec(851_000_000), None, t0);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let ask = |r: &Registry, system: &str, now: i64| r.query(&json!({ "what": "freqs", "system": system, "hours": 24 }), now, &n);
        // Kept across runs, by id.
        let mut back = Registry::default();
        back.load(d, &serde_json::to_string(&r.systems[&d].whole()).unwrap());
        for r in [&r, &back] {
            let q = ask(r, "dcfd", t0 + 60);
            assert_eq!([&q["rows"][0]["sites"], &q["rows"][1]["sites"], &q["outOfBand"][0]["sites"]], [&json!(["West", "East"]), &json!(["East"]), &json!(["North"])], "the latest heard first");
        }
        assert_eq!(ask(&r, "x", t0 + 60)["rows"][0]["sites"], json!([]));
        assert!(serde_json::to_value(&r.systems[&sid("x")].freqs[&851_000_000]).unwrap().get("sites").is_none(), "none: not saved");
        // West moves off 851.0: a week on, only East is named.
        let later = t0 + 8 * 86_400;
        r.concluded(d, &rec(851_000_000), Some(site_of("East")), later);
        assert_eq!(ask(&r, "dcfd", later)["rows"][0]["sites"], json!(["East"]));
    }

    /// The rows taken as they change, made over the registry as it was
    /// when last taken, are the registry: what went past a cap and what was
    /// heard again since, the newest affiliations, lengths and tones too.
    #[test]
    fn changes_taken_by_row_make_the_registry() {
        let mut r = Registry::default();
        r.call_end(sid("x"), &call(100, &[(1, 0.0), (2, 1.0)], 0.0, 3.0), 3);
        assert_eq!(r.take_changes().len(), 1);
        assert!(r.take_changes().is_empty(), "nothing since");
        let mut kept = r.systems[&sid("x")].clone();
        // Past the caps: radios and pairs go, the oldest first.
        let n = (Caps::default().pairs / 5 + Caps::default().pairs / 40) as u32;
        for i in 0..n {
            let talkers: Vec<(u32, f64)> = (0..6).map(|k| (10_000 + 6 * i + k, k as f64)).collect();
            r.call_end(sid("x"), &call(200 + i % 50, &talkers, 0.0, 6.0), 10 + i as i64);
        }
        // Radio 1 went, and is heard again.
        r.call_end(sid("x"), &call(100, &[(1, 0.0)], 0.0, 2.0), 100_000);
        r.unit(sid("x"), &UnitEvent { unit: 1, talkgroup: Some(300), what: UnitWhat::Affiliation, ..Default::default() }, None, 100_001);
        r.tone_pattern(sid("x"), 100, 77, &trunk_recorder_plugin::TonePattern { origin: "frame".into(), ..Default::default() }, 100_002);
        r.concluded(sid("x"), &trunk_recorder_plugin::CallRecord { freq: 851_000_000, ..Default::default() }, None, 100_003);
        let changes = r.take_changes();
        let (_, c) = &changes[0];
        assert!(!c.gone.units.is_empty() && !c.gone.pairs.is_empty() && c.gone.units.contains(&2), "{} radios, {} pairs went", c.gone.units.len(), c.gone.pairs.len());
        assert!(c.units.iter().any(|(u, _)| *u == 1), "radio 1 heard again");
        assert!(c.units.len() < r.systems[&sid("x")].units.len() + c.gone.units.len(), "only what changed");
        kept.apply(c);
        assert_eq!(serde_json::to_value(&kept).unwrap(), serde_json::to_value(&r.systems[&sid("x")]).unwrap());
        // The whole system as rows, made again: what a store imports and loads.
        let again = SystemRadio::from_changes(&r.systems[&sid("x")].whole());
        assert_eq!(serde_json::to_value(&again).unwrap(), serde_json::to_value(&r.systems[&sid("x")]).unwrap());
        // As a log's line, and back.
        let line = serde_json::to_string(c).unwrap();
        assert_eq!(serde_json::from_str::<RegistryChanges>(&line).unwrap().units.len(), c.units.len());
        // Its call saved later: the path is a change of its own, which makes the tone's again.
        r.call_saved(sid("x"), 77, "x/a");
        let changes = r.take_changes();
        assert_eq!(changes[0].1.tone_paths, [(100_002, 100, "x/a".to_string())]);
        let back: RegistryChanges = serde_json::from_str(&serde_json::to_string(&changes[0].1).unwrap()).unwrap();
        kept.apply(&back);
        assert_eq!(kept.tones.back().map(|h| h.path.as_str()), Some("x/a"), "kept across a restart");
    }

    /// The caps the storage settings make: the defaults as ever, a number
    /// of radios with the other tables in proportion, 0 for none.
    #[test]
    fn caps_follow_the_storage_settings() {
        use crate::config::StorageSettings;
        let of = |registry_radios, registry_days| Caps::of(&StorageSettings { registry_radios, registry_days, ..Default::default() });
        assert_eq!(Caps::default(), Caps { tgs: 5000, units: 20_000, pairs: 50_000, days: Some(365) });
        assert_eq!(of(100_000, 30), Caps { tgs: 25_000, units: 100_000, pairs: 250_000, days: Some(30) });
        assert_eq!(of(1_000, 0), Caps { tgs: 5000, units: 1_000, pairs: 2_500, days: None }, "talkgroups 5,000 at least");
        assert_eq!(of(0, 90).units, usize::MAX, "no cap: the days alone");
    }

    /// Rows not heard for the caps' days go, as gone: a store is told.
    #[test]
    fn what_isnt_heard_for_its_days_goes() {
        let mut r = Registry::default();
        r.set_caps(Caps::of(&crate::config::StorageSettings { registry_days: 30, ..Default::default() }));
        let t0 = 1_700_000_000;
        r.call_end(sid("x"), &call(100, &[(1, 0.0), (2, 1.0)], 0.0, 3.0), t0);
        r.call_end(sid("x"), &call(200, &[(3, 0.0)], 0.0, 3.0), t0 + 29 * 86_400);
        r.take_changes();
        r.expire(t0 + 31 * 86_400);
        let x = &r.systems[&sid("x")];
        assert!(!x.units.contains_key(&1) && !x.units.contains_key(&2) && x.units.contains_key(&3));
        assert!(!x.tgs.contains_key(&100) && x.tgs.contains_key(&200) && x.pairs.is_empty());
        let (_, c) = r.take_changes().remove(0);
        let mut gone = c.gone.units.clone();
        gone.sort_unstable();
        assert_eq!((gone, c.gone.tgs.clone(), c.gone.pairs.len()), (vec![1, 2], vec![100], 1), "the store is told");
        r.set_caps(Caps::of(&crate::config::StorageSettings { registry_days: 0, ..Default::default() }));
        r.expire(t0 + 10_000 * 86_400);
        assert!(r.systems[&sid("x")].units.contains_key(&3), "0: kept however old");
    }

    /// A page is 500 rows by default, and a `limit` up to the cap is every
    /// radio heard (from PR #112: an interface listing a system's radios).
    #[test]
    fn a_query_may_ask_for_every_radio_heard() {
        let t = 1_790_000_000i64;
        let mut s = SystemRadio::new(t);
        for u in 0..6_000u32 {
            s.units.insert(1_000_000 + u, Unit { first: t, last: t, last_tx: t, tx: 1, tx_secs: 1.0, aff: None, aff_t: 0, aff_site: None, reg: None, tgs: Default::default(), recent: Default::default(), signal: String::new() });
        }
        let mut r = Registry::default();
        r.put(sid("x"), s);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let rows = |r: &Registry, limit: Option<u64>| {
            let mut q = json!({ "what": "units", "system": "x", "hours": 24 });
            if let Some(l) = limit {
                q["limit"] = json!(l);
            }
            let a = r.query(&q, t + 60, &n);
            assert_eq!(a["total"], 6_000);
            a["rows"].as_array().unwrap().len()
        };
        assert_eq!(rows(&r, None), 500, "the default page");
        assert_eq!(rows(&r, Some(Caps::default().units as u64)), 6_000, "every radio heard");
        assert_eq!(rows(&r, Some(1_000_000)), 6_000, "more than were heard is all of them");
        r.set_caps(Caps::of(&crate::config::StorageSettings { registry_radios: 0, ..Default::default() }));
        assert_eq!(rows(&r, Some(1_000_000)), 6_000, "no cap: as many as asked for");
    }

    #[test]
    fn caps_bound_the_tables_and_the_query() {
        let mut r = Registry::default();
        r.set_caps(Caps::of(&crate::config::StorageSettings { registry_radios: 1_000, ..Default::default() }));
        let t0 = 1_700_000_000;
        for u in 1..=1_200u32 {
            r.call_end(sid("x"), &call(100, &[(u, 0.0)], 0.0, 1.0), t0 + u as i64);
        }
        let n = r.systems[&sid("x")].units.len();
        assert!((1_000..=1_100).contains(&n), "past the cap by a tenth, the least recently heard go: {n}");
        assert!(!r.systems[&sid("x")].units.contains_key(&1) && r.systems[&sid("x")].units.contains_key(&1_200));
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let q = r.query(&json!({ "what": "units", "system": "x", "limit": 50_000 }), t0 + 1_300, &n);
        assert_eq!(q["rows"].as_array().unwrap().len(), 1_000, "a limit past the cap is the cap");
        let q = r.query(&json!({ "what": "summary" }), t0 + 1_300, &n);
        assert_eq!(q["caps"], json!({ "talkgroups": 5000, "radios": 1_000, "days": 365 }));
        // A system put from the store, and one made later, get the caps too.
        r.put(sid("y"), SystemRadio::new(t0));
        r.call_end(sid("z"), &call(100, &[(1, 0.0)], 0.0, 1.0), t0);
        assert_eq!((r.systems[&sid("y")].caps, r.systems[&sid("z")].caps), (r.caps(), r.caps()));
    }

    #[test]
    fn tables_stay_bounded() {
        let mut m: HashMap<u32, i64> = (0..1200).map(|i| (i, i as i64)).collect();
        assert_eq!(evict(&mut m, 1000, |v| *v).len(), 200, "those that went");
        assert_eq!(m.len(), 1000);
        assert!(m.contains_key(&1199) && !m.contains_key(&10));
    }

    #[test]
    fn ciphers_are_counted_per_talkgroup() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let adp = CipherId { algid: 0xAA, keyid: 0x1B50 };
        for (i, cipher) in [Some(adp), None, Some(adp), Some(CipherId { algid: 0x84, keyid: 2 })].into_iter().enumerate() {
            let c = Call { encrypted: cipher.is_some(), cipher, ..call(100, &[], 0.0, 5.0) };
            r.call_end(sid("dcfd"), &c, t0 + 10 * i as i64);
        }
        assert_eq!(r.systems[&sid("dcfd")].tgs[&100].ciphers, vec![(0x84, 2, 1, t0 + 30), (0xAA, 0x1B50, 2, t0 + 20)]);
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let q = r.query(&json!({ "what": "tg", "system": "dcfd", "key": 100, "hours": 24 }), t0 + 40, &n);
        assert_eq!(q["row"]["ciphers"][1], json!({ "algid": 0xAA, "keyId": 0x1B50, "name": "ADP", "calls": 2, "last": t0 + 20 }));
    }

    #[test]
    fn enc_pct_and_ciphers_are_of_the_querys_hours() {
        let mut r = Registry::default();
        let t0 = 1_700_000_000;
        let adp = CipherId { algid: 0xAA, keyid: 0x1B50 };
        // Two days ago: four encrypted calls. Now: one encrypted in four.
        for i in 0..4 {
            r.call_end(sid("dcfd"), &Call { encrypted: true, cipher: Some(adp), ..call(100, &[], 0.0, 5.0) }, t0 + i);
        }
        let now = t0 + 2 * 86_400;
        for i in 0..4 {
            r.call_end(sid("dcfd"), &Call { encrypted: i == 0, ..call(100, &[], 0.0, 5.0) }, now - 100 + i);
        }
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let row = |r: &Registry, hours: i64| r.query(&json!({ "what": "tg", "system": "dcfd", "key": 100, "hours": hours }), now, &n)["row"].clone();
        let day = row(&r, 24);
        assert_eq!((day["calls"].as_u64(), day["encPct"].as_f64(), day["totalCalls"].as_u64()), (Some(4), Some(25.0), Some(8)));
        assert_eq!(day["ciphers"], json!([]), "ADP wasn't heard in the last day");
        let week = row(&r, 168);
        assert_eq!(week["encPct"].as_f64(), Some(62.5));
        assert_eq!(week["ciphers"][0]["calls"], 4);

        // Kept: a clear hour as it always was, `[calls, seconds]`; an encrypted one with its count and ciphers.
        let kept = serde_json::to_value(&r.systems[&sid("dcfd")].tgs[&100].hours).unwrap();
        let (h0, h1) = (t0.div_euclid(3600), now.div_euclid(3600));
        assert_eq!(kept, json!([[h0, [4, 20.0, 4, [[0xAA, 0x1B50, 4]]]], [h1, [4, 20.0, 1, []]]]));
        assert_eq!(serde_json::to_value(TgHour { calls: 2, secs: 9.5, ..Default::default() }).unwrap(), json!([2, 9.5]));
        // A registry kept before: it reads, its hours' calls and air as they were.
        let old: Tg = serde_json::from_value(json!({ "calls": 3, "enc": 3, "hours": [[h1, [3, 15.0]]] })).unwrap();
        assert_eq!(old.hours[0].1, TgHour { calls: 3, secs: 15.0, ..Default::default() });
    }

    /// A registry kept by v0.3.0 (its hours `[calls, seconds]` alone): once
    /// loaded, an encrypted talkgroup's ENC% is what it was, not 0 for the
    /// week its older hours are in the window, and its ciphers are listed;
    /// a clear one's stays 0. Done once: saved again, it isn't redone.
    #[test]
    fn a_registry_kept_before_hours_held_encryption_keeps_its_enc_pct() {
        let now: i64 = 1_700_000_000;
        let (h0, h1) = ((now - 7200).div_euclid(3600), (now - 3600).div_euclid(3600));
        let kept = json!({ "tgs": [
            [100, { "first": now - 9000, "last": now - 3600, "calls": 10, "enc": 10, "ciphers": [[0xAA, 0x1B50, 10, now - 3600]], "hours": [[h0, [6, 30.0]], [h1, [4, 20.0]]] }],
            [200, { "first": now - 9000, "last": now - 3600, "calls": 4, "enc": 0, "hours": [[h1, [4, 20.0]]] }]
        ] });
        let mut r = Registry::default();
        r.load(sid("dcfd"), &kept.to_string());
        let (tg, unit) = names();
        let n = Names { tg: &tg, unit: &unit, signals: &no_signals, name: &sname, id: &sidof, site: &site_name };
        let row = |r: &Registry, k: u32| r.query(&json!({ "what": "tg", "system": "dcfd", "key": k, "hours": 24 }), now, &n)["row"].clone();
        assert_eq!(row(&r, 100)["encPct"].as_f64(), Some(100.0), "as before the upgrade");
        assert_eq!(row(&r, 100)["ciphers"][0]["calls"], 10);
        assert_eq!(row(&r, 200)["encPct"].as_f64(), Some(0.0));
        // Saved again (marked) and loaded: not redone over hours since.
        let again = serde_json::to_string(&r.systems[&sid("dcfd")].whole()).unwrap();
        let mut r2 = Registry::default();
        r2.load(sid("dcfd"), &again);
        assert_eq!(r2.systems[&sid("dcfd")].tgs[&100].hours, r.systems[&sid("dcfd")].tgs[&100].hours);
        assert!(r2.systems[&sid("dcfd")].tgs[&100].enc_hourly);
    }

    /// How big a system's registry file gets, and how long turning it into
    /// JSON and copying it take: at every cap (a week of a very large
    /// system), and at about half. `cargo test --release -p trunk-app --lib
    /// registry_size -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn registry_size() {
        for (label, tgs, units, pairs) in [("at the caps", Caps::default().tgs, Caps::default().units, Caps::default().pairs), ("about half", Caps::default().tgs / 2, Caps::default().units / 2, Caps::default().pairs / 2)] {
            let t = 1_790_000_000i64;
            let mut s = SystemRadio::new(t);
            let hours = |n: usize| (0..n as i64).map(|h| (t / 3600 - h, TgHour { calls: 12, secs: 95.5, ..Default::default() })).collect::<VecDeque<_>>();
            for g in 0..tgs as u32 {
                s.tgs.insert(10_000 + g, Tg { first: t, last: t + 600_000, name: format!("TG {g} Dispatch"), calls: 4321, secs: 98_765.5, enc: 12, ciphers: vec![(0x84, 0x1234, 40, t)], hours: hours(HOURS as usize), ..Default::default() });
            }
            for u in 0..units as u32 {
                let recent = (0..MAX_RECENT_TX as i64).map(|k| (t + k * 60, 10_000 + u % 500, 4.25f32)).collect();
                s.units.insert(1_000_000 + u, Unit { first: t, last: t + 600_000, last_tx: t + 599_000, tx: 321, tx_secs: 1234.5, aff: Some(10_001), aff_t: t, aff_site: None, reg: Some(true), tgs: (0..TOP_TGS as u32).map(|k| (10_000 + k, 40 - k)).collect(), recent, signal: String::new() });
            }
            for p in 0..pairs as u64 {
                s.pairs.insert(pair_key(1_000_000 + (p % 20_000) as u32, 1_020_000 + p as u32), Pair { n: 17, last: t });
            }
            for f in 0..MAX_FREQS as u64 {
                let hours = (0..HOURS).map(|h| (t / 3600 - h, (40u32, 100_000u64, 2_000u64, 30u64))).collect();
                s.freqs.insert(851_000_000 + f * 12_500, Freq { calls: 5000, frames: 9_000_000, errors: 12_345, bad: 678, snr: Some(18.5), ferr: Some(0.2), clean: Some(0.97), last: t, hours, ..Default::default() });
            }
            s.affiliations = (0..MAX_AFFILIATIONS as i64).map(|k| (t + k, 1_000_000 + k as u32, 10_001)).collect();
            s.lengths = (0..MAX_LENGTHS as i64).map(|k| (t + k, 10_001, 5.5f32)).collect();
            let at = std::time::Instant::now();
            let copy = s.clone();
            let cloned = at.elapsed();
            let at = std::time::Instant::now();
            let json = serde_json::to_string(&copy).unwrap();
            let made = at.elapsed();
            let at = std::time::Instant::now();
            let back: SystemRadio = serde_json::from_str(&json).unwrap();
            let read = at.elapsed();
            assert_eq!(back.units.len(), units);
            println!("{label}: {tgs} talkgroups, {units} radios, {pairs} pairs: {:.1} MB; copied in {cloned:.1?}, JSON in {made:.1?}, read back in {read:.1?}", json.len() as f64 / 1e6);
        }
    }
}

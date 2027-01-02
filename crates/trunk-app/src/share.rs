//! Sharing a system with the community directory (trunkrecorder.pro/directory):
//! what this recorder hears of it, sent now and then while it's recorded, as
//! long as the system's `share` is on.
//!
//! What's shared is what the radio heard: the sites' identities and control
//! channels, the voice channels granted (and of those grants, how many no
//! source here covered: out of band), a DMR site's colour code, a DMR or NXDN site's channel
//! numbers (which frequency each is, the config's beside those learned), the talkgroups granted (their numbers,
//! how often, where, whether encrypted), the neighbours announced, the call
//! signs sent on the air. Of what people typed or loaded: the names given to
//! its sites, each saying where it came from as a row does, unless the system's `shareSiteNames` is off; its name and its
//! talkgroups' names, descriptions, tags, groups, modes and priorities, each
//! row saying where it came from ([`source`]), unless its `shareTalkgroups`
//! is off. Never: names given to neighbours (`siteNames`), keys, audio, radio
//! IDs or aliases, a location.
//!
//! When: once there's something new (a talkgroup or voice channel heard the
//! first time, a call sign), at most hourly; else daily, to say it's still
//! heard; only while it's decoded. One that fails is tried again by itself
//! ([`RETRY`]), or at once when the user asks ([`Ledger::now`]) or switches
//! sharing on again: what's gone wrong is forgotten when a share is taken, not
//! by the switch. The platform sends it (`Output::Share`)
//! and says how it went ([`Ledger::done`]); the directory's answer links the
//! system and its sites ([`crate::config::Config::link_shared`]).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use trunk_core::trunk::calls::NotRecorded;
use trunk_core::trunk::{Call, OriginKind, SiteStatus, SystemId, Talkgroup, Talkgroups};
use crate::problems::{Problem, Service};

use crate::backoff::Backoff;
use crate::config::{FccFrom, System};

/// The first share: after this long decoding it (Unix ms).
pub const FIRST_AFTER_MS: f64 = 5.0 * 60_000.0;
/// At most this often (something new to say).
pub const MIN_GAP_MS: f64 = 3600_000.0;
/// At least this often while it's decoded (still heard).
pub const HEARTBEAT_MS: f64 = 24.0 * 3600_000.0;
/// After a failure: 5 min, doubling each time, up to 6 h.
const RETRY: Backoff = Backoff::doubling(Duration::from_secs(5 * 60), Duration::from_secs(6 * 3600));

/// A system can be shared: the directory takes its kind, and its `share` is on.
pub fn shareable(sys: &System) -> bool {
    sys.share && sys.kind.info().shareable
}

/// Whether the system has an FCC call sign (Identify, the air, or typed): for
/// now, a system is shared only once it has one.
pub fn has_call_sign(sys: &System) -> bool {
    sys.fcc.values().any(|l| !l.call_sign.trim().is_empty())
}

/// What sharing uses of a system's config (its switch, directory links and
/// licenses), from `src` as it is now into `dst`.
pub fn sync(dst: &mut System, src: &System) {
    (dst.share, dst.share_site_names, dst.share_talkgroups, dst.directory, dst.fcc) = (src.share, src.share_site_names, src.share_talkgroups, src.directory.clone(), src.fcc.clone());
    for (a, b) in dst.sites.iter_mut().zip(&src.sites) {
        a.directory_id = b.directory_id.clone();
        if a.name == b.name {
            a.name_origin = b.name_origin.clone();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Heard {
    grants: u32,
    /// Engine site numbers.
    sites: BTreeSet<u16>,
    encrypted: bool,
}

/// What the directory made of a share: its record, at this version.
#[derive(Clone, Debug, PartialEq)]
pub struct Linked {
    pub id: String,
    pub rev: u64,
}

/// A directory record's sharing, as kept beside the config: the version this
/// recorder last had of it, and when it last shared it (Unix ms).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Shared {
    pub rev: u64,
    pub shared_at: f64,
}

/// A voice channel's grants, and those no source covered.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Voice {
    grants: u32,
    out_of_band: u32,
}

/// What this run has heard of one shared system, since its last share.
#[derive(Clone, Debug, Default)]
pub struct Evidence {
    /// When it was first decoded this run (Unix ms).
    since_ms: Option<f64>,
    talkgroups: BTreeMap<u32, Heard>,
    voice: BTreeMap<(u16, u64), Voice>,
    /// Hz → call sign.
    call_signs: BTreeMap<u64, String>,
    known_talkgroups: BTreeSet<u32>,
    known_voice: BTreeSet<(u16, u64)>,
    /// Something new since the last share.
    changed: bool,
    /// The last share (Unix ms; 0: never).
    last_ms: f64,
    /// A share on its way.
    pending: bool,
    /// Its directory record and the version this recorder last had of it (none: not shared yet).
    link: Option<(String, u64)>,
    /// Its config has an FCC call sign (or one is in [`Evidence::call_signs`]; neither: not shared yet).
    fcc_call_sign: bool,
    /// Failing: its waits, and when it's tried again (Unix ms).
    retry: Option<(Backoff, f64)>,
    error: Option<String>,
}

impl Evidence {
    /// An FCC call sign, in its config or heard on the air: sharing waits for one.
    fn has_call_sign(&self) -> bool {
        self.fcc_call_sign || !self.call_signs.is_empty()
    }

    /// Failing: tried again now, not when its wait is over (someone asked: its waits start over).
    fn try_now(&mut self) {
        if let Some((waits, at)) = &mut self.retry {
            waits.reset();
            *at = 0.0;
        }
    }
}

/// Every shared system's evidence and schedule, by short name.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    systems: BTreeMap<String, Evidence>,
    /// Those switched off this run, as they were: switched on again, they go on from there.
    off: BTreeMap<String, Evidence>,
    /// What sharing has done, by directory ID: kept beside the config (the
    /// platform saves [`Ledger::unsaved`], `sharing.json`), so sharing never
    /// rewrites the config itself.
    state: BTreeMap<String, Shared>,
    dirty: bool,
    /// In place of [`FIRST_AFTER_MS`] (testing against a short capture).
    first_after_ms: Option<f64>,
}

impl Ledger {
    /// The systems shared in `systems` (their last shares: [`Ledger::load`]).
    pub fn new<'a>(systems: impl IntoIterator<Item = &'a System>) -> Ledger {
        let mut l = Ledger::default();
        for s in systems {
            l.set(s);
        }
        l
    }

    /// A system's `share` as it is now (switched on or off while recording).
    pub fn set(&mut self, sys: &System) {
        if shareable(sys) {
            let mut on_again = self.off.remove(&sys.short_name);
            if let Some(e) = &mut on_again {
                e.try_now();
            }
            let e = self.systems.entry(sys.short_name.clone()).or_insert_with(|| on_again.unwrap_or_default());
            if let Some(d) = sys.directory.as_ref().filter(|d| !d.id.is_empty()) {
                let st = self.state.get(&d.id).cloned().unwrap_or_default();
                e.link = Some((d.id.clone(), st.rev));
                e.last_ms = e.last_ms.max(st.shared_at);
            }
            e.fcc_call_sign = has_call_sign(sys);
        } else if let Some(e) = self.systems.remove(&sys.short_name) {
            self.off.insert(sys.short_name.clone(), e);
        }
    }

    /// What sharing did in earlier runs ([`Ledger::unsaved`] gave): each
    /// directory record's version and last share. Systems already set take it.
    pub fn load(&mut self, json: &str) {
        self.state = serde_json::from_str(json).unwrap_or_default();
        for e in self.systems.values_mut() {
            if let Some((id, rev)) = &mut e.link
                && let Some(st) = self.state.get(id.as_str())
            {
                *rev = st.rev;
                e.last_ms = e.last_ms.max(st.shared_at);
            }
        }
    }

    /// What sharing did, as JSON to keep beside the config, when it changed since the last call.
    pub fn unsaved(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        serde_json::to_string_pretty(&self.state).ok()
    }

    /// Share first after `ms` of decoding, not [`FIRST_AFTER_MS`] (testing).
    pub fn first_after(&mut self, ms: f64) {
        self.first_after_ms = Some(ms);
    }

    pub fn shares(&self, short_name: &str) -> bool {
        self.systems.contains_key(short_name)
    }

    /// A call of `talkgroup` was granted on the system, however many sites heard it.
    pub fn call(&mut self, short_name: &str, talkgroup: u32) {
        let Some(e) = self.systems.get_mut(short_name) else { return };
        e.talkgroups.entry(talkgroup).or_default().grants += 1;
    }

    /// One site's copy of a call: its voice channel, and what it's on.
    pub fn copy(&mut self, short_name: &str, c: &Call) {
        let Some(e) = self.systems.get_mut(short_name) else { return };
        let h = e.talkgroups.entry(c.talkgroup).or_default();
        h.encrypted |= c.encrypted;
        if let Some(s) = c.site {
            h.sites.insert(s);
            let v = e.voice.entry((s, c.freq_hz)).or_default();
            v.grants += 1;
            v.out_of_band += (c.reason == Some(NotRecorded::NoSource)) as u32;
            e.changed |= e.known_voice.insert((s, c.freq_hz));
        }
        e.changed |= e.known_talkgroups.insert(c.talkgroup);
    }

    /// A call sign heard on the air for one of the system's frequencies.
    pub fn call_sign(&mut self, short_name: &str, freq_hz: u64, call_sign: &str) {
        let Some(e) = self.systems.get_mut(short_name) else { return };
        if e.call_signs.insert(freq_hz, call_sign.to_string()).as_deref() != Some(call_sign) {
            e.changed = true;
        }
    }

    /// The system is being decoded now.
    pub fn decoding(&mut self, short_name: &str, now_ms: f64) {
        if let Some(e) = self.systems.get_mut(short_name) {
            e.since_ms.get_or_insert(now_ms);
        }
    }

    /// Whether to share it now.
    pub fn due(&self, short_name: &str, now_ms: f64) -> bool {
        let Some(e) = self.systems.get(short_name) else { return false };
        let Some(since) = e.since_ms else { return false };
        if !e.has_call_sign() || e.pending || e.retry.is_some_and(|(_, at)| now_ms < at) || now_ms - since < self.first_after_ms.unwrap_or(FIRST_AFTER_MS) {
            return false;
        }
        let gap = now_ms - e.last_ms;
        (e.changed && gap >= MIN_GAP_MS) || gap >= HEARTBEAT_MS
    }

    /// The user asked for a share that failed to be tried again now.
    pub fn now(&mut self, short_name: &str) {
        if let Some(e) = self.systems.get_mut(short_name) {
            e.try_now();
        }
    }

    /// Its share is on its way.
    pub fn sent(&mut self, short_name: &str) {
        if let Some(e) = self.systems.get_mut(short_name) {
            e.pending = true;
        }
    }

    /// How its share went: taken (its counts start again), or why not (tried again later).
    pub fn done(&mut self, short_name: &str, now_ms: f64, result: Result<Option<Linked>, String>) {
        // (One switched off since is still answered: it isn't on its way any more when it's on again.)
        let Some(e) = self.systems.get_mut(short_name).or_else(|| self.off.get_mut(short_name)) else { return };
        e.pending = false;
        match result {
            Ok(linked) => {
                // (None: taken, but not linked to a record: a quarantined recorder's.)
                if let Some(l) = linked {
                    self.state.insert(l.id.clone(), Shared { rev: l.rev, shared_at: now_ms });
                    self.dirty = true;
                    e.link = Some((l.id, l.rev));
                }
                e.last_ms = now_ms;
                e.changed = false;
                e.retry = None;
                e.error = None;
                e.talkgroups.clear();
                e.voice.clear();
            }
            Err(err) => {
                let (waits, at) = e.retry.get_or_insert((RETRY, 0.0));
                *at = now_ms + waits.failed(Duration::ZERO).as_secs_f64() * 1000.0;
                e.error = Some(err);
            }
        }
    }

    /// For the interface: `{ state: needsCallSign | waiting | shared | error, lastShared, error, retryS }`, or null when it isn't
    /// shared. `retryS`: when one that failed is tried again (Unix s), null while it is.
    pub fn status_json(&self, short_name: &str) -> Value {
        let Some(e) = self.systems.get(short_name) else { return Value::Null };
        let state = if !e.has_call_sign() { "needsCallSign" } else if e.error.is_some() { "error" } else if e.last_ms > 0.0 { "shared" } else { "waiting" };
        json!({ "state": state, "lastShared": if e.last_ms > 0.0 { Some(e.last_ms) } else { None }, "error": e.error, "retryS": e.retry.filter(|&(_, at)| at > 0.0 && !e.pending).map(|(_, at)| (at / 1000.0).round()) })
    }

    /// The shares of `systems` (id, short name) that keep failing ([`crate::problems::update`]).
    pub fn problems<'a>(&self, systems: impl IntoIterator<Item = (SystemId, &'a str)>) -> Vec<Problem> {
        let failing = |(id, name): (SystemId, &str)| {
            let e = self.systems.get(name)?;
            crate::problems::update(id, Service::Directory, e.retry?.0.failures(), e.error.as_deref()?)
        };
        systems.into_iter().filter_map(failing).collect()
    }

    pub fn evidence(&self, short_name: &str) -> Option<&Evidence> {
        self.systems.get(short_name)
    }
}

/// Where a row's names, or a site's, came from, as the directory's format says it: typed
/// (or not known), a file loaded (a talkgroup file, a Trunk Recorder config),
/// RadioReference (a pasted table, its API), the directory (which backs nothing).
pub fn source(origin: Option<OriginKind>) -> &'static str {
    match origin {
        None | Some(OriginKind::Edited) => "user",
        Some(OriginKind::File | OriginKind::TrunkRecorder) => "file",
        Some(OriginKind::RadioReference) => "radioReference",
        Some(OriginKind::Directory) => "directory",
    }
}

/// Each talkgroup's row as the directory takes it: its names and settings, and
/// where they came from (`origin`: by number). Not Ignore, or what's
/// only the recorder's (preferred NAC and site). In number order.
pub fn talkgroup_rows(talkgroups: &Talkgroups, origin: &dyn Fn(u32) -> Option<OriginKind>) -> Vec<Value> {
    let mut rows: Vec<&Talkgroup> = talkgroups.values().collect();
    rows.sort_by_key(|r| r.number);
    rows.into_iter()
        .map(|t| {
            json!({
                "number": t.number, "alpha": t.alpha_tag, "description": t.description, "mode": t.mode,
                "tag": t.tag, "category": t.group, "priority": if t.priority > 0 { t.priority.to_string() } else { String::new() },
                "source": source(origin(t.number)),
            })
        })
        .collect()
}

/// The share of `sys` (version 1 of the directory's format): its sites heard
/// (`sites`: its running sites' status), what this run heard of it, and its
/// talkgroups' text if that's shared. With the site names in the order of the
/// share's sites, for linking them to the directory's answer. None: nothing
/// of it heard yet. `origin`: where each talkgroup's row came from, by number.
pub fn observation(recorder: &str, app: &str, sys: &System, sites: &[&SiteStatus], ev: &Evidence, talkgroups: Option<&Talkgroups>, origin: &dyn Fn(u32) -> Option<OriginKind>) -> Option<(Value, Vec<String>)> {
    if !sys.kind.info().shareable {
        return None;
    }
    let kind = sys.kind.name();
    // The configured sites that are heard (decoded), in the config's order.
    let mut order: Vec<(&crate::config::Site, &SiteStatus)> = Vec::new();
    for s in sys.active_sites() {
        if let Some(st) = sites.iter().find(|y| y.site_name == sys.site_name(s) && y.good > 0 && y.mismatch.is_none()) {
            order.push((s, st));
        }
    }
    if order.is_empty() {
        return None;
    }
    let index: BTreeMap<u16, usize> = order.iter().enumerate().map(|(i, (_, st))| (st.site, i)).collect();
    let site_json: Vec<Value> = order
        .iter()
        .map(|(cfg, st)| {
            let id = crate::session::identity_json(&st.identity);
            let mut call_signs: BTreeMap<u64, String> = st.callsigns.iter().map(|(c, hz)| (*hz, c.clone())).collect();
            for (hz, c) in &ev.call_signs {
                call_signs.entry(*hz).or_insert_with(|| c.clone());
            }
            let mut site = json!({
                "controlChannelsHz": cfg.control_channels_hz,
                "expect": id,
                "modulation": st.modulation,
                "heard": {
                    "identity": id,
                    "controlChannelHz": st.control_channel_hz,
                    "voice": ev.voice.iter().filter(|((s, _), _)| *s == st.site).map(|((_, hz), v)| json!({ "freqHz": hz, "grants": v.grants, "outOfBand": v.out_of_band })).collect::<Vec<_>>(),
                    // Other systems' too, by their WACN and System ID: the
                    // directory claims each under its own system. (Its address
                    // and channel side by side, as the directory reads them.)
                    "neighbours": st.adjacent.iter().map(|a| { let mut n = json!(a.identity); n["freqHz"] = json!(a.freq_hz); n }).collect::<Vec<_>>(),
                    "callSigns": call_signs.iter().filter(|(hz, _)| **hz > 0).map(|(hz, c)| json!({ "freqHz": hz, "callSign": c })).collect::<Vec<_>>(),
                    "good": st.good,
                    "bad": st.bad,
                },
            });
            if let Some(name) = sys.given_site_name(cfg).filter(|_| sys.share_site_names) {
                site["name"] = json!(name);
                site["nameSource"] = json!(source(cfg.name_origin.as_ref().map(|o| o.kind)));
            }
            if !cfg.directory_id.is_empty() {
                site["directoryId"] = json!(cfg.directory_id);
            }
            // Which frequency each channel number is: the air's, and (apart: they may be a guess, or the directory's own) the config's.
            let learned: Vec<Value> = st.protocol.channels().iter().filter(|c| !c.configured).map(|c| json!({ "number": c.number, "freqHz": c.hz })).collect();
            if !learned.is_empty() {
                site["heard"]["channels"] = json!(learned);
            }
            if !cfg.lcn_table_hz.is_empty() {
                site["lcnTableHz"] = json!(cfg.lcn_table_hz);
            }
            if !cfg.bandplan.is_empty() {
                site["bandplan"] = json!({ "bandplan": cfg.bandplan, "bandplanBaseHz": cfg.bandplan_base_hz, "bandplanSpacingHz": cfg.bandplan_spacing_hz, "bandplanOffset": cfg.bandplan_offset, "bandplanHighHz": cfg.bandplan_high_hz });
            }
            site
        })
        .collect();
    // Call signs heard on the air (the config's `fcc` entries from the air), not looked up or typed.
    let fcc: serde_json::Map<String, Value> = sys.fcc.iter().filter(|(_, l)| l.from == FccFrom::Air).map(|(k, l)| (k.clone(), json!({ "callSign": l.call_sign, "from": "air" }))).collect();
    let heard_tgs: Vec<Value> = ev
        .talkgroups
        .iter()
        .map(|(tg, h)| json!({ "number": tg, "grants": h.grants, "sites": h.sites.iter().filter_map(|s| index.get(s)).collect::<Vec<_>>(), "encrypted": h.encrypted }))
        .collect();
    let mut o = json!({
        "v": 1,
        "recorder": recorder,
        "app": app,
        "system": { "type": kind, "sites": site_json, "fcc": fcc },
        "heardTalkgroups": heard_tgs,
    });
    if let Some((id, rev)) = &ev.link {
        o["directory"] = json!({ "id": id, "rev": rev });
    }
    if sys.share_talkgroups {
        if let Some(t) = talkgroups.filter(|t| !t.is_empty()) {
            o["talkgroups"] = json!(talkgroup_rows(t, origin));
        }
        if !sys.name.is_empty() {
            o["system"]["name"] = json!(sys.name);
        }
    }
    Some((o, order.iter().map(|(s, _)| sys.site_name(s).to_string()).collect()))
}

/// A new recorder ID (the install's, anonymous): `r_` and 16 base32 characters from `random`.
pub fn recorder_id(random: &[u8; 16]) -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";
    format!("r_{}", random.iter().map(|b| ALPHABET[(b & 31) as usize] as char).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const MIN: f64 = 60_000.0;
    /// A Unix ms now (the session's clock).
    const NOW: f64 = 1.8e12;

    fn config(share: bool) -> Config {
        let sys = json!({
            "shortName": "dcfd", "name": "DC Fire", "type": "p25", "enabled": true, "share": share,
            "fcc": { "857987500": { "callSign": "WPXT459", "from": "air" }, "858987500": { "callSign": "KNJA391", "name": "DC", "from": "lookup" } },
            "sites": [
                { "name": "north", "enabled": true, "controlChannelsHz": [857_987_500.0], "modulation": "auto", "expect": {}, "voiceChannelsHz": [] },
                { "name": "south", "enabled": true, "controlChannelsHz": [858_987_500.0], "modulation": "auto", "expect": {}, "voiceChannelsHz": [] },
            ],
        });
        Config::from_json(&json!({ "systems": [sys] }).to_string()).unwrap()
    }

    /// A grant on engine site `site`.
    fn grant(site: Option<u16>, talkgroup: u32, freq_hz: u64, encrypted: bool) -> Call {
        Call { site, talkgroup, freq_hz, encrypted, ..Call::default() }
    }

    /// A call heard first on this site.
    fn granted(l: &mut Ledger, c: &Call) {
        l.call("dcfd", c.talkgroup);
        l.copy("dcfd", c);
    }

    fn site(n: u16, name: &str, good: u64) -> SiteStatus {
        SiteStatus { site: n, short_name: "dcfd".into(), site_name: name.into(), control_channel_hz: Some(857_987_500), good, modulation: "fsk4", ..SiteStatus::default() }
    }

    #[test]
    fn only_shared_trunked_systems() {
        let c = config(true);
        assert!(Ledger::new(&c.systems).shares("dcfd"));
        assert!(!Ledger::new(&config(false).systems).shares("dcfd"));
        let mut s = c.systems[0].clone();
        s.kind = crate::config::SystemKind::Edacs;
        assert!(!shareable(&s));
    }

    #[test]
    fn first_after_a_few_minutes_then_on_change_at_most_hourly_else_daily() {
        let c = config(true);
        let mut l = Ledger::new(&c.systems);
        let t0 = NOW;
        assert!(!l.due("dcfd", t0), "not decoded yet");
        l.decoding("dcfd", t0);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        assert!(!l.due("dcfd", t0 + 4.0 * MIN));
        assert!(l.due("dcfd", t0 + 5.0 * MIN));
        l.sent("dcfd");
        assert!(!l.due("dcfd", t0 + 6.0 * MIN), "one on its way");
        let t1 = t0 + 6.0 * MIN;
        l.done("dcfd", t1, Ok(Some(Linked { id: "sys_1".into(), rev: 1 })));
        assert_eq!(l.status_json("dcfd")["state"], "shared");
        // The same talkgroup on the same channel again: nothing new.
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        assert!(!l.due("dcfd", t1 + 2.0 * 60.0 * MIN));
        // A new one: but not within the hour.
        granted(&mut l, &grant(Some(0), 102, 851_000_000, true));
        assert!(!l.due("dcfd", t1 + 30.0 * MIN));
        assert!(l.due("dcfd", t1 + 60.0 * MIN));
        // Shared, then nothing new: daily.
        let t2 = t1 + 60.0 * MIN;
        l.done("dcfd", t2, Ok(Some(Linked { id: "sys_1".into(), rev: 2 })));
        assert!(!l.due("dcfd", t2 + 23.0 * 60.0 * MIN));
        assert!(l.due("dcfd", t2 + 24.0 * 60.0 * MIN));
    }

    #[test]
    fn not_shared_without_a_call_sign_until_one_is_known() {
        let mut c = config(true);
        c.systems[0].fcc.clear();
        let mut l = Ledger::new(&c.systems);
        l.decoding("dcfd", NOW);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        assert!(!l.due("dcfd", NOW + 10.0 * MIN), "no call sign: not shared");
        assert_eq!(l.status_json("dcfd")["state"], "needsCallSign");
        // One heard on the air (a Motorola base station ID): shared.
        l.call_sign("dcfd", 857_987_500, "WPXT459");
        assert!(l.due("dcfd", NOW + 10.0 * MIN));
        // Or one looked up (Identify), told while recording.
        let mut l = Ledger::new(&c.systems);
        l.decoding("dcfd", NOW);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        assert!(!l.due("dcfd", NOW + 10.0 * MIN));
        c.systems[0].fcc.insert("857987500".into(), crate::config::FccLicense { call_sign: "WPXT459".into(), name: "DISTRICT OF COLUMBIA".into(), from: FccFrom::Lookup });
        l.set(&c.systems[0]);
        assert!(l.due("dcfd", NOW + 10.0 * MIN));
        assert_eq!(l.status_json("dcfd")["state"], "waiting");
        // Removed again: not shared again.
        c.systems[0].fcc.clear();
        l.set(&c.systems[0]);
        assert!(!l.due("dcfd", NOW + 10.0 * MIN));
        assert_eq!(l.status_json("dcfd")["state"], "needsCallSign");
    }

    #[test]
    fn failures_back_off() {
        let c = config(true);
        let mut l = Ledger::new(&c.systems);
        l.decoding("dcfd", NOW);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        let t = NOW + 10.0 * MIN;
        l.sent("dcfd");
        let told = |l: &Ledger| l.problems([(SystemId(4), "dcfd"), (SystemId(5), "other")]);
        l.done("dcfd", t, Err("down".into()));
        assert_eq!(l.status_json("dcfd")["error"], "down");
        assert!(!l.due("dcfd", t + 4.0 * MIN));
        assert!(l.due("dcfd", t + 5.0 * MIN));
        l.done("dcfd", t + 5.0 * MIN, Err("down".into()));
        assert!(!l.due("dcfd", t + 14.0 * MIN), "twice as long");
        assert!(l.due("dcfd", t + 15.0 * MIN));
        assert_eq!(told(&l), vec![], "a blip or two isn't told");
        l.done("dcfd", t + 15.0 * MIN, Err("HTTP 500".into()));
        assert_eq!(told(&l), vec![Problem { about: crate::problems::About::System(4), level: crate::problems::Level::Info, what: crate::problems::What::UpdateFailing { service: Service::Directory, error: "HTTP 500".into() }, since: 0.0 }]);
        for _ in 0..10 {
            l.done("dcfd", t, Err("down".into()));
        }
        assert!(l.due("dcfd", t + 6.0 * 60.0 * MIN), "never longer than its cap");
        l.done("dcfd", t, Ok(None));
        assert_eq!(told(&l), vec![], "taken: gone");
    }

    /// The user asks: tried at once, and still failing until it's taken. Switching it off and on is
    /// asking too: it forgets neither the failure nor what was heard, and no share waits minutes for it.
    #[test]
    fn a_failure_is_tried_again_when_asked() {
        let c = config(true);
        let off = config(false);
        let asks: [(&str, &dyn Fn(&mut Ledger)); 2] = [("Try now", &|l| l.now("dcfd")), ("off and on", &|l| { l.set(&off.systems[0]); l.set(&c.systems[0]) })];
        for (how, ask) in asks {
            let mut l = Ledger::new(&c.systems);
            l.decoding("dcfd", NOW);
            granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
            let t = NOW + 10.0 * MIN;
            for _ in 0..5 {
                l.sent("dcfd");
                assert_eq!(l.status_json("dcfd")["retryS"], Value::Null, "being tried");
                l.done("dcfd", t, Err("down".into()));
            }
            assert_eq!(l.status_json("dcfd")["retryS"], json!(((t + 80.0 * MIN) / 1000.0).round()));
            assert!(!l.due("dcfd", t + MIN));
            ask(&mut l);
            assert!(l.due("dcfd", t + MIN), "{how}: at once");
            assert_eq!((&l.status_json("dcfd")["state"], &l.status_json("dcfd")["error"], &l.status_json("dcfd")["retryS"]), (&json!("error"), &json!("down"), &Value::Null), "{how}: not yet shared");
            assert!(l.evidence("dcfd").unwrap().talkgroups.contains_key(&101), "{how}: what it heard is kept");
            l.sent("dcfd");
            l.done("dcfd", t + MIN, Err("down".into()));
            assert!(!l.due("dcfd", t + 5.0 * MIN) && l.due("dcfd", t + 6.0 * MIN), "{how}: its waits start over");
            l.done("dcfd", t + 6.0 * MIN, Ok(None));
            assert_eq!(l.status_json("dcfd")["state"], "shared");
            // Nothing wrong: asking changes nothing.
            ask(&mut l);
            assert!(!l.due("dcfd", t + 7.0 * MIN), "{how}");
        }
    }

    /// Switched off while a share is on its way, and on again after its answer: it isn't waited for.
    #[test]
    fn an_answer_after_its_switched_off_counts() {
        let c = config(true);
        let mut l = Ledger::new(&c.systems);
        l.decoding("dcfd", NOW);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        l.sent("dcfd");
        l.set(&config(false).systems[0]);
        assert_eq!((l.shares("dcfd"), l.status_json("dcfd"), l.due("dcfd", NOW + 10.0 * MIN)), (false, Value::Null, false));
        l.done("dcfd", NOW + 5.0 * MIN, Err("down".into()));
        l.set(&c.systems[0]);
        assert!(l.due("dcfd", NOW + 10.0 * MIN));
    }

    #[test]
    fn what_sharing_did_is_kept_beside_the_config_and_survives_a_restart() {
        let mut c = config(true);
        let mut l = Ledger::new(&c.systems);
        l.decoding("dcfd", NOW);
        l.sent("dcfd");
        l.done("dcfd", NOW, Ok(Some(Linked { id: "sys_1".into(), rev: 3 })));
        // Kept: the record's version and when, by its ID (once: unsaved again only after a change).
        let saved = l.unsaved().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&saved).unwrap(), json!({ "sys_1": { "rev": 3, "sharedAt": NOW } }));
        assert_eq!(l.unsaved(), None);
        // The config gets the link once (its ID and its sites'), never the version or the time.
        assert!(c.link_shared("dcfd", "sys_1", &["south".into()], &["site_s".into()]));
        assert!(!c.link_shared("dcfd", "sys_1", &["south".into()], &["site_s".into()]), "the next share changes nothing in it");
        let json = serde_json::to_value(&c.systems[0]).unwrap();
        assert_eq!(json["directory"], json!({ "id": "sys_1" }));
        // After a restart: half an hour since that share, so not yet; and its next share names the version it had.
        let mut l = Ledger::new(&c.systems);
        l.load(&saved);
        l.decoding("dcfd", NOW);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        assert!(!l.due("dcfd", NOW + 30.0 * MIN), "shared half an hour ago, before the restart");
        assert!(l.due("dcfd", NOW + 60.0 * MIN));
        assert_eq!(l.evidence("dcfd").unwrap().link, Some(("sys_1".into(), 3)));
    }

    /// A DMR site's colour code and channel numbers: what the air taught apart from what the config says.
    #[test]
    fn a_dmr_site_is_shared_with_its_colour_code_and_channel_numbers() {
        use trunk_core::trunk::message::ChannelEntry;
        let mut c = config(true);
        let sys = &mut c.systems[0];
        sys.kind = crate::config::SystemKind::Dmr;
        sys.sites.truncate(1);
        sys.sites[0].lcn_table_hz = [("9".to_string(), 452_700_000.0)].into();
        let l = Ledger::new(&c.systems);
        let entry = |number, hz, configured| ChannelEntry { number, hz, configured };
        let mut north = site(0, "dcfd", 50);
        north.site_name = c.systems[0].site_name(&c.systems[0].sites[0]).to_string();
        north.identity = trunk_core::trunk::Identity::default().with(trunk_core::trunk::identity::IdField::ColorCode, 3);
        north.protocol = trunk_core::trunk::ProtocolStatus::Dmr(trunk_core::dmr::SiteStatus { channels: vec![entry(7, 452_462_500, false), entry(9, 452_700_000, true)], ..Default::default() });
        let (o, _) = observation("r_0123456789abcdef", "t", &c.systems[0], &[&north], l.evidence("dcfd").unwrap(), None, &|_| None).unwrap();
        let s = &o["system"]["sites"][0];
        assert_eq!(s["heard"]["identity"]["colorCode"], 3);
        assert_eq!(s["heard"]["channels"], json!([{ "number": 7, "freqHz": 452_462_500u64 }]));
        assert_eq!(s["lcnTableHz"], json!({ "9": 452_700_000.0 }));
    }

    #[test]
    fn what_is_shared_is_what_was_heard() {
        let mut c = config(true);
        c.link_shared("dcfd", "sys_1", &["north".into()], &["site_n".into()]);
        let sys = &c.systems[0];
        let mut l = Ledger::new(&c.systems);
        l.load(r#"{ "sys_1": { "rev": 3, "sharedAt": 1 } }"#);
        granted(&mut l, &grant(Some(0), 101, 851_000_000, false));
        l.copy("dcfd", &grant(Some(0), 101, 851_000_000, false));
        l.copy("dcfd", &grant(Some(1), 101, 852_000_000, false));
        granted(&mut l, &grant(Some(1), 202, 852_000_000, true));
        granted(&mut l, &Call { reason: Some(NotRecorded::NoSource), ..grant(Some(1), 202, 869_000_000, true) });
        let mut tgs = Talkgroups::default();
        tgs.insert(101, Talkgroup { number: 101, alpha_tag: "Dispatch".into(), description: "From a website".into(), ..Talkgroup::default() });
        tgs.insert(102, Talkgroup { number: 102, alpha_tag: "Fire Tac".into(), priority: 2, ignore: true, preferred_nac: 0x293, ..Talkgroup::default() });
        let (north, mut south, unheard) = (site(0, "north", 50), site(1, "south", 9), site(2, "east", 0));
        // Its neighbours: its own system's, and another WACN's.
        let adj = |wacn, sys_id, site, freq_hz| trunk_core::trunk::AdjacentSite { identity: trunk_recorder_plugin::SiteIdentity { wacn: Some(wacn), sys_id: Some(sys_id), rfss: Some(1), site: Some(site), ..Default::default() }, freq_hz };
        south.adjacent = vec![adj(0xbee00, 0x3a9, 7, 853_000_000), adj(0xabcde, 0x97, 1, 854_000_000)];
        let (o, names) = observation("r_0123456789abcdef", "trunk-pro/test", sys, &[&north, &south, &unheard], l.evidence("dcfd").unwrap(), Some(&tgs), &|n| (n == 101).then_some(OriginKind::RadioReference)).unwrap();
        assert_eq!(names, ["north", "south"]);
        assert_eq!(o["v"], 1);
        assert_eq!(o["directory"], json!({ "id": "sys_1", "rev": 3 }));
        let s = &o["system"];
        assert_eq!(s["type"], "p25");
        assert_eq!(s["sites"].as_array().unwrap().len(), 2);
        assert_eq!(s["sites"][0]["directoryId"], "site_n");
        assert_eq!(s["sites"][1].get("directoryId"), None);
        assert_eq!(s["sites"][0]["heard"]["voice"], json!([{ "freqHz": 851_000_000u64, "grants": 2, "outOfBand": 0 }]));
        assert_eq!(s["sites"][1]["heard"]["voice"][1], json!({ "freqHz": 869_000_000u64, "grants": 1, "outOfBand": 1 }), "a voice channel no source here covered");
        assert_eq!(s["sites"][1]["heard"]["neighbours"], json!([
            { "wacn": 0xbee00, "sysId": 0x3a9, "rfss": 1, "site": 7, "freqHz": 853_000_000u64 },
            { "wacn": 0xabcde, "sysId": 0x97, "rfss": 1, "site": 1, "freqHz": 854_000_000u64 },
        ]), "as the directory reads them (its observation.ts), another WACN's too");
        assert_eq!(s["fcc"], json!({ "857987500": { "callSign": "WPXT459", "from": "air" } }), "call signs from the air only");
        assert_eq!(o["heardTalkgroups"], json!([
            { "number": 101, "grants": 1, "sites": [0, 1], "encrypted": false },
            { "number": 202, "grants": 2, "sites": [1], "encrypted": true },
        ]));
        // Its name, its sites', and its talkgroups' rows, each with where it came from;
        // not what's only this recorder's (Ignore, a preferred NAC).
        assert_eq!(s["name"], "DC Fire");
        assert_eq!(s["sites"][0]["name"], "north");
        assert_eq!(o["talkgroups"], json!([
            { "number": 101, "alpha": "Dispatch", "description": "From a website", "mode": "", "tag": "", "category": "", "priority": "", "source": "radioReference" },
            { "number": 102, "alpha": "Fire Tac", "description": "", "mode": "", "tag": "", "category": "", "priority": "2", "source": "user" },
        ]));
        // Switched off: its name and talkgroups' are left out; what was heard isn't.
        let mut off = sys.clone();
        off.share_talkgroups = false;
        let (o, _) = observation("r_0123456789abcdef", "t", &off, &[&north, &south], l.evidence("dcfd").unwrap(), Some(&tgs), &|_| None).unwrap();
        assert_eq!((o.get("talkgroups"), o["system"].get("name")), (None, None));
        assert!(!o.to_string().contains("Dispatch"));
        assert_eq!(o["heardTalkgroups"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn each_row_says_where_it_came_from() {
        let all = [None, Some(OriginKind::Edited), Some(OriginKind::File), Some(OriginKind::TrunkRecorder), Some(OriginKind::RadioReference), Some(OriginKind::Directory)];
        assert_eq!(all.map(source), ["user", "user", "file", "file", "radioReference", "directory"], "as the directory's observation.ts reads them");
    }

    #[test]
    fn talkgroups_are_shared_unless_switched_off() {
        let mut c = config(true);
        assert!(c.systems[0].share_talkgroups, "on when the config says nothing of it");
        assert!(serde_json::to_value(&c.systems[0]).unwrap().get("shareTalkgroups").is_none());
        c.systems[0].share_talkgroups = false;
        let off = Config::from_json(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(!off.systems[0].share_talkgroups, "kept so in the file");
        let mut run = config(true).systems.remove(0);
        sync(&mut run, &off.systems[0]);
        assert!(!run.share_talkgroups, "switched off while recording: the next share says none");
    }

    #[test]
    fn site_names_are_shared_when_given_unless_switched_off() {
        let mut c = config(true);
        let shared = |sys: &System| {
            let l = Ledger::new([sys]);
            let sites: Vec<SiteStatus> = sys.sites.iter().enumerate().map(|(i, s)| site(i as u16, sys.site_name(s), 50)).collect();
            let (o, _) = observation("r_0123456789abcdef", "t", sys, &sites.iter().collect::<Vec<_>>(), l.evidence("dcfd").unwrap(), None, &|_| None).unwrap();
            assert!(!o.to_string().contains("Private"), "a neighbour's name is never shared");
            o["system"]["sites"].as_array().unwrap().iter().map(|s| s["name"].as_str().map(str::to_string)).collect::<Vec<_>>()
        };
        c.systems[0].site_names = vec![crate::config::SiteName { name: "Private".into(), ..Default::default() }];
        assert_eq!(shared(&c.systems[0]), [Some("north".to_string()), Some("south".into())], "a config that says nothing of it shares them");
        // Each says where it came from, as a talkgroup's row does.
        let source = |sys: &System| {
            let l = Ledger::new([sys]);
            let sites: Vec<SiteStatus> = sys.sites.iter().enumerate().map(|(i, s)| site(i as u16, sys.site_name(s), 50)).collect();
            let (o, _) = observation("r_0123456789abcdef", "t", sys, &sites.iter().collect::<Vec<_>>(), l.evidence("dcfd").unwrap(), None, &|_| None).unwrap();
            o["system"]["sites"][0].get("nameSource").cloned()
        };
        for kind in [None, Some(OriginKind::Edited), Some(OriginKind::File), Some(OriginKind::TrunkRecorder), Some(OriginKind::RadioReference), Some(OriginKind::Directory)] {
            c.systems[0].sites[0].name_origin = kind.map(|kind| trunk_core::trunk::Origin { kind, ..Default::default() });
            assert_eq!(source(&c.systems[0]), Some(json!(super::source(kind))), "{kind:?}");
            // (Said of a site while recording: the next share says it.)
            let mut run = config(true).systems.remove(0);
            sync(&mut run, &c.systems[0]);
            assert_eq!(source(&run), Some(json!(super::source(kind))), "{kind:?}");
        }
        c.systems[0].sites[0].name_origin = None;
        assert!(serde_json::to_value(&c.systems[0]).unwrap().get("shareSiteNames").is_none());
        // Switched off: kept so in the file, and none are said.
        c.systems[0].share_site_names = false;
        let off = Config::from_json(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(shared(&off.systems[0]), [None, None]);
        // Switched off while recording: the next share says none.
        let mut run = config(true).systems.remove(0);
        sync(&mut run, &c.systems[0]);
        assert!(!run.share_site_names);
        c.systems[0].share_site_names = true;
        // Made by the interface, not given: the short name, or it with the site's number.
        for made in ["", "dcfd", "dcfd-1-3", "dcfd-2"] {
            c.systems[0].sites[0].name = made.into();
            assert_eq!(shared(&c.systems[0])[0], None, "{made:?}");
        }
        c.systems[0].sites[0].name = "dcfd-north".into();
        assert_eq!(shared(&c.systems[0])[0].as_deref(), Some("dcfd-north"));
    }

    #[test]
    fn nothing_to_share_until_a_site_is_decoded() {
        let c = config(true);
        let l = Ledger::new(&c.systems);
        let mut wrong = site(0, "north", 50);
        wrong.mismatch = Some("another system".into());
        assert!(observation("r_0123456789abcdef", "t", &c.systems[0], &[&site(1, "south", 0), &wrong], l.evidence("dcfd").unwrap(), None, &|_| None).is_none());
    }

    #[test]
    fn recorder_ids_are_the_directorys_shape() {
        let id = recorder_id(&[255; 16]);
        assert_eq!(id.len(), 18);
        assert!(id[2..].chars().all(|c| "0123456789abcdefghjkmnpqrstvwxyz".contains(c)));
    }

    #[test]
    fn linking_names_sites_by_name() {
        let mut c = config(true);
        assert!(c.link_shared("dcfd", "sys_1", &["south".into(), "north".into()], &["site_s".into(), "site_n".into()]));
        let s = &c.systems[0];
        assert_eq!(s.directory.as_ref().map(|d| d.id.as_str()), Some("sys_1"));
        assert_eq!((s.sites[0].directory_id.as_str(), s.sites[1].directory_id.as_str()), ("site_n", "site_s"));
        assert!(!c.link_shared("dcfd", "sys_1", &[], &[]), "nothing changed");
        // Kept in the config file, read back.
        let back = Config::from_json(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.systems[0], c.systems[0]);
    }
}

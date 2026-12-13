//! Plugin delays: how long a plugin waits for what's sent to it about a call
//! (the config's `pluginDelays`, and each system's). This decides; the
//! [`super::hold`] keeps things until then.
//!
//! A rule picks what it's for by its fields: the system it's in (or every
//! system, at the top of the config), `plugins` and `talkgroups` (the SDK's
//! [`Talkgroups`](trunk_recorder_plugin::Talkgroups), as a system's recorded
//! talkgroups are picked), each left out picking everything. Of the rules that
//! pick something:
//!
//! 1. one that narrows another replaces it: it picks only what the other
//!    does, and isn't the same (a system's narrows every system's; one for
//!    some of a system's talkgroups narrows the system's; one for a plugin
//!    narrows one for every plugin);
//! 2. of those left, the longest wins.
//!
//! So a sensitive system's delay isn't cut short by a plugin's own, and a
//! system can still change a plugin's for itself:
//!
//! | Rules | OpenMHz waits |
//! |---|---|
//! | every system: OpenMHz 2 min; dcfd: 30 min | 30 min on dcfd (neither narrows the other) |
//! | every system: OpenMHz 10 min; dcfd: OpenMHz 0 | none on dcfd |
//! | dcfd: talkgroups 1000-1099 30 min; dcfd: OpenMHz 0 | 30 min for 1000–1099, else none |
//! | dcfd: 10 min; dcfd: talkgroup 1001 0 | none for 1001 |
//! | every system: OpenMHz 10 min; dcfd: talkgroup 1001 0 | 10 min (the talkgroup's rule isn't OpenMHz's) |
//! | dcfd: all but 1001 30 min | 30 min, but none for 1001 |
//! | dcfd: 10 min; dcfd: all but 1000-1099 0 | 10 min for 1000–1099, else none |
//!
//! Whether one rule's talkgroups are within another's is read as written: a
//! rule's are within one that excepts some only when it excepts those too.
//! When that can't tell (only 1001, against all but 2000), neither narrows,
//! and the longer delay wins.
//!
//! Another way to pick (a talkgroup's tag, emergencies, the hour) is a field
//! of [`Subject`], one of [`Rule`], and its part of `picks` and `within`.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::{CallRecord, HostMessage, TalkgroupFilter};

use trunk_core::trunk::{SiteId, SystemId};

use crate::config::{Config, DelayRule};

/// What something sent to the plugins is about: what the rules pick by, and what decides whether
/// a plugin may have it at all ([`Subject::of`] makes it, for every message).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Subject {
    /// Its system (none: no one system's, as the recorder's status: never
    /// delayed). By id: a rename keeps its delays.
    pub system: SystemId,
    pub talkgroup: Option<u32>,
    /// Some of it was decrypted with our keys (only plugins with
    /// `shareDecrypted` may have it, then or later).
    pub decrypted: bool,
    /// The site it's of, by id (none: no one site's: a call, or the system's own).
    #[serde(skip_serializing_if = "is_no_site")]
    pub site: SiteId,
}

fn is_no_site(s: &SiteId) -> bool {
    s.0 == 0
}

impl Subject {
    /// What message `m` to a plugin is about: the one place the plugin gate's input is read off
    /// a message, by the ids it carries, never a name. (Status and totals are of every system:
    /// each plugin is sent the part it's on for.)
    pub fn of(m: &HostMessage) -> Subject {
        let on = |system: u32, talkgroup: Option<u32>| Subject { system: SystemId(system), talkgroup, ..Default::default() };
        match m {
            // (Decided 2026-11-29: a plugin is on or off for calls by their system alone, and for
            // what they send, their audio, voice and taps too: `sitesOff` is for what is of one
            // site, a unit's event or a line of the log. So no call is of a site here.)
            HostMessage::CallStart(c) | HostMessage::CallUpdate(c) | HostMessage::CallEnd(c) => on(c.system_id, Some(c.talkgroup)),
            HostMessage::CallConcluded(c) => Subject::record(&c.call),
            HostMessage::Audio(a) => Subject { decrypted: a.decrypted, ..on(a.system_id, Some(a.talkgroup)) },
            HostMessage::Voice(v) => Subject { decrypted: v.decrypted, ..on(v.system_id, Some(v.talkgroup)) },
            HostMessage::Tap(t) => Subject { decrypted: t.decrypted, ..on(t.system_id, t.talkgroup) },
            // (Its tones may have been heard in decrypted voice.)
            HostMessage::TonePattern(t) => Subject { decrypted: t.decrypted, ..on(t.system_id, Some(t.talkgroup)) },
            HostMessage::Unit(u) => Subject { site: SiteId(u.site_id), ..on(u.system_id, u.talkgroup) },
            HostMessage::Log(l) => Subject { site: SiteId(l.site_id), ..on(l.system_id, l.talkgroup) },
            // (A product is of its call, as `record` has it.)
            _ => Subject::default(),
        }
    }

    /// What a problem about `about` is about, as the gate reads it: a system by its id; a site by
    /// its id and the system of `systems` (the run's) that has it (none when none does: the gate
    /// then sends it to no plugin, as a message of a system the run doesn't have); the rest (a
    /// radio, the computer, the store, a plugin) no one system's, every plugin's.
    pub fn problem(about: &trunk_recorder_plugin::About, systems: &[super::RunSystem]) -> Subject {
        use trunk_recorder_plugin::About as Of;
        match *about {
            Of::System(id) => Subject { system: SystemId(id), ..Default::default() },
            Of::Site(id) => {
                let system = systems.iter().find(|s| s.info.sites.iter().any(|y| y.id == id)).map(|s| s.id).unwrap_or_default();
                Subject { system, site: SiteId(id), ..Default::default() }
            }
            _ => Subject::default(),
        }
    }

    /// What finished call `r` (a concluded one, or one in the store) is about.
    pub fn record(r: &CallRecord) -> Subject {
        Subject { system: SystemId(r.system_id), talkgroup: Some(r.talkgroup), decrypted: r.decrypted, site: SiteId(0) }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    /// None: every system's.
    system: Option<SystemId>,
    /// Plugin ids or copies' labels (`openmhz#2`); empty: all.
    plugins: Vec<String>,
    /// Its talkgroups' filter, its lists sorted ([`Rule::within`] reads them as written). None:
    /// lists that aren't talkgroups, which the config's check refuses: it picks none.
    talkgroups: Option<TalkgroupFilter>,
    delay: Duration,
}

impl Rule {
    fn new(system: Option<SystemId>, r: &DelayRule) -> Rule {
        let clean = |v: &[String]| -> Vec<String> {
            let mut v: Vec<String> = v.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
            v.sort();
            v.dedup();
            v
        };
        // (Talkgroups as typed, "101 102" two and "1000 - 1099" one range: the SDK's reading.)
        let talkgroups = r.talkgroups.filter().ok().map(|f| TalkgroupFilter::new(&clean(f.allow()), &clean(f.deny())));
        let delay = if r.delay_s.is_finite() && r.delay_s > 0.0 { Duration::from_secs_f64(r.delay_s) } else { Duration::ZERO };
        Rule { system, plugins: clean(&r.plugins), talkgroups, delay }
    }

    fn picks(&self, label: &str, about: &Subject) -> bool {
        self.system.is_none_or(|s| s == about.system)
            && (self.plugins.is_empty() || self.plugins.iter().any(|p| covers(p, label)))
            // (Something with no talkgroup, a unit's event, is of every talkgroup's rules: none excepts it.)
            && self.talkgroups.as_ref().is_some_and(|f| about.talkgroup.map_or(f.allow().is_empty(), |tg| f.passes(tg)))
    }

    /// It picks only what `other` picks (as written: a pattern is only within
    /// another list when that list has it too).
    fn within(&self, other: &Rule) -> bool {
        let ((allow, deny), (other_allow, other_deny)) = (self.lists(), other.lists());
        (other.system.is_none() || self.system == other.system)
            && (other.plugins.is_empty() || (!self.plugins.is_empty() && self.plugins.iter().all(|p| other.plugins.iter().any(|o| covers(o, p)))))
            && (other_allow.is_empty() || (!allow.is_empty() && allow.iter().all(|t| other_allow.contains(t))))
            && other_deny.iter().all(|t| deny.contains(t))
    }

    /// Its talkgroups' allow and deny lists (none for one that picks none).
    fn lists(&self) -> (&[String], &[String]) {
        self.talkgroups.as_ref().map_or((&[], &[]), |f| (f.allow(), f.deny()))
    }

    fn narrows(&self, other: &Rule) -> bool {
        self.within(other) && !other.within(self)
    }
}

/// A rule's plugin `p` (an id, or one copy's label) covers `label`, a running
/// copy's: the same, or its plugin.
fn covers(p: &str, label: &str) -> bool {
    p == label || super::parse_label(label).0 == p
}

/// The config's delay rules, ready to ask.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Delays {
    rules: Vec<Rule>,
}

impl Delays {
    pub fn of(cfg: &Config) -> Delays {
        let mut rules: Vec<Rule> = cfg.plugin_delays.iter().map(|r| Rule::new(None, r)).collect();
        for s in &cfg.systems {
            rules.extend(s.plugin_delays.iter().map(|r| Rule::new(Some(s.id), r)));
        }
        for c in &cfg.conventional {
            rules.extend(c.plugin_delays.iter().map(|r| Rule::new(Some(c.id), r)));
        }
        Delays { rules }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.rules.iter().all(|r| r.delay.is_zero())
    }

    /// The longest any rule asks for (what may be waiting, at most).
    pub fn longest(&self) -> Duration {
        self.rules.iter().map(|r| r.delay).max().unwrap_or_default()
    }

    /// How long plugin `label` (its id; a copy's `id#2`) waits for something about `about`.
    pub fn delay(&self, label: &str, about: &Subject) -> Duration {
        if about.system == SystemId::default() {
            return Duration::ZERO;
        }
        let picked: Vec<&Rule> = self.rules.iter().filter(|r| r.picks(label, about)).collect();
        picked.iter().filter(|r| !picked.iter().any(|o| o.narrows(r))).map(|r| r.delay).max().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIN: u64 = 60;

    fn delays(v: serde_json::Value) -> Delays {
        Delays::of(&Config::from_value(v).unwrap())
    }
    /// About `system`: dcfd, the first system of each test's config (numbered 1 as it's read), or
    /// another not in it; "": none.
    fn on(system: &str, tg: Option<u32>) -> Subject {
        let id = match system {
            "" => 0,
            "dcfd" => 1,
            _ => 99,
        };
        Subject { system: SystemId(id), talkgroup: tg, ..Default::default() }
    }
    fn mins(d: &Delays, plugin: &str, about: &Subject) -> u64 {
        d.delay(plugin, about).as_secs() / MIN
    }

    /// What a message is about is read off it by its ids, the same way for every kind: a call is
    /// of its system alone (never a site: decided 2026-11-29), what a site said is of that site,
    /// and what decrypted voice made says so.
    #[test]
    fn a_message_is_about_what_its_ids_say() {
        use trunk_recorder_plugin::{AudioChunk, CallInfo, CallRecord, ConcludedCall, LogLine, TonePatternEvent, UnitEvent, VoiceChunk};
        let system = SystemId(7);
        let site = SiteId(9);
        let call = Subject { system, talkgroup: Some(5), ..Default::default() };
        let c = CallInfo { system: 3, system_id: 7, site_id: 9, talkgroup: 5, ..Default::default() };
        for m in [HostMessage::CallStart(c.clone()), HostMessage::CallUpdate(c.clone()), HostMessage::CallEnd(c)] {
            assert_eq!(Subject::of(&m), call, "a call is of its system alone");
        }
        let record = CallRecord { system_id: 7, site_id: 9, talkgroup: 5, decrypted: true, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::CallConcluded(ConcludedCall { call: record.clone(), ..Default::default() })), Subject { decrypted: true, ..call.clone() });
        assert_eq!(Subject::record(&record), Subject { decrypted: true, ..call.clone() }, "a call in the store, as one concluded");
        let a = AudioChunk { system_id: 7, talkgroup: 5, decrypted: true, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Audio(a)), Subject { decrypted: true, ..call.clone() });
        let v = VoiceChunk { system_id: 7, talkgroup: 5, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Voice(v)), call);
        let t = TonePatternEvent { system_id: 7, site_id: 9, talkgroup: 5, decrypted: true, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::TonePattern(t)), Subject { decrypted: true, ..call.clone() });
        let u = UnitEvent { system_id: 7, site_id: 9, talkgroup: Some(5), ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Unit(u)), Subject { site, ..call.clone() }, "a unit's event is of the site that heard it");
        let l = LogLine { system_id: 7, site_id: 9, talkgroup: Some(5), ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Log(l)), Subject { site, ..call.clone() });
        assert_eq!(Subject::of(&HostMessage::Log(LogLine::default())), Subject::default(), "a line about no system");
        assert_eq!(Subject::of(&HostMessage::Status(Default::default())), Subject::default(), "status and totals are of every system");
    }

    /// The examples in the module's documentation.
    #[test]
    fn the_documented_cases() {
        let d = delays(json!({
            "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 2 * MIN }],
            "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 30 * MIN }] }]
        }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1))), 30, "a sensitive system isn't cut short by a plugin's delay");
        assert_eq!(mins(&d, "openmhz", &on("wmata", Some(1))), 2);
        assert_eq!(mins(&d, "rdioscanner", &on("wmata", Some(1))), 0);

        let d = delays(json!({
            "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 10 * MIN }],
            "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 0 }] }]
        }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1))), 0, "a system changes a plugin's delay for itself");
        assert_eq!(mins(&d, "openmhz", &on("wmata", Some(1))), 10);

        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [
            { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1000-1099"] }, "delayS": 30 * MIN }, { "plugins": ["openmhz"], "delayS": 0 }] }] }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1050))), 30);
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(2000))), 0);

        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 10 * MIN }, { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": [1001] }, "delayS": 0 }] }] }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1001))), 0, "a talkgroup let through");
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1002))), 10);
        assert_eq!(mins(&d, "openmhz", &on("dcfd", None)), 10, "a unit's event with no talkgroup is the system's");

        let d = delays(json!({
            "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 10 * MIN }],
            "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": [1001] }, "delayS": 0 }] }]
        }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1001))), 10, "the talkgroup's rule isn't OpenMHz's");
    }

    /// All but some talkgroups: those excepted aren't picked, and a rule for
    /// all but some narrows one for all of them.
    #[test]
    fn all_but_some_talkgroups() {
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": ["1001"] }, "delayS": 30 * MIN }] }] }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1002))), 30);
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1001))), 0, "excepted");
        assert_eq!(mins(&d, "openmhz", &on("dcfd", None)), 30, "a unit's event with no talkgroup isn't excepted");

        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 10 * MIN }, { "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": ["1000 - 1099"] }, "delayS": 0 }] }] }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1050))), 10, "only the system's rule picks it");
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(2000))), 0, "all but 1000-1099 narrows the system's");

        // Only some, except some of those.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1000-1099"], "talkgroupDeny": [1050] }, "delayS": 5 * MIN }] }] }));
        assert_eq!([1001, 1050, 2000].map(|tg| mins(&d, "x", &on("dcfd", Some(tg)))), [5, 0, 0]);

        // Can't tell (only 1001, against all but 2000): neither narrows, the longer wins.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": [1001] }, "delayS": 0 }, { "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": [2000] }, "delayS": 20 * MIN }] }] }));
        assert_eq!(mins(&d, "x", &on("dcfd", Some(1001))), 20);
        // As typed, as the form keeps it: two talkgroups in one entry.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1001 1002"] }, "delayS": 60 }] }] }));
        assert_eq!(d.delay("x", &on("dcfd", Some(1002))).as_secs(), 60);
        // A list its mode doesn't use is kept and ignored, as the SDK's `Talkgroups` has it: every talkgroup.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "all", "talkgroupAllow": [1001] }, "delayS": 60 }] }] }));
        assert_eq!(d.delay("x", &on("dcfd", Some(2000))).as_secs(), 60);
        // One that isn't a talkgroup (the config's check refuses it): the rule picks none.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 60 }, { "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": ["10x1"] }, "delayS": 0 }] }] }));
        assert_eq!(d.delay("x", &on("dcfd", Some(2000))).as_secs(), 60);
    }

    /// The narrowest rule for a talkgroup and a plugin together: a private
    /// plugin let have a sensitive talkgroup at once, the others waiting.
    #[test]
    fn a_talkgroup_for_one_plugin() {
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [
            { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1001", "1002"] }, "delayS": 30 * MIN },
            { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1001"] }, "plugins": ["rdioscanner"], "delayS": 0 }] }] }));
        assert_eq!(mins(&d, "rdioscanner", &on("dcfd", Some(1001))), 0);
        assert_eq!(mins(&d, "rdioscanner", &on("dcfd", Some(1002))), 30, "1002 isn't in the narrower rule");
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1001))), 30);
    }

    /// A copy of a plugin: picked by its plugin's rules, and its own narrow them.
    #[test]
    fn copies_of_a_plugin() {
        let d = delays(json!({ "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 5 * MIN }, { "plugins": ["openmhz#2"], "delayS": 0 }] }));
        assert_eq!(mins(&d, "openmhz", &on("dcfd", Some(1))), 5);
        assert_eq!(mins(&d, "openmhz#2", &on("dcfd", Some(1))), 0);
        assert_eq!(mins(&d, "openmhz#3", &on("dcfd", Some(1))), 5);
    }

    /// The same rule twice, or two that pick the same: the longer.
    #[test]
    fn equals_give_the_longer() {
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 60 }, { "delayS": 120 }, { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["5*"] }, "delayS": 30 }, { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["5*"] }, "delayS": 90 }] }] }));
        assert_eq!(d.delay("x", &on("dcfd", Some(1))).as_secs(), 120);
        assert_eq!(d.delay("x", &on("dcfd", Some(51))).as_secs(), 90);
        assert_eq!(d.longest().as_secs(), 120);
    }

    /// A system renamed keeps its delays: they're its id's.
    #[test]
    fn a_rename_keeps_a_systems_delay() {
        let mut cfg = Config::from_value(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 30 * MIN }] }] })).unwrap();
        let about = on("dcfd", Some(1));
        assert_eq!(mins(&Delays::of(&cfg), "openmhz", &about), 30);
        cfg.systems[0].short_name = "fire".into();
        assert_eq!(mins(&Delays::of(&cfg), "openmhz", &about), 30, "what was about it still is");
    }

    #[test]
    fn what_is_never_delayed() {
        let d = delays(json!({ "pluginDelays": [{ "delayS": 600 }] }));
        assert_eq!(d.delay("x", &on("", None)), Duration::ZERO, "the recorder's status is no system's");
        assert!(delays(json!({})).is_empty());
        assert!(delays(json!({ "pluginDelays": [{ "delayS": 0 }, { "delayS": -5 }] })).is_empty());
        assert!(!d.is_empty());
    }
}

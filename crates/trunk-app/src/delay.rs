//! Plugin delays: how long a plugin waits for what's sent to it about a call
//! (the config's `pluginDelays`, and each system's). This decides, for the
//! recorder (its `plugins::hold` keeps things until then) and for Setup, which
//! says what the rules come to ([`Delays::in_effect`], over rules.rs).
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
//! of the recorder's `plugins::subject::Subject`, asked with ([`Delays::delay`]),
//! one of [`Rule`], and its part of `picks` and `within`.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use trunk_recorder_plugin::filter::talkgroup_matches;
use trunk_recorder_plugin::TalkgroupFilter;

use crate::config::{Config, CopyId, DelayRule, SystemId};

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
        // (Less than none, or more than a Duration holds, written by hand: none.)
        let delay = Duration::try_from_secs_f64(r.delay_s).unwrap_or(Duration::ZERO);
        Rule { system, plugins: clean(&r.plugins), talkgroups, delay }
    }

    fn picks(&self, label: &str, system: SystemId, talkgroup: Option<u32>) -> bool {
        self.is_for(label, system)
            // (Something with no talkgroup, a unit's event, is of every talkgroup's rules: none excepts it.)
            && self.talkgroups.as_ref().is_some_and(|f| talkgroup.map_or(f.allow().is_empty(), |tg| f.passes(tg)))
    }

    /// It's for plugin `label` and `system`, some talkgroups or all.
    fn is_for(&self, label: &str, system: SystemId) -> bool {
        self.system.is_none_or(|s| s == system) && (self.plugins.is_empty() || self.plugins.iter().any(|p| covers(p, label)))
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
    p == label || CopyId::parse(label).0 == p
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

    /// How long plugin `label` (its id; a copy's `id#2`) waits for something about `system` (none
    /// of them: never delayed) and `talkgroup` (None: it has none).
    pub fn delay(&self, label: &str, system: SystemId, talkgroup: Option<u32>) -> Duration {
        if system == SystemId::default() {
            return Duration::ZERO;
        }
        let picked: Vec<&Rule> = self.rules.iter().filter(|r| r.picks(label, system, talkgroup)).collect();
        picked.iter().filter(|r| !picked.iter().any(|o| o.narrows(r))).map(|r| r.delay).max().unwrap_or_default()
    }

    /// What the rules come to for plugin `label` on `system`, to show: how long it waits for the
    /// talkgroups no rule names, and for those named that wait otherwise, by the talkgroups
    /// themselves ([`Self::delay`] of each), not by the rule that names them: `1001: 5 min` beside
    /// `1000-1099: 30 min` is 30 min for 1001, since neither narrows the other.
    pub fn in_effect(&self, label: &str, system: SystemId) -> InEffect {
        let rest = self.delay(label, system, None);
        let mut named: Vec<Named> = Vec::new();
        for r in self.rules.iter().filter(|r| r.is_for(label, system)) {
            let (allow, deny) = r.lists();
            for entry in allow.iter().chain(deny) {
                if !named.iter().any(|n| n.entry == entry) {
                    named.push(Named { entry, spans: spans_of(entry) });
                }
            }
        }
        // The talkgroups cut where any entry begins or ends: within a piece, all are named by the
        // same entries, so they wait alike. The pieces, by which entries name them.
        let mut turns: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
        for (k, n) in named.iter().enumerate() {
            for &(a, b) in &n.spans {
                turns.entry(a as u64).or_default().push(k);
                turns.entry(b as u64 + 1).or_default().push(k);
            }
        }
        let mut pieces: BTreeMap<Vec<usize>, Vec<(u32, u32)>> = BTreeMap::new();
        let (mut by, mut from) = (vec![false; named.len()], 0u64);
        for (at, ks) in turns {
            let names: Vec<usize> = (0..by.len()).filter(|&k| by[k]).collect();
            if !names.is_empty() {
                pieces.entry(names).or_default().push((from as u32, (at - 1) as u32));
            }
            ks.into_iter().for_each(|k| by[k] = !by[k]);
            from = at;
        }
        // Each lot of pieces goes by the entry that names them most narrowly (within every other
        // that does), else (two that overlap) by the talkgroups themselves.
        let lots: Vec<(Vec<usize>, Option<usize>, Vec<(u32, u32)>, Duration)> = pieces
            .into_iter()
            .map(|(names, spans)| {
                let own = names.iter().copied().find(|&e| names.iter().all(|&f| named[e].is_within(&named[f])));
                let delay = self.delay(label, system, Some(spans[0].0));
                (names, own, spans, delay)
            })
            .collect();
        let of_entry: BTreeMap<usize, Duration> = lots.iter().filter_map(|(_, own, _, d)| Some(((*own)?, *d))).collect();
        let mut said: Vec<(u32, String, Duration)> = lots
            .iter()
            .filter(|(names, own, _, d)| {
                // (Left out when what's said of the wider entries, or of the rest, says it already.)
                let mut wider = names.iter().filter(|&k| Some(*k) != *own).filter_map(|k| of_entry.get(k)).peekable();
                if wider.peek().is_none() { *d != rest } else { !wider.all(|w| w == d) }
            })
            .map(|(_, own, spans, d)| (spans[0].0, own.map_or_else(|| spans_text(spans), |e| named[e].entry.to_string()), *d))
            .collect();
        said.sort();
        let mut own: Vec<OwnDelay> = Vec::new();
        for (_, talkgroups, d) in said {
            match own.iter_mut().find(|o| o.delay_s == d.as_secs_f64()) {
                Some(o) => o.talkgroups.push(talkgroups),
                None => own.push(OwnDelay { talkgroups: vec![talkgroups], delay_s: d.as_secs_f64() }),
            }
        }
        InEffect { rest_s: rest.as_secs_f64(), own }
    }
}

/// What the rules come to for a plugin on a system ([`Delays::in_effect`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InEffect {
    /// The delay of the talkgroups no rule names (and of what has none), s.
    pub rest_s: f64,
    /// Those that wait otherwise.
    pub own: Vec<OwnDelay>,
}

/// Talkgroups that wait alike: as the rules' lists name them (numbers, ranges, patterns; one
/// inside another is the narrower's), and how long, s.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnDelay {
    pub talkgroups: Vec<String>,
    pub delay_s: f64,
}

/// An entry of a rule's talkgroup lists, and the talkgroups it names, in order.
struct Named<'a> {
    entry: &'a str,
    spans: Vec<(u32, u32)>,
}

impl Named<'_> {
    /// Every talkgroup it names, `other` does.
    fn is_within(&self, other: &Named) -> bool {
        self.spans.iter().all(|&(a, b)| {
            let i = other.spans.partition_point(|&(_, end)| end < a);
            other.spans.get(i).is_some_and(|&(from, end)| from <= a && b <= end)
        })
    }
}

/// The talkgroups `entry` names (as [`talkgroup_matches`] has it), as spans in order, none
/// touching the next. A pattern with a wildcard before a digit (`5*7`) names them one here, one
/// there: those up to 65535 (a trunked system's) are found by trying each.
fn spans_of(entry: &str) -> Vec<(u32, u32)> {
    if let Some((a, b)) = entry.split_once('-').and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?))) {
        return vec![(a.min(b), a.max(b))];
    }
    let digits = entry.trim_end_matches(['*', '?']);
    let tail = &entry[digits.len()..];
    let mut spans: Vec<(u32, u32)> = Vec::new();
    let mut add = |a: u64, b: u64| match spans.last_mut() {
        _ if a > u32::MAX as u64 => {}
        Some(last) if last.1 as u64 + 1 == a => last.1 = b.min(u32::MAX as u64) as u32,
        _ => spans.push((a as u32, b.min(u32::MAX as u64) as u32)),
    };
    if digits.contains(['*', '?']) {
        (0..=u16::MAX as u32).filter(|&n| talkgroup_matches(entry, n)).for_each(|n| add(n as u64, n as u64));
        if spans.is_empty() {
            // (Only larger ones: one of them.)
            let one = entry.replace('?', "1").replace('*', "").parse().ok().filter(|&n| talkgroup_matches(entry, n));
            spans.extend(one.map(|n| (n, n)));
        }
        return spans;
    }
    // The digits, then as many more as the wildcards take.
    let more = tail.matches('?').count() as u32;
    for n in more..=if tail.contains('*') { 10 } else { more.min(10) } {
        let ten = 10u64.pow(n);
        match digits.parse::<u64>() {
            Ok(d) if d > 0 && !digits.starts_with('0') => add(d.saturating_mul(ten), d.saturating_mul(ten).saturating_add(ten - 1)),
            Ok(0) if digits == "0" && n == 0 => add(0, 0),
            Err(_) if digits.is_empty() && n > 0 => add(if n == 1 { 0 } else { ten / 10 }, ten - 1),
            _ => {}
        }
    }
    spans
}

/// `spans` as a talkgroup list says them: the first few.
fn spans_text(spans: &[(u32, u32)]) -> String {
    let some: Vec<String> = spans.iter().take(4).map(|&(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect();
    format!("{}{}", some.join(", "), if spans.len() > 4 { "…" } else { "" })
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
    fn on(system: &str, tg: Option<u32>) -> (SystemId, Option<u32>) {
        let id = match system {
            "" => 0,
            "dcfd" => 1,
            _ => 99,
        };
        (SystemId(id), tg)
    }
    fn mins(d: &Delays, plugin: &str, about: &(SystemId, Option<u32>)) -> u64 {
        d.delay(plugin, about.0, about.1).as_secs() / MIN
    }
    fn secs(d: &Delays, plugin: &str, tg: u32) -> u64 {
        d.delay(plugin, SystemId(1), Some(tg)).as_secs()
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
        assert_eq!(secs(&d, "x", 1002), 60);
        // A list its mode doesn't use is kept and ignored, as the SDK's `Talkgroups` has it: every talkgroup.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "all", "talkgroupAllow": [1001] }, "delayS": 60 }] }] }));
        assert_eq!(secs(&d, "x", 2000), 60);
        // One that isn't a talkgroup (the config's check refuses it): the rule picks none.
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 60 }, { "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": ["10x1"] }, "delayS": 0 }] }] }));
        assert_eq!(secs(&d, "x", 2000), 60);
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
    /// A `delayS` no wait can be, written by hand, is none: read, not a crash as recording starts.
    #[test]
    fn a_delay_no_wait_can_be_is_none() {
        for s in [-60.0, 1e30] {
            assert_eq!(secs(&delays(json!({ "pluginDelays": [{ "delayS": s }] })), "x", 1), 0, "{s}");
        }
    }

    #[test]
    fn equals_give_the_longer() {
        let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "delayS": 60 }, { "delayS": 120 }, { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["5*"] }, "delayS": 30 }, { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["5*"] }, "delayS": 90 }] }] }));
        assert_eq!(secs(&d, "x", 1), 120);
        assert_eq!(secs(&d, "x", 51), 90);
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
        assert_eq!(mins(&d, "x", &on("", None)), 0, "the recorder's status is no system's");
        assert!(delays(json!({})).is_empty());
        assert!(delays(json!({ "pluginDelays": [{ "delayS": 0 }, { "delayS": -5 }] })).is_empty());
        assert!(!d.is_empty());
    }

    /// What Setup says the rules come to is what each talkgroup waits: every talkgroup is under
    /// the narrowest entry said for it, with the delay the recorder gives it. Lists that overlap,
    /// nest or except, as well as ones that don't.
    #[test]
    fn what_is_said_is_what_each_waits() {
        let only = |list: &[&str], s: u64| json!({ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": list }, "delayS": s });
        let but = |list: &[&str], s: u64| json!({ "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": list }, "delayS": s });
        let all = |s: u64| json!({ "delayS": s });
        type Said<'a> = (u64, &'a [(&'a str, u64)]);
        let cases: [(Vec<serde_json::Value>, Said); 14] = [
            (vec![], (0, &[])),
            (vec![all(60)], (60, &[])),
            // One inside a range, neither narrowing the other as written: the longer.
            (vec![only(&["1000-1099"], 1800), only(&["1001"], 300)], (0, &[("1000-1099", 1800)])),
            (vec![only(&["1000-1099"], 300), only(&["1001"], 1800)], (0, &[("1000-1099", 300), ("1001", 1800)])),
            // Written in the wider list too, it narrows it: none for 1001, as the rest.
            (vec![only(&["1000-1099", "1001"], 1800), only(&["1001"], 0)], (0, &[("1000-1099", 1800), ("1001", 0)])),
            (vec![all(600), only(&["1001"], 0)], (600, &[("1001", 0)])),
            // Two ranges that overlap: what both name, said itself.
            (vec![only(&["1000-1099"], 300), only(&["1050-1200"], 600)], (0, &[("1000-1099", 300), ("1050-1099, 1050-1200", 600)])),
            (vec![all(60), only(&["1000-1099"], 1800), only(&["1050-1200"], 0)], (60, &[("1000-1099, 1050-1099", 1800), ("1050-1200", 0)])),
            // All but some, and all but some of those let through.
            (vec![but(&["1001"], 1800)], (1800, &[("1001", 0)])),
            (vec![all(600), but(&["1000-1099"], 0)], (0, &[("1000-1099", 600)])),
            (vec![but(&["1000-1099"], 600), only(&["1001"], 30)], (600, &[("1000-1099", 0), ("1001", 30)])),
            // Patterns, one within another and one that crosses it.
            (vec![only(&["507*"], 60), only(&["5071?"], 120)], (0, &[("507*", 60), ("5071?", 120)])),
            (vec![only(&["1?5"], 60), only(&["120-129"], 120)], (0, &[("1?5", 60), ("120-129, 125", 120)])),
            // Several alike: one line.
            (vec![only(&["7", "9", "20-29"], 60)], (0, &[("7, 9, 20-29", 60)])),
        ];
        for (rules, (rest, own)) in cases {
            let d = delays(json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": rules }] }));
            let said = d.in_effect("x", SystemId(1));
            assert_eq!((said.rest_s, said.own.iter().map(|o| (o.talkgroups.join(", "), o.delay_s)).collect::<Vec<_>>()), (rest as f64, own.iter().map(|&(t, s)| (t.to_string(), s as f64)).collect()), "{rules:?}");
            let entries: Vec<(&str, f64)> = said.own.iter().flat_map(|o| o.talkgroups.iter().flat_map(|t| t.split(", ")).map(|t| (t, o.delay_s))).collect();
            let size = |e: &str| spans_of(e).iter().map(|&(a, b)| (b - a) as u64 + 1).sum::<u64>();
            for tg in (0..2100).chain(50700..50800) {
                let narrowest = entries.iter().filter(|(e, _)| talkgroup_matches(e, tg)).min_by_key(|(e, _)| size(e)).map_or(said.rest_s, |x| x.1);
                assert_eq!(narrowest, d.delay("x", SystemId(1), Some(tg)).as_secs_f64(), "{tg}: {rules:?}");
            }
        }
        // Another plugin's rule isn't said of this one, nor another system's.
        let d = delays(json!({ "pluginDelays": [{ "plugins": ["y"], "delayS": 60 }], "systems": [{ "shortName": "dcfd" }, { "shortName": "b", "pluginDelays": [only(&["5"], 9)] }] }));
        assert_eq!(d.in_effect("x", SystemId(1)), InEffect { rest_s: 0.0, own: vec![] });
        assert_eq!((d.in_effect("y#2", SystemId(1)).rest_s, d.in_effect("x", SystemId(2)).own.len()), (60.0, 1));
    }

    /// An entry's spans are the talkgroups it matches.
    #[test]
    fn an_entrys_spans_are_what_it_matches() {
        for e in ["7", "0", "07", "10-20", "20 - 10", "5*", "5?", "?", "??", "*", "1?5", "*9", "5*7?", "0*", "12?*"] {
            let spans = spans_of(e);
            for tg in 0..20_000 {
                assert_eq!(spans.iter().any(|&(a, b)| (a..=b).contains(&tg)), talkgroup_matches(e, tg), "{e}: {tg}");
            }
        }
        assert_eq!(spans_of("4*").last(), Some(&(4_000_000_000, u32::MAX)));
        assert_eq!(spans_of("31?0100"), [(3110100, 3110100)], "a larger one's: one of them");
    }
}

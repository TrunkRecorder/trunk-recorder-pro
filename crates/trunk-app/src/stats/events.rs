//! Notable things, as they happen: the hook alerting will hang on. A
//! [`Monitor`] hands every [`MonitorEvent`] to its [`Watcher`]s (none yet —
//! a rules engine will be one) and keeps the recent ones for the dashboard's
//! event feed. Edge-triggered events (a control channel lost, a talkgroup
//! never heard before) are always made; per-call ones (a talkgroup active, a
//! radio keying up) only when a watcher wants them, as they are frequent.
//!
//! The feed keeps a trouble's start and its end as one episode
//! ([`MonitorEvent::episode`]): its start, then its end, at most one of each.
//! One that comes back within [`REOPEN_S`] of ending, the same way, is the
//! same episode going on, counted (memory pressure coming and going all day
//! is one row, not a hundred). Watchers still see every edge.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{json, Value};
use trunk_core::metrics::Device;
use trunk_core::trunk::SourceId;

use super::ring::Ring;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MonitorEvent {
    /// A talkgroup heard for the first time.
    #[serde(rename_all = "camelCase")]
    TgFirstSeen { system: String, talkgroup: u32, alpha_tag: String },
    /// A radio heard for the first time (only once the registry has a baseline).
    #[serde(rename_all = "camelCase")]
    UnitFirstSeen { system: String, unit: u32, alias: String },
    /// A call began on a talkgroup (per call: watchers only).
    #[serde(rename_all = "camelCase")]
    TgActive { system: String, talkgroup: u32, units: Vec<u32> },
    /// A radio transmitted (per call: watchers only).
    #[serde(rename_all = "camelCase")]
    UnitActive { system: String, unit: u32, talkgroup: u32 },
    /// A radio affiliated with a talkgroup (watchers only).
    #[serde(rename_all = "camelCase")]
    UnitAffiliated { system: String, unit: u32, talkgroup: u32 },
    /// Calls in the last minute (once a minute: watchers only).
    #[serde(rename_all = "camelCase")]
    CallVolume { system: String, per_min: u32 },
    /// A call's tones made a pattern: one of the system's signals (always),
    /// or any other (watchers only).
    #[serde(rename_all = "camelCase")]
    TonePattern { system: String, talkgroup: u32, alpha_tag: String, text: String, signals: Vec<String> },
    /// A site's control channel stopped decoding (`site`: its own name, if it has one).
    #[serde(rename_all = "camelCase")]
    ControlLost {
        system: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        site: Option<String>,
        freq_hz: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    ControlRegained {
        system: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        site: Option<String>,
        freq_hz: Option<u64>,
    },
    /// A source dropped samples after a quiet spell. Each source event names it by `source`, its
    /// number ([`crate::config::Source::id`]), and `title`, what it was called then
    /// ([`crate::config::Source::title`], "Source 2 (roof)"), so the feed can say it after the
    /// source has changed or gone; and `device`, its radio (its kind and serial or address,
    /// [`crate::config::Source::device`]), when known: what its series go by.
    #[serde(rename_all = "camelCase")]
    SourceDrops {
        source: SourceId,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        device: Option<Device>,
        per_s: f64,
    },
    /// A source's samples hit the rails (gain too high?).
    #[serde(rename_all = "camelCase")]
    SourceClipping {
        source: SourceId,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        device: Option<Device>,
        pct: f64,
    },
    /// A source's samples stayed tiny for a minute and it carried no call for a day (gain maybe low): `peak_db`, their peaks' average, dBFS.
    #[serde(rename_all = "camelCase")]
    SourceQuiet {
        source: SourceId,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        device: Option<Device>,
        peak_db: f64,
    },
    #[serde(rename_all = "camelCase")]
    SourceRecovered {
        source: SourceId,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        device: Option<Device>,
    },
    // ── the desktop host's own ──
    #[serde(rename_all = "camelCase")]
    PluginHealth { plugin: String, state: trunk_recorder_plugin::State, message: String },
    #[serde(rename_all = "camelCase")]
    LinkDown { target: String },
    #[serde(rename_all = "camelCase")]
    LinkUp { target: String, down_s: f64 },
    /// A disk watched is filling: under [`crate::problems::DISK_LOW_PCT`] free, then under
    /// [`crate::problems::DISK_FULL_PCT`] (`bad`); `path`: its name.
    #[serde(rename_all = "camelCase")]
    DiskLow { path: String, free_pct: f64 },
    /// A folder calls are written to ("recordings", "spool") stopped taking
    /// files: `why` in a few words, `detail` what the system said, `fix` what to do.
    #[serde(rename_all = "camelCase")]
    FolderUnwritable {
        folder: String,
        path: String,
        why: String,
        detail: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        fix: Option<String>,
    },
    /// And takes them again; `lost`: files not written meanwhile.
    #[serde(rename_all = "camelCase")]
    FolderWritable { folder: String, path: String, lost: u64 },
    /// The RAM spool is filling (uploads not keeping up); `critical`: nearly full.
    #[serde(rename_all = "camelCase")]
    SpoolLow { free_pct: f64, critical: bool },
    /// It had no room: calls went to the recordings folder.
    #[serde(rename_all = "camelCase")]
    SpoolFull { calls: u64 },
    #[serde(rename_all = "camelCase")]
    SpoolRecovered { free_pct: f64 },
    /// Its folder went while the app ran (Linux: systemd's RemoveIPC at
    /// logout; macOS: the RAM disk ejected); `spool`: its kind ("tmpfs",
    /// "service", "RAM disk", "folder"); `remade`: made again (else calls go to disk).
    #[serde(rename_all = "camelCase")]
    SpoolRemoved { spool: String, remade: bool },
    /// The clock is off, or not synchronized (`why`); `bad`: badly off.
    #[serde(rename_all = "camelCase")]
    ClockOff { why: String, bad: bool },
    /// And right again.
    #[serde(rename_all = "camelCase")]
    ClockOk {},
    /// One of the computer's problems with no event of its own (memory, CPU, heat, a Pi
    /// throttled, the call store) appeared or got worse ([`crate::problems`]).
    #[serde(rename_all = "camelCase")]
    Problem { problem: crate::problems::Problem },
    /// And it's gone.
    #[serde(rename_all = "camelCase")]
    ProblemGone { problem: crate::problems::Problem },
    /// A plugin's [`trunk_recorder_plugin::Alert`] (an emergency, a rule matched), by its `plugin`
    /// ([`MonitorEvent::alert`]): `system` the short name it's about.
    #[serde(rename_all = "camelCase")]
    Alert {
        plugin: String,
        title: String,
        #[serde(skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(skip_serializing_if = "String::is_empty")]
        rule: String,
        #[serde(skip_serializing_if = "String::is_empty")]
        system: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        talkgroup: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        unit: Option<u32>,
        #[serde(skip_serializing_if = "String::is_empty")]
        transmission_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        call_id: Option<u32>,
        #[serde(skip_serializing_if = "String::is_empty")]
        path: String,
    },
    /// The wall clock jumped `by_ms` (positive: forward): its time service
    /// set it, or the computer slept. Calls being recorded keep their clock.
    #[serde(rename_all = "camelCase")]
    ClockStep { by_ms: f64 },
}

/// The place among `sources` of the source a source event names (`e`: its JSON, [`MonitorEvent::to_json`]); none: it names none of them.
pub fn source_place(e: &Value, sources: &[crate::config::Source]) -> Option<usize> {
    crate::config::source_at(sources, SourceId(u32::try_from(e["source"].as_u64()?).ok()?))
}

impl MonitorEvent {
    /// Plugin `plugin`'s alert, on the feed.
    pub fn alert(plugin: &str, a: trunk_recorder_plugin::Alert) -> Self {
        let trunk_recorder_plugin::Alert { title, text, rule, short_name, talkgroup, unit, transmission_id, call_id, path } = a;
        MonitorEvent::Alert { plugin: plugin.to_string(), title, text, rule, system: short_name, talkgroup, unit, transmission_id, call_id, path }
    }

    /// Made on every call or more often: built only for watchers.
    pub fn frequent(&self) -> bool {
        matches!(self, MonitorEvent::TgActive { .. } | MonitorEvent::UnitActive { .. } | MonitorEvent::UnitAffiliated { .. } | MonitorEvent::CallVolume { .. })
    }

    /// "info" | "warn" | "bad" | "ok": how the feed colours it.
    pub fn level(&self) -> &'static str {
        match self {
            MonitorEvent::ControlLost { .. } | MonitorEvent::LinkDown { .. } | MonitorEvent::SpoolFull { .. } | MonitorEvent::FolderUnwritable { .. } => "bad",
            MonitorEvent::DiskLow { free_pct, .. } => if *free_pct < crate::problems::DISK_FULL_PCT { "bad" } else { "warn" },
            MonitorEvent::Problem { problem } => match problem.level {
                crate::problems::Level::Error | crate::problems::Level::Fatal => "bad",
                crate::problems::Level::Warning => "warn",
                _ => "info",
            },
            MonitorEvent::SpoolLow { critical, .. } | MonitorEvent::ClockOff { bad: critical, .. } => if *critical { "bad" } else { "warn" },
            MonitorEvent::SpoolRemoved { remade, .. } => if *remade { "warn" } else { "bad" },
            MonitorEvent::SourceDrops { .. } | MonitorEvent::SourceClipping { .. } | MonitorEvent::ClockStep { .. } => "warn",
            MonitorEvent::PluginHealth { state, .. } => match state {
                trunk_recorder_plugin::State::Error => "bad",
                trunk_recorder_plugin::State::Warning => "warn",
                _ => "ok",
            },
            MonitorEvent::ControlRegained { .. } | MonitorEvent::LinkUp { .. } | MonitorEvent::SourceRecovered { .. } | MonitorEvent::SpoolRecovered { .. } | MonitorEvent::FolderWritable { .. } | MonitorEvent::ClockOk {} | MonitorEvent::ProblemGone { .. } => "ok",
            _ => "info",
        }
    }

    /// What's heard (a talkgroup or radio new, a signal): kept apart in the feed ([`RECENT_AIR`]).
    fn heard(&self) -> bool {
        use MonitorEvent::*;
        matches!(self, TgFirstSeen { .. } | UnitFirstSeen { .. } | TonePattern { .. })
    }

    /// The trouble it starts or ends, `(what it's about, whether it ends it)`; none: a one-off.
    pub fn episode(&self) -> Option<(String, bool)> {
        use MonitorEvent::*;
        let control = |system: &str, site: &Option<String>| format!("control/{system}/{}", site.as_deref().unwrap_or(""));
        let problem = |p: &crate::problems::Problem| format!("problem/{}/{}", serde_json::to_string(&p.about).unwrap_or_default(), p.what.kind());
        Some(match self {
            ControlLost { system, site, .. } => (control(system, site), false),
            ControlRegained { system, site, .. } => (control(system, site), true),
            SourceDrops { source, .. } | SourceClipping { source, .. } | SourceQuiet { source, .. } => (format!("source/{}", source.0), false),
            SourceRecovered { source, .. } => (format!("source/{}", source.0), true),
            PluginHealth { plugin, state, .. } => (format!("plugin/{plugin}"), !matches!(state, trunk_recorder_plugin::State::Warning | trunk_recorder_plugin::State::Error)),
            LinkDown { target } => (format!("link/{target}"), false),
            LinkUp { target, .. } => (format!("link/{target}"), true),
            FolderUnwritable { folder, .. } => (format!("folder/{folder}"), false),
            FolderWritable { folder, .. } => (format!("folder/{folder}"), true),
            SpoolLow { .. } => ("spool".into(), false),
            SpoolRecovered { .. } => ("spool".into(), true),
            ClockOff { .. } => ("clock".into(), false),
            ClockOk {} => ("clock".into(), true),
            Problem { problem: p } => (problem(p), false),
            ProblemGone { problem: p } => (problem(p), true),
            _ => return None,
        })
    }

    /// The `monitorEvent` message: `{type, t, level, kind, …}`.
    pub fn to_json(&self, t: f64) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(json!({}));
        v["type"] = json!("monitorEvent");
        v["t"] = json!((t * 10.0).round() / 10.0);
        v["level"] = json!(self.level());
        v
    }
}

/// Something that acts on events (an alert rule; nothing yet).
pub trait Watcher: Send {
    /// `t`: Unix seconds.
    fn event(&mut self, t: f64, e: &MonitorEvent);
}

/// Recent events kept for a dashboard that connects later: what's heard (a
/// new system's radios come by the thousand) apart from the rest, so it
/// can't push the troubles out.
pub const RECENT_AIR: usize = 500;
pub const RECENT: usize = 1000;
/// A trouble that starts again this soon after it ended, s, the same way (its
/// kind and level), is the same episode going on.
pub const REOPEN_S: f64 = 900.0;

/// A trouble's episode, by what it's about ([`MonitorEvent::episode`]).
struct Episode {
    id: u64,
    /// How it started: its start's kind and level.
    how: String,
    /// When it first started, the times it has, and when it ended (none: going on).
    since: f64,
    times: u32,
    ended: Option<f64>,
}

pub struct Monitor {
    watchers: Vec<Box<dyn Watcher>>,
    air: Ring<Value>,
    rest: Ring<Value>,
    episodes: HashMap<String, Episode>,
    next: u64,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor { watchers: Vec::new(), air: Ring::new(RECENT_AIR), rest: Ring::new(RECENT), episodes: HashMap::new(), next: 1 }
    }
}

impl Monitor {
    pub fn add_watcher(&mut self, w: Box<dyn Watcher>) {
        self.watchers.push(w);
    }

    /// Someone acts on per-call events (build them).
    pub fn wants_frequent(&self) -> bool {
        !self.watchers.is_empty()
    }

    /// Hand `e` to the watchers; returns its message when it is one for
    /// the feed (frequent ones aren't, nor a trouble coming back that's
    /// counted on its episode's start, which is sent again).
    ///
    /// An episode's events carry `episode` (its id), `sinceS` (when it first
    /// started) and `times` (how many times it started, when more than once);
    /// its end `ends`. The feed has at most one start and one end of each: a
    /// start replaces the episode's rows, an end its end.
    pub fn emit(&mut self, t: f64, e: MonitorEvent) -> Option<Value> {
        for w in self.watchers.iter_mut() {
            w.event(t, &e);
        }
        if e.frequent() {
            return None;
        }
        let mut v = e.to_json(t);
        let ring = if e.heard() { &mut self.air } else { &mut self.rest };
        if let Some((key, ends)) = e.episode() {
            self.episodes.retain(|_, ep| ep.ended.is_none_or(|end| t - end < REOPEN_S));
            let how = format!("{}:{}", v["kind"].as_str().unwrap_or_default(), v["level"].as_str().unwrap_or_default());
            let ep = match self.episodes.get_mut(&key) {
                // Its end: the one it had (lately ended, it came back) goes.
                Some(ep) if ends && ep.ended.is_none() => {
                    ep.ended = Some(t);
                    let id = ep.id;
                    ring.retain(|x| !(x["episode"] == id && x["ends"] == true));
                    v["ends"] = json!(true);
                    Some(ep)
                }
                // Going on, or back the way it went: the same episode, its start this one.
                Some(ep) if !ends && (ep.ended.is_none() || ep.how == how) => {
                    if ep.ended.take().is_some() {
                        ep.times += 1;
                    }
                    ep.how = how;
                    let id = ep.id;
                    ring.retain(|x| x["episode"] != id);
                    Some(ep)
                }
                _ if !ends => {
                    let ep = Episode { id: self.next, how, since: t, times: 1, ended: None };
                    self.next += 1;
                    self.episodes.insert(key.clone(), ep);
                    self.episodes.get_mut(&key)
                }
                // An end of nothing the feed has (it started before this run): as it is.
                _ => None,
            };
            if let Some(ep) = ep {
                v["episode"] = json!(ep.id);
                v["sinceS"] = json!((ep.since * 10.0).round() / 10.0);
                if ep.times > 1 {
                    v["times"] = json!(ep.times);
                }
            }
        }
        ring.push(v.clone());
        Some(v)
    }

    /// Oldest first.
    pub fn recent(&self) -> Vec<Value> {
        let mut all: Vec<Value> = self.air.iter().chain(self.rest.iter()).cloned().collect();
        all.sort_by(|a, b| a["t"].as_f64().unwrap_or(0.0).total_cmp(&b["t"].as_f64().unwrap_or(0.0)));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Count(Arc<Mutex<Vec<String>>>);
    impl Watcher for Count {
        fn event(&mut self, _: f64, e: &MonitorEvent) {
            self.0.lock().unwrap().push(format!("{e:?}"));
        }
    }

    #[test]
    fn watchers_see_everything_the_feed_only_edges() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut m = Monitor::default();
        assert!(!m.wants_frequent());
        m.add_watcher(Box::new(Count(seen.clone())));
        assert!(m.wants_frequent());
        let v = m.emit(100.0, MonitorEvent::ControlLost { system: "dcfd".into(), site: None, freq_hz: Some(851_000_000) }).unwrap();
        assert_eq!(v["kind"], "controlLost");
        assert_eq!(v["level"], "bad");
        assert_eq!(v["freqHz"], 851_000_000);
        assert!(m.emit(101.0, MonitorEvent::TgActive { system: "dcfd".into(), talkgroup: 1, units: vec![] }).is_none());
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(m.recent().len(), 1);
    }

    /// A plugin's alert, as a plugin sends it, is the feed's: camelCase, by its plugin, kept for one connecting later.
    #[test]
    fn a_plugins_alert_is_on_the_feed() {
        let sent: trunk_recorder_plugin::PluginMessage = serde_json::from_value(json!({ "type": "alert", "title": "Emergency", "text": "TG 1541 Prisons PICC", "rule": "Emergencies", "short_name": "phila", "talkgroup": 1541, "call_id": 77 })).unwrap();
        let trunk_recorder_plugin::PluginMessage::Alert(a) = sent else { panic!("{sent:?}") };
        let mut m = Monitor::default();
        let v = m.emit(100.0, MonitorEvent::alert("notify", a)).unwrap();
        assert_eq!(v, json!({ "type": "monitorEvent", "t": 100.0, "level": "info", "kind": "alert", "plugin": "notify", "title": "Emergency", "text": "TG 1541 Prisons PICC", "rule": "Emergencies", "system": "phila", "talkgroup": 1541, "callId": 77 }));
        assert_eq!(m.recent(), [v]);
    }

    fn mem(level: crate::problems::Level) -> crate::problems::Problem {
        crate::problems::Problem { about: crate::problems::About::Computer, level, what: crate::problems::What::MemoryShort { used_pct: Some(58.0) }, since: 0.0 }
    }

    /// A trouble's start and end are one episode; coming back soon after the same way, it goes on
    /// (counted), one start and one end in the feed however often it comes and goes.
    #[test]
    fn a_trouble_coming_and_going_is_one_episode() {
        use crate::problems::Level::*;
        let mut m = Monitor::default();
        let a = m.emit(100.0, MonitorEvent::Problem { problem: mem(Warning) }).unwrap();
        assert_eq!((a["episode"].as_u64(), a["sinceS"].as_f64(), &a["ends"]), (Some(1), Some(100.0), &Value::Null));
        let b = m.emit(300.0, MonitorEvent::ProblemGone { problem: mem(Warning) }).unwrap();
        assert_eq!((b["episode"].as_u64(), &b["ends"]), (Some(1), &json!(true)));
        for i in 0..10 {
            let t = 900.0 + i as f64 * 800.0;
            let s = m.emit(t, MonitorEvent::Problem { problem: mem(Warning) }).unwrap();
            assert_eq!((s["episode"].as_u64(), s["times"].as_u64(), s["sinceS"].as_f64()), (Some(1), Some(i + 2), Some(100.0)), "back within {REOPEN_S} s: the same");
            m.emit(t + 200.0, MonitorEvent::ProblemGone { problem: mem(Warning) });
        }
        let kinds: Vec<_> = m.recent().iter().map(|v| (v["kind"].as_str().unwrap().to_string(), v["times"].as_u64())).collect();
        assert_eq!(kinds, [("problem".into(), Some(11)), ("problemGone".into(), Some(11))], "a start and an end");
        // Worse while going on: the same episode, its start the worse one.
        m.emit(8400.0, MonitorEvent::Problem { problem: mem(Warning) });
        let w = m.emit(8500.0, MonitorEvent::Problem { problem: mem(Error) }).unwrap();
        assert_eq!((w["episode"].as_u64(), w["level"].as_str()), (Some(1), Some("bad")));
        assert_eq!(m.recent().len(), 1, "going on: its start only");
        m.emit(8600.0, MonitorEvent::ProblemGone { problem: mem(Error) });
        // Back soon but only a warning now: another way, a new episode; and long after, another.
        assert_eq!(m.emit(8700.0, MonitorEvent::Problem { problem: mem(Warning) }).unwrap()["episode"], 2);
        m.emit(8800.0, MonitorEvent::ProblemGone { problem: mem(Warning) });
        let n = m.emit(8800.0 + REOPEN_S + 1.0, MonitorEvent::Problem { problem: mem(Warning) }).unwrap();
        assert_eq!((n["episode"].as_u64(), n["times"].as_u64()), (Some(3), None));
        assert_eq!(m.recent().len(), 5);
    }

    /// Back soon but another way (clipping after drops ended) is news; troubles of different
    /// things are apart; an end of nothing begun (before this run) is kept as it is.
    #[test]
    fn episodes_are_by_what_and_how() {
        let src = |n| SourceId(n);
        let mut m = Monitor::default();
        let d = m.emit(10.0, MonitorEvent::SourceDrops { source: src(1), title: "Source 1".into(), device: None, per_s: 5.0 }).unwrap();
        m.emit(20.0, MonitorEvent::SourceRecovered { source: src(1), title: "Source 1".into(), device: None });
        let c = m.emit(30.0, MonitorEvent::SourceClipping { source: src(1), title: "Source 1".into(), device: None, pct: 2.0 }).unwrap();
        assert_ne!(d["episode"], c["episode"]);
        let other = m.emit(31.0, MonitorEvent::SourceClipping { source: src(2), title: "Source 2".into(), device: None, pct: 2.0 }).unwrap();
        assert_ne!(other["episode"], c["episode"]);
        let up = m.emit(40.0, MonitorEvent::LinkUp { target: "openmhz.com".into(), down_s: 3.0 }).unwrap();
        assert_eq!((&up["episode"], &up["ends"]), (&Value::Null, &Value::Null));
        assert_eq!(m.recent().len(), 5);
    }

    /// What's heard is kept apart: a new system's thousands of radios don't push out its troubles.
    #[test]
    fn new_radios_dont_push_out_troubles() {
        let mut m = Monitor::default();
        m.emit(1.0, MonitorEvent::ControlLost { system: "dcfd".into(), site: None, freq_hz: None });
        for i in 0..(RECENT_AIR as u32 * 3) {
            m.emit(2.0 + i as f64, MonitorEvent::UnitFirstSeen { system: "dcfd".into(), unit: i, alias: String::new() });
        }
        let r = m.recent();
        assert_eq!(r.len(), RECENT_AIR + 1);
        assert_eq!(r[0]["kind"], "controlLost", "oldest first");
    }
}

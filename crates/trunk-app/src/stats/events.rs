//! Notable things, as they happen: the hook alerting will hang on. A
//! [`Monitor`] hands every [`MonitorEvent`] to its [`Watcher`]s (none yet —
//! a rules engine will be one) and keeps the recent ones for the dashboard's
//! event feed. A trouble is a problem ([`crate::problems`]): its events are its
//! list's edges ([`MonitorEvent::edge`]: what appeared or got worse, and what
//! went), made where each list is judged and nowhere else. The rest are
//! one-offs (a talkgroup never heard before, a plugin's alert, the clock
//! stepped); per-call ones (a talkgroup active, a radio keying up) are made
//! only when a watcher wants them, as they are frequent.
//!
//! The feed keeps a problem's life as one episode, by what it's about and its
//! kind ([`Episode`]): its start, then its end, at most one of each. One that
//! comes back within [`REOPEN_S`] of ending, as serious, is the same episode
//! going on, counted (memory pressure coming and going all day is one row, not
//! a hundred). What's going on now is the problems list's, not the feed's.
//! Watchers still see every edge.

use std::collections::HashMap;
use std::mem::Discriminant;

use serde::Serialize;
use serde_json::{json, Value};
use trunk_core::metrics::Device;
use trunk_core::trunk::SourceId;

use super::ring::Ring;
use crate::problems::{About, Edge, Level, Problem, What};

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
    /// A problem appeared, or got more serious: an edge of its list ([`crate::problems::List::set`]).
    /// `named`: what its thing was called then.
    Problem {
        problem: Problem,
        #[serde(flatten)]
        named: Named,
    },
    /// And it's gone (as it last was).
    ProblemGone {
        problem: Problem,
        #[serde(flatten)]
        named: Named,
    },
    /// The RAM spool had no room: `calls` went to the recordings folder.
    #[serde(rename_all = "camelCase")]
    SpoolFull { calls: u64 },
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

/// What a problem's thing was called when its event was made, for the feed to say after the config
/// changed (a source renamed, a site removed). What it's about is the problem's `about`, by id.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    /// A site's or a system's system, by its short name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// A site's own name, when it has one other than its system's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// A source's title ([`crate::config::Source::title`], "Source 2 (roof)") and its radio, when
    /// known ([`crate::config::Source::device`]: what its series go by).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
}

/// The place among `sources` of the source a problem event is about (`e`: its JSON,
/// [`MonitorEvent::to_json`]); none: it's about none of them.
pub fn source_place(e: &Value, sources: &[crate::config::Source]) -> Option<usize> {
    let about = &e["problem"]["about"];
    (about["of"] == "source").then_some(())?;
    crate::config::source_at(sources, SourceId(u32::try_from(about["id"].as_u64()?).ok()?))
}

impl MonitorEvent {
    /// Every kind, as `kind` spells it.
    pub const KINDS: [&'static str; 12] = ["tgFirstSeen", "unitFirstSeen", "tgActive", "unitActive", "unitAffiliated", "callVolume", "tonePattern", "problem", "problemGone", "spoolFull", "alert", "clockStep"];

    /// An edge of a problems list as its event; `named`: what its thing is called now.
    pub fn edge(e: Edge, named: Named) -> Self {
        match e {
            Edge::Raised(problem) => MonitorEvent::Problem { problem, named },
            Edge::Gone(problem) => MonitorEvent::ProblemGone { problem, named },
        }
    }

    /// Plugin `plugin`'s alert, on the feed.
    pub fn alert(plugin: &str, a: trunk_recorder_plugin::Alert) -> Self {
        let trunk_recorder_plugin::Alert { title, text, rule, short_name, talkgroup, unit, transmission_id, call_id, path } = a;
        MonitorEvent::Alert { plugin: plugin.to_string(), title, text, rule, system: short_name, talkgroup, unit, transmission_id, call_id, path }
    }

    /// Its kind, as `kind` spells it.
    pub fn kind(&self) -> &'static str {
        use MonitorEvent::*;
        match self {
            TgFirstSeen { .. } => "tgFirstSeen",
            UnitFirstSeen { .. } => "unitFirstSeen",
            TgActive { .. } => "tgActive",
            UnitActive { .. } => "unitActive",
            UnitAffiliated { .. } => "unitAffiliated",
            CallVolume { .. } => "callVolume",
            TonePattern { .. } => "tonePattern",
            Problem { .. } => "problem",
            ProblemGone { .. } => "problemGone",
            SpoolFull { .. } => "spoolFull",
            Alert { .. } => "alert",
            ClockStep { .. } => "clockStep",
        }
    }

    /// Made on every call or more often: built only for watchers.
    pub fn frequent(&self) -> bool {
        matches!(self, MonitorEvent::TgActive { .. } | MonitorEvent::UnitActive { .. } | MonitorEvent::UnitAffiliated { .. } | MonitorEvent::CallVolume { .. })
    }

    /// How serious: a problem's own level; of the one-offs, the spool overflowing an error, the
    /// clock stepping a warning, the rest news.
    pub fn level(&self) -> Level {
        match self {
            MonitorEvent::Problem { problem, .. } | MonitorEvent::ProblemGone { problem, .. } => problem.level,
            MonitorEvent::SpoolFull { .. } => Level::Error,
            MonitorEvent::ClockStep { .. } => Level::Warning,
            _ => Level::Info,
        }
    }

    /// What's heard (a talkgroup or radio new, a signal): kept apart in the feed ([`RECENT_AIR`]).
    pub fn heard(&self) -> bool {
        HEARD.contains(&self.kind())
    }

    /// The problem it starts or ends, and whether it ends it; none: a one-off.
    fn problem(&self) -> Option<(&Problem, bool)> {
        match self {
            MonitorEvent::Problem { problem, .. } => Some((problem, false)),
            MonitorEvent::ProblemGone { problem, .. } => Some((problem, true)),
            _ => None,
        }
    }

    /// The `monitorEvent` message: `{type, t, level, kind, …}`.
    pub fn to_json(&self, t: f64) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(json!({}));
        v["type"] = json!("monitorEvent");
        v["t"] = json!((t * 10.0).round() / 10.0);
        v["level"] = json!(self.level().name());
        v
    }
}

/// Something that acts on events (an alert rule; nothing yet).
pub trait Watcher: Send {
    /// `t`: Unix seconds.
    fn event(&mut self, t: f64, e: &MonitorEvent);
}

/// Recent events kept for a dashboard that connects later: what's heard (a
/// new system's radios come by the thousand: [`HEARD`]) apart from the rest, so
/// it can't push the troubles out. The page keeps the same two
/// (`web/src/events.gen.ts`, written from these).
pub const RECENT_AIR: usize = 500;
pub const RECENT: usize = 1000;
/// The kinds that are what's heard ([`RECENT_AIR`]).
pub const HEARD: [&str; 3] = ["tgFirstSeen", "unitFirstSeen", "tonePattern"];
/// A problem that starts again this soon after it ended, s, as serious, is the same episode going on.
pub const REOPEN_S: f64 = 900.0;

/// What an episode is of: what its problem is about, and its kind.
type EpisodeKey = (About, Discriminant<What>);

/// A problem's episode ([`EpisodeKey`]).
struct Episode {
    id: u64,
    /// How serious it started (or last got).
    level: Level,
    /// When it first started, the times it has, and when it ended (none: going on).
    since: f64,
    times: u32,
    ended: Option<f64>,
}

pub struct Monitor {
    watchers: Vec<Box<dyn Watcher>>,
    air: Ring<Value>,
    rest: Ring<Value>,
    episodes: HashMap<EpisodeKey, Episode>,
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
    /// the feed (frequent ones aren't).
    ///
    /// A problem's events carry `episode` (its id), `sinceS` (when it first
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
        if let Some((p, ends)) = e.problem() {
            self.episodes.retain(|_, ep| ep.ended.is_none_or(|end| t - end < REOPEN_S));
            let key: EpisodeKey = (p.about.clone(), std::mem::discriminant(&p.what));
            let ep = match self.episodes.get_mut(&key) {
                // Its end: the one it had (lately ended, it came back) goes.
                Some(ep) if ends && ep.ended.is_none() => {
                    ep.ended = Some(t);
                    let id = ep.id;
                    ring.retain(|x| !(x["episode"] == id && x["ends"] == true));
                    v["ends"] = json!(true);
                    Some(ep)
                }
                // Going on, or back as serious as it went: the same episode, its start this one.
                Some(ep) if !ends && (ep.ended.is_none() || ep.level == p.level) => {
                    if ep.ended.take().is_some() {
                        ep.times += 1;
                    }
                    ep.level = p.level;
                    let id = ep.id;
                    ring.retain(|x| x["episode"] != id);
                    Some(ep)
                }
                _ if !ends => {
                    let ep = Episode { id: self.next, level: p.level, since: t, times: 1, ended: None };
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

/// The page's event rings (`web/src/events.gen.ts`), from [`RECENT_AIR`], [`RECENT`] and [`HEARD`].
#[cfg(test)]
fn rings_ts() -> String {
    let heard = HEARD.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(", ");
    format!(
        "// Written from the recorder's event rings (trunk-app stats/events.rs): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_event_rings_are_these` writes it again.\n\n/** Events kept, as the recorder keeps them: what's heard (`HEARD_KINDS`) apart from the rest, so a new system's thousands of radios can't push out its troubles. */\nexport const EVENTS_KEPT = {{ heard: {RECENT_AIR}, rest: {RECENT} }} as const;\nexport const HEARD_KINDS: readonly string[] = [{heard}];\n"
    )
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
    fn the_webs_event_rings_are_these() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/events.gen.ts");
        let ts = rings_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/events.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_event_rings_are_these");
    }

    /// One of each kind (a kind added must be added here: the match says so).
    pub(crate) fn one_of_each() -> Vec<MonitorEvent> {
        use MonitorEvent::*;
        let all = vec![
            TgFirstSeen { system: "s".into(), talkgroup: 1, alpha_tag: String::new() },
            UnitFirstSeen { system: "s".into(), unit: 1, alias: String::new() },
            TgActive { system: "s".into(), talkgroup: 1, units: vec![] },
            UnitActive { system: "s".into(), unit: 1, talkgroup: 1 },
            UnitAffiliated { system: "s".into(), unit: 1, talkgroup: 1 },
            CallVolume { system: "s".into(), per_min: 1 },
            TonePattern { system: "s".into(), talkgroup: 1, alpha_tag: String::new(), text: String::new(), signals: vec![] },
            Problem { problem: mem(Level::Warning), named: Named::default() },
            ProblemGone { problem: mem(Level::Warning), named: Named::default() },
            SpoolFull { calls: 1 },
            MonitorEvent::alert("p", trunk_recorder_plugin::Alert { title: "t".into(), ..Default::default() }),
            ClockStep { by_ms: 1.0 },
        ];
        for e in &all {
            match e {
                TgFirstSeen { .. } | UnitFirstSeen { .. } | TgActive { .. } | UnitActive { .. } | UnitAffiliated { .. } | CallVolume { .. } | TonePattern { .. } | Problem { .. } | ProblemGone { .. } | SpoolFull { .. } | Alert { .. } | ClockStep { .. } => {}
            }
        }
        all
    }

    /// Each kind's name is what it's sent as, and [`MonitorEvent::KINDS`] has them all.
    #[test]
    fn every_kind_is_named_as_sent() {
        let all = one_of_each();
        assert_eq!(all.iter().map(|e| e.to_json(0.0)["kind"].as_str().unwrap().to_string()).collect::<Vec<_>>(), all.iter().map(|e| e.kind()).collect::<Vec<_>>());
        assert_eq!(all.iter().map(|e| e.kind()).collect::<Vec<_>>(), MonitorEvent::KINDS);
        assert!(HEARD.iter().all(|k| MonitorEvent::KINDS.contains(k)));
    }

    #[test]
    fn watchers_see_everything_the_feed_only_edges() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut m = Monitor::default();
        assert!(!m.wants_frequent());
        m.add_watcher(Box::new(Count(seen.clone())));
        assert!(m.wants_frequent());
        let lost = crate::problems::Problem { about: About::Site(4), level: Level::Error, what: What::ControlLost { hz: Some(851_000_000.0) }, since: 90.0 };
        let named = Named { system: Some("dcfd".into()), ..Default::default() };
        let v = m.emit(100.0, MonitorEvent::edge(Edge::Raised(lost), named)).unwrap();
        assert_eq!((&v["kind"], &v["level"], &v["system"]), (&json!("problem"), &json!("error"), &json!("dcfd")));
        assert_eq!(v["problem"], json!({ "about": { "of": "site", "id": 4 }, "level": "error", "what": { "kind": "controlLost", "hz": 851_000_000.0 }, "since": 90.0 }));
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

    fn mem(level: Level) -> crate::problems::Problem {
        crate::problems::Problem { about: About::Computer, level, what: What::MemoryShort { used_pct: Some(58.0) }, since: 0.0 }
    }

    fn up(p: crate::problems::Problem) -> MonitorEvent {
        MonitorEvent::edge(Edge::Raised(p), Named::default())
    }

    fn gone(p: crate::problems::Problem) -> MonitorEvent {
        MonitorEvent::edge(Edge::Gone(p), Named::default())
    }

    /// A problem's start and end are one episode; coming back soon after as serious, it goes on
    /// (counted), one start and one end in the feed however often it comes and goes.
    #[test]
    fn a_trouble_coming_and_going_is_one_episode() {
        use Level::*;
        let mut m = Monitor::default();
        let a = m.emit(100.0, up(mem(Warning))).unwrap();
        assert_eq!((a["episode"].as_u64(), a["sinceS"].as_f64(), &a["ends"]), (Some(1), Some(100.0), &Value::Null));
        let b = m.emit(300.0, gone(mem(Warning))).unwrap();
        assert_eq!((b["episode"].as_u64(), &b["ends"]), (Some(1), &json!(true)));
        for i in 0..10 {
            let t = 900.0 + i as f64 * 800.0;
            let s = m.emit(t, up(mem(Warning))).unwrap();
            assert_eq!((s["episode"].as_u64(), s["times"].as_u64(), s["sinceS"].as_f64()), (Some(1), Some(i + 2), Some(100.0)), "back within {REOPEN_S} s: the same");
            m.emit(t + 200.0, gone(mem(Warning)));
        }
        let kinds: Vec<_> = m.recent().iter().map(|v| (v["kind"].as_str().unwrap().to_string(), v["times"].as_u64())).collect();
        assert_eq!(kinds, [("problem".into(), Some(11)), ("problemGone".into(), Some(11))], "a start and an end");
        // Worse while going on: the same episode, its start the worse one.
        m.emit(8400.0, up(mem(Warning)));
        let w = m.emit(8500.0, up(mem(Error))).unwrap();
        assert_eq!((w["episode"].as_u64(), w["level"].as_str()), (Some(1), Some("error")));
        assert_eq!(m.recent().len(), 1, "going on: its start only");
        m.emit(8600.0, gone(mem(Error)));
        // Back soon but only a warning now: another way, a new episode; and long after, another.
        assert_eq!(m.emit(8700.0, up(mem(Warning))).unwrap()["episode"], 2);
        m.emit(8800.0, gone(mem(Warning)));
        let n = m.emit(8800.0 + REOPEN_S + 1.0, up(mem(Warning))).unwrap();
        assert_eq!((n["episode"].as_u64(), n["times"].as_u64()), (Some(3), None));
        assert_eq!(m.recent().len(), 5);
    }

    /// An episode is a problem's life by what it's about and its kind, not by names: a site renamed
    /// mid-episode is the same one, clipping after drops ended is news, and troubles of different
    /// things are apart; an end of nothing begun (before this run) is kept as it is.
    #[test]
    fn episodes_are_by_what_its_about_and_its_kind() {
        let src = |id: u32, what: What| crate::problems::Problem { about: About::Source(id), level: Level::Error, what, since: 0.0 };
        let mut m = Monitor::default();
        let d = m.emit(10.0, up(src(1, What::Dropping { per_s: 5.0 }))).unwrap();
        m.emit(20.0, gone(src(1, What::Dropping { per_s: 5.0 })));
        let c = m.emit(30.0, up(src(1, What::Clipping { pct: 2.0 }))).unwrap();
        assert_ne!(d["episode"], c["episode"]);
        let other = m.emit(31.0, up(src(2, What::Clipping { pct: 2.0 }))).unwrap();
        assert_ne!(other["episode"], c["episode"]);
        let site = |name: &str| Named { system: Some("dcfd".into()), site: Some(name.into()), ..Default::default() };
        let lost = crate::problems::Problem { about: About::Site(7), level: Level::Error, what: What::ControlLost { hz: None }, since: 0.0 };
        let a = m.emit(40.0, MonitorEvent::edge(Edge::Raised(lost.clone()), site("North"))).unwrap();
        let b = m.emit(50.0, MonitorEvent::edge(Edge::Gone(lost.clone()), site("Northside"))).unwrap();
        assert_eq!((&b["episode"], &b["ends"], &b["site"]), (&a["episode"], &json!(true), &json!("Northside")), "renamed: the same episode");
        let late = m.emit(60.0, gone(src(9, What::Dropping { per_s: 1.0 }))).unwrap();
        assert_eq!((&late["episode"], &late["ends"]), (&Value::Null, &Value::Null));
        assert_eq!(m.recent().len(), 7);
    }

    /// What's heard is kept apart: a new system's thousands of radios don't push out its troubles.
    #[test]
    fn new_radios_dont_push_out_troubles() {
        let mut m = Monitor::default();
        m.emit(1.0, up(mem(Level::Warning)));
        for i in 0..(RECENT_AIR as u32 * 3) {
            m.emit(2.0 + i as f64, MonitorEvent::UnitFirstSeen { system: "dcfd".into(), unit: i, alias: String::new() });
        }
        let r = m.recent();
        assert_eq!(r.len(), RECENT_AIR + 1);
        assert_eq!(r[0]["kind"], "problem", "oldest first");
    }
}

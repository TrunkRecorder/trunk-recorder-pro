//! Notable things, as they happen: the hook alerting will hang on. A
//! [`Monitor`] hands every [`MonitorEvent`] to its [`Watcher`]s (none yet —
//! a rules engine will be one) and keeps the recent ones for the dashboard's
//! event feed. Edge-triggered events (a control channel lost, a talkgroup
//! never heard before) are always made; per-call ones (a talkgroup active, a
//! radio keying up) only when a watcher wants them, as they are frequent.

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

/// Recent events kept for a dashboard that connects later.
pub const RECENT: usize = 200;

pub struct Monitor {
    watchers: Vec<Box<dyn Watcher>>,
    recent: Ring<Value>,
}

impl Default for Monitor {
    fn default() -> Self {
        Monitor { watchers: Vec::new(), recent: Ring::new(RECENT) }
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
    pub fn emit(&mut self, t: f64, e: MonitorEvent) -> Option<Value> {
        for w in self.watchers.iter_mut() {
            w.event(t, &e);
        }
        if e.frequent() {
            return None;
        }
        let v = e.to_json(t);
        self.recent.push(v.clone());
        Some(v)
    }

    /// Newest last.
    pub fn recent(&self) -> Vec<Value> {
        self.recent.iter().cloned().collect()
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
}

//! What's wrong now, as the recorder judges it: the list the dashboard shows, `GET
//! /api/v1/problems` answers and the [`crate::Status`] topic carries to plugins. Each [`Problem`]
//! is about something by its id ([`About`]), of a kind with its figures ([`What`]), and how
//! serious it is ([`Level`]: `Info` a suggestion, `Warning`, `Error`). The recorder judges them
//! (its `problems` module); this is what they are.
//!
//! In JSON: `{"about": {"of": "site", "id": 2}, "level": "error", "what": {"kind": "controlPoor",
//! "lostPct": 34.0}, "since": 1790771560.0}`. A kind or a thing a newer recorder adds reads as
//! [`What::Other`] or [`About::Other`], and a level as `info`.

use std::mem::Discriminant;

use serde::{Deserialize, Serialize};

use crate::Level;

/// What a problem is about, by id: `{"of": "source", "id": 3}`. Its name is the page's to show.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "of", content = "id", rename_all = "camelCase")]
pub enum About {
    /// A source (radio), by its config `id`.
    Source(u32),
    /// A site, by its [`crate::SiteInfo::id`].
    Site(u32),
    /// A system, by its [`crate::SystemInfo::id`].
    System(u32),
    /// A copy of a plugin, by its label: the plugin's id for its first copy, `id#N` for copy N
    /// (each copy's problems are its own).
    Plugin(String),
    /// A folder calls are written to (`recordings`, `spool`), as the `host` message's `folders` name it.
    Folder(String),
    /// A disk watched (`recordings`, `data`, `spool`), as its `disks` name it.
    Disk(String),
    /// The computer: its memory, CPU, heat, the hosts it checks, its M4A encoder.
    Computer,
    Clock,
    /// The call store.
    Store,
    /// Something a newer recorder has problems with that this build has no name for.
    Other,
}

impl<'de> Deserialize<'de> for About {
    // (By hand: serde's `other` can't take an adjacently tagged variant that has an `id`.)
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            of: String,
            #[serde(default)]
            id: serde_json::Value,
        }
        let r = Raw::deserialize(d)?;
        let num = r.id.as_u64().and_then(|n| u32::try_from(n).ok());
        let text = r.id.as_str().map(str::to_string);
        Ok(match (r.of.as_str(), num, text) {
            ("source", Some(n), _) => About::Source(n),
            ("site", Some(n), _) => About::Site(n),
            ("system", Some(n), _) => About::System(n),
            ("plugin", _, Some(t)) => About::Plugin(t),
            ("folder", _, Some(t)) => About::Folder(t),
            ("disk", _, Some(t)) => About::Disk(t),
            ("computer", ..) => About::Computer,
            ("clock", ..) => About::Clock,
            ("store", ..) => About::Store,
            _ => About::Other,
        })
    }
}

/// A service on the internet the recorder keeps something up to date with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Service {
    /// A system's talkgroups or channels, taken from RadioReference daily (**Keep updated**).
    RadioReference,
    /// A system shared with the directory at trunkrecorder.pro.
    Directory,
    /// One a newer recorder has that this build has no name for.
    #[serde(other)]
    Other,
}

/// A problem's kind and its figures: `{"kind": "clipping", "pct": 2.5}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum What {
    // ── a source ──
    /// Samples lost, a second: calls lose audio.
    Dropping { per_s: f64 },
    /// What its radio said went wrong.
    RadioError { error: String },
    /// Samples at full scale, %.
    Clipping { pct: f64 },
    /// Its peaks, dBFS, at full scale.
    FullScale { peak_db: f64 },
    /// Its samples a few ADC steps tall for a minute, and for a day no call on it, nor a control channel that decoded well: its gain may be low
    /// (a suggestion: a band can be that quiet at a working gain). `peak_db`: that minute's average.
    GainLow { peak_db: f64 },
    /// Its frequency error, ppm, and the ppm that removes it.
    PpmOff { ppm: f64, apply: Option<f64> },
    /// The rate it delivers samples at, and its own, Hz.
    RateOff { measured_hz: f64, rate_hz: f64 },
    // ── a site ──
    /// Its control channel isn't in any source's band.
    NoControlChannel,
    /// The control channel heard is another system's or site's: why.
    OtherSystem { why: String },
    /// A TETRA carrier of a site whose control channel, on this frequency (Hz), no source receives:
    /// no calls on it can be followed.
    ControlElsewhere { hz: f64 },
    /// Its control channel stopped decoding: hunting. `hz`: the control channel it's on, Hz (as it
    /// hunts, the one it tries; none: none yet).
    ControlLost { hz: Option<f64> },
    /// Control messages lost, %.
    ControlPoor { lost_pct: f64 },
    /// Messages a second, against its usual.
    UnderUsual { rate: f64, usual: f64 },
    // ── a system ──
    /// Calls lost lately for want of a free recorder.
    NoRecorder,
    /// Calls lost lately outside every source's band.
    OutOfBand,
    /// Its voice needs a codec that doesn't come with the app and isn't set up (TETRA's tables):
    /// its calls are followed, not recorded.
    NoCodec,
    /// What's done for it in the background with `service` keeps failing (a few times in a row now),
    /// what was last said of it. It's tried again by itself; recording goes on.
    UpdateFailing { service: Service, error: String },
    // ── a site or a system ──
    /// Its decoding panicked, was reset, and after the last reset the recorder allows (three) was
    /// left off until recording starts again: a site's control channel (`hz` empty), or a system's
    /// voice or conventional channels on these frequencies, Hz (no call is recorded there).
    DecoderStopped { hz: Vec<f64> },
    // ── the computer ──
    /// A folder calls are written to takes no files: why, in a few words, and the files not written since.
    Unwritable { why: String, lost: u64 },
    /// A disk's used share, %.
    DiskFull { used_pct: f64 },
    /// The RAM spool went and wasn't made again: calls go to the recordings folder.
    SpoolGone,
    /// The RAM spool was deleted while running (made again), this many times, the last within a day.
    SpoolRemoved { times: u64 },
    /// The RAM spool's used share, %: uploads aren't keeping up.
    SpoolFilling { used_pct: f64 },
    /// Memory used, %, when known.
    MemoryShort { used_pct: Option<f64> },
    CpuBusy { pct: f64 },
    /// A Raspberry Pi throttled (under-voltage or heat).
    Throttled,
    Hot { celsius: f64 },
    /// Of the hosts checked (`monitor.checkHosts`), the share answering, %, and those that don't
    /// (`host:port`, as checked).
    HostsDown { up_pct: f64, down: Vec<String> },
    /// The clock is off or not synchronized: the clock's verdict, in its words.
    ClockOff { why: String },
    /// Calls are to be kept as M4A (`archiveM4a`, or a plugin that's on takes it) and can't be:
    /// encoding is off (`m4a.encoder` none), or no encoder was found. They're kept as WAV.
    NoEncoder { off: bool },
    // ── the call store ──
    /// It couldn't be opened: nothing is kept until it opens (the calls' index, talkgroups,
    /// aliases, the radio registry, the dashboard's history). What it said.
    StoreOff { error: String },
    /// Its writer stopped: nothing more is written to it.
    WriterStopped,
    /// Its last batch of writes failed, what it said (they're lost to it until the next start
    /// indexes the calls from their files).
    WriteFailed { error: String },
    /// Its daily backup of what can't be rebuilt failed.
    BackupFailed { error: String },
    /// Cutting calls past `retentionDays` failed.
    RetentionFailed { error: String },
    // ── a plugin ──
    /// It can't be run (its description couldn't be read).
    PluginProblem { why: String },
    /// A service it talks to isn't answering.
    ServiceDown { name: String, error: String },
    /// It says it isn't well (a warning or an error), in its words.
    PluginState { message: String },
    /// Calls it failed of those it tried, its last hour.
    CallsFailing { failed: u64, tries: u64 },
    /// Calls it was given and never reported on within the hour the recorder waits (their
    /// files waited that long), its last hour.
    CallsUnreported { calls: u64 },
    /// A kind a newer recorder judges that this build has no name for.
    #[serde(other)]
    Other,
}

impl What {
    /// Its name, as `kind` spells it.
    pub fn kind(&self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v["kind"].as_str().map(str::to_string)).unwrap_or_default()
    }

    /// What makes it the same kind of problem as another about the same thing, whatever its figures: its
    /// kind, and the service when it's of one.
    pub fn sort(&self) -> (Discriminant<What>, Option<Service>) {
        let service = match self {
            What::UpdateFailing { service, .. } => Some(*service),
            _ => None,
        };
        (std::mem::discriminant(self), service)
    }
}

/// Something wrong now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub about: About,
    /// How serious (a level this build has no name for: `info`, [`Level::told`]).
    #[serde(deserialize_with = "Level::told")]
    pub level: Level,
    pub what: What,
    /// Since when, Unix s (when it was first judged so).
    pub since: f64,
}

impl Problem {
    /// The same problem (about the same thing, of the same [`What::sort`]), however its figures or level changed.
    pub fn same(&self, o: &Problem) -> bool {
        self.about == o.about && self.what.sort() == o.what.sort()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the recorder writes them, read back; what a newer recorder adds is read as `Other`, not lost.
    #[test]
    fn problems_read_as_written() {
        let p = Problem { about: About::Site(2), level: Level::Error, what: What::ControlPoor { lost_pct: 34.0 }, since: 5.0 };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v, serde_json::json!({ "about": { "of": "site", "id": 2 }, "level": "error", "what": { "kind": "controlPoor", "lostPct": 34.0 }, "since": 5.0 }));
        assert_eq!(serde_json::from_value::<Problem>(v).unwrap(), p);
        let computer: Problem = serde_json::from_str(r#"{"about":{"of":"computer"},"level":"warning","what":{"kind":"cpuBusy","pct":95},"since":1}"#).unwrap();
        assert_eq!((computer.about, computer.what.kind()), (About::Computer, "cpuBusy".to_string()));
        let newer: Problem = serde_json::from_str(r#"{"about":{"of":"antenna","id":1},"level":"warning","what":{"kind":"iced","mm":3},"since":1}"#).unwrap();
        assert_eq!((newer.about, newer.what), (About::Other, What::Other));
    }

    /// One system can have an update failing with each service: two problems, not one that changes.
    #[test]
    fn each_services_failing_is_its_own() {
        let p = |service, error: &str| Problem { about: About::System(1), level: Level::Info, what: What::UpdateFailing { service, error: error.into() }, since: 5.0 };
        assert!(p(Service::Directory, "HTTP 500").same(&p(Service::Directory, "HTTP 502")));
        assert!(!p(Service::Directory, "HTTP 500").same(&p(Service::RadioReference, "HTTP 500")));
        assert_eq!(serde_json::to_value(p(Service::RadioReference, "no").what).unwrap(), serde_json::json!({ "kind": "updateFailing", "service": "radioReference", "error": "no" }));
    }

    /// A level a newer recorder adds reads as `info`: the `status` message carrying it is still read.
    #[test]
    fn a_newer_level_doesnt_lose_the_status() {
        let p: Problem = serde_json::from_str(r#"{"about":{"of":"computer"},"level":"dire","what":{"kind":"cpuBusy","pct":95},"since":1}"#).unwrap();
        assert_eq!((p.level, p.what.kind()), (Level::Info, "cpuBusy".to_string()));
        let status = serde_json::json!({ "type": "status", "problems": [{ "about": { "of": "site", "id": 2 }, "level": "dire", "what": { "kind": "controlPoor", "lostPct": 34.0 }, "since": 5.0 }] });
        let Ok(crate::HostMessage::Status(s)) = serde_json::from_value::<crate::HostMessage>(status) else { panic!("status not read") };
        assert_eq!((s.problems.len(), s.problems[0].about.clone()), (1, About::Site(2)));
    }
}

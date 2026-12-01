//! What's wrong now, as the recorder judges it: one list of [`Problem`]s, each
//! about something by its id ([`About`]), of a kind with its figures ([`What`]),
//! and how serious it is (the SDK's [`Level`]: `Info` a suggestion, `Warning`,
//! `Error`). This module is the one place that judges: its thresholds are here,
//! its judges take plain facts (so they're tested as they are), and the page
//! only shows the list, drawing a threshold where it needs one from
//! `web/src/problems.gen.ts`, which is written from [`THRESHOLDS`].
//!
//! The session judges its sources, sites and systems ([`source`], [`site`],
//! [`system`]) into each `stats` message; the desktop app judges the computer,
//! its disks, folders and clock, the call store ([`host`]) and the plugins
//! ([`plugin`]) into each `host` message. Events are the list's edges ([`List::set`]): what
//! appeared or got worse, and what went.

use serde::Serialize;
use trunk_core::trunk::{SiteId, SourceId, SystemId};
pub use trunk_recorder_plugin::Level;

/// A source clipping more than this share of samples, %, has its gain too high
/// (and a gain the tuner tries that clips so is refused, [`crate::tune`]).
pub const CLIP_PCT: f64 = 0.5;
/// A source whose samples peak over this, dBFS, is at full scale: its gain is too high.
pub const FULL_SCALE_DB: f64 = -1.0;
/// A source's frequency error this far from what's applied, ppm, wants its ppm set (AutoTune off).
pub const PPM_OFF: f64 = 2.0;
/// A source delivering its samples this far off its rate (a share) isn't keeping up.
pub const RATE_OFF: f64 = 0.05;
/// A radio's error is a problem this long after it, s.
pub const RADIO_ERROR_S: f64 = 60.0;
/// Seconds of a source's drops and clipping averaged.
pub const RECENT_S: usize = 10;
/// Seconds of a control channel's rate averaged, and of its messages that its share lost is judged over.
pub const RATE_S: usize = 30;
pub const CONTROL_S: usize = 60;
/// A control channel losing more than this share of its messages, %: a warning, then an error.
pub const CONTROL_POOR_PCT: f64 = 10.0;
pub const CONTROL_BAD_PCT: f64 = 30.0;
/// A control channel decoding under this share of its usual rate, once that's over
/// [`USUAL_MIN`] messages a second.
pub const UNDER_USUAL: f64 = 0.6;
pub const USUAL_MIN: f64 = 5.0;
/// A system that lost a call for want of a recorder or a source is missing calls this long after, s.
pub const MISSED_S: f64 = 300.0;
/// A disk with less than this free, %: a warning, then an error.
pub const DISK_LOW_PCT: f64 = 10.0;
pub const DISK_FULL_PCT: f64 = 5.0;
/// The RAM spool with less than this free, %: uploads aren't keeping up; then calls soon go to disk.
pub const SPOOL_LOW_PCT: f64 = 25.0;
pub const SPOOL_FULL_PCT: f64 = 10.0;
/// The RAM spool deleted while running is a problem this long after, s (systemd at each logout).
pub const SPOOL_REMOVED_S: f64 = 24.0 * 3600.0;
/// Memory used over this, %: under pressure, then critically short (or the OS says so: its level,
/// 1 or 2, or its pressure stall over [`MEM_PSI`] %).
pub const MEM_LOW_PCT: f64 = 90.0;
pub const MEM_SHORT_PCT: f64 = 97.0;
pub const MEM_PSI: f64 = 10.0;
/// CPU busy over this, %: decoding may fall behind.
pub const CPU_PCT: f64 = 90.0;
/// Seconds the CPU's share and the heat are averaged over: a busy moment isn't a problem (nor an event each).
pub const STEADY_S: f64 = 60.0;
/// Hotter than this, °C.
pub const HOT_C: f64 = 80.0;
/// A plugin failing more than this share of its calls (of at least [`PLUGIN_TRIES`], its last hour).
pub const PLUGIN_FAILED: f64 = 0.05;
pub const PLUGIN_TRIES: u64 = 10;

/// The thresholds the page draws by (a meter's zones, a figure's colour), as `web/src/problems.gen.ts` has them.
pub const THRESHOLDS: &[(&str, f64)] = &[
    ("fullScaleDb", FULL_SCALE_DB),
    ("diskLowPct", DISK_LOW_PCT),
    ("diskFullPct", DISK_FULL_PCT),
    ("spoolLowPct", SPOOL_LOW_PCT),
    ("spoolFullPct", SPOOL_FULL_PCT),
    ("memLowPct", MEM_LOW_PCT),
    ("memShortPct", MEM_SHORT_PCT),
    ("cpuPct", CPU_PCT),
];

/// What a problem is about, by id: `{"of": "source", "id": 3}`. Its name is the page's to show.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "of", content = "id", rename_all = "camelCase")]
pub enum About {
    Source(SourceId),
    Site(SiteId),
    System(SystemId),
    /// A plugin, by its id.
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
}

/// A problem's kind and its figures: `{"kind": "clipping", "pct": 2.5}`.
#[derive(Clone, Debug, PartialEq, Serialize)]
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
    /// Its samples a few ADC steps tall for a minute, and no call on it for a day: its gain may be low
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
    /// Its control channel stopped decoding: hunting.
    ControlLost,
    /// Control messages lost, %.
    ControlPoor { lost_pct: f64 },
    /// Messages a second, against its usual.
    UnderUsual { rate: f64, usual: f64 },
    // ── a system ──
    /// Calls lost lately for want of a free recorder.
    NoRecorder,
    /// Calls lost lately outside every source's band.
    OutOfBand,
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
    /// Of the hosts checked (`monitor.checkHosts`), the share answering, %.
    HostsDown { up_pct: f64 },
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
}

impl What {
    /// Its name, as `kind` spells it.
    pub fn kind(&self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v["kind"].as_str().map(str::to_string)).unwrap_or_default()
    }
}

/// Something wrong now.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub about: About,
    pub level: Level,
    pub what: What,
    /// Since when, Unix s ([`List::set`]: when it was first judged so).
    pub since: f64,
}

impl Problem {
    fn new(about: &About, (level, what): (Level, What)) -> Problem {
        Problem { about: about.clone(), level, what, since: 0.0 }
    }

    /// The same problem (its kind, about the same thing), however its figures or level changed.
    pub fn same(&self, o: &Problem) -> bool {
        self.about == o.about && std::mem::discriminant(&self.what) == std::mem::discriminant(&o.what)
    }
}

/// One decimal: figures change less often, and read as the page shows them.
fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// A change in the list: a problem that appeared or got worse, or one gone.
#[derive(Clone, Debug, PartialEq)]
pub enum Edge {
    Raised(Problem),
    Gone(Problem),
}

/// The list as last judged, each problem's `since` kept.
#[derive(Clone, Debug, Default)]
pub struct List {
    now: Vec<Problem>,
}

impl List {
    /// The list is now `next` (judged at `t`, Unix s): each problem that was there keeps its
    /// `since`. Its edges: each new one or one more serious than it was, then each gone.
    pub fn set(&mut self, mut next: Vec<Problem>, t: f64) -> Vec<Edge> {
        let mut edges = Vec::new();
        for p in &mut next {
            match self.now.iter().find(|q| q.same(p)) {
                Some(q) => {
                    p.since = q.since;
                    if p.level > q.level {
                        edges.push(Edge::Raised(p.clone()));
                    }
                }
                None => {
                    p.since = t;
                    edges.push(Edge::Raised(p.clone()));
                }
            }
        }
        edges.extend(self.now.drain(..).filter(|q| !next.iter().any(|p| p.same(q))).map(Edge::Gone));
        self.now = next;
        edges
    }

    pub fn problems(&self) -> &[Problem] {
        &self.now
    }

    /// Whether there's a problem of `what`'s kind about `about`.
    pub fn has(&self, about: &About, what: fn(&What) -> bool) -> bool {
        self.now.iter().any(|p| p.about == *about && what(&p.what))
    }
}

// ───────────────────────────── the session's ─────────────────────────────

/// What's known of a running source this second.
#[derive(Clone, Debug, Default)]
pub struct SourceFacts {
    pub id: SourceId,
    /// Samples dropped a second, and the share clipped, %: averages of the last [`RECENT_S`].
    pub drops: f64,
    pub clip_pct: f64,
    /// Its samples' peak this second, dBFS.
    pub peak_db: Option<f64>,
    /// Quiet ([`crate::stats::SampleMeter::quiet`]): its peaks' average, dBFS.
    pub quiet_db: Option<f64>,
    /// The gain tuner found no gain better than the one it has ([`crate::tune::TuneReport::vouches`]).
    pub tuned: bool,
    /// Its last error, and how long ago, s.
    pub error: Option<(String, f64)>,
    /// Its frequency error measured, the correction AutoTune applies, ppm, whether AutoTune is on,
    /// and the ppm that removes the error.
    pub error_ppm: Option<f64>,
    pub applied_ppm: f64,
    pub auto_tune: bool,
    pub ppm_apply: Option<f64>,
    pub rate_hz: f64,
    pub rate_measured: f64,
    pub released: bool,
    pub ended: bool,
}

/// A source's problems: none while it's released or has ended (nothing it should be doing).
pub fn source(f: &SourceFacts) -> Vec<Problem> {
    if f.released || f.ended {
        return Vec::new();
    }
    let mut out = Vec::new();
    if f.drops > 0.0 {
        out.push((Level::Error, What::Dropping { per_s: f.drops.round() }));
    }
    if let Some((e, _)) = f.error.as_ref().filter(|(_, ago)| *ago < RADIO_ERROR_S) {
        out.push((Level::Error, What::RadioError { error: e.clone() }));
    }
    if f.clip_pct > CLIP_PCT {
        out.push((Level::Warning, What::Clipping { pct: r1(f.clip_pct) }));
    } else if let Some(p) = f.peak_db.filter(|p| *p > FULL_SCALE_DB) {
        out.push((Level::Warning, What::FullScale { peak_db: r1(p) }));
    } else if let Some(db) = f.quiet_db.filter(|_| !f.tuned) {
        out.push((Level::Info, What::GainLow { peak_db: db.round() }));
    }
    if let Some(e) = f.error_ppm.filter(|e| !f.auto_tune && (e - f.applied_ppm).abs() > PPM_OFF) {
        out.push((Level::Warning, What::PpmOff { ppm: r1(e), apply: f.ppm_apply }));
    }
    if f.rate_measured > 0.0 && f.rate_hz > 0.0 && (f.rate_measured / f.rate_hz - 1.0).abs() > RATE_OFF {
        out.push((Level::Warning, What::RateOff { measured_hz: f.rate_measured.round(), rate_hz: f.rate_hz }));
    }
    let about = About::Source(f.id);
    out.into_iter().map(|w| Problem::new(&about, w)).collect()
}

/// What's known of a trunked site this second.
#[derive(Clone, Debug, Default)]
pub struct SiteFacts {
    pub id: SiteId,
    /// Its control channel is open (it's among the running sites).
    pub running: bool,
    /// Nothing it should be doing, as asked while recording: the radio its control channel is on
    /// released, or its system switched off. Losing its control channel then is no problem.
    pub off: bool,
    pub mismatch: Option<String>,
    /// A TETRA carrier: its site's control channel is on this frequency, Hz, which no source receives.
    pub control_elsewhere_hz: Option<u64>,
    /// Decoding this second (none: not said yet).
    pub locked: Option<bool>,
    /// Messages a second: decoded, averaged over [`RATE_S`]; decoded and lost, over [`CONTROL_S`].
    pub rate: Option<f64>,
    pub good: f64,
    pub bad: f64,
    /// Its usual rate decoded (none: not known yet).
    pub usual: Option<f64>,
}

/// A site's problem, its worst only: one lost isn't also poor.
pub fn site(f: &SiteFacts) -> Option<Problem> {
    if f.off {
        return None;
    }
    let w = if !f.running {
        (Level::Error, What::NoControlChannel)
    } else if let Some(why) = &f.mismatch {
        (Level::Error, What::OtherSystem { why: why.clone() })
    } else if let Some(hz) = f.control_elsewhere_hz {
        (Level::Warning, What::ControlElsewhere { hz: hz as f64 })
    } else if f.locked == Some(false) {
        (Level::Error, What::ControlLost)
    } else {
        let rate = f.rate?;
        let lost = if f.good + f.bad > 0.0 { 100.0 * f.bad / (f.good + f.bad) } else { 0.0 };
        match f.usual {
            Some(u) if u > USUAL_MIN && rate < u * UNDER_USUAL => (Level::Warning, What::UnderUsual { rate: r1(rate), usual: r1(u) }),
            _ if lost > CONTROL_BAD_PCT => (Level::Error, What::ControlPoor { lost_pct: lost.round() }),
            _ if lost > CONTROL_POOR_PCT => (Level::Warning, What::ControlPoor { lost_pct: lost.round() }),
            _ => return None,
        }
    };
    Some(Problem::new(&About::Site(f.id), w))
}

/// A system's problems: calls lost for want of a recorder, or outside every band, within [`MISSED_S`]
/// (`no_recorder`, `no_source`: when the last was, Unix s) of `now`.
pub fn system(id: SystemId, no_recorder: Option<f64>, no_source: Option<f64>, now: f64) -> Vec<Problem> {
    let lately = |at: Option<f64>| at.is_some_and(|t| now - t < MISSED_S);
    let about = About::System(id);
    let mut out = Vec::new();
    if lately(no_recorder) {
        out.push(Problem::new(&about, (Level::Warning, What::NoRecorder)));
    }
    if lately(no_source) {
        out.push(Problem::new(&about, (Level::Warning, What::OutOfBand)));
    }
    out
}

// ───────────────────────────── the computer's ─────────────────────────────

/// A disk watched, as the `host` message's `disks` have it: its name, size and room, bytes.
#[derive(Clone, Debug, Default)]
pub struct DiskFacts {
    pub name: String,
    pub total: f64,
    pub free: f64,
}

/// The RAM spool: gone (and not made again), its disk, and when it was last deleted while
/// running, s ago, and how many times.
#[derive(Clone, Debug, Default)]
pub struct SpoolFacts {
    pub missing: bool,
    pub disk: DiskFacts,
    pub removed: u64,
    pub removed_ago: Option<f64>,
}

/// What's known of the computer this tick (the desktop app's `host`).
#[derive(Clone, Debug, Default)]
pub struct HostFacts {
    pub disks: Vec<DiskFacts>,
    pub spool: Option<SpoolFacts>,
    /// Each folder calls are written to that takes no files: its name, why, the files not written.
    pub unwritable: Vec<(String, String, u64)>,
    /// Memory used, %; the OS's word on it (0 fine, 1 low, 2 critical) and its pressure stall, %.
    pub mem_pct: Option<f64>,
    pub mem_level: Option<f64>,
    pub mem_psi: Option<f64>,
    pub cpu_pct: Option<f64>,
    pub temp_c: Option<f64>,
    pub throttled: bool,
    /// The share of the hosts checked answering, 0–1 (none: none checked).
    pub hosts_up: Option<f64>,
    /// The clock's verdict: badly off, and why.
    pub clock: Option<(bool, String)>,
    /// M4A is wanted and can't be made: encoding off (`true`), or no encoder found.
    pub no_encoder: Option<bool>,
    pub store: StoreFacts,
}

/// The call store: off (why), its writer stopped, and what it's failing at (what it said).
#[derive(Clone, Debug, Default)]
pub struct StoreFacts {
    pub off: Option<String>,
    pub writer_stopped: bool,
    pub batch: Option<String>,
    pub backup: Option<String>,
    pub retention: Option<String>,
}

/// The computer's problems.
pub fn host(f: &HostFacts) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut add = |about: About, level, what| out.push(Problem::new(&about, (level, what)));
    for (name, why, lost) in &f.unwritable {
        add(About::Folder(name.clone()), Level::Error, What::Unwritable { why: why.clone(), lost: *lost });
    }
    let free = |d: &DiskFacts| 100.0 * d.free / d.total.max(1.0);
    for d in &f.disks {
        let level = match free(d) {
            p if p < DISK_FULL_PCT => Level::Error,
            p if p < DISK_LOW_PCT => Level::Warning,
            _ => continue,
        };
        add(About::Disk(d.name.clone()), level, What::DiskFull { used_pct: r1(100.0 - free(d)) });
    }
    if let Some(s) = &f.spool {
        let spool = || About::Disk("spool".into());
        if s.missing {
            add(spool(), Level::Error, What::SpoolGone);
        } else {
            if s.removed_ago.is_some_and(|ago| ago < SPOOL_REMOVED_S) {
                add(spool(), Level::Warning, What::SpoolRemoved { times: s.removed });
            }
            let level = match free(&s.disk) {
                p if p < SPOOL_FULL_PCT => Some(Level::Error),
                p if p < SPOOL_LOW_PCT => Some(Level::Warning),
                _ => None,
            };
            if let Some(level) = level {
                add(spool(), level, What::SpoolFilling { used_pct: r1(100.0 - free(&s.disk)) });
            }
        }
    }
    let over = |v: Option<f64>, line: f64| v.is_some_and(|v| v > line);
    let (mem_level, used_pct) = (f.mem_level.unwrap_or(0.0), f.mem_pct.map(r1));
    if mem_level >= 2.0 || over(f.mem_pct, MEM_SHORT_PCT) {
        add(About::Computer, Level::Error, What::MemoryShort { used_pct });
    } else if mem_level >= 1.0 || over(f.mem_psi, MEM_PSI) || over(f.mem_pct, MEM_LOW_PCT) {
        add(About::Computer, Level::Warning, What::MemoryShort { used_pct });
    }
    if let Some(pct) = f.cpu_pct.filter(|p| *p > CPU_PCT) {
        add(About::Computer, Level::Warning, What::CpuBusy { pct: pct.round() });
    }
    if f.throttled {
        add(About::Computer, Level::Warning, What::Throttled);
    }
    if let Some(up) = f.hosts_up.filter(|u| *u < 1.0) {
        add(About::Computer, if up == 0.0 { Level::Error } else { Level::Warning }, What::HostsDown { up_pct: (up * 100.0).round() });
    }
    if let Some(c) = f.temp_c.filter(|c| *c > HOT_C) {
        add(About::Computer, Level::Warning, What::Hot { celsius: c.round() });
    }
    if let Some((bad, why)) = &f.clock {
        add(About::Clock, if *bad { Level::Error } else { Level::Warning }, What::ClockOff { why: why.clone() });
    }
    if let Some(off) = f.no_encoder {
        add(About::Computer, Level::Warning, What::NoEncoder { off });
    }
    let st = &f.store;
    if let Some(error) = &st.off {
        add(About::Store, Level::Error, What::StoreOff { error: error.clone() });
    } else if st.writer_stopped {
        add(About::Store, Level::Error, What::WriterStopped);
    }
    if let Some(error) = &st.batch {
        add(About::Store, Level::Error, What::WriteFailed { error: error.clone() });
    }
    if let Some(error) = &st.backup {
        add(About::Store, Level::Warning, What::BackupFailed { error: error.clone() });
    }
    if let Some(error) = &st.retention {
        add(About::Store, Level::Warning, What::RetentionFailed { error: error.clone() });
    }
    out
}

/// What's known of a plugin that's on.
#[derive(Clone, Debug, Default)]
pub struct PluginFacts {
    pub id: String,
    /// Why it can't be run.
    pub problem: Option<String>,
    /// What it says of itself: warning or error, and its words.
    pub state: Option<(Level, String)>,
    /// A service it talks to that isn't answering: its name and its last error.
    pub down: Option<(String, String)>,
    /// Its last hour's calls: failed, and tried (done and failed).
    pub failed: u64,
    pub tries: u64,
}

/// A plugin's problem, its worst only.
pub fn plugin(f: &PluginFacts) -> Option<Problem> {
    let w = if let Some(why) = &f.problem {
        (Level::Error, What::PluginProblem { why: why.clone() })
    } else if let Some((name, error)) = &f.down {
        (Level::Error, What::ServiceDown { name: name.clone(), error: error.clone() })
    } else if let Some((level, message)) = f.state.as_ref().filter(|(l, _)| *l >= Level::Warning) {
        (*level, What::PluginState { message: message.clone() })
    } else if f.tries >= PLUGIN_TRIES && f.failed as f64 > PLUGIN_FAILED * f.tries as f64 {
        (Level::Warning, What::CallsFailing { failed: f.failed, tries: f.tries })
    } else {
        return None;
    };
    Some(Problem::new(&About::Plugin(f.id.clone()), w))
}

/// A control channel's usual rate: the average of its last day's quarter hours, once there are
/// six ([`Usual::rate`]), as the dashboard's history shows it.
#[derive(Clone, Debug, Default)]
pub struct Usual {
    /// The quarter hours' averages, oldest first, and the one being filled (sum, minutes).
    quarters: std::collections::VecDeque<f64>,
    filling: (f64, u32),
}

impl Usual {
    /// Quarter hours kept (a day), and needed before it's known.
    const KEPT: usize = 96;
    const NEEDED: usize = 6;

    /// One minute's average rate.
    pub fn minute(&mut self, rate: f64) {
        self.filling.0 += rate;
        self.filling.1 += 1;
        if self.filling.1 == 15 {
            if self.quarters.len() == Self::KEPT {
                self.quarters.pop_front();
            }
            self.quarters.push_back(self.filling.0 / 15.0);
            self.filling = (0.0, 0);
        }
    }

    pub fn rate(&self) -> Option<f64> {
        (self.quarters.len() >= Self::NEEDED).then(|| self.quarters.iter().sum::<f64>() / self.quarters.len() as f64)
    }
}

/// The page's table of thresholds (`web/src/problems.gen.ts`), from [`THRESHOLDS`].
#[cfg(test)]
fn thresholds_ts() -> String {
    let mut ts = String::from("// Written from the recorder's thresholds (trunk-app problems.rs, THRESHOLDS): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_thresholds_are_these` writes it again.\n\n/** The levels the recorder judges problems by, for drawing (a meter's zones, a figure's colour): the recorder judges, the page draws. */\nexport const THRESHOLDS = {\n");
    for (k, v) in THRESHOLDS {
        ts += &format!("  {k}: {v},\n");
    }
    ts += "} as const;\n";
    ts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(ps: &[Problem]) -> Vec<String> {
        ps.iter().map(|p| format!("{}:{}", p.what.kind(), p.level.name())).collect()
    }

    #[test]
    fn the_webs_thresholds_are_these() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/problems.gen.ts");
        let ts = thresholds_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/problems.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_thresholds_are_these");
    }

    /// A problem names what it's about by id, its kind and figures apart.
    #[test]
    fn a_problem_in_json() {
        let p = Problem { about: About::Source(SourceId(3)), level: Level::Warning, what: What::Clipping { pct: 2.5 }, since: 100.0 };
        assert_eq!(serde_json::to_value(&p).unwrap(), serde_json::json!({ "about": { "of": "source", "id": 3 }, "level": "warning", "what": { "kind": "clipping", "pct": 2.5 }, "since": 100.0 }));
        let p = Problem { about: About::Site(SiteId(2)), level: Level::Error, what: What::NoControlChannel, since: 1.0 };
        assert_eq!(serde_json::to_value(&p).unwrap()["what"], serde_json::json!({ "kind": "noControlChannel" }));
        assert_eq!(What::PpmOff { ppm: 1.0, apply: None }.kind(), "ppmOff");
    }

    /// A source: drops and errors are errors; clipping, then full scale, then quiet (unless the
    /// tuner found its gain as good as any) say its gain; a ppm off with AutoTune off; a rate off.
    #[test]
    fn a_sources_problems() {
        let f = SourceFacts { id: SourceId(1), rate_hz: 2_400_000.0, rate_measured: 2_400_000.0, ..Default::default() };
        assert!(source(&f).is_empty(), "clean");
        assert_eq!(kinds(&source(&SourceFacts { drops: 1.0, clip_pct: 0.6, ..f.clone() })), ["dropping:error", "clipping:warning"]);
        assert!(source(&SourceFacts { clip_pct: CLIP_PCT, ..f.clone() }).is_empty(), "at the line: fine");
        assert_eq!(kinds(&source(&SourceFacts { peak_db: Some(-0.5), ..f.clone() })), ["fullScale:warning"]);
        assert!(source(&SourceFacts { peak_db: Some(-1.0), ..f.clone() }).is_empty());
        assert_eq!(kinds(&source(&SourceFacts { quiet_db: Some(-34.0), ..f.clone() })), ["gainLow:info"], "a suggestion");
        assert!(source(&SourceFacts { quiet_db: Some(-34.0), tuned: true, ..f.clone() }).is_empty(), "the tuner found none better");
        assert_eq!(kinds(&source(&SourceFacts { error: Some(("USB gone".into(), 30.0)), ..f.clone() })), ["radioError:error"]);
        assert!(source(&SourceFacts { error: Some(("USB gone".into(), 61.0)), ..f.clone() }).is_empty(), "long past");
        assert_eq!(kinds(&source(&SourceFacts { error_ppm: Some(3.1), ..f.clone() })), ["ppmOff:warning"]);
        assert!(source(&SourceFacts { error_ppm: Some(3.1), auto_tune: true, ..f.clone() }).is_empty(), "AutoTune corrects it");
        assert!(source(&SourceFacts { error_ppm: Some(3.1), applied_ppm: 2.0, ..f.clone() }).is_empty());
        assert_eq!(kinds(&source(&SourceFacts { rate_measured: 2_200_000.0, ..f.clone() })), ["rateOff:warning"]);
        assert!(source(&SourceFacts { drops: 5.0, released: true, ..f.clone() }).is_empty(), "released: nothing to judge");
    }

    /// A site: no control channel, another's, lost, then under its usual or losing messages.
    #[test]
    fn a_sites_problem() {
        let f = SiteFacts { id: SiteId(4), running: true, locked: Some(true), rate: Some(20.0), good: 95.0, bad: 5.0, ..Default::default() };
        assert_eq!(site(&f), None);
        let k = |f: SiteFacts| site(&f).map(|p| format!("{}:{}", p.what.kind(), p.level.name()));
        assert_eq!(k(SiteFacts { running: false, ..f.clone() }).as_deref(), Some("noControlChannel:error"));
        assert_eq!(k(SiteFacts { off: true, locked: Some(false), ..f.clone() }), None, "its radio released: not a red light");
        assert_eq!(k(SiteFacts { off: true, running: false, ..f.clone() }), None, "its system switched off: its control channel closed, as asked");
        assert_eq!(k(SiteFacts { mismatch: Some("NAC 293".into()), ..f.clone() }).as_deref(), Some("otherSystem:error"));
        assert_eq!(k(SiteFacts { control_elsewhere_hz: Some(400_012_500), ..f.clone() }).as_deref(), Some("controlElsewhere:warning"));
        assert_eq!(k(SiteFacts { locked: Some(false), bad: 95.0, ..f.clone() }).as_deref(), Some("controlLost:error"), "lost, not also poor");
        assert_eq!(k(SiteFacts { rate: None, ..f.clone() }), None, "starting");
        assert_eq!(k(SiteFacts { good: 85.0, bad: 15.0, ..f.clone() }).as_deref(), Some("controlPoor:warning"));
        assert_eq!(k(SiteFacts { good: 60.0, bad: 40.0, ..f.clone() }).as_deref(), Some("controlPoor:error"));
        assert_eq!(k(SiteFacts { usual: Some(40.0), ..f.clone() }).as_deref(), Some("underUsual:warning"));
        assert_eq!(k(SiteFacts { usual: Some(30.0), ..f.clone() }), None, "20 of 30 is two thirds");
        assert_eq!(k(SiteFacts { rate: Some(1.0), usual: Some(4.0), ..f.clone() }), None, "a channel that quiet has no usual to fall from");
    }

    #[test]
    fn a_system_missing_calls() {
        let k = |r, s| kinds(&system(SystemId(1), r, s, 1000.0));
        assert_eq!(k(Some(900.0), None), ["noRecorder:warning"]);
        assert_eq!(k(Some(600.0), Some(999.0)), ["outOfBand:warning"], "five minutes on, no longer");
    }

    /// The computer: a folder, a disk 10% and 5% from full, the spool (gone, deleted lately, 25% and
    /// 10% from full), memory by its share or the OS's word, CPU, a Pi throttled, the hosts checked,
    /// heat, the clock's verdict, M4A that can't be made; and the call store.
    #[test]
    fn the_computers_problems() {
        let disk = |name: &str, free: f64| DiskFacts { name: name.into(), total: 100.0, free };
        let f = HostFacts { disks: vec![disk("recordings", 50.0)], mem_pct: Some(40.0), cpu_pct: Some(20.0), temp_c: Some(50.0), hosts_up: Some(1.0), ..Default::default() };
        assert!(host(&f).is_empty());
        let k = |f: HostFacts| kinds(&host(&f));
        assert_eq!(k(HostFacts { disks: vec![disk("recordings", 9.0), disk("data", 4.0)], ..f.clone() }), ["diskFull:warning", "diskFull:error"]);
        assert_eq!(k(HostFacts { unwritable: vec![("spool".into(), "read-only".into(), 3)], ..f.clone() }), ["unwritable:error"]);
        let spool = |missing, free, removed_ago| Some(SpoolFacts { missing, disk: disk("spool", free), removed: 2, removed_ago });
        assert_eq!(k(HostFacts { spool: spool(true, 0.0, None), ..f.clone() }), ["spoolGone:error"], "gone: not also full");
        assert_eq!(k(HostFacts { spool: spool(false, 20.0, Some(60.0)), ..f.clone() }), ["spoolRemoved:warning", "spoolFilling:warning"]);
        assert_eq!(k(HostFacts { spool: spool(false, 9.0, Some(SPOOL_REMOVED_S + 1.0)), ..f.clone() }), ["spoolFilling:error"], "deleted over a day ago: no longer");
        assert_eq!(k(HostFacts { mem_pct: Some(92.0), ..f.clone() }), ["memoryShort:warning"]);
        assert_eq!(k(HostFacts { mem_pct: Some(98.0), ..f.clone() }), ["memoryShort:error"]);
        assert_eq!(k(HostFacts { mem_level: Some(2.0), ..f.clone() }), ["memoryShort:error"], "the OS's word");
        assert_eq!(k(HostFacts { mem_psi: Some(12.0), ..f.clone() }), ["memoryShort:warning"]);
        assert_eq!(k(HostFacts { cpu_pct: Some(95.0), throttled: true, temp_c: Some(85.0), ..f.clone() }), ["cpuBusy:warning", "throttled:warning", "hot:warning"]);
        assert_eq!(k(HostFacts { hosts_up: Some(0.5), ..f.clone() }), ["hostsDown:warning"]);
        assert_eq!(k(HostFacts { hosts_up: Some(0.0), ..f.clone() }), ["hostsDown:error"]);
        assert_eq!(k(HostFacts { clock: Some((true, "badly off".into())), ..f.clone() }), ["clockOff:error"]);
        assert_eq!(k(HostFacts { no_encoder: Some(false), ..f.clone() }), ["noEncoder:warning"]);
        let store = |st: StoreFacts| k(HostFacts { store: st, ..f.clone() });
        assert_eq!(store(StoreFacts { off: Some("locked".into()), writer_stopped: true, ..Default::default() }), ["storeOff:error"], "off: no writer to stop");
        assert_eq!(store(StoreFacts { writer_stopped: true, batch: Some("disk I/O error".into()), backup: Some("no room".into()), retention: Some("busy".into()), ..Default::default() }), ["writerStopped:error", "writeFailed:error", "backupFailed:warning", "retentionFailed:warning"]);
        let p = &host(&HostFacts { disks: vec![disk("data", 4.0)], ..f })[0];
        assert_eq!(serde_json::to_value(p).unwrap()["about"], serde_json::json!({ "of": "disk", "id": "data" }));
        assert_eq!(serde_json::to_value(Problem { about: About::Computer, ..p.clone() }).unwrap()["about"], serde_json::json!({ "of": "computer" }));
    }

    /// A plugin: can't run, a service down, its own word, then failing more than 5% of 10 or more.
    #[test]
    fn a_plugins_problem() {
        let f = PluginFacts { id: "openmhz".into(), failed: 0, tries: 100, ..Default::default() };
        assert_eq!(plugin(&f), None);
        let k = |f: PluginFacts| plugin(&f).map(|p| format!("{}:{}", p.what.kind(), p.level.name()));
        assert_eq!(k(PluginFacts { problem: Some("no manifest".into()), down: Some(("OpenMHz".into(), String::new())), ..f.clone() }).as_deref(), Some("pluginProblem:error"));
        assert_eq!(k(PluginFacts { down: Some(("OpenMHz".into(), "timed out".into())), ..f.clone() }).as_deref(), Some("serviceDown:error"));
        assert_eq!(k(PluginFacts { state: Some((Level::Warning, "3 uploads waiting".into())), ..f.clone() }).as_deref(), Some("pluginState:warning"));
        assert_eq!(k(PluginFacts { state: Some((Level::Info, "fine".into())), ..f.clone() }), None);
        assert_eq!(k(PluginFacts { failed: 6, ..f.clone() }).as_deref(), Some("callsFailing:warning"));
        assert_eq!(k(PluginFacts { failed: 5, ..f.clone() }), None, "5% is the line");
        assert_eq!(k(PluginFacts { failed: 2, tries: 9, ..f }), None, "too few to tell");
    }

    #[test]
    fn usual_is_the_days_quarter_hours() {
        let mut u = Usual::default();
        for _ in 0..(15 * 5) {
            u.minute(10.0);
        }
        assert_eq!(u.rate(), None, "five quarter hours");
        for _ in 0..15 {
            u.minute(40.0);
        }
        assert_eq!(u.rate(), Some(15.0));
    }

    /// The list keeps each problem's since; its edges are what appeared or got worse, and what went.
    #[test]
    fn the_lists_edges() {
        let p = |what: What, level| Problem { about: About::Source(SourceId(1)), level, what, since: 0.0 };
        let mut l = List::default();
        let e = l.set(vec![p(What::Clipping { pct: 1.0 }, Level::Warning)], 10.0);
        assert!(matches!(&e[..], [Edge::Raised(x)] if x.since == 10.0));
        assert!(l.set(vec![p(What::Clipping { pct: 3.0 }, Level::Warning)], 11.0).is_empty(), "its figures changed: no news");
        assert_eq!(l.problems()[0].since, 10.0);
        let e = l.set(vec![p(What::Clipping { pct: 3.0 }, Level::Error), p(What::Dropping { per_s: 5.0 }, Level::Error)], 12.0);
        assert_eq!(e.len(), 2, "worse, and new");
        let e = l.set(vec![p(What::Dropping { per_s: 5.0 }, Level::Error)], 13.0);
        assert!(matches!(&e[..], [Edge::Gone(x)] if x.what.kind() == "clipping"));
        assert!(l.has(&About::Source(SourceId(1)), |w| matches!(w, What::Dropping { .. })));
    }
}

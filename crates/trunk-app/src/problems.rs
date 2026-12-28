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
//! appeared (once it lasted [`NEWS_S`]) or got worse, and what went; each list's judge makes them
//! (`crate::stats::Stats`, the desktop app's monitor), and nothing else tells a trouble.

use trunk_core::trunk::{SiteId, SourceId, SystemId};
pub use trunk_recorder_plugin::Level;

/// A source clipping more than this share of samples, %, has its gain too high
/// (and a gain the tuner tries that clips so is refused, [`crate::tune`]).
pub const CLIP_PCT: f64 = 0.5;
/// A source whose samples peak over this, dBFS, is at full scale: its gain is too high.
pub const FULL_SCALE_DB: f64 = -1.0;
/// A source's frequency error this far from what's applied, ppm, wants its ppm set (AutoTune off).
pub const PPM_OFF: f64 = 2.0;
/// A source delivering its samples this far off its rate (a share) isn't keeping up. (Measured over
/// 5 s, a stream's over 30 s: trunk-app's `Delivery`.)
pub const RATE_OFF: f64 = 0.05;
/// A radio's error is a problem this long after it, s, and for as long as the radio sends no samples since.
pub const RADIO_ERROR_S: f64 = 60.0;
/// Seconds of a source's drops and clipping averaged.
pub const RECENT_S: usize = 10;
/// Seconds of a control channel's rate averaged, and of its messages that its share lost is judged over.
pub const RATE_S: usize = 30;
/// A control channel's rate is messages a second it was on the air
/// ([`trunk_core::trunk::SiteStatus::air_s`]), judged only once it was on the air this long, s: a
/// quiet Capacity Plus site isn't decoding nothing.
pub const RATE_AIR_MIN_S: f64 = 5.0;

/// A control channel's decode rate: `good` messages over `air_s` seconds on the air (none: under
/// [`RATE_AIR_MIN_S`]). The one rule for it: the dashboard's series and the judge, the log's
/// rate check and status summary, and plugins' `status`.
pub fn on_air_rate(good: f64, air_s: f64) -> Option<f64> {
    (air_s >= RATE_AIR_MIN_S).then(|| good / air_s)
}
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
/// An update in the background "keeps failing" once it has failed this many times in a row: one blip
/// isn't told.
pub const UPDATE_FAILURES: u32 = 3;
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

/// A problem is news (an event, [`List::set`]) once it has lasted this long, s: one that comes and
/// goes sooner (a control channel locking as recording starts, a peak at full scale for a second) is
/// on the lights alone.
pub const NEWS_S: f64 = 10.0;

// The lines a figure is coloured by where no problem is judged on it (yet): here so that there's one
// of each. (A control channel's decoded share has the problem's: [`CONTROL_POOR_PCT`], [`CONTROL_BAD_PCT`].)

/// A signal's SNR under this, dB: fair, then poor.
pub const SNR_FAIR_DB: f64 = 15.0;
pub const SNR_POOR_DB: f64 = 8.0;
/// Voice frames that couldn't be decoded, %: heard as gaps, then a call hard to follow.
pub const VOICE_LOST_PCT: f64 = 2.0;
pub const VOICE_BAD_PCT: f64 = 8.0;
/// Decoding busy this share of the time or more, or its queue this full or more, %: near the point
/// where it can't keep up, though nothing was lost (the log's minute summary says so too); then at it.
pub const DECODING_NEAR_PCT: f64 = 80.0;
pub const DECODING_FULL_PCT: f64 = 95.0;
pub const QUEUE_NEAR_PCT: f64 = 50.0;
pub const QUEUE_FULL_PCT: f64 = 100.0;
/// A disk with room for fewer days than this, at the rate calls came lately.
pub const DISK_SOON_DAYS: f64 = 7.0;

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
    ("rateOffPct", RATE_OFF * 100.0),
    ("ppmOff", PPM_OFF),
    ("controlPoorPct", CONTROL_POOR_PCT),
    ("controlBadPct", CONTROL_BAD_PCT),
    ("snrFairDb", SNR_FAIR_DB),
    ("snrPoorDb", SNR_POOR_DB),
    ("voiceLostPct", VOICE_LOST_PCT),
    ("voiceBadPct", VOICE_BAD_PCT),
    ("decodingNearPct", DECODING_NEAR_PCT),
    ("decodingFullPct", DECODING_FULL_PCT),
    ("queueNearPct", QUEUE_NEAR_PCT),
    ("queueFullPct", QUEUE_FULL_PCT),
    ("diskSoonDays", DISK_SOON_DAYS),
];

/// What a problem is about, its kind and the problem: the SDK's, as plugins are told them.
pub use trunk_recorder_plugin::{About, Problem, Service, What};

/// A problem about `about`, as a judge has it (`since` is [`List::set`]'s to set).
fn problem(about: &About, (level, what): (Level, What)) -> Problem {
    Problem { about: about.clone(), level, what, since: 0.0 }
}

/// One decimal: figures change less often, and read as the page shows them.
fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// A change in the list, as news: a problem that appeared or got worse, or one gone.
#[derive(Clone, Debug, PartialEq)]
pub enum Edge {
    Raised(Problem),
    Gone(Problem),
}

impl Edge {
    pub fn problem(&self) -> &Problem {
        match self {
            Edge::Raised(p) | Edge::Gone(p) => p,
        }
    }
}

/// The list as last judged, each problem's `since` kept, and whether it was told (raised as news).
#[derive(Clone, Debug, Default)]
pub struct List {
    now: Vec<Problem>,
    told: Vec<bool>,
}

impl List {
    /// The list is now `next` (judged at `t`, Unix s): each problem that was there keeps its
    /// `since`. Its edges: each that has now lasted [`NEWS_S`], or was told and got more serious;
    /// then each told one gone. (Emptied, as recording stops: each told one gone.)
    pub fn set(&mut self, mut next: Vec<Problem>, t: f64) -> Vec<Edge> {
        let mut edges = Vec::new();
        let mut told = Vec::with_capacity(next.len());
        for p in &mut next {
            let was = self.now.iter().position(|q| q.same(p));
            let (since, before) = was.map_or((t, None), |i| (self.now[i].since, Some((self.now[i].level, self.told[i]))));
            p.since = since;
            let tell = match before {
                Some((level, true)) => p.level > level,
                _ => t - since >= NEWS_S,
            };
            if tell {
                edges.push(Edge::Raised(p.clone()));
            }
            told.push(tell || before.is_some_and(|(_, t)| t));
        }
        let gone = self.now.drain(..).zip(self.told.drain(..)).filter(|(q, told)| *told && !next.iter().any(|p| p.same(q)));
        edges.extend(gone.map(|(q, _)| Edge::Gone(q)));
        (self.now, self.told) = (next, told);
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
    /// Down: it has sent no samples since an error (tried again, it may not fail again for a while).
    pub down: bool,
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
    if let Some((e, _)) = f.error.as_ref().filter(|(_, ago)| f.down || *ago < RADIO_ERROR_S) {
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
    let about = About::Source(f.id.0);
    out.into_iter().map(|w| problem(&about, w)).collect()
}

/// What's known of a trunked site this second.
#[derive(Clone, Debug, Default)]
pub struct SiteFacts {
    pub id: SiteId,
    /// Its control channel is open (it's among the running sites).
    pub running: bool,
    /// Its control channel decoding panicked too often and is left off until recording starts again
    /// ([`trunk_core::trunk::Status::left_off`]).
    pub left_off: bool,
    /// Nothing it should be doing, as asked while recording: the radio its control channel is on
    /// released, or its system switched off. Losing its control channel then is no problem.
    pub off: bool,
    pub mismatch: Option<String>,
    /// A TETRA carrier: its site's control channel is on this frequency, Hz, which no source receives.
    pub control_elsewhere_hz: Option<u64>,
    /// Decoding this second (none: not said yet), and the control channel it's on, Hz.
    pub locked: Option<bool>,
    pub control_hz: Option<u64>,
    /// Messages a second: decoded, a second on the air over [`RATE_S`] (none: on the air under
    /// [`RATE_AIR_MIN_S`] of them); decoded and lost, over [`CONTROL_S`].
    pub rate: Option<f64>,
    pub good: f64,
    pub bad: f64,
    /// Its usual rate decoded, a second on the air, at this time of day ([`Usual`]; none: not
    /// known yet).
    pub usual: Option<f64>,
}

/// A site's problem, its worst only: one lost isn't also poor.
pub fn site(f: &SiteFacts) -> Option<Problem> {
    if f.off {
        return None;
    }
    let w = if f.left_off {
        (Level::Error, What::DecoderStopped { hz: Vec::new() })
    } else if !f.running {
        (Level::Error, What::NoControlChannel)
    } else if let Some(why) = &f.mismatch {
        (Level::Error, What::OtherSystem { why: why.clone() })
    } else if let Some(hz) = f.control_elsewhere_hz {
        (Level::Warning, What::ControlElsewhere { hz: hz as f64 })
    } else if f.locked == Some(false) {
        (Level::Error, What::ControlLost { hz: f.control_hz.map(|hz| hz as f64) })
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
    Some(problem(&About::Site(f.id.0), w))
}

/// Whether a site's control channel is decoding, as well as it should, for long enough to say: the gain
/// of the radio it's on is enough for it ([`crate::stats::SampleMeter::quiet`]).
pub fn decodes_well(f: &SiteFacts) -> bool {
    !f.off && f.locked == Some(true) && f.rate.is_some_and(|r| r > 0.0) && site(f).is_none()
}

/// A system's problems: its voice or conventional channels left off after their decoding panicked (`stopped_hz`,
/// their frequencies, Hz), and calls lost for want of a recorder, or outside every band, within
/// [`MISSED_S`] (`no_recorder`, `no_source`: when the last was, Unix s) of `now`.
pub fn system(id: SystemId, stopped_hz: Vec<f64>, no_recorder: Option<f64>, no_source: Option<f64>, now: f64) -> Vec<Problem> {
    let lately = |at: Option<f64>| at.is_some_and(|t| now - t < MISSED_S);
    let about = About::System(id.0);
    let mut out = Vec::new();
    if !stopped_hz.is_empty() {
        out.push(problem(&about, (Level::Error, What::DecoderStopped { hz: stopped_hz })));
    }
    if lately(no_recorder) {
        out.push(problem(&about, (Level::Warning, What::NoRecorder)));
    }
    if lately(no_source) {
        out.push(problem(&about, (Level::Warning, What::OutOfBand)));
    }
    out
}

/// A system's update in the background with `service` that failed `failures` times in a row, the last
/// with `error`: a problem once it keeps failing ([`UPDATE_FAILURES`]). Only told: recording goes on
/// without it, and it's tried again by itself.
pub fn update(id: SystemId, service: Service, failures: u32, error: &str) -> Option<Problem> {
    (failures >= UPDATE_FAILURES).then(|| problem(&About::System(id.0), (Level::Info, What::UpdateFailing { service, error: error.into() })))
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
    /// The share of the hosts checked answering, 0–1 (none: none checked), and those that don't.
    pub hosts_up: Option<f64>,
    pub hosts_down: Vec<String>,
    /// The clock's verdict: badly off, and why.
    pub clock: Option<(bool, String)>,
    /// M4A is wanted and can't be made: encoding off (`true`), or no encoder found.
    pub no_encoder: Option<bool>,
    /// The active systems whose voice needs a codec that doesn't come with the app (TETRA's), and
    /// whether its tables were found.
    pub needs_codec: Vec<SystemId>,
    pub codec_found: bool,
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
    let mut add = |about: About, level, what| out.push(problem(&about, (level, what)));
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
        add(About::Computer, if up == 0.0 { Level::Error } else { Level::Warning }, What::HostsDown { up_pct: (up * 100.0).round(), down: f.hosts_down.clone() });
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
    for id in f.needs_codec.iter().filter(|_| !f.codec_found) {
        add(About::System(id.0), Level::Warning, What::NoCodec);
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
    /// The copy's label (`id`, or `id#N` for copy N): what its problem is about.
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
    /// Its last hour's calls given up on, never reported on: none of `tries`.
    pub unreported: u64,
}

/// A copy of a plugin's problem, its worst only.
pub fn plugin(f: &PluginFacts) -> Option<Problem> {
    let w = if let Some(why) = &f.problem {
        (Level::Error, What::PluginProblem { why: why.clone() })
    } else if let Some((name, error)) = &f.down {
        (Level::Error, What::ServiceDown { name: name.clone(), error: error.clone() })
    } else if let Some((level, message)) = f.state.as_ref().filter(|(l, _)| *l >= Level::Warning) {
        (*level, What::PluginState { message: message.clone() })
    } else if f.unreported > 0 {
        (Level::Warning, What::CallsUnreported { calls: f.unreported })
    } else if f.tries >= PLUGIN_TRIES && f.failed as f64 > PLUGIN_FAILED * f.tries as f64 {
        (Level::Warning, What::CallsFailing { failed: f.failed, tries: f.tries })
    } else {
        return None;
    };
    Some(problem(&About::Plugin(f.id.clone()), w))
}

/// A control channel's usual rate at this time of day: the same quarter hour's average on the
/// last [`Usual::DAYS`] days it was on the air then. A site busy by day and quiet at night, or
/// quiet after a busy spell, is judged against itself at that hour, not against the day's average.
#[derive(Clone, Debug, Default)]
pub struct Usual {
    /// Per quarter hour of the local day: its averages on the days it was measured, oldest first
    /// (empty until the first is).
    quarters: Vec<std::collections::VecDeque<f64>>,
    /// The quarter hour being filled: its number (local time, from 1970), Σ rate, minutes.
    filling: Option<(i64, f64, u32)>,
    /// The last minute added (local time, Unix s): one the history kept and this run's live
    /// minutes both have counts once.
    last: Option<i64>,
}

impl Usual {
    /// Quarter hours in a day, and the days each keeps.
    const DAY: i64 = 96;
    const DAYS: usize = 7;
    /// Minutes of a quarter hour measured for it to count (a minute hardly on the air isn't one).
    const MINUTES_NEEDED: u32 = 5;

    /// The minute starting at `local_s` (local time, Unix s), its rate a second on the air.
    pub fn minute(&mut self, local_s: i64, rate: f64) {
        if self.last.is_some_and(|l| local_s <= l) {
            return;
        }
        self.last = Some(local_s);
        let q = local_s.div_euclid(900);
        if self.filling.is_some_and(|f| f.0 != q) {
            self.close();
        }
        let f = self.filling.get_or_insert((q, 0.0, 0));
        f.1 += rate;
        f.2 += 1;
    }

    fn close(&mut self) {
        let Some((q, sum, n)) = self.filling.take() else { return };
        if n < Self::MINUTES_NEEDED {
            return;
        }
        if self.quarters.is_empty() {
            self.quarters = vec![Default::default(); Self::DAY as usize];
        }
        let days = &mut self.quarters[q.rem_euclid(Self::DAY) as usize];
        if days.len() == Self::DAYS {
            days.pop_front();
        }
        days.push_back(sum / f64::from(n));
    }

    /// Its usual at `local_s` (local time, Unix s): that quarter hour's average on the earlier days
    /// (none: not measured then yet). The quarter hour being filled isn't among them.
    pub fn rate(&self, local_s: i64) -> Option<f64> {
        let days = self.quarters.get(local_s.div_euclid(900).rem_euclid(Self::DAY) as usize)?;
        (!days.is_empty()).then(|| days.iter().sum::<f64>() / days.len() as f64)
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
        let p = Problem { about: About::Source(3), level: Level::Warning, what: What::Clipping { pct: 2.5 }, since: 100.0 };
        assert_eq!(serde_json::to_value(&p).unwrap(), serde_json::json!({ "about": { "of": "source", "id": 3 }, "level": "warning", "what": { "kind": "clipping", "pct": 2.5 }, "since": 100.0 }));
        let p = Problem { about: About::Site(2), level: Level::Error, what: What::NoControlChannel, since: 1.0 };
        assert_eq!(serde_json::to_value(&p).unwrap()["what"], serde_json::json!({ "kind": "noControlChannel" }));
        assert_eq!(serde_json::to_value(What::ControlLost { hz: None }).unwrap(), serde_json::json!({ "kind": "controlLost", "hz": null }));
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
        assert_eq!(kinds(&source(&SourceFacts { error: Some(("USB gone".into(), 61.0)), down: true, ..f.clone() })), ["radioError:error"], "not back since");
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
        assert_eq!(k(SiteFacts { running: false, left_off: true, ..f.clone() }).as_deref(), Some("decoderStopped:error"), "left off after its panics: not a control channel missing");
        assert_eq!(k(SiteFacts { off: true, locked: Some(false), ..f.clone() }), None, "its radio released: not a red light");
        assert_eq!(k(SiteFacts { off: true, running: false, ..f.clone() }), None, "its system switched off: its control channel closed, as asked");
        assert_eq!(k(SiteFacts { mismatch: Some("NAC 293".into()), ..f.clone() }).as_deref(), Some("otherSystem:error"));
        assert_eq!(k(SiteFacts { control_elsewhere_hz: Some(400_012_500), ..f.clone() }).as_deref(), Some("controlElsewhere:warning"));
        assert_eq!(k(SiteFacts { locked: Some(false), bad: 95.0, ..f.clone() }).as_deref(), Some("controlLost:error"), "lost, not also poor");
        assert_eq!(site(&SiteFacts { locked: Some(false), control_hz: Some(851_012_500), ..f.clone() }).unwrap().what, What::ControlLost { hz: Some(851_012_500.0) }, "on the frequency it's on");
        assert_eq!(k(SiteFacts { rate: None, ..f.clone() }), None, "starting");
        assert_eq!(k(SiteFacts { good: 85.0, bad: 15.0, ..f.clone() }).as_deref(), Some("controlPoor:warning"));
        assert_eq!(k(SiteFacts { good: 60.0, bad: 40.0, ..f.clone() }).as_deref(), Some("controlPoor:error"));
        assert_eq!(k(SiteFacts { usual: Some(40.0), ..f.clone() }).as_deref(), Some("underUsual:warning"));
        assert_eq!(k(SiteFacts { usual: Some(30.0), ..f.clone() }), None, "20 of 30 is two thirds");
        assert_eq!(k(SiteFacts { rate: Some(1.0), usual: Some(4.0), ..f.clone() }), None, "a channel that quiet has no usual to fall from");
        // Decoding well, it says its radio's gain is enough (#509); starting, lost, poor or off, it says nothing of it.
        assert!(decodes_well(&f));
        for (why, not) in [
            ("starting", SiteFacts { rate: None, ..f.clone() }),
            ("lost", SiteFacts { locked: Some(false), ..f.clone() }),
            ("poor", SiteFacts { good: 85.0, bad: 15.0, ..f.clone() }),
            ("nothing decoded", SiteFacts { rate: Some(0.0), ..f.clone() }),
            ("off", SiteFacts { off: true, ..f.clone() }),
        ] {
            assert!(!decodes_well(&not), "{why}");
        }
    }

    #[test]
    fn a_system_missing_calls() {
        let k = |r, s| kinds(&system(SystemId(1), Vec::new(), r, s, 1000.0));
        assert_eq!(k(Some(900.0), None), ["noRecorder:warning"]);
        assert_eq!(k(Some(600.0), Some(999.0)), ["outOfBand:warning"], "five minutes on, no longer");
        assert_eq!(kinds(&system(SystemId(1), vec![155_000_000.0], None, None, 1000.0)), ["decoderStopped:error"], "a conventional channel left off after its panics");
    }

    /// The computer: a folder, a disk 10% and 5% from full, the spool (gone, deleted lately, 25% and
    /// 10% from full), memory by its share or the OS's word, CPU, a Pi throttled, the hosts checked,
    /// heat, the clock's verdict, M4A that can't be made, a codec not set up; and the call store.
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
        assert_eq!(host(&HostFacts { hosts_up: Some(0.5), hosts_down: vec!["openmhz.com:443".into()], ..f.clone() })[0].what, What::HostsDown { up_pct: 50.0, down: vec!["openmhz.com:443".into()] }, "which don't answer");
        assert_eq!(k(HostFacts { clock: Some((true, "badly off".into())), ..f.clone() }), ["clockOff:error"]);
        assert_eq!(k(HostFacts { no_encoder: Some(false), ..f.clone() }), ["noEncoder:warning"]);
        let tetra = HostFacts { needs_codec: vec![SystemId(3)], ..f.clone() };
        assert_eq!(host(&tetra).iter().map(|p| (p.about.clone(), p.what.kind())).collect::<Vec<_>>(), [(About::System(3), "noCodec".to_string())], "about the system whose calls it can't record");
        assert!(host(&HostFacts { codec_found: true, ..tetra }).is_empty());
        let store = |st: StoreFacts| k(HostFacts { store: st, ..f.clone() });
        assert_eq!(store(StoreFacts { off: Some("locked".into()), writer_stopped: true, ..Default::default() }), ["storeOff:error"], "off: no writer to stop");
        assert_eq!(store(StoreFacts { writer_stopped: true, batch: Some("disk I/O error".into()), backup: Some("no room".into()), retention: Some("busy".into()), ..Default::default() }), ["writerStopped:error", "writeFailed:error", "backupFailed:warning", "retentionFailed:warning"]);
        let p = &host(&HostFacts { disks: vec![disk("data", 4.0)], ..f })[0];
        assert_eq!(serde_json::to_value(p).unwrap()["about"], serde_json::json!({ "of": "disk", "id": "data" }));
        assert_eq!(serde_json::to_value(Problem { about: About::Computer, ..p.clone() }).unwrap()["about"], serde_json::json!({ "of": "computer" }));
    }

    /// A plugin: can't run, a service down, its own word, a call it never reported on, then
    /// failing more than 5% of 10 or more.
    #[test]
    fn a_plugins_problem() {
        let f = PluginFacts { id: "openmhz".into(), failed: 0, tries: 100, ..Default::default() };
        assert_eq!(plugin(&f), None);
        let k = |f: PluginFacts| plugin(&f).map(|p| format!("{}:{}", p.what.kind(), p.level.name()));
        assert_eq!(k(PluginFacts { problem: Some("no manifest".into()), down: Some(("OpenMHz".into(), String::new())), ..f.clone() }).as_deref(), Some("pluginProblem:error"));
        assert_eq!(k(PluginFacts { down: Some(("OpenMHz".into(), "timed out".into())), ..f.clone() }).as_deref(), Some("serviceDown:error"));
        assert_eq!(k(PluginFacts { state: Some((Level::Warning, "3 uploads waiting".into())), ..f.clone() }).as_deref(), Some("pluginState:warning"));
        assert_eq!(k(PluginFacts { state: Some((Level::Info, "fine".into())), ..f.clone() }), None);
        assert_eq!(k(PluginFacts { unreported: 1, failed: 6, ..f.clone() }).as_deref(), Some("callsUnreported:warning"), "one is enough: its files waited the hour");
        assert_eq!(k(PluginFacts { failed: 6, ..f.clone() }).as_deref(), Some("callsFailing:warning"));
        assert_eq!(k(PluginFacts { failed: 5, ..f.clone() }), None, "5% is the line");
        assert_eq!(k(PluginFacts { failed: 2, tries: 9, ..f }), None, "too few to tell");
    }

    /// The usual is the same quarter hour on earlier days: a busy afternoon isn't the night's.
    #[test]
    fn usual_is_the_same_quarter_hour_on_earlier_days() {
        const DAY: i64 = 86_400;
        let mut u = Usual::default();
        let busy = 15 * 3600; // 15:00, busy at 40 a second
        let quiet = 3 * 3600; // 03:00, quiet at 8
        let quarter = |u: &mut Usual, t: i64, rate: f64| (0..15).for_each(|m| u.minute(t + m * 60, rate));
        quarter(&mut u, quiet, 8.0);
        quarter(&mut u, busy, 40.0);
        assert_eq!(u.rate(DAY + busy), None, "still being filled");
        u.minute(busy + 900, 1.0);
        assert_eq!(u.rate(DAY + quiet), Some(8.0), "the night's, not the day's average");
        assert_eq!(u.rate(DAY + busy), Some(40.0));
        assert_eq!(u.rate(DAY + busy + 900), None, "a quarter hour not measured before");
        quarter(&mut u, DAY + quiet, 10.0);
        u.minute(DAY + quiet + 900, 1.0); // its quarter hour closes as the next begins
        assert_eq!(u.rate(2 * DAY + quiet), Some(9.0), "the days averaged");
        u.minute(DAY + quiet + 900, 99.0);
        assert_eq!(u.filling, Some(((DAY + quiet + 900) / 900, 1.0, 1)), "a minute already added isn't again");
        // Under five minutes measured, a quarter hour doesn't count.
        (0..4).for_each(|m| u.minute(DAY + busy + m * 60, 1.0));
        u.minute(DAY + busy + 900, 1.0);
        assert_eq!(u.rate(2 * DAY + busy), Some(40.0));
        // A week kept: the eighth day pushes out the first.
        for d in 2..8 {
            quarter(&mut u, d * DAY + quiet, 20.0);
        }
        u.minute(8 * DAY, 1.0);
        assert_eq!(u.rate(8 * DAY + quiet), Some((10.0 + 6.0 * 20.0) / 7.0));
    }

    /// The list keeps each problem's since; its edges are what has lasted [`NEWS_S`] or got worse
    /// once told, and what went of those told: one that came and went sooner is no news.
    #[test]
    fn the_lists_edges() {
        let p = |what: What, level| Problem { about: About::Source(1), level, what, since: 0.0 };
        let clip = |pct, level| p(What::Clipping { pct }, level);
        let drops = || p(What::Dropping { per_s: 5.0 }, Level::Error);
        let mut l = List::default();
        assert!(l.set(vec![clip(1.0, Level::Warning)], 10.0).is_empty(), "new: not news yet");
        assert_eq!(l.problems().len(), 1, "on the list at once");
        assert!(l.set(vec![clip(3.0, Level::Error)], 15.0).is_empty(), "worse before told: still not");
        let e = l.set(vec![clip(3.0, Level::Error)], 10.0 + NEWS_S);
        assert!(matches!(&e[..], [Edge::Raised(x)] if x.since == 10.0 && x.level == Level::Error), "{e:?}");
        assert!(l.set(vec![clip(4.0, Level::Error)], 21.0).is_empty(), "told once; its figures changed: no news");
        assert_eq!(l.problems()[0].since, 10.0);
        let e = l.set(vec![clip(4.0, Level::Error), drops()], 22.0);
        assert!(e.is_empty(), "new");
        let e = l.set(vec![drops()], 23.0);
        assert!(matches!(&e[..], [Edge::Gone(x)] if x.what.kind() == "clipping"));
        assert!(l.set(vec![], 24.0).is_empty(), "drops came and went in two seconds: never news");
        l.set(vec![p(What::Clipping { pct: 1.0 }, Level::Warning)], 30.0);
        let e = l.set(vec![p(What::Clipping { pct: 1.0 }, Level::Error)], 40.0);
        assert!(matches!(&e[..], [Edge::Raised(x)] if x.level == Level::Error));
        let e = l.set(vec![p(What::Clipping { pct: 1.0 }, Level::Error)], 41.0);
        assert!(e.is_empty());
        assert!(l.has(&About::Source(1), |w| matches!(w, What::Clipping { .. })));
        assert!(matches!(&l.set(vec![], 42.0)[..], [Edge::Gone(_)]), "emptied as recording stops: what was told ends");
    }
}

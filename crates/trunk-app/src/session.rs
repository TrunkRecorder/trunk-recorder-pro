//! One recording session, independent of platform: the engine plus what the
//! interface needs — status, spectrum, log lines, concluded calls (with their
//! files) and live audio — as [`Output`]s. The platform supplies samples, the
//! wall clock (`now_ms`), the local date for folder names, and does the I/O.

use serde_json::{json, Value};
use trunk_core::metrics;
use trunk_core::trunk::{heard_code, Call, CallLoss, ChannelKind, Engine, EngineConfig, Event, Identity, LiveAudio, NoteLevel, NotRecorded, NotSaved, ProtocolStatus, SystemId, TapSet};

use crate::facts::CallFacts;
use crate::filename;
use sdr_core::clock::{ClockConfig, ClockEvent, SampleClock};
use crate::log::{Body, CallState, CallTag, Level, LogSystem, Record};
use crate::saving::Saved;
use trunk_core::dsp::iq16::I16Scale;
use trunk_core::dsp::iq_slice::IqSlice;

use crate::config::{Config, SampleFormat, SourceKind};
use crate::stats::{NameBook, Rollup, SampleMeter, Shared, Stats, Topics};
use std::sync::atomic::{AtomicU64, Ordering};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trunk_recorder_plugin::{CallInfo, HostMessage, SystemStatus as PluginSystemStatus, TalkgroupName, Topic, UnitEvent, UnitWhat};

use crate::protocol::{log_topic, DroppedCall, LogLine, LossKind, Lost, ToClient};

pub enum Output {
    /// A message for the interface.
    Message(ToClient),
    /// Live audio of a call of `audio.system` — that system's number for this
    /// run (from 0, trunked then conventional: `status.systemIds`) — whose
    /// identity is `system` and short name `short_name`. (A call heard on several
    /// sites of a system plays from one of them at a time.) `voice`: its
    /// vocoder frames ([`voice_chunk`]) while plugins take topic `voice` or
    /// interfaces listen with it (`voice_listened`); none for analog.
    Audio { system: SystemId, short_name: String, audio: LiveAudio, voice: Option<trunk_recorder_plugin::VoiceChunk>, voice_listened: bool },
    /// A concluded call to store at `<rel>.wav` / `<rel>.json` (relative to
    /// the recordings folder); `record` is its call JSON, and [`call_entry`]
    /// its history entry, which the platform sends as a `concluded` message
    /// once the files are stored.
    /// `cleaning`: its .m4a is made from a cleaned copy, made where the .m4a is (none: from `wav`).
    /// `frames`: the vocoder frames `wav` was made from, while plugins take them ([`PluginTopics::frames`]; none: analog).
    /// `call`: the call as the engine had it (`call.decrypted`: some of it was decrypted with our keys).
    /// What counts the call as saved (its audio bytes, the frequency's codes heard) waits for its files:
    /// [`Session::saved`], or [`Session::lost`] when they can't be written.
    File { rel: String, call: Call, wav: Vec<u8>, cleaning: Option<trunk_core::denoise::Cleaning>, frames: Option<Vec<trunk_recorder_plugin::CallFrame>>, record: trunk_recorder_plugin::CallRecord },
    /// An event for plugins (only those [`Session::plugin_topics`] asks for).
    Plugin(HostMessage),
    /// A piece of a signal tap's stream, for the plugins subscribed to its topic. `save`: its
    /// stream is saved ([`crate::config::TapRoute`]), to files at this path (relative to the
    /// recordings folder, without an extension: the same for each chunk of the stream).
    Tap { chunk: trunk_recorder_plugin::TapChunk, save: Option<String> },
    /// A line for the log (the platform's logger formats and routes it).
    Log(Record),
    /// A message only for interfaces watching `topic` ([`crate::stats::Topics`]).
    Topic { topic: String, msg: ToClient },
    /// A minute of the dashboard's series, for the history (and its files).
    Rollup(Rollup),
    /// Something capture rules can be on (`on`), and what's known of it.
    Fact { on: &'static str, facts: Value },
    /// A frequency of system `short_name` is identified by this FCC call
    /// sign (Motorola's base station ID, on its control channel or the
    /// voice channel itself): once a run for each frequency and call sign.
    /// The platform puts it in the config's [`crate::config::FccLicenses`]
    /// ([`Config::learn_call_sign`]), saved.
    CallSign { short_name: String, freq_hz: f64, call_sign: String },
    /// System `short_name`'s share for the community directory is due
    /// ([`crate::share`]): the platform posts `observation` to the directory,
    /// links the answer into the config (`site_names`: the share's sites, in
    /// order: [`Config::link_shared`]) and says how it went ([`Session::share_done`]).
    Share { short_name: String, observation: Value, site_names: Vec<String> },
}

/// A call lost after it was recorded ([`Session::lost`]): what it was, and why it wasn't kept.
#[derive(Clone, Debug)]
pub struct LostCall {
    pub call: Call,
    pub record: trunk_recorder_plugin::CallRecord,
    pub why: NotSaved,
    /// The platform's own words (a write's error).
    pub detail: Option<String>,
    /// Its voice frames and how many were bad (the engine's: the platform has no counts).
    pub frames: Option<(u64, u64)>,
}

/// A site's control channel decode rate, messages a second on the air, and the messages counted,
/// once [`RATE_EVERY_S`] have gone since `at` (its time, air time and count when last judged)
/// and its control channel was on the air [`crate::problems::RATE_AIR_MIN_S`] of them; `at` moves on then (and
/// starts afresh when its clock or counts go back).
fn decode_rate(at: &mut (f64, f64, u64), y: &trunk_core::trunk::SiteStatus) -> Option<(f64, u64)> {
    let (t0, a0, n0) = *at;
    if t0.is_nan() || y.now_s < t0 || y.air_s < a0 || y.good < n0 {
        *at = (y.now_s, y.air_s, y.good);
        return None;
    }
    if y.now_s - t0 < RATE_EVERY_S {
        return None;
    }
    let per_s = crate::problems::on_air_rate((y.good - n0) as f64, y.air_s - a0)?;
    *at = (y.now_s, y.air_s, y.good);
    Some((per_s, y.good - n0))
}

/// Trunk Recorder's status summary comes this often (engine time), s.
const STATUS_EVERY_S: f64 = 200.0;
/// The control channel decode rate is checked over this long, s, once its control channel was on
/// the air at least [`crate::problems::RATE_AIR_MIN_S`] of it ([`trunk_core::trunk::SiteStatus::air_s`]:
/// a quiet Capacity Plus site is judged when it next keys up, not as decoding nothing).
const RATE_EVERY_S: f64 = 10.0;
/// A control channel's clock standing still this long, ms by the caller's clock, has stopped:
/// plugins hear of it within two of their statuses.
const CLOCK_STOPPED_MS: f64 = 10_000.0;
/// Every series' running totals go to plugins this often, ms.
const TOTALS_EVERY_MS: f64 = 10_000.0;
/// A running source that sends nothing for this long is fed silence in its
/// place ([`Engine::push_gap`]), so time goes on: calls on it end, and its
/// clock stays in step with the others'. ms of wall clock.
const QUIET_MS: f64 = 1000.0;
/// A source's delivered rate is measured over this long, from one buffer's
/// arrival to another's: drivers hand samples over in chunks (an RTL-SDR's
/// are 131,072, 55 ms at 2.4 MS/s), and a window timed by the status tick
/// would count a whole one in or out of it. ms. (Its decoding's time is read
/// over the same windows.)
const RATE_WINDOW_MS: f64 = 5000.0;
/// A bursty source's ([`Delivery::Bursty`]) [`QUIET_MS`], and the span its delivered rate is
/// measured over, ms: a scanner feed at 16 kb/s sends 0.7 s of audio at a time, up to 1.6 s apart,
/// which over 5 s is ±20 % from one window to the next, over 30 s under 3 %. (Quiet this long, a
/// stream is down: its reader connects again once it's been quiet for `Silence::SLOW`, 10 s, which
/// trunk-pro's stream tests hold longer than this. A radio's server, quiet for `Silence::LINK`, 3 s,
/// is connected to again: what that missed is filled in here once 5 s have passed, otherwise the
/// clock re-anchors to it.)
pub const BURSTY_QUIET_MS: f64 = 5000.0;
const BURSTY_RATE_MS: f64 = 30_000.0;

/// How a source's samples come to it, which sets what's judged by their arrival: how long it may
/// be quiet before silence is filled in, the span its delivered rate is measured over, and how its
/// clock is fitted ([`ClockFit`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Delivery {
    /// A radio on this computer: blocks every few ms, made by its own clock; arriving late, they were lost.
    #[default]
    Steady,
    /// A stream's audio, sent in bursts as it comes to its server: late is only late.
    Bursty,
    /// A radio over the network ([`crate::config::Source::on_network`]), behind `rtl_tcp`, a SpyServer
    /// or SoapyRemote: judged as [`Delivery::Bursty`], as TCP holds its samples up now and then (a
    /// retransmit, a queue in a router or in either computer). Samples the server dropped are its
    /// driver's to report (a SpyServer's skipped messages, SoapyRemote's overflows); how late they
    /// came is measured (the link's delay), and a steady shortfall looked for ([`Shortfall`]).
    Link,
}

impl Delivery {
    fn of(s: &crate::config::Source) -> Delivery {
        match () {
            _ if s.audio() => Delivery::Bursty,
            _ if s.on_network() => Delivery::Link,
            _ => Delivery::Steady,
        }
    }

    /// Quiet this long, ms of wall clock, it's filled in with silence ([`Feeder::idle`]), and its
    /// rate is measured to now.
    fn quiet_ms(self) -> f64 {
        match self {
            Delivery::Steady => QUIET_MS,
            Delivery::Bursty | Delivery::Link => BURSTY_QUIET_MS,
        }
    }

    /// The span its delivered rate is measured over, ms (in [`RATE_WINDOW_MS`] windows).
    fn rate_ms(self) -> f64 {
        match self {
            Delivery::Steady => RATE_WINDOW_MS,
            Delivery::Bursty | Delivery::Link => BURSTY_RATE_MS,
        }
    }

    fn clock(self, rate: f64) -> SampleClock {
        match self {
            Delivery::Steady => SampleClock::new(rate),
            Delivery::Bursty | Delivery::Link => SampleClock::with_config(rate, BURSTY_CLOCK),
        }
    }
}

/// A source's last error is shown this long after it, s.
const ERROR_SHOWN_S: f64 = 300.0;
/// A move of the wall clock this big or more is logged, ms
/// ([`Session::correct_wall_clock`]): a step, not drift.
const STEP_TOLD_MS: f64 = 500.0;
/// The most silence fed for one gap, s: a driver's count of samples lost.
const MAX_GAP_S: f64 = 10.0;

/// What plugins subscribe to, so nothing else is built ([`PluginTopics::add`] each one's topics).
#[derive(Clone, Debug, Default)]
pub struct PluginTopics {
    pub calls: bool,
    pub call_updates: bool,
    pub units: bool,
    pub status: bool,
    /// Every series' running totals ([`trunk_recorder_plugin::Totals`]).
    pub totals: bool,
    pub tone_patterns: bool,
    pub voice: bool,
    /// The signal taps subscribed to (topic `tap.<id>`): turned on for every system.
    pub taps: TapSet,
    /// The systems a plugin takes concluded calls' vocoder frames of (no topic: its manifest's
    /// `audio_formats`, and the systems it's on for).
    pub frames: std::collections::BTreeSet<SystemId>,
}

impl PluginTopics {
    /// A plugin subscribed to `t`: what it takes is built from now on.
    pub fn add(&mut self, t: &Topic) {
        match t {
            Topic::CallStart | Topic::CallEnd => self.calls = true,
            Topic::CallUpdate => self.call_updates = true,
            Topic::Unit => self.units = true,
            Topic::Status => self.status = true,
            Topic::Totals => self.totals = true,
            Topic::TonePattern => self.tone_patterns = true,
            Topic::Voice => self.voice = true,
            Topic::Tap(tap) => self.taps = self.taps.with(*tap),
            // (Concluded calls, live audio, the log and products are the platform's, not built for a plugin.)
            Topic::CallConcluded | Topic::Audio | Topic::Log | Topic::Product(_) | Topic::Other(_) => {}
        }
    }
}

/// Live audio as the browsers take it, a binary frame ([`crate::protocol::Frame::Pcm`]):
/// `[2][u16 system][u32 call][u32 tg][i16…]`.
pub fn audio_frame(a: &LiveAudio) -> Vec<u8> {
    let mut frame = crate::protocol::Frame::Pcm.audio(a.system, a.call_id, a.talkgroup, a.samples.len() * 2);
    frame.extend(trunk_core::wav::pcm16(&a.samples));
    frame
}

/// Live voice as the vocoder frames its audio was made from (`unit_name`: the
/// talker's, "": none): what the `voice` plugin topic and interfaces listening
/// with `voice` are sent ([`Output::Audio`]). None: analog, no frames.
pub fn voice_chunk(system_id: u32, short_name: &str, unit_name: &str, a: &LiveAudio) -> Option<trunk_recorder_plugin::VoiceChunk> {
    (!a.frames.is_empty()).then(|| trunk_recorder_plugin::VoiceChunk {
        call_id: a.call_id,
        system: a.system,
        system_id,
        short_name: short_name.to_string(),
        talkgroup: a.talkgroup,
        unit: a.unit,
        unit_name: unit_name.to_string(),
        decrypted: a.decrypted,
        // (Not as they came off the air: three times the rest, for the call's frames file.)
        frames: a.frames.iter().map(|f| trunk_recorder_plugin::VoiceFrame { air: None, ..f.clone() }).collect(),
    })
}

/// Local time's offset from UTC at a Unix time, s (east positive) — Trunk
/// Recorder's folders are in local time, which only the platform knows.
pub type LocalOffset = fn(i64) -> i32;

/// What sees each of the engine's events as a session handles it ([`Session::watch`]).
pub type EventWatch = Box<dyn FnMut(&Event, &Engine) + Send>;

/// The radio a source opened, as it says it is ([`Session::source_opened`]): its serial and
/// model, each "" when it doesn't say. A source naming no serial (the first found) learns which
/// it got only so.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct OpenedRadio {
    pub serial: String,
    pub model: String,
}

impl std::fmt::Display for OpenedRadio {
    /// "Blog V4 · SN 00000201", either part alone, or "" when it said neither.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let sn = (!self.serial.is_empty()).then(|| format!("SN {}", self.serial));
        let parts: Vec<&str> = [Some(self.model.as_str()).filter(|m| !m.is_empty()), sn.as_deref()].into_iter().flatten().collect();
        f.write_str(&parts.join(" · "))
    }
}

/// The ppm that removes source `s`'s frequency error `error` (measured against the ppm this run opened its radio with).
fn ppm_removing(s: &crate::config::Source, error: f64) -> f64 {
    s.settable_ppm(s.ppm - error)
}

/// What the session knows of each source now (`now_s`: Unix s), for its problems
/// ([`crate::problems::source`]; the meters' figures are the stats' to fill in).
fn source_facts(cfg: &Config, engine: &Engine, stats: &[Arc<Mutex<SourceStats>>], now_s: f64) -> Vec<crate::problems::SourceFacts> {
    let st = engine.status();
    let run = cfg.sources.iter().zip(engine.sources()).zip(stats).enumerate();
    run.map(|(i, ((s, sc), ss))| {
        let ss = ss.lock().unwrap();
        let tune = st.sources.get(i).copied().unwrap_or_default();
        crate::problems::SourceFacts {
            id: s.id,
            error: ss.last_error.clone().map(|e| (e, now_s - ss.last_error_s)),
            down: ss.down.is_some(),
            error_ppm: tune.error_ppm,
            applied_ppm: tune.applied_ppm,
            auto_tune: s.auto_tune,
            ppm_apply: tune.error_ppm.map(|e| ppm_removing(s, e)),
            rate_hz: sc.rate_hz,
            rate_measured: ss.rate_measured,
            released: ss.released,
            ended: ss.ended,
            ..Default::default()
        }
    })
    .collect()
}

/// A source's counts this run ([`Session::source_counts`]).
#[derive(Clone, Debug, Default)]
pub struct SourceCounts {
    pub samples: u64,
    pub dropped: u64,
    pub errors: u64,
    pub rate_measured: f64,
    /// The gain its radio is set to, when that isn't the gain asked for ([`Session::source_gain`]).
    pub gain_set: Option<String>,
    /// The radio it opened last ([`Session::source_opened`]).
    pub opened: Option<OpenedRadio>,
}

#[derive(Default, Clone)]
struct SourceStats {
    samples: u64,
    /// Its samples lost, by where.
    lost: Lost,
    errors: u64,
    last_error: Option<String>,
    /// When it came, Unix s (the error is shown for [`ERROR_SHOWN_S`]).
    last_error_s: f64,
    /// It failed, and hasn't sent any samples since ([`Session::say_back`]).
    down: Option<Down>,
    rate_measured: f64,
    gain_set: Option<String>,
    /// The radio it opened last ([`Session::source_opened`]).
    opened: Option<OpenedRadio>,
    /// Its radio released while recording ([`Session::source_released`]).
    released: bool,
    /// The newest buffer's arrival (ms) and the samples to its end.
    arrived: Option<(f64, u64)>,
    /// Its sample clock's count ([`ClockFit::samples`]) at that buffer's end: what's filled in since is
    /// beyond it.
    clock_at_arrival: u64,
    /// Its radio was opened again since that buffer ([`Feeder::reopened`]).
    reopened: bool,
    /// The latest its samples came over the network since the minute's summary, ms ([`ClockFit::observe`]).
    late_ms: Option<f64>,
    /// Where each window since its rate's span began ended: arrival (ms) and samples
    /// ([`Delivery::rate_ms`]).
    rate_marks: VecDeque<(f64, u64)>,
    ended: bool,
    /// Pushed to since the last poll.
    fed: bool,
    /// Wall clock (ms) when it was last fed or filled in.
    fed_ms: Option<f64>,
    /// How its samples come.
    delivery: Delivery,
    /// Its sample clock against the wall clock (live sources only).
    clock: ClockFit,
    /// A [`Feeder`] feeds it from a thread of its own (and fills in its quiet spells there).
    threaded: bool,
    /// How its decoding keeps up ([`Window`]): measured since the window began, the last window
    /// closed (the status's), and the minute the log sums up ([`Session::sum_up_minutes`]).
    /// `room`: the blocks its queue holds (0: unknown).
    window: Window,
    reading: Option<Reading>,
    minute: Option<Minute>,
    room: usize,
}

/// A source down: it failed and has sent no samples since. Its problem lasts while it is
/// ([`crate::problems::SourceFacts::down`]); the log says when it's back ([`Session::say_back`]).
#[derive(Clone, Copy)]
struct Down {
    /// Its first failure in a row, Unix s (0: before the first poll, so from the start).
    since_s: f64,
    /// Its samples to its last failure: more, and it's back.
    samples: u64,
    /// When it's tried again, Unix s (none: it isn't, until Stop).
    retry_s: Option<f64>,
}

impl SourceStats {
    /// A window of its rate's ended at `t` (ms), its samples to then `n`: its delivered rate, over
    /// its span ([`Delivery::rate_ms`]) from the latest window's end at least that long before, once
    /// there's one. (A steady source's: the window just ended.)
    fn mark_rate(&mut self, t: f64, n: u64) {
        let span = self.delivery.rate_ms();
        self.rate_marks.push_back((t, n));
        while self.rate_marks.len() > 2 && t - self.rate_marks[1].0 >= span {
            self.rate_marks.pop_front();
        }
        let (t0, n0) = self.rate_marks[0];
        if self.rate_marks.len() > 1 && t - t0 >= span {
            self.rate_measured = (n - n0) as f64 * 1000.0 / (t - t0);
        }
    }
}

/// The most blocks in a source's queue as one went in, and the longest one waited, ms ([`Feeder::took`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Peak {
    blocks: usize,
    waited_ms: f64,
}

impl Peak {
    fn max(self, o: Peak) -> Peak {
        Peak { blocks: self.blocks.max(o.blocks), waited_ms: self.waited_ms.max(o.waited_ms) }
    }
}

/// A thread's time spent decoding ([`Feeder::push_iq`], and an Airspy's samples made I/Q:
/// [`Busy::begin`] / [`Busy::end`] around each; the browser build's one thread, [`Busy::add`]):
/// the work done, and the work under way since when. So it can be read at any instant, work under
/// way included, and a share of time read between two instants is of work in those instants
/// only, never more than all of it: a block that takes longer than a window counts in each window
/// it spans.
#[derive(Default)]
pub struct Busy(Mutex<BusyState>);

#[derive(Default)]
struct BusyState {
    done: Duration,
    since: Option<Instant>,
}

impl Busy {
    /// Work begins now.
    pub fn begin(&self) {
        self.begin_at(Instant::now());
    }

    /// The work begun last ends now.
    pub fn end(&self) {
        self.end_at(Instant::now());
    }

    /// Work timed by the caller, done.
    pub fn add(&self, d: Duration) {
        self.0.lock().unwrap().done += d;
    }

    fn begin_at(&self, at: Instant) {
        self.0.lock().unwrap().since = Some(at);
    }

    fn end_at(&self, at: Instant) {
        let mut s = self.0.lock().unwrap();
        if let Some(t) = s.since.take() {
            s.done += at.saturating_duration_since(t);
        }
    }

    /// The work done, and what's under way of it at `at`.
    fn total_at(&self, at: Instant) -> Duration {
        let s = self.0.lock().unwrap();
        s.done + s.since.map_or(Duration::ZERO, |t| at.saturating_duration_since(t))
    }
}

/// How a thread's decoding kept up over some time: busy for how long of how long (None: not
/// timed), and its queue's [`Peak`]. Readings of windows in a row add up to the reading of them
/// all (the minute's of the status's).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reading {
    busy: Option<(Duration, Duration)>,
    peak: Peak,
}

impl Reading {
    fn add(&mut self, o: Reading) {
        self.busy = match (self.busy, o.busy) {
            (Some((b, w)), Some((ob, ow))) => Some((b + ob, w + ow)),
            (a, b) => a.or(b),
        };
        self.peak = self.peak.max(o.peak);
    }

    /// The share of the time it was busy, % (None: not timed, or no time passed). (A read can
    /// count a block that ended as it was read a little past the read's instant: at most 100.)
    fn decoding_pct(self) -> Option<f64> {
        let (b, w) = self.busy?;
        (!w.is_zero()).then(|| (b.as_secs_f64() / w.as_secs_f64() * 100.0).min(100.0))
    }

    /// Its queue at its fullest, % of `room` (unknown: None).
    fn queue_pct(self, room: usize) -> Option<f64> {
        (room > 0).then(|| self.peak.blocks as f64 * 100.0 / room as f64)
    }
}

/// A window of a thread's decoding being measured: from when, its [`Busy`] total then (None: not
/// timed), and its queue's [`Peak`] so far ([`Feeder::took`]).
#[derive(Clone, Copy, Debug, Default)]
struct Window {
    mark: Option<(Instant, Duration)>,
    peak: Peak,
}

impl Window {
    /// Begun at `at`, if it isn't yet (what its queue held so far is kept).
    fn open(&mut self, busy: Option<&Busy>, at: Instant) {
        if self.mark.is_none() {
            self.mark = busy.map(|b| (at, b.total_at(at)));
        }
    }

    /// The window so far, read at `at`, and the next begun there. `busy`: the thread's, when it's
    /// timed (a source fed from a thread of its own, or the browser build's one thread).
    fn close(&mut self, busy: Option<&Busy>, at: Instant) -> Reading {
        let now = busy.map(|b| (at, b.total_at(at)));
        let busy = self.mark.zip(now).map(|((t0, b0), (t1, b1))| (b1.saturating_sub(b0), t1.saturating_duration_since(t0)));
        let peak = std::mem::take(&mut self.peak);
        self.mark = now;
        Reading { busy, peak }
    }
}

/// The larger, of what's measured.
fn most(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// The minute the log sums up for a source ([`Session::sum_up_minutes`]): when it began, its
/// losses then, and its windows' readings since.
#[derive(Clone, Copy, Debug, Default)]
struct Minute {
    at_ms: f64,
    lost: Lost,
    reading: Reading,
}

/// How often each source's losses and decoding are summed up in the log, when there's something
/// to say ([`minute_summary`]), ms.
const MINUTE_MS: f64 = 60_000.0;
/// A radio over the network whose samples came this late or more in a minute, ms, has it said in
/// the minute's summary ([`minute_summary`]): more than one TCP retransmit (Linux waits 200 ms at
/// the least before one), a link or a server that held them up.
const LATE_TOLD_MS: f64 = 250.0;

/// A source's minute as the log says it: the samples it lost, by where ([`LossKind`]), and how its
/// decoding kept up (`decoding_pct`, the share of the time its decoding thread was busy;
/// `queue_pct`, its queue at its fullest; `waited_ms`, the longest a block took from its driver to
/// decoding; `late_ms`, the latest a radio over the network's samples came, [`ClockFit::observe`]).
/// Nothing when nothing was lost, decoding kept well up and its samples came no later than
/// [`LATE_TOLD_MS`]. What each kind points at is a likely cause, not a finding: an unreported
/// shortfall is only what the sample clock shows.
fn minute_summary(title: &str, rate_hz: f64, lost: Lost, decoding_pct: Option<f64>, queue_pct: Option<f64>, waited_ms: f64, late_ms: Option<f64>) -> Option<(Level, String)> {
    let ms = |n: u64| n as f64 / rate_hz * 1000.0;
    let mut how = vec![decoding_pct.map_or("decoding time not measured".to_string(), |p| format!("decoding kept its thread busy {p:.0} % of the time"))];
    if let Some(q) = queue_pct {
        how.push(format!("its queue was up to {q:.0} % full"));
        how.push(format!("blocks waited up to {waited_ms:.0} ms"));
    }
    let how = how.join(", ");
    let late = late_ms.filter(|&l| l >= LATE_TOLD_MS).map(|l| format!("its samples came up to {l:.0} ms late, the network or its server holding them up (late, not lost)"));
    if lost.total() == 0 {
        let near = decoding_pct.is_some_and(|p| p >= crate::problems::DECODING_NEAR_PCT) || queue_pct.is_some_and(|q| q >= crate::problems::QUEUE_NEAR_PCT);
        let said: Vec<String> = [near.then(|| format!("{how}: close to dropping samples")), late].into_iter().flatten().collect();
        return (!said.is_empty()).then(|| (Level::Info, format!("{title}: nothing lost in the last minute, but {}", said.join("; and "))));
    }
    let how = match late {
        Some(late) => format!("{how}; {late}"),
        None => how,
    };
    let kinds: Vec<LossKind> = LossKind::ALL.into_iter().filter(|&k| lost.get(k) > 0).collect();
    let parts: Vec<String> = kinds.iter().map(|&k| format!("{:.0} ms {}", ms(lost.get(k)), k.counted())).collect();
    // What the biggest share points at: every kind tied for it, when more than one is.
    let top = kinds.iter().map(|&k| lost.get(k)).max().unwrap_or(0);
    let causes: Vec<&str> = kinds.iter().filter(|&&k| lost.get(k) == top).map(|k| k.cause()).collect();
    let lead = match (parts.len(), causes.len()) {
        (1, _) => "",
        (_, 1) => "most of it: ",
        _ => "equal shares: ",
    };
    Some((Level::Warning, format!("{title}: {:.0} ms of samples lost in the last minute ({}); {how} — {lead}{}", ms(lost.total()), parts.join(", "), causes.join("; and "))))
}

/// A source's sample clock against the wall clock. Sample time runs slow or
/// fast by the radio's crystal error, starts late by the time the radio took
/// to open, and jumps when samples are lost or silence is filled in for
/// more than was missing. Each buffer is measured when the driver handed it
/// over (`push`'s `at_ms`), so time spent queued for a busy engine doesn't
/// count, by sdr-core's [`SampleClock`]: the least-delayed handover each
/// second (NTP's clock filter), a phase-and-rate loop between, and a jump
/// held for 3 s beyond 5 ms re-anchored at once — positive, samples lost that
/// nobody reported (an RTL-SDR's FIFO overflowing on a busy USB bus: it can't
/// say so). The offset that makes sample time wall time is set on the engine
/// ([`Engine::set_clock_offset`]).
#[derive(Default, Clone)]
struct ClockFit {
    /// Whether the wall clock means anything for it (not a capture played
    /// as fast as it can be).
    live: bool,
    /// Samples fed, silence filled in for gaps included.
    samples: u64,
    /// From the first samples.
    clock: Option<SampleClock>,
    /// The offset last set, and whether the clock was re-anchored since.
    applied: Option<f64>,
    stepped: bool,
    /// Samples lost unreported, not yet taken.
    unreported: u64,
    /// A radio over the network's samples that never come ([`Shortfall`]); none for any other source.
    shortfall: Option<Shortfall>,
}

/// The most a radio's crystal is off, ppm: a cheap RTL-SDR's is some tens, a TCXO's 1 or 2. A radio
/// over the network whose samples come slower than this allows is losing them on the way
/// ([`Shortfall`]), and its clock's rate isn't its crystal's ([`ClockFit::ppm`]).
const CRYSTAL_PPM: f64 = 1000.0;
/// [`Shortfall`]'s span, s, the spans its least lag must rise in, running, and the least rise
/// counted, s (a span's least lag is the link at its best in it: a few ms of jitter).
const SHORTFALL_SPAN_S: f64 = 30.0;
const SHORTFALL_SPANS: u32 = 3;
const SHORTFALL_MIN_S: f64 = 0.02;

/// A radio over the network's samples that never come, nobody saying so (an `rtl_tcp` server, a
/// SpyServer or the radio behind either dropping them; the link too slow for the stream): its
/// clock, fitted loosely ([`BURSTY_CLOCK`]), takes a steady shortfall for a slow crystal and counts
/// none of it. So it's looked for here, against the radio's own rate: each span's least lag (wall
/// time less the samples' time at that rate: the link at its best in it) rising by more than a
/// crystal allows ([`CRYSTAL_PPM`]), [`SHORTFALL_SPANS`] spans running, is samples missing, and those
/// rises are. A delay that lasts raises one span, not three, and fills for gaps (reported losses,
/// quiet spells, reconnects) lower it: neither counts.
#[derive(Default, Clone)]
struct Shortfall {
    /// The span under way: when it began (s) and its least lag (s).
    span: Option<(f64, f64)>,
    /// The last span's least lag.
    last: Option<f64>,
    /// Spans running whose least lag rose more than a crystal allows, and their rises not yet counted (s).
    rising: u32,
    pending_s: f64,
}

impl Shortfall {
    /// `n` samples so far (filled gaps included) at `rate`, the last of them come at `t` (s). The
    /// samples found missing, s of them, as a span closes on the [`SHORTFALL_SPANS`]th rise running
    /// (all of them) or one after it.
    fn observe(&mut self, n: u64, t: f64, rate: f64) -> f64 {
        let lag = t - n as f64 / rate;
        let (began, least) = self.span.get_or_insert((t, lag));
        *least = least.min(lag);
        if t - *began < SHORTFALL_SPAN_S {
            return 0.0;
        }
        let (began, least) = (*began, *least);
        self.span = None;
        let Some(last) = self.last.replace(least) else { return 0.0 };
        let rise = least - last - CRYSTAL_PPM * 1e-6 * (t - began);
        if rise < SHORTFALL_MIN_S {
            (self.rising, self.pending_s) = (0, 0.0);
            return 0.0;
        }
        self.rising += 1;
        self.pending_s += rise;
        if self.rising < SHORTFALL_SPANS {
            return 0.0;
        }
        std::mem::take(&mut self.pending_s)
    }
}

/// A bursty link's clock fit ([`Delivery::Bursty`]): a server sends what it has as it has it, and
/// TCP holds it up now and then, a second's buffering either way being nothing out of the way; and
/// a step is the link's delay, not samples lost.
const BURSTY_CLOCK: ClockConfig = ClockConfig { window_s: 5.0, tau_min_s: 30.0, tau_max_s: 600.0, step_threshold_s: 1.0, step_windows: 3 };

impl ClockFit {
    /// The samples so far, come as `delivery` has them, ended at `at_ms` on the wall clock. How late
    /// they came, ms: after the time the clock has for the last of them, which follows its
    /// earliest arrivals (for a source over the network, the link at its best). A delay that lasts
    /// fades from it as the clock follows it (over its time constant, 30 s to 10 min for a bursty
    /// source) or re-anchors to it (one of over 1 s).
    fn observe(&mut self, at_ms: f64, epoch_ms: f64, rate: f64, delivery: Delivery) -> Option<f64> {
        if !self.live {
            return None;
        }
        let t = (at_ms - epoch_ms) / 1000.0;
        let clock = self.clock.get_or_insert_with(|| delivery.clock(rate));
        if let Some(ClockEvent::Step { offset_s, .. }) = clock.observe(self.samples, t) {
            self.stepped = true;
            if offset_s > 0.0 && delivery == Delivery::Steady {
                self.unreported += (offset_s * rate).round() as u64;
            }
        }
        let late = (t - clock.time_of(self.samples)).max(0.0) * 1000.0;
        if let Some(missing) = self.shortfall.as_mut().map(|f| f.observe(self.samples, t, rate)) {
            self.unreported += (missing * rate).round() as u64;
        }
        Some(late)
    }

    /// The offset to set (wall time less sample time, s), when it moved, and
    /// whether the clock was re-anchored (a step, not drift).
    fn steer(&mut self, rate: f64) -> Option<(f64, bool)> {
        let clock = self.clock.as_ref()?;
        let next = clock.time_of(self.samples) - self.samples as f64 / rate;
        if self.applied == Some(next) {
            return None;
        }
        self.applied = Some(next);
        Some((next, std::mem::take(&mut self.stepped)))
    }

    /// The radio's measured crystal error, ppm (positive: fast), once it has run a while. None for a
    /// radio over the network whose rate is past any crystal's ([`CRYSTAL_PPM`]): that is samples
    /// missing ([`Shortfall`], counted as unreported) or made up, not its crystal.
    fn ppm(&self) -> Option<f64> {
        self.clock.as_ref().filter(|c| c.tau() > 8.0).map(SampleClock::ppm).filter(|p| self.shortfall.is_none() || p.abs() <= CRYSTAL_PPM)
    }
}

/// Feeds one source from a thread of its own ([`Session::feeder`]): its
/// samples to the engine (decoded under its source's own lock), its counts,
/// clock and sample meter to the session.
pub struct Feeder {
    source: usize,
    engine: Engine,
    stats: Arc<Mutex<SourceStats>>,
    meter: Arc<Mutex<SampleMeter>>,
    rate_hz: f64,
    epoch_ms: f64,
    busy: Arc<Busy>,
    /// Of the samples lost before the next block, those the queue had no room for
    /// ([`Feeder::queue_lost`]): counted with them, under one lock, so totals never show half of it.
    queue_lost: AtomicU64,
}

impl Feeder {
    /// The source it feeds.
    pub fn source(&self) -> usize {
        self.source
    }

    /// Its thread's time spent decoding: for other work on the thread to count in too (an
    /// Airspy's samples made I/Q).
    pub fn busy(&self) -> Arc<Busy> {
        self.busy.clone()
    }

    /// A block of `n` samples (a stream's: frames) after the `dropped` lost before it: those
    /// counted, `feed` run (the engine, the meter), then the clock fed. Every push, of every
    /// format, comes through here.
    fn take(&self, n: u64, dropped: u64, at_ms: f64, feed: impl FnOnce()) {
        self.gap(dropped);
        feed();
        self.fed(n, at_ms);
    }

    /// [`Feeder::take`], its time counted as this thread's decoding; a radio's block (`radio`)
    /// after [`Feeder::resume`].
    fn timed(&self, n: u64, dropped: u64, at_ms: f64, radio: bool, feed: impl FnOnce()) {
        self.busy.begin();
        if radio {
            self.resume(n, at_ms);
        }
        self.take(n, dropped, at_ms, feed);
        self.busy.end();
    }

    /// A radio's samples in any format ([`IqSlice`]): `dropped`, the samples its driver knows it
    /// lost before these (fed as silence, so time keeps up); `at_ms`, when the driver handed them
    /// over, on `poll`'s clock. Into the engine and the sample meter (a real block's as the ADC's
    /// own: its peak and clipping). Every radio's samples, of every format, come through here.
    pub fn push_iq<'a>(&self, s: impl Into<IqSlice<'a>>, dropped: u64, at_ms: f64) {
        let s = s.into();
        if let IqSlice::Real16(_) = s {
            // (Before the gap it may carry is filled: with real samples, as the channelizer takes.)
            self.engine.real_samples(self.source);
        }
        self.timed(s.len() as u64, dropped, at_ms, true, || {
            self.engine.push_iq(self.source, s);
            self.meter.lock().unwrap().push_iq(s);
        });
    }

    /// A capture's bytes in its `format`, as [`Feeder::push_iq`] takes them.
    pub fn push_bytes(&self, format: SampleFormat, bytes: &[u8], dropped: u64, at_ms: f64) {
        match format {
            SampleFormat::Cu8 => self.push_iq(IqSlice::U8(bytes), dropped, at_ms),
            SampleFormat::Cs16 => self.push_iq(IqSlice::I16(&crate::samples::i16s(bytes).collect::<Vec<_>>(), I16Scale::BITS16), dropped, at_ms),
            SampleFormat::Cf32 => self.push_iq(&crate::samples::to_iq(format, bytes), dropped, at_ms),
        }
    }

    /// A stream's audio ([`Source::audio`]), `channels` interleaved; as [`Feeder::push_iq`]. (A
    /// stream has no sample meter: that is of a radio's IQ.)
    pub fn push_audio(&self, audio: &[f32], channels: usize, dropped: u64, at_ms: f64) {
        let n = (audio.len() / channels.max(1)) as u64;
        // (No [`Feeder::resume`]: a stream's server sends what it has kept of the last seconds as
        // it's connected to again, which is what it missed; silence before it would put that time
        // in twice and run its clock ahead.)
        self.timed(n, dropped, at_ms, false, || self.engine.push_audio(self.source, audio, channels));
    }

    /// Of the samples lost before the next block (its `dropped`), `n` the queue to this thread
    /// had no room for: its decoding fell behind, not the driver.
    /// (Counted with the next block's `dropped`, in [`Feeder::push_iq`].)
    pub fn queue_lost(&self, n: u64) {
        if n > 0 {
            self.queue_lost.fetch_add(n, Ordering::Relaxed);
        }
    }

    /// The next block was one of `queued` blocks in a queue that holds `room` as it went in, and
    /// came `waited` after its driver handed it over (its time in the queue, and any time spent
    /// making it ready since). (A capture played as fast as it can be waits for nothing.)
    pub fn took(&self, queued: usize, room: usize, waited: Duration) {
        let mut guard = self.stats.lock().unwrap();
        let s = &mut *guard;
        if !s.clock.live {
            return;
        }
        s.window.peak = s.window.peak.max(Peak { blocks: queued, waited_ms: waited.as_secs_f64() * 1000.0 });
        s.room = room;
    }

    fn fed(&self, n: u64, at_ms: f64) {
        let mut s = self.stats.lock().unwrap();
        s.samples += n;
        s.arrived = Some((at_ms, s.samples));
        s.clock.samples += n;
        s.clock_at_arrival = s.clock.samples;
        let delivery = s.delivery;
        // How late they came: its link's delay, for a radio over the network (a radio's on USB is
        // the driver's buffering, and late there is lost: counted below; a stream's audio comes
        // seconds apart by design).
        let late = s.clock.observe(at_ms, self.epoch_ms, self.rate_hz, delivery).filter(|_| delivery == Delivery::Link);
        if let Some(ms) = late {
            s.late_ms = Some(s.late_ms.map_or(ms, |m| m.max(ms)));
        }
        s.fed = true;
        // (Lost all the same: nobody's report, the clock's finding.)
        let lost = std::mem::take(&mut s.clock.unreported);
        if lost > 0 {
            s.lost.add(LossKind::Unreported, lost);
        }
        drop(s);
        if lost > 0 || late.is_some() {
            let mut m = self.meter.lock().unwrap();
            m.lost.add(LossKind::Unreported, lost);
            if let Some(ms) = late {
                m.late(ms);
            }
        }
    }

    /// `n` samples the radio didn't make, on purpose (a change it halted
    /// for: [`trunk_core`]'s callers say so with the change): fed as
    /// silence, so time goes on, but not counted as lost.
    pub fn quiet(&self, n: u64) {
        let most = n.min((MAX_GAP_S * self.rate_hz) as u64);
        if most == 0 {
            return;
        }
        self.stats.lock().unwrap().clock.samples += most;
        self.engine.push_gap(self.source, most);
    }

    /// Its radio was opened again (a server reconnected to, a radio reopened after an error or taken
    /// back after a release): what it missed is filled in before its next samples ([`Feeder::resume`];
    /// not a stream's, whose server sends it).
    pub fn reopened(&self) {
        self.stats.lock().unwrap().reopened = true;
    }

    /// Before `n` samples handed over at `at_ms`, the first since its radio was opened again: silence
    /// for what it missed, the wall clock since the last samples less what was filled in since
    /// ([`Feeder::idle`]), so its samples go on at the time they were made. Not counted as lost, as a
    /// quiet spell isn't: a network radio's reconnect, before it was quiet for [`Delivery::quiet_ms`],
    /// had none filled in, and its clock was left that far behind the air. (Not before its first
    /// samples: a radio opening isn't a gap, and its clock is anchored to them.)
    fn resume(&self, n: u64, at_ms: f64) {
        let fill = {
            let mut s = self.stats.lock().unwrap();
            // (Taken whether or not samples came before it: one said as a radio that failed to open
            // opens is not a gap before its second block.)
            if !std::mem::take(&mut s.reopened) || !s.clock.live {
                return;
            }
            let Some((last_ms, _)) = s.arrived else { return };
            let missed = ((at_ms - last_ms).max(0.0) / 1000.0 * self.rate_hz) as u64;
            let filled = s.clock.samples - s.clock_at_arrival;
            let fill = missed.saturating_sub(n).saturating_sub(filled).min((MAX_GAP_S * self.rate_hz) as u64);
            s.clock.samples += fill;
            fill
        };
        if fill > 0 {
            self.engine.push_gap(self.source, fill);
        }
    }

    /// `dropped` samples lost: counted, and fed as silence.
    fn gap(&self, dropped: u64) {
        if dropped == 0 {
            return;
        }
        let most = dropped.min((MAX_GAP_S * self.rate_hz) as u64);
        // Of them, the queue's (never more than they are), the rest the driver's: counted together,
        // under one lock, so totals never show half of it.
        let queue = self.queue_lost.swap(0, Ordering::Relaxed).min(dropped);
        let lost = Lost { driver: dropped - queue, queue, unreported: 0 };
        {
            let mut s = self.stats.lock().unwrap();
            s.lost.count(lost);
            s.clock.samples += most;
        }
        self.meter.lock().unwrap().lost.count(lost);
        self.engine.push_gap(self.source, most);
    }

    /// Nothing came for a while (`now_ms`: on `poll`'s clock): once it's been
    /// quiet long enough while running (unplugged, a driver reopening),
    /// silence for the time it sent nothing.
    pub fn idle(&self, now_ms: f64) {
        let n = {
            let mut s = self.stats.lock().unwrap();
            if std::mem::take(&mut s.fed) || s.fed_ms.is_none() {
                // (Not before its first samples: a radio still opening isn't a gap.)
                if s.samples > 0 {
                    s.fed_ms = Some(now_ms);
                }
                return;
            }
            let since = s.fed_ms.unwrap_or(now_ms);
            if s.ended || now_ms - since < s.delivery.quiet_ms() {
                return;
            }
            s.fed_ms = Some(now_ms);
            let n = (((now_ms - since) / 1000.0).min(MAX_GAP_S) * self.rate_hz) as u64;
            s.clock.samples += n;
            n
        };
        self.engine.push_gap(self.source, n);
    }
}

/// A radio system's own clock against the one calls are stamped by
/// ([`Session::radio_clocks`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RadioClock {
    /// The site that said it.
    pub site: String,
    /// The system's time less the recording's, ms: positive when the
    /// recording's clock is behind the system's.
    pub offset_ms: f64,
    /// When it was heard, Unix s.
    pub at_s: f64,
    /// The system vouches for its time (P25's IST clear).
    pub valid: bool,
}

/// Signals found are listened to only while the busiest decoding thread is busy less than this share of the time.
const FIND_LOAD: f64 = 0.6;

pub struct Session {
    cfg: Config,
    engine: Engine,
    /// How many of the frequencies the config lists each source is the
    /// first to reach ([`Config::placement`]): 0, and no voice channel on
    /// it this run, and it isn't needed.
    listed: Vec<usize>,
    /// (Each behind a lock: a source's [`Feeder`] updates it from its thread.)
    stats: Vec<Arc<Mutex<SourceStats>>>,
    /// Each source's decoding thread's time spent decoding ([`Feeder`]: a source fed from a thread of its own).
    busy: Vec<Arc<Busy>>,
    /// The caller's: the browser build decodes every source on one thread, and times it ([`Session::add_busy_ms`]); its
    /// window, and its share of the last one (None: not timed, as natively, where nothing calls it).
    caller: Busy,
    caller_window: Window,
    caller_at_ms: f64,
    caller_pct: Option<f64>,
    /// The busiest thread's share of the last window each was measured in (the load: the status's, and `eng/load`).
    load: f64,
    /// The engine finds signals ([`Session::follow_finding`]).
    finding: bool,
    /// The dashboard's measurements ([`crate::stats`]).
    meas: Stats,
    log: Vec<LogLine>,
    /// Log records not yet handed out.
    records: Vec<Record>,
    /// What the config set to receive on a source that isn't one, left out of this run, and why ([`Session::left_out`]).
    left_out: crate::config::Unreceivable,
    local_offset: LocalOffset,
    start_ms: Option<f64>,
    last_status_ms: f64,
    last_spec_ms: f64,
    /// Build audio frames (skip when nobody is listening).
    pub want_audio: bool,
    /// Capture rules are on: tell them what happens ([`Output::Fact`]).
    pub want_facts: bool,
    /// Each site, as calls number them: its system's number and its name.
    sites: Vec<(u16, String, trunk_core::trunk::SiteId)>,
    /// Each system's recording rules, as calls number them ([`Config::recordings`]).
    recordings: Vec<crate::config::Recording>,
    pub plugin_topics: PluginTopics,
    /// Each system's signal taps, as the engine was last told ([`Session::set_taps`]).
    taps: Vec<TapSet>,
    /// Whether each system's calls keep their vocoder frames, as the engine was last told ([`Self::set_keep_frames`]).
    keep_frames: Vec<bool>,
    /// The tap streams being saved, each with its files' path ([`Output::Tap`]).
    tap_files: std::collections::HashMap<u64, String>,
    /// How the computer's clock is kept ([`trunk_recorder_plugin::ClockState::sync`]), as the
    /// app last saw; none: the operating system doesn't say.
    pub clock_sync: Option<String>,
    /// Wall clock (Unix ms) at the engine's time 0, as at Start: the clock
    /// sources are measured against. What times are given out by is the
    /// engine's ([`Session::correct_wall_clock`]).
    epoch_ms: f64,
    /// The wall clock's correction last applied, ms ([`Session::correct_wall_clock`]).
    wall_correction_ms: f64,
    last_plugin_status_ms: f64,
    last_plugin_totals_ms: f64,
    /// AutoTune scores by source id, as loaded and as last given to save.
    tune: serde_json::Map<String, Value>,
    tune_saved: String,
    /// When what's kept between runs is next due ([`Session::due`]).
    saving: crate::saving::Clock,
    /// Each system's control messages counted at (its time, its air time, the count), for the decode rate.
    rate_at: Vec<(f64, f64, u64)>,
    /// Each site's control channel decode rate as last judged ([`decode_rate`]): what the status
    /// summary and plugins are told (none: not judged yet).
    decode_rates: Vec<Option<f64>>,
    /// Each site's control channel's clock, and when (the caller's clock, ms) it was last seen to
    /// move ([`Session::forget_stopped`]).
    clock_at: Vec<(f64, f64)>,
    next_status_s: f64,
    /// The call sign each frequency of each system (by number) was last heard to say.
    call_signs: std::collections::BTreeMap<(u16, u64), String>,
    /// What the systems shared with the directory have been heard doing, and when to share them.
    share: crate::share::Ledger,
    /// Where each system's talkgroup rows came from, by number, for its shares (a row without one: none).
    tg_origins: std::collections::BTreeMap<SystemId, std::collections::HashMap<u32, trunk_core::trunk::OriginKind>>,
    /// This install's anonymous ID for the directory (the platform keeps it); empty: nothing is shared.
    recorder_id: String,
    /// Given each of the engine's events before the session handles it (`replay` prints them).
    pub watch: Option<EventWatch>,
}

/// Where each of `rows` came from, by talkgroup number (rows without one left out).
fn origins_of(rows: &[trunk_core::trunk::TalkgroupRow]) -> std::collections::HashMap<u32, trunk_core::trunk::OriginKind> {
    rows.iter().filter_map(|r| Some((r.tg.number, r.origin.as_ref()?.kind))).collect()
}

impl Session {
    /// `bandplan`: the band plan saved for a site, by its key
    /// ([`Session::bandplans`], [`bandplan_key`]).
    /// `names`: each system's talkgroups and radio names ([`crate::config::NameLists`]).
    pub fn new(cfg: Config, names: &crate::config::NameLists, epoch_ms: f64, bandplan: &dyn Fn(&str) -> Option<String>, local_offset: LocalOffset) -> Result<Session, String> {
        Session::on(Shared::new(), cfg, names, epoch_ms, bandplan, local_offset)
    }

    /// A session feeding `shared` (the platform's radio registry and monitor, which outlive it), its
    /// calls numbered from `shared`'s sequence, where earlier runs' left off ([`Shared::calls`]).
    pub fn on(shared: Arc<Shared>, mut cfg: Config, names: &crate::config::NameLists, epoch_ms: f64, bandplan: &dyn Fn(&str) -> Option<String>, local_offset: LocalOffset) -> Result<Session, String> {
        // What's set to receive on a source that isn't one is left out, and said; the rest records (#216).
        if let Some(p) = cfg.problem() {
            return Err(p);
        }
        let aside = cfg.set_aside_unreceivable();
        // (A config read is numbered; one built in code may not be.)
        cfg.assign_system_ids();
        let engine = Engine::new(EngineConfig { call_ids: shared.calls.clone(), ..cfg.engine_config(epoch_ms, names) })?;
        let systems = engine.systems();
        let mut sites = Vec::new();
        for (i, (system, s)) in trunk_core::trunk::sites(&systems).enumerate() {
            if let Some(b) = bandplan(&bandplan_key(&systems[system as usize], s)).or_else(|| bandplan(crate::migrate::old_bandplan(s))) {
                engine.load_bandplan(i, &b);
            }
            sites.push((system, s.name.clone(), s.id));
        }
        let n = cfg.sources.len();
        // (A capture played as fast as it can be has no wall clock to keep to.)
        let stats = cfg
            .sources
            .iter()
            .map(|s| {
                let delivery = Delivery::of(s);
                // (A radio over the network: its samples that never come are looked for, as its clock doesn't.)
                let shortfall = (delivery == Delivery::Link).then(Shortfall::default);
                Arc::new(Mutex::new(SourceStats { delivery, clock: ClockFit { live: !matches!(s.kind, SourceKind::File { realtime: false, .. }), shortfall, ..Default::default() }, ..Default::default() }))
            })
            .collect();
        let recordings = cfg.recordings();
        shared.start_finding(&cfg);
        let meas = Stats::new(&cfg, shared, local_offset);
        {
            let mut book = meas.shared().names.lock().unwrap();
            book.set_systems(&systems);
            book.set_rows(&cfg);
        }
        meas.shared().radio.lock().unwrap().set_caps(crate::stats::radio::Caps::of(&cfg.storage));
        let mut session = Session {
            meas,
            listed: cfg.placement().iter().map(|p| p.listed).collect(),
            cfg,
            engine,
            stats,
            busy: (0..n).map(|_| Default::default()).collect(),
            log: Vec::new(),
            records: Vec::new(),
            left_out: Default::default(),
            local_offset,
            caller: Busy::default(),
            caller_window: Window::default(),
            caller_at_ms: 0.0,
            caller_pct: None,
            load: 0.0,
            finding: false,
            start_ms: None,
            last_status_ms: 0.0,
            last_spec_ms: 0.0,
            want_audio: true,
            want_facts: false,
            sites,
            recordings,
            plugin_topics: PluginTopics::default(),
            taps: Vec::new(),
            keep_frames: Vec::new(),
            tap_files: Default::default(),
            clock_sync: None,
            epoch_ms,
            wall_correction_ms: 0.0,
            last_plugin_status_ms: 0.0,
            last_plugin_totals_ms: 0.0,
            tune: Default::default(),
            tune_saved: String::new(),
            saving: Default::default(),
            rate_at: Vec::new(),
            decode_rates: Vec::new(),
            clock_at: Vec::new(),
            next_status_s: STATUS_EVERY_S,
            call_signs: Default::default(),
            share: Default::default(),
            tg_origins: names.iter().map(|(id, n)| (*id, origins_of(&n.talkgroups))).collect(),
            recorder_id: String::new(),
            watch: None,
        };
        session.share = crate::share::Ledger::new(session.cfg.systems.iter());
        if let Some(why) = Some(&aside).filter(|a| !a.is_empty()) {
            session.records.push(Record::text(Level::Error, None, format!("Not started: {why}")));
        }
        session.left_out = aside;
        session.key_sources();
        session.follow_finding();
        Ok(session)
    }

    /// Signals are found while recording, or not, as the config says now ([`Shared::set_finding`]), and
    /// listened to while no thread is busier than [`FIND_LOAD`].
    fn follow_finding(&mut self) {
        let shared = self.meas.shared();
        shared.busy.store(self.load > FIND_LOAD, Ordering::Relaxed);
        let on = shared.finding.load(Ordering::Relaxed);
        if on != self.finding {
            self.finding = on;
            let shared = shared.clone();
            self.engine.find_signals(on.then(|| Arc::new(move |hz| shared.want(hz)) as trunk_core::finder::Wants));
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The sequence its calls are numbered from: its engine's, the [`Shared::calls`] it's on.
    pub fn call_ids(&self) -> trunk_core::trunk::calls::CallIds {
        self.engine.call_ids()
    }

    /// What was left out of this run (set to receive on a source that isn't one), as said while it
    /// records: "Not started: …"; none when nothing was.
    pub fn left_out(&self) -> Option<String> {
        (!self.left_out.is_empty()).then(|| format!("Not started: {}", self.left_out))
    }

    /// The registry and monitor this session feeds.
    pub fn shared(&self) -> Arc<Shared> {
        self.meas.shared().clone()
    }

    /// What the connected interfaces watch: costly outputs are made for these only.
    pub fn set_topics(&mut self, topics: Topics) {
        self.meas.topics = topics;
    }

    /// A system's talkgroups are now `rows` (a list loaded): calls from now on go by them.
    pub fn set_talkgroups(&mut self, system: SystemId, rows: &[trunk_core::trunk::TalkgroupRow]) -> bool {
        let Some(i) = self.index_of(system) else { return false };
        let set = self.engine.set_talkgroups(i, crate::config::talkgroups_of(rows));
        self.meas.shared().names.lock().unwrap().set_systems(&self.engine.systems());
        self.tg_origins.insert(system, origins_of(rows));
        set
    }

    /// One talkgroup of system `system`, as its row is now (none: not one of its talkgroups).
    pub fn set_talkgroup(&mut self, system: SystemId, number: u32, row: Option<trunk_core::trunk::TalkgroupRow>) -> bool {
        let Some(i) = self.index_of(system) else { return false };
        let origins = self.tg_origins.entry(system).or_default();
        // (As the row says: what an edit makes of it is the list's to say, `edit_rows`.)
        match row.as_ref().and_then(|r| r.origin.as_ref()) {
            Some(o) => origins.insert(number, o.kind),
            None => origins.remove(&number),
        };
        let tg = row.map(|r| r.tg);
        self.meas.shared().names.lock().unwrap().set_talkgroup(system, number, tg.clone());
        self.engine.set_talkgroup(i, number, tg)
    }

    /// System `system`'s own names for its radios are now `rows`: calls from now on are named by them.
    /// The sites running, each with the source its control channel is on.
    pub fn sites(&self) -> Vec<trunk_core::trunk::SiteStatus> {
        self.engine.status().sites
    }

    /// Source `i`'s series key, once its radio is known ([`Session::key_sources`]).
    pub fn source_key(&self, i: usize) -> Option<String> {
        self.meas.source_key(i).0.map(str::to_string)
    }

    /// Each source's series key and radio to the stats ([`crate::config::Source::device`],
    /// [`metrics::source_keys`]): at Start (a radio on the network, a capture file and a stream are
    /// known then) and as each radio opens (the serial it opened). A key stays for the run unless
    /// its radio changes: resumed onto another, or another opened that says the same serial (both
    /// then go by their numbers).
    fn key_sources(&mut self) {
        let devices: Vec<_> = self.cfg.sources.iter().zip(&self.stats).map(|(s, st)| s.device(st.lock().unwrap().opened.as_ref().map(|o| o.serial.as_str()))).collect();
        let keys = metrics::source_keys(&self.cfg.sources.iter().zip(&devices).map(|(s, d)| (s.id, d.as_ref().map(Option::as_ref))).collect::<Vec<_>>());
        self.meas.key_sources(keys, devices.into_iter().map(Option::flatten).collect());
    }

    pub fn set_unit_names(&mut self, system: SystemId, rows: &[trunk_core::trunk::UnitNameRow]) -> bool {
        let Some(i) = self.index_of(system) else { return false };
        let set = self.engine.set_unit_names(i, rows);
        self.meas.shared().names.lock().unwrap().set_systems(&self.engine.systems());
        set
    }

    /// The codec tables that don't come with the app, as whoever looks for them finds them
    /// (TETRA's: [`crate::tetra_codec`]): calls whose voice needs them are recorded once they're there.
    pub fn share_codecs(&mut self, codecs: trunk_core::trunk::CodecTables) {
        self.engine.share_codecs(codecs);
    }

    /// Each system's signal taps — those saved to files (the config's) and those plugins
    /// subscribe to — told to the engine when they change: channels opened from then on give them.
    fn set_taps(&mut self) {
        let asked = self.plugin_topics.taps;
        let now: Vec<TapSet> = self.cfg.call_systems().iter().map(|s| self.cfg.recording.saved_taps(s.id).and(asked)).collect();
        if now != self.taps {
            for (i, &set) in now.iter().enumerate() {
                self.engine.set_taps(i as u16, set);
            }
            self.taps = now;
        }
    }

    /// Whether each system's calls keep their vocoder frames for plugins, told to the engine when
    /// it changes: calls begun from then on do.
    fn set_keep_frames(&mut self) {
        let now: Vec<bool> = self.cfg.call_systems().iter().map(|s| self.plugin_topics.frames.contains(&s.id)).collect();
        if now != self.keep_frames {
            for (i, &on) in now.iter().enumerate() {
                self.engine.keep_frames(i as u16, on);
            }
            self.keep_frames = now;
        }
    }

    /// The encryption keys of system `system` (trunked or
    /// conventional): voice channels opened from now on decrypt with them.
    pub fn set_keys(&mut self, system: SystemId, keys: Option<std::sync::Arc<trunk_core::p25::crypt::Keyring>>) -> bool {
        self.index_of(system).is_some_and(|i| self.engine.set_keys(i, keys))
    }

    /// A radio's talker alias on system `system`.
    pub fn unit_alias(&self, system: SystemId, unit: u32) -> Option<String> {
        self.engine.unit_alias(self.index_of(system)?, unit)
    }


    /// A radio's samples from `source`, in any format; as [`Feeder::push_iq`].
    pub fn push_iq<'a>(&mut self, source: usize, s: impl Into<IqSlice<'a>>, dropped: u64, at_ms: f64) {
        self.feed_of(source).push_iq(s, dropped, at_ms);
    }

    /// A capture's bytes from `source` in its `format`; as [`Feeder::push_bytes`].
    pub fn push_bytes(&mut self, source: usize, format: SampleFormat, bytes: &[u8], dropped: u64, at_ms: f64) {
        self.feed_of(source).push_bytes(format, bytes, dropped, at_ms);
    }

    fn feed_of(&self, source: usize) -> Feeder {
        Feeder {
            source,
            engine: self.engine.clone(),
            stats: self.stats[source].clone(),
            meter: self.meas.meter_handle(source),
            rate_hz: self.engine.sources()[source].rate_hz,
            epoch_ms: self.epoch_ms,
            busy: self.busy[source].clone(),
            queue_lost: AtomicU64::new(0),
        }
    }

    /// Source `source` fed from a thread of its own: push its samples there
    /// ([`Feeder::push_iq`]), each source's decoding on its own core. The
    /// session no longer fills in its quiet spells ([`Feeder::idle`] does).
    pub fn feeder(&mut self, source: usize) -> Feeder {
        self.stats[source].lock().unwrap().threaded = true;
        self.feed_of(source)
    }

    /// Fill in for sources that went quiet while running (unplugged, a
    /// driver reopening): silence for the time they've sent nothing.
    fn fill_quiet(&mut self, now_ms: f64) {
        for i in 0..self.stats.len() {
            if !self.stats[i].lock().unwrap().threaded {
                self.feed_of(i).idle(now_ms);
            }
        }
    }

    /// Set each live source's clock offset ([`ClockFit`]).
    fn steer_clocks(&mut self) {
        // (Samples it finds lost are counted as unreported, and told in the minute's summary: [`Session::sum_up_minutes`].)
        for i in 0..self.stats.len() {
            let rate = self.engine.sources()[i].rate_hz;
            let steered = self.stats[i].lock().unwrap().clock.steer(rate);
            let Some((offset, step)) = steered else { continue };
            if step {
                let moved = offset - self.engine.clock_offset(i);
                self.records.push(Record::text(Level::Info, None, format!("{}: clock re-anchored to the wall clock ({:+.3} s)", self.cfg.sources[i].title(i), moved)));
            }
            self.engine.set_clock_offset(i, offset);
        }
    }

    /// Each source down ([`Down`]) that sends samples again is back: the log says so, and how long after
    /// it first failed (`start_ms`: the first poll, for one that failed before it).
    fn say_back(&mut self, now_ms: f64, start_ms: f64) {
        for i in 0..self.stats.len() {
            let down = {
                let mut s = self.stats[i].lock().unwrap();
                match s.down {
                    Some(d) if s.samples != d.samples => s.down.take().unwrap(),
                    _ => continue,
                }
            };
            // (None before: it had failed from the start.)
            let again = if down.samples > 0 { "again " } else { "" };
            let since_ms = if down.since_s > 0.0 { down.since_s * 1000.0 } else { start_ms };
            let after = crate::log::span(Duration::from_secs_f64((now_ms - since_ms).max(0.0) / 1000.0));
            self.records.push(Record::text(Level::Info, None, format!("{}: connected {again}after {after}", self.source_title(i))));
        }
    }

    /// Once a minute, each live source's losses by where and how its decoding kept up, in the log
    /// when there's something to say ([`minute_summary`]): its losses to now, and the windows that
    /// closed in it (each window is the status's, whole: one under way goes in the next minute).
    fn sum_up_minutes(&mut self, now_ms: f64) {
        for i in 0..self.stats.len() {
            let rate = self.engine.sources()[i].rate_hz;
            let said = {
                let mut s = self.stats[i].lock().unwrap();
                if !s.clock.live || s.minute.is_some_and(|m| now_ms - m.at_ms < MINUTE_MS) {
                    continue;
                }
                let lost = s.lost;
                let late = s.late_ms.take();
                let Some(m) = s.minute.replace(Minute { at_ms: now_ms, lost, reading: Reading::default() }) else { continue };
                minute_summary(&self.cfg.sources[i].title(i), rate, lost.since(m.lost), m.reading.decoding_pct(), m.reading.queue_pct(s.room), m.reading.peak.waited_ms, late)
            };
            if let Some((level, text)) = said {
                self.records.push(Record::text(level, None, text));
            }
        }
    }

    /// Time spent decoding on the caller's thread (the browser build's one thread), measured by the caller.
    pub fn add_busy_ms(&mut self, ms: f64) {
        self.caller.add(Duration::from_secs_f64(ms.max(0.0) / 1000.0));
    }

    /// Source `source` failed with `error`; `retry`: it's tried again this long after (none: it isn't). It's
    /// down until its samples come again ([`Down`]).
    pub fn source_error(&mut self, source: usize, error: &str, retry: Option<Duration>) {
        self.meas.meter(source).errors += 1;
        let now_s = self.meas.now();
        let retry_s = retry.map(|r| now_s + r.as_secs_f64());
        {
            let mut s = self.stats[source].lock().unwrap();
            s.errors += 1;
            s.last_error = Some(error.to_string());
            s.last_error_s = now_s;
            let samples = s.samples;
            let since_s = s.down.map_or(now_s, |d| d.since_s);
            s.down = Some(Down { since_s, samples, retry_s });
        }
        // (The log says when it's tried again; its status has the time, its error and problem the error alone.)
        let then = retry.map_or(String::new(), |r| format!("; trying again in {}", crate::log::span(r)));
        let text = format!("{}: {error}{then}", self.source_title(source));
        self.log.push(LogLine { time_s: self.engine.status().now_s, kind: "error".into(), text: text.clone(), ..Default::default() });
        self.records.push(Record::text(Level::Error, None, text));
    }

    /// The radio the gain tuner found no better gain for ([`crate::tune::TuneReport::vouches`]): its
    /// samples being small is no problem of its gain.
    pub fn gain_tuned(&mut self, source: Option<trunk_core::trunk::SourceId>) {
        self.meas.set_tuned(source);
    }

    /// What source `source` is called in the log ([`Source::title`](crate::config::Source::title)).
    fn source_title(&self, source: usize) -> String {
        self.cfg.sources.get(source).map_or_else(|| format!("Source {}", source + 1), |s| s.title(source))
    }

    /// Source `source`'s radio released (closed while recording goes on, so it can be swapped or
    /// looked at) or, `released` false, resumed: the status shows it and the log says so. To the
    /// engine it's a radio gone quiet, as an unplugged one is.
    pub fn source_released(&mut self, source: usize, released: bool) {
        let Some(st) = self.stats.get(source) else { return };
        {
            let mut s = st.lock().unwrap();
            s.released = released;
            // (Taken back: "resumed" is what's said.)
            s.down = None;
        }
        self.meas.released(source, released);
        let title = self.source_title(source);
        let text = if released { format!("{title}: radio released (Resume opens it again)") } else { format!("{title}: radio resumed") };
        self.records.push(Record::text(Level::Info, None, text));
    }

    /// System `id` switched off (`on` false) while the others record on, or on again: its calls
    /// end and are saved, its control and conventional channels close; on, its sites hunt as at
    /// Start. Its radios stay open (Release lets one go). Err: it isn't part of this recording
    /// (off at Start, or new: the next Start has it), or it couldn't start.
    pub fn set_system_enabled(&mut self, id: SystemId, on: bool) -> Result<(), String> {
        let Some(system) = self.index_of(id) else {
            return Err("it isn't part of this recording: it starts with the next Start".into());
        };
        self.engine.set_system_enabled(system, on)?;
        let name = self.system_name(system).to_string();
        let text = if on { format!("{name}: recording again") } else { format!("{name}: not recording (the others record on)") };
        self.records.push(Record::text(Level::Info, None, text));
        Ok(())
    }

    /// The gain source `source`'s radio is set to, as it opened or changed:
    /// `set` when that isn't the gain `asked` for (the radio's nearest step, or
    /// within its range here), which the log says and the status shows.
    pub fn source_gain(&mut self, source: usize, asked: &str, set: Option<String>) {
        if let Some(set) = &set {
            let text = format!("{}: gain {asked} is set as {set} (the radio's nearest)", self.source_title(source));
            self.records.push(Record::text(Level::Info, None, text));
        }
        if let Some(s) = self.stats.get(source) {
            s.lock().unwrap().gain_set = set;
        }
    }

    /// Source `source` opened `radio`: the log says which when it's another than last time
    /// (the first open, or a different radio after one was swapped), and the status shows it.
    pub fn source_opened(&mut self, source: usize, radio: OpenedRadio) {
        let Some(st) = self.stats.get(source) else { return };
        let mut st = st.lock().unwrap();
        if st.opened.as_ref() == Some(&radio) {
            return;
        }
        let title = self.source_title(source);
        let what = radio.to_string();
        if !what.is_empty() {
            self.records.push(Record::text(Level::Info, None, format!("{title}: opened {what}")));
        }
        st.opened = Some(radio);
        drop(st);
        self.key_sources();
    }

    /// A finite source ran out; true when all have.
    pub fn source_ended(&mut self, source: usize) -> bool {
        self.stats[source].lock().unwrap().ended = true;
        self.stats.iter().all(|s| s.lock().unwrap().ended)
    }

    /// Collect what happened since the last poll; status every 500 ms and
    /// spectra every 150 ms of wall clock. `now_ms`: the wall clock, Unix
    /// ms, on the same clock as [`Session::new`]'s `epoch_ms` and never
    /// jumping (the epoch plus a monotonic clock): sources' clocks are
    /// measured against it.
    pub fn poll(&mut self, now_ms: f64, out: &mut Vec<Output>) {
        let start = *self.start_ms.get_or_insert(now_ms);
        self.steer_clocks();
        self.say_back(now_ms, start);
        self.meas.set_now(now_ms / 1000.0);
        self.fill_quiet(now_ms);
        self.set_taps();
        self.set_keep_frames();
        for ev in self.engine.drain_events() {
            self.handle(ev, out);
        }
        self.log_rates_and_status(out);
        out.extend(self.records.drain(..).map(Output::Log));
        if now_ms - self.last_spec_ms >= 150.0 {
            self.last_spec_ms = now_ms;
            // Only for sources someone has a waterfall open on.
            for (i, s) in self.engine.sources().iter().enumerate() {
                let topic = format!("spectrum:{i}");
                if !self.meas.topics.has(&topic) {
                    continue;
                }
                let bins: Vec<f32> = self.engine.spectrum(i, 512).iter().map(|v| (v * 10.0).round() / 10.0).collect();
                out.push(Output::Topic { topic, msg: ToClient::Spectrum { source: i, center_hz: s.center_hz, rate_hz: s.rate_hz, bins } });
            }
        }
        {
            let load = self.load;
            let (cfg, sites, engine, stats) = (&self.cfg, &self.sites, &self.engine, &self.stats);
            let names = |system: u16, site: Option<u16>| {
                (cfg.short_name_of(system).unwrap_or("conv").to_string(), site.and_then(|s| sites.get(s as usize)).map_or(String::new(), |s| s.1.clone()))
            };
            let facts = || source_facts(cfg, engine, stats, now_ms / 1000.0);
            let share = &self.share;
            let updates = || share.problems(cfg.systems.iter().map(|s| (s.id, s.short_name.as_str())));
            self.meas.tick(now_ms, load, engine, &names, decode_sites, &facts, &updates, out);
        }
        if now_ms - self.last_status_ms >= 500.0 {
            self.last_status_ms = now_ms;
            let at = Instant::now();
            for (i, s) in self.stats.iter().enumerate() {
                let mut s = s.lock().unwrap();
                let Some((arrived, n)) = s.arrived else { continue };
                // Quiet since its last buffer: measured to now, so the rate falls.
                let t = if now_ms - arrived > s.delivery.quiet_ms() { now_ms } else { arrived };
                if s.rate_marks.back().is_some_and(|&(t0, _)| t - t0 < RATE_WINDOW_MS) {
                    continue;
                }
                // Its decoding over the window (its own thread's busy time, by the clock: filling in for lost
                // samples is work too; its queue at its fullest and the longest wait), into the minute's.
                let busy = s.threaded.then_some(&*self.busy[i]);
                if s.rate_marks.is_empty() {
                    s.window.open(busy, at);
                } else {
                    let reading = s.window.close(busy, at);
                    s.reading = Some(reading);
                    if let Some(m) = &mut s.minute {
                        m.reading.add(reading);
                    }
                }
                s.mark_rate(t, n);
            }
            // The caller's thread (the browser build's), over the same windows, once it has timed any work.
            if now_ms - self.caller_at_ms >= RATE_WINDOW_MS {
                self.caller_at_ms = now_ms;
                let timed = (!self.caller.total_at(at).is_zero()).then_some(&self.caller);
                self.caller_pct = self.caller_window.close(timed, at).decoding_pct();
            }
            // Each thread's last window, whichever closed now (theirs close at times of their own).
            let busiest = self.stats.iter().map(|s| s.lock().unwrap().reading.and_then(Reading::decoding_pct)).fold(self.caller_pct, most);
            if let Some(p) = busiest {
                self.load = p / 100.0;
            }
            self.follow_finding();
            // (Once its windows have closed, so a minute's summary has the one that ended with it.)
            self.sum_up_minutes(now_ms);
            out.extend(self.records.drain(..).map(Output::Log));
            self.flush_log(out);
            out.extend(self.meas.shared().changed_lists().map(Output::Message));
            if self.plugin_topics.status && now_ms - self.last_plugin_status_ms >= 5000.0 {
                self.last_plugin_status_ms = now_ms;
                self.forget_stopped(now_ms);
                out.push(Output::Plugin(HostMessage::Status(self.plugin_status())));
            }
            if self.plugin_topics.totals && now_ms - self.last_plugin_totals_ms >= TOTALS_EVERY_MS {
                self.last_plugin_totals_ms = now_ms;
                out.push(Output::Plugin(HostMessage::Totals(self.plugin_totals(start / 1000.0))));
            }
            self.poll_share(now_ms, out);
            out.push(Output::Message(self.status_message(self.load)));
        }
    }

    /// End of recording: release held frames, end every call; its problems end.
    pub fn finish(&mut self, out: &mut Vec<Output>) {
        self.engine.finish();
        for ev in self.engine.drain_events() {
            self.handle(ev, out);
        }
        self.meas.stop(&self.engine, out);
        self.meas.shared().busy.store(false, Ordering::Relaxed);
        self.flush(out);
    }

    /// What the session has to log and say to the log's watchers, now.
    pub fn flush(&mut self, out: &mut Vec<Output>) {
        out.extend(self.records.drain(..).map(Output::Log));
        self.flush_log(out);
    }

    /// Preload each system's talker aliases: `units` gives the CSV saved
    /// for a system ([`Saved::Units`]).
    pub fn load_units(&mut self, units: &dyn Fn(SystemId) -> Option<String>) {
        for (i, id) in self.ids().into_iter().enumerate() {
            if let Some(csv) = units(id) {
                self.engine.load_units(i as u16, &csv);
                self.meas.shared().names.lock().unwrap().set_units(id, &csv);
            }
        }
    }

    /// Forget the talker aliases of system `system` (none: every system's),
    /// as deleted from the store: none is saved again unless heard again.
    pub fn forget_units(&mut self, system: Option<SystemId>) {
        let mut book = self.meas.shared().names.lock().unwrap();
        for (i, id) in self.ids().into_iter().enumerate().filter(|(_, id)| system.is_none_or(|s| s == *id)) {
            self.engine.load_units(i as u16, "");
            book.set_units(id, "");
        }
    }

    /// (system, talker alias CSV) of each system that learned an alias
    /// since the last call, to save; the names the dashboard shows take them.
    fn units_changed(&mut self) -> Vec<(SystemId, String)> {
        let changed: Vec<(SystemId, String)> = self.engine.units_changed().into_iter().map(|(i, csv)| (self.system_id(i), csv)).collect();
        let mut book = self.meas.shared().names.lock().unwrap();
        for (id, csv) in &changed {
            book.set_units(*id, csv);
        }
        changed
    }

    /// Start each AutoTune source from the score an earlier run kept (what
    /// [`Saved::Tune`] gave), shifted by any change to its ppm since.
    pub fn load_tune(&mut self, json: &str) {
        self.tune = serde_json::from_str(json).unwrap_or_default();
        self.tune_saved = serde_json::to_string_pretty(&self.tune).unwrap_or_default();
        for (i, c) in self.cfg.sources.iter().enumerate() {
            let v = self.tune.get(&c.id.to_string());
            let (e, at) = (v.and_then(|v| v["errorPpm"].as_f64()), v.and_then(|v| v["atPpm"].as_f64()));
            if let (true, Some(e), Some(at)) = (c.auto_tune, e, at) {
                self.engine.seed_tune(i, e + (c.ppm - at));
            }
        }
    }

    /// Each source's AutoTune score, to keep for the next run, as JSON
    /// `{id: {errorPpm, atPpm}}` (`atPpm`: the ppm set then), when it
    /// changed since the last call. Sources not measured keep what was loaded.
    fn tune_unsaved(&mut self) -> Option<String> {
        let st = self.engine.status();
        for (c, t) in self.cfg.sources.iter().zip(&st.sources) {
            if let Some(e) = t.error_ppm {
                self.tune.insert(c.id.to_string(), json!({ "errorPpm": (e * 100.0).round() / 100.0, "atPpm": c.ppm }));
            }
        }
        let text = serde_json::to_string_pretty(&self.tune).unwrap_or_default();
        (text != self.tune_saved && !self.tune.is_empty()).then(|| {
            self.tune_saved = text.clone();
            text
        })
    }

    /// What's kept between runs that is due to be written now ([`crate::saving`]
    /// says when each is); `all`: everything that changed (the recording's end).
    pub fn due(&mut self, now_ms: f64, all: bool) -> Vec<Saved> {
        let due = self.saving.tick(now_ms, all);
        let mut out = Vec::new();
        if due.soon {
            out.extend(self.units_changed().into_iter().map(|(system, csv)| Saved::Units { system, csv }));
            out.extend(self.share.unsaved().map(Saved::Sharing));
            for (key, plan) in self.bandplans() {
                if !plan.is_empty() && self.saving.plans.get(&key) != Some(&plan) {
                    self.saving.plans.insert(key.clone(), plan.clone());
                    out.push(Saved::Bandplan { key, plan });
                }
            }
        }
        if due.minute {
            out.extend(self.meas.shared().unsaved_lists());
            out.extend(self.tune_unsaved().map(Saved::Tune));
        }
        if due.registry {
            // (What hasn't been heard for the caps' days goes now, and is saved as gone.)
            let mut radio = self.meas.shared().radio.lock().unwrap();
            radio.expire((now_ms / 1000.0) as i64);
            let changes = radio.take_changes();
            drop(radio);
            out.extend(changes.into_iter().map(|(system, changes)| Saved::Registry { system, changes: Box::new(changes) }));
        }
        out
    }

    /// Write the radio registry every `ms` rather than [`crate::saving::REGISTRY_MS`]
    /// (the browser: a tab can be closed without the recording's end).
    pub fn save_registry_every(&mut self, ms: f64) {
        self.saving.registry_every_ms = Some(ms);
    }

    /// The voice channels' tapes finished since last asked.
    pub fn take_voice_tapes(&self) -> Vec<trunk_core::trunk::tape::VoiceTape> {
        self.engine.take_voice_tapes()
    }

    /// What the control channels have received lately.
    pub fn control_tapes(&self) -> Vec<trunk_core::trunk::tape::ControlTape> {
        self.engine.control_tapes()
    }

    /// Tape channels from now on, or stop.
    pub fn keep_tapes(&self, on: bool) {
        self.engine.keep_tapes(on);
    }

    /// How each source has done this run.
    pub fn source_counts(&self) -> Vec<SourceCounts> {
        self.stats
            .iter()
            .map(|s| {
                let s = s.lock().unwrap();
                SourceCounts { samples: s.samples, dropped: s.lost.total(), errors: s.errors, rate_measured: s.rate_measured, gain_set: s.gain_set.clone(), opened: s.opened.clone() }
            })
            .collect()
    }

    /// The engine's status, and each site's band plan in site order.
    pub fn status_and_bandplans(&self) -> (trunk_core::trunk::Status, Vec<String>) {
        (self.engine.status(), self.bandplans().into_iter().map(|b| b.1).collect())
    }

    /// Each site's (band plan key, band plan), to keep for the next run.
    fn bandplans(&self) -> Vec<(String, String)> {
        let systems = self.engine.systems();
        trunk_core::trunk::sites(&systems).enumerate().map(|(i, (system, s))| (bandplan_key(&systems[system as usize], s), self.engine.bandplan(i))).collect()
    }

    /// A system's short name (a call's `system`).
    /// The install's ID for the directory: sharing starts once there is one.
    pub fn set_recorder(&mut self, id: &str) {
        self.recorder_id = id.to_string();
    }

    /// Share first after `ms` of decoding, not 5 minutes (testing against a short capture).
    pub fn share_after(&mut self, ms: f64) {
        self.share.first_after(ms);
    }

    /// A system's config changed while recording: what sharing uses of it ([`crate::share::sync`]).
    pub fn set_share(&mut self, sys: &crate::config::System) {
        self.share.set(sys);
        if let Some(c) = self.cfg.systems.iter_mut().find(|s| s.short_name == sys.short_name) {
            crate::share::sync(c, sys);
        }
    }

    /// The user asked for system `id`'s share, which failed, to be tried again now.
    pub fn share_now(&mut self, id: SystemId) {
        let name = self.short_name(id).to_string();
        self.share.now(&name);
    }

    /// How system `short_name`'s share went.
    pub fn share_done(&mut self, short_name: &str, now_ms: f64, result: Result<Option<crate::share::Linked>, String>) {
        self.share.done(short_name, now_ms, result);
    }

    /// What sharing did before (what [`Saved::Sharing`] gave, kept as `sharing.json` beside the config).
    pub fn load_sharing(&mut self, json: &str) {
        self.share.load(json);
    }

    /// Each shared system: decoded now? due? its share, then.
    fn poll_share(&mut self, now_ms: f64, out: &mut Vec<Output>) {
        if self.recorder_id.is_empty() {
            return;
        }
        let st = self.engine.status();
        let systems = self.engine.systems();
        let shared: Vec<crate::config::System> = self.cfg.systems.iter().filter(|s| self.share.shares(&s.short_name)).cloned().collect();
        for sys in &shared {
            let sites: Vec<&trunk_core::trunk::SiteStatus> = st.sites.iter().filter(|y| y.short_name == sys.short_name).collect();
            if sites.iter().any(|y| y.good > 0 && y.mismatch.is_none()) {
                self.share.decoding(&sys.short_name, now_ms);
            }
            if !self.share.due(&sys.short_name, now_ms) {
                continue;
            }
            let Some(ev) = self.share.evidence(&sys.short_name) else { continue };
            let tgs = systems.iter().find(|y| y.short_name == sys.short_name).map(|y| &y.talkgroups);
            let origins = self.tg_origins.get(&sys.id);
            let origin = |n: u32| origins.and_then(|o| o.get(&n).copied());
            if let Some((observation, site_names)) = crate::share::observation(&self.recorder_id, concat!("trunk-pro/", env!("CARGO_PKG_VERSION")), sys, &sites, ev, tgs, &origin) {
                out.push(Output::Share { short_name: sys.short_name.clone(), observation, site_names });
            }
        }
        for o in out.iter() {
            if let Output::Share { short_name, .. } = o {
                self.share.sent(short_name);
            }
        }
    }

    fn system_name(&self, system: u16) -> &str {
        self.cfg.short_name_of(system).unwrap_or("conv")
    }

    /// The id of system `system` (a call's), as this run's config has it.
    pub fn system_id(&self, system: u16) -> SystemId {
        self.cfg.call_systems().get(system as usize).map_or_else(Default::default, |s| s.id)
    }

    /// System `id`'s short name, as this run's config has it ("": not one of the run's).
    pub fn short_name(&self, id: SystemId) -> &str {
        self.index_of(id).map_or("", |i| self.system_name(i))
    }

    /// The number calls of system `id` carry this run (none: not one of the run's).
    pub fn index_of(&self, id: SystemId) -> Option<u16> {
        self.cfg.call_systems().iter().find(|s| s.id == id).map(|s| s.index)
    }

    /// Each system's id, as calls number them.
    fn ids(&self) -> Vec<SystemId> {
        self.cfg.call_systems().iter().map(|s| s.id).collect()
    }

    /// The system of site `site` (a call's `site`).
    fn system_of(&self, site: u16) -> u16 {
        self.sites.get(site as usize).map_or(0, |s| s.0)
    }

    /// Site `site`'s name (empty: none, a conventional call's).
    fn site_name(&self, site: Option<u16>) -> String {
        site.and_then(|s| self.sites.get(s as usize)).map_or(String::new(), |s| s.1.clone())
    }

    /// Site `site`'s id when its system has several sites: the registry keeps where a talkgroup,
    /// a radio and a frequency were heard only then (a system of one site keeps nothing more), and only while
    /// the storage settings keep it ([`crate::config::StorageSettings::keeps_sites`]).
    fn sited(&self, site: Option<u16>) -> Option<trunk_core::trunk::SiteId> {
        let s = self.sites.get(site? as usize)?;
        (self.cfg.storage.keeps_sites() && s.2 .0 != 0 && self.sites.iter().filter(|x| x.0 == s.0).nth(1).is_some()).then_some(s.2)
    }

    /// Site `site`'s id, as plugins know it (0: none).
    fn site_id(&self, site: Option<u16>) -> u32 {
        site.and_then(|s| self.sites.get(s as usize)).map_or(0, |s| s.2 .0)
    }

    /// What a log line about system `system` (its site `site`) is about: its ids, and how the log
    /// names it, "dcfd", or "dcfd/south".
    fn log_system(&self, system: u16, site: Option<u16>) -> LogSystem {
        let label = trunk_core::trunk::SiteKey { system: self.system_name(system), site: &self.site_name(site) }.to_string();
        LogSystem { id: self.system_id(system), site: trunk_core::trunk::SiteId(self.site_id(site)), label }
    }

    /// The talkgroups patched with call `c`'s, named (its own aside: the call names that one),
    /// as the interface's calls and plugins' events both list them.
    fn patched(&self, c: &Call) -> Vec<TalkgroupName> {
        named(&self.meas.shared().names.lock().unwrap(), self.system_id(c.system), c.patched_talkgroups.iter().copied().filter(|&t| t != c.talkgroup))
    }

    /// Talkgroup `tg`'s name in system `system` ([`NameBook::tg`]; "": none), as plugins' events give it (`alpha_tag`).
    /// (Where there's a call, its own name: a conventional row names its calls more closely than a number can.)
    fn alpha_tag(&self, system: u16, tg: u32) -> String {
        self.meas.shared().names.lock().unwrap().alpha_tag(self.system_id(system), tg)
    }

    /// Radio `unit`'s name ("": none), as a call's JSON gives it (`tag`): by
    /// the rule [`NameBook::unit`] names it by, on the engine's aliases (an
    /// alias heard is the engine's at once, the book's when next saved).
    fn unit_tag(&self, system: u16, unit: u32) -> String {
        self.engine.unit_name(system, unit).unwrap_or_default()
    }

    /// Unix seconds of engine time `s`.
    fn wall(&self, s: f64) -> f64 {
        self.wall_of(s, s)
    }

    /// Unix seconds of engine time `s`, a time of a call begun at
    /// `start_s`: by the epoch it began under, as its record is.
    fn wall_of(&self, s: f64, start_s: f64) -> f64 {
        (self.engine.wall_epoch_at(start_s) + s * 1000.0) / 1000.0
    }

    /// The host's wall clock now reads `correction_ms` more than the clock
    /// `poll` is given (the epoch at Start carried on by a monotonic clock):
    /// a time service corrected it, or the monotonic clock runs at its
    /// crystal's rate (macOS's). Times given out from now on — calls begun
    /// from now, units, status — are by the corrected clock; calls up keep
    /// the epoch they began under. The engine's own time, and the sources'
    /// clocks, are untouched. A capture played as fast as it can be has no
    /// wall clock to keep to: ignored. True when it moved.
    pub fn correct_wall_clock(&mut self, correction_ms: f64) -> bool {
        if !correction_ms.is_finite() || self.cfg.sources.iter().any(|s| matches!(s.kind, SourceKind::File { realtime: false, .. })) {
            return false;
        }
        if !self.engine.set_wall_epoch(self.epoch_ms + correction_ms) {
            return false;
        }
        let moved = correction_ms - std::mem::replace(&mut self.wall_correction_ms, correction_ms);
        // (Drift moves it a ms at a time; a step is worth saying.)
        if moved.abs() >= STEP_TOLD_MS {
            self.records.push(Record::text(Level::Info, None, format!("The wall clock moved {:+.3} s: times are by it from now on", moved / 1000.0)));
        }
        true
    }

    /// Why the engine stopped following its sources, if it did ([`Engine::broken`]): recording
    /// must start afresh.
    pub fn broken(&self) -> Option<String> {
        self.engine.broken()
    }

    /// The radio systems' own clocks (P25's SYNC_BCST, on Phase 2 systems)
    /// against the clock calls are stamped by: each site's latest. None from
    /// a capture: it carries its own day's.
    pub fn radio_clocks(&self) -> Vec<RadioClock> {
        self.engine.status().sites.iter().filter_map(|y| self.radio_clock(y)).collect()
    }

    /// Site `y`'s radio clock ([`Session::radio_clocks`]).
    fn radio_clock(&self, y: &trunk_core::trunk::SiteStatus) -> Option<RadioClock> {
        let (t, system_ms, valid) = y.system_time.filter(|_| !self.cfg.sources.iter().any(|s| matches!(s.kind, SourceKind::File { .. })))?;
        let at_s = self.wall(t);
        Some(RadioClock { site: y.site_name.clone(), offset_ms: system_ms as f64 - at_s * 1000.0, at_s, valid })
    }

    /// The log header for a call.
    fn call_tag(c: &Call) -> CallTag {
        CallTag {
            num: c.id as u64,
            talkgroup: c.talkgroup,
            tag: c.talkgroup_info.as_ref().map_or(String::new(), |t| t.alpha_tag.clone()),
            encrypted: c.encrypted,
            freq_hz: c.freq_hz as f64,
            ota: c.talkgroup_ota,
        }
    }

    fn call_record(&self, level: Level, c: &Call, body: Body) -> Record {
        Record { level, system: Some(self.log_system(c.system, c.site)), call: Some(Self::call_tag(c)), body }
    }

    /// Trunk Recorder's control channel decode rate check, and its status summary.
    fn log_rates_and_status(&mut self, _out: &mut [Output]) {
        let st = self.engine.status();
        let warn = self.cfg.log.control_warn_rate_per_s;
        self.rate_at.resize(self.sites.len(), (f64::NAN, 0.0, 0));
        self.decode_rates.resize(self.sites.len(), None);
        for y in &st.sites {
            let Some((per_s, count)) = decode_rate(&mut self.rate_at[y.site as usize], y) else { continue };
            self.decode_rates[y.site as usize] = Some(per_s);
            let level = if per_s < warn { Level::Error } else if warn == -1.0 { Level::Info } else { continue };
            let body = Body::DecodeRate { freq_hz: y.control_channel_hz.map(|f| f as f64), per_s, count };
            self.records.push(Record { level, system: Some(self.log_system(y.system, Some(y.site))), call: None, body });
        }
        if st.now_s < self.next_status_s {
            return;
        }
        self.next_status_s = st.now_s + STATUS_EVERY_S;
        let calls = self.engine.active_calls();
        self.records.push(Record::text(Level::Info, None, format!("Active Calls: {}", calls.len())));
        for c in &calls {
            let state = if c.recording { CallState::Recording } else { CallState::Monitoring(c.reason) };
            let r = self.call_record(Level::Info, c, Body::State { elapsed_s: (st.now_s - c.start_s).max(0.0), state });
            self.records.push(r);
        }
        self.records.push(Record::text(Level::Info, None, format!("Recorders: {} recording, {} channels open", st.recording, st.channels_open)));
        self.records.push(Record::text(Level::Info, None, "Control Channel Decode Rates:"));
        for y in &st.sites {
            let freq = y.control_channel_hz.map_or("-".to_string(), |f| self.cfg.log.format().freq(f as f64));
            let rate = self.decode_rate_of(y.site);
            self.records.push(Record::text(Level::Info, Some(self.log_system(y.system, Some(y.site))), format!("{freq}\t{rate:.1} msg/sec")));
        }
    }

    fn call_info(&self, c: &Call) -> CallInfo {
        CallInfo {
            id: c.id,
            system: c.system,
            system_id: self.system_id(c.system).0,
            short_name: self.system_name(c.system).to_string(),
            site: self.site_name(c.site),
            site_id: self.site_id(c.site),
            talkgroup: c.talkgroup,
            talkgroup_ota: c.talkgroup_ota,
            unit_to_unit: c.unit_to_unit,
            talkgroup_tag: c.talkgroup_info.as_ref().map_or(String::new(), |t| t.alpha_tag.clone()),
            freq_hz: c.freq_hz,
            tdma_slot: c.voice.slot(),
            analog: c.voice.analog(),
            encrypted: c.encrypted,
            algid: c.cipher.map(|k| k.algid),
            key_id: c.cipher.map(|k| k.keyid),
            decrypted: c.decrypted,
            emergency: c.emergency,
            duplex: c.duplex,
            packet: c.mode,
            priority: c.priority,
            recording: c.recording,
            reason: c.reason,
            start_time: self.wall_of(c.start_s, c.start_s),
            units: c.sources.iter().map(|s| s.src).collect(),
            sources: c
                .sources
                .iter()
                .map(|s| {
                    let f = s.flags;
                    trunk_recorder_plugin::CallSource { unit: s.src, tag: self.unit_tag(c.system, s.src), time: self.wall_of(s.time_s, c.start_s), emergency: f.emergency, encrypted: f.encrypted, duplex: f.duplex, packet: f.packet, priority: f.priority }
                })
                .collect(),
            patched_talkgroups: c.patched_talkgroups.clone(),
            patched: self.patched(c),
        }
    }

    fn plugin_status(&self) -> trunk_recorder_plugin::Status {
        let st = self.engine.status();
        let systems = st
            .sites
            .iter()
            .map(|y| PluginSystemStatus { scope: Self::site_scope(y), decode_rate: (self.decode_rate_of(y.site) * 10.0).round() / 10.0, active_calls: y.active_calls as u32, recording: y.recording as u32 })
            .collect();
        // (Its problems are the app's to add: it has the computer's beside the recording's.)
        trunk_recorder_plugin::Status { time: self.wall(st.now_s), systems, problems: Vec::new() }
    }

    /// A site whose control channel's clock has stood still [`CLOCK_STOPPED_MS`] by the caller's
    /// (its radio is unplugged or hung: no samples, so nothing judges it) is decoding nothing: its
    /// last judged rate is forgotten, and it is judged afresh once samples come again. (A quiet
    /// site's clock runs on: its rate stands till it's next on the air.)
    fn forget_stopped(&mut self, now_ms: f64) {
        let st = self.engine.status();
        self.clock_at.resize(self.sites.len(), (f64::NAN, now_ms));
        for y in &st.sites {
            let i = y.site as usize;
            let (seen_s, moved_ms) = self.clock_at[i];
            if y.now_s != seen_s {
                self.clock_at[i] = (y.now_s, now_ms);
            } else if now_ms - moved_ms >= CLOCK_STOPPED_MS {
                if let Some(r) = self.decode_rates.get_mut(i) {
                    *r = None;
                }
                if let Some(at) = self.rate_at.get_mut(i) {
                    at.0 = f64::NAN;
                }
            }
        }
    }

    /// Site `site`'s control channel decode rate as last judged, messages a second on the air (0: not
    /// yet, or its radio has stopped sending: [`Session::forget_stopped`]).
    fn decode_rate_of(&self, site: u16) -> f64 {
        self.decode_rates.get(site as usize).copied().flatten().unwrap_or(0.0)
    }

    /// Which site `y` is, as plugins are told ([`trunk_recorder_plugin::SiteScope`]).
    fn site_scope(y: &trunk_core::trunk::SiteStatus) -> trunk_recorder_plugin::SiteScope {
        trunk_recorder_plugin::SiteScope {
            index: y.system,
            system_id: y.system_id.0,
            short_name: y.short_name.clone(),
            site_name: y.site_name.clone(),
            site_id: y.site_id.0,
            key: y.key.clone(),
            protocol: y.kind,
            control_channel_hz: y.control_channel_hz,
            source: y.source,
            voice_sources: y.voice_sources.clone(),
            symbol_rate: y.symbol_rate,
            identity: y.identity.to_site(),
        }
    }

    /// Every series' running totals for plugins, and which sites, channels and radios they're
    /// of (`since`: when recording started, Unix s).
    fn plugin_totals(&self, since: f64) -> trunk_recorder_plugin::Totals {
        use trunk_recorder_plugin::{ChannelScope, ClockState};
        let sites = self.engine.status().sites.iter().map(Self::site_scope).collect();
        let channels = self
            .engine
            .channels()
            .into_iter()
            .filter_map(|c| {
                let ChannelKind::Conventional(mode) = c.kind else { return None };
                let short_name = self.system_name(c.system).to_string();
                Some(ChannelScope { key: metrics::channel_key(&short_name, c.freq_hz as f64), index: c.system, system_id: self.system_id(c.system).0, short_name, freq_hz: c.freq_hz, mode: mode.as_str().to_string(), names: c.names, access: c.access, source: c.source })
            })
            .collect();
        // (A source whose radio isn't known yet has no series: it isn't one of them.)
        let sources = self
            .cfg
            .sources
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some(s.scope(i, self.source_key(i)?)))
            .collect();
        // The recorder's clock less the systems': the latest any site said.
        let system_offset_ms = self.radio_clocks().into_iter().filter(|c| c.valid).max_by(|a, b| a.at_s.total_cmp(&b.at_s)).map(|c| -c.offset_ms);
        let clock = (self.clock_sync.is_some() || system_offset_ms.is_some()).then(|| ClockState { sync: self.clock_sync.clone(), system_offset_ms });
        trunk_recorder_plugin::Totals { time: self.meas.now(), since, series: self.meas.totals(), sites, channels, sources, clock }
    }

    /// Each system's lines to those watching it (`log:<shortName>`: its Radio system page's
    /// control channel log), and every line to those watching them all (`log`).
    fn flush_log(&mut self, out: &mut Vec<Output>) {
        if self.log.is_empty() {
            return;
        }
        let lines = std::mem::take(&mut self.log);
        let mut each: std::collections::BTreeMap<&str, Vec<LogLine>> = Default::default();
        for l in &lines {
            if let Some(sys) = l.system.as_deref().filter(|s| self.meas.topics.has(&log_topic(s))) {
                each.entry(sys).or_default().push(l.clone());
            }
        }
        for (sys, lines) in each {
            out.push(Output::Topic { topic: log_topic(sys), msg: ToClient::Log { lines } });
        }
        if self.meas.topics.wants(&Topic::Log) {
            out.push(Output::Topic { topic: Topic::Log.name(), msg: ToClient::Log { lines } });
        }
    }

    /// Radio `unit` did `what` (told by `site`'s control channel; none: heard on a call), at engine
    /// time `time_s`: the one place a unit event is made and sent on. The radio registry and the
    /// monitor's events, the `unit` topic (to interfaces watching it and plugins taking it)
    /// and the browsers' `unitAlias` all have it from here. `talkgroup`: the talkgroup involved, or
    /// for an answer request or a private call the radio called.
    #[allow(clippy::too_many_arguments)]
    fn unit_event(&mut self, system: u16, site: Option<u16>, unit: u32, talkgroup: Option<u32>, emergency: bool, time_s: f64, what: UnitWhat, out: &mut Vec<Output>) {
        let watched = self.meas.topics.wants(&Topic::Unit);
        // (Names are looked up only for those who take them: the registry has no use for them.)
        let named = watched || self.plugin_topics.units;
        let group = talkgroup.filter(|_| !matches!(what, UnitWhat::AnswerRequest | UnitWhat::PrivateCall));
        let e = UnitEvent {
            system,
            system_id: self.system_id(system).0,
            short_name: self.system_name(system).to_string(),
            site: self.site_name(site),
            site_id: self.site_id(site),
            unit,
            tag: if named { self.unit_tag(system, unit) } else { String::new() },
            talkgroup,
            alpha_tag: group.filter(|_| named).map(|tg| self.alpha_tag(system, tg)).unwrap_or_default(),
            emergency,
            time: self.wall(time_s),
            what,
        };
        self.meas.unit(&e, self.sited(site), out);
        if let UnitWhat::Alias { text } = &e.what {
            out.push(Output::Message(ToClient::UnitAlias { system: e.short_name.clone(), unit, alias: text.clone() }));
        }
        if watched {
            out.push(Output::Topic { topic: Topic::Unit.name(), msg: ToClient::UnitEvent { event: e.clone() } });
        }
        if self.plugin_topics.units {
            out.push(Output::Plugin(HostMessage::Unit(e)));
        }
    }

    /// A system's control messages are made log lines only while someone shows them.
    fn logging(&self, system: &str) -> bool {
        self.meas.topics.wants(&Topic::Log) || self.meas.topics.has(&log_topic(system))
    }

    fn handle(&mut self, ev: Event, out: &mut Vec<Output>) {
        if let Some(w) = self.watch.as_mut() {
            w(&ev, &self.engine);
        }
        if let Some(sys) = self.event_system(&ev) {
            let name = self.system_name(sys).to_string();
            let site = match &ev {
                Event::CallStart(c) | Event::CopyEnd(c) => self.sited(c.site),
                Event::Concluded(k) => self.sited(k.call.site),
                _ => None,
            };
            self.meas.observe(&ev, self.system_id(sys), &name, site, &self.engine, out);
        }
        match ev {
            Event::Found(h) => {
                let ms = self.wall(self.engine.status().now_s) * 1000.0;
                self.meas.shared().found_signal(&h, ms);
            }
            Event::Message { site, msg: m } => {
                self.meas.shared().told_of(m.freq_hz);
                let system = self.system_of(site);
                let name = self.system_name(system).to_string();
                if let Some((unit, what)) = m.unit_what() {
                    let talkgroup = Some(m.talkgroup).filter(|&tg| tg != 0 && matches!(what, UnitWhat::Affiliation | UnitWhat::Location | UnitWhat::AnswerRequest | UnitWhat::PrivateCall | UnitWhat::CallAlert | UnitWhat::EmergencyAlarm));
                    self.unit_event(system, Some(site), unit, talkgroup, m.emergency, m.time_s, what, out);
                }
                self.records.push(Record::text(Level::Trace, Some(self.log_system(system, Some(site))), m.meta.clone()));
                if self.logging(&name) {
                    self.log.push(LogLine { time_s: m.time_s, kind: m.kind.as_str().into(), text: m.meta, site: self.site_name(Some(site)), system: Some(name), ..Default::default() })
                }
            }
            Event::ControlChannel { site, freq_hz } => {
                let system = self.system_of(site);
                let name = self.system_name(system).to_string();
                self.records.push(Record { level: Level::Info, system: Some(self.log_system(system, Some(site))), call: None, body: Body::ControlChannel { freq_hz: freq_hz as f64 } });
                self.log.push(LogLine { kind: "control".into(), text: format!("Control channel {:.5} MHz", freq_hz as f64 / 1e6), site: self.site_name(Some(site)), system: Some(name), ..Default::default() })
            }
            Event::Note { system, site, level, text } => {
                let name = self.system_name(system).to_string();
                if self.want_facts && matches!(level, NoteLevel::Warning) {
                    out.push(Output::Fact { on: "note.warning", facts: json!({ "note": { "system": name, "site": self.site_name(site), "text": text } }) });
                }
                let (level, kind) = match level {
                    NoteLevel::Info => (Level::Info, "note"),
                    NoteLevel::Warning => (Level::Warning, "error"),
                };
                self.records.push(Record::text(level, Some(self.log_system(system, site)), text.clone()));
                self.log.push(LogLine { time_s: self.engine.status().now_s, kind: kind.into(), text, site: self.site_name(site), system: Some(name), ..Default::default() })
            }
            Event::Reset(r) => {
                let name = r.system.map(|s| self.system_name(s).to_string());
                let place = r.system.map(|s| self.log_system(s, r.site));
                self.records.push(Record::text(Level::Warning, place, r.text.clone()));
                self.log.push(LogLine { time_s: self.engine.status().now_s, kind: "error".into(), text: r.text, site: self.site_name(r.site), system: name, ..Default::default() })
            }
            Event::Audio(audio) => {
                if !self.want_audio {
                    return;
                }
                let short_name = self.system_name(audio.system).to_string();
                let voice_listened = self.meas.topics.wants(&Topic::Voice);
                let voice = (self.plugin_topics.voice || voice_listened)
                    .then(|| {
                        let unit_name = if audio.unit != 0 { self.unit_tag(audio.system, audio.unit) } else { String::new() };
                        voice_chunk(self.system_id(audio.system).0, &short_name, &unit_name, &audio)
                    })
                    .flatten();
                out.push(Output::Audio { system: self.system_id(audio.system), short_name, audio, voice, voice_listened });
            }
            Event::Tap { time_s, mut chunk } => {
                let id = self.system_id(chunk.system);
                chunk.system_id = id.0;
                chunk.short_name = self.system_name(chunk.system).to_string();
                chunk.time = self.wall(time_s);
                // Saved from its start, when a row says so (a tap on for a plugin alone isn't): each
                // stream beside its system's calls, named for when and where it began.
                if chunk.first && self.cfg.recording.saved_taps(id).has(chunk.tap) {
                    let start = chunk.time as i64;
                    let base = format!("{start}_{:.0}-tap_{}.{}", chunk.freq_hz, chunk.stream, chunk.tap);
                    self.tap_files.insert(chunk.stream, filename::default_path(&chunk.short_name, &base, start, (self.local_offset)(start)));
                }
                let save = if chunk.last { self.tap_files.remove(&chunk.stream) } else { self.tap_files.get(&chunk.stream).cloned() };
                out.push(Output::Tap { chunk, save });
            }
            Event::ConvSkipped { freq_hz, code } => {
                let ms = self.wall(self.engine.status().now_s) * 1000.0;
                self.meas.shared().heard.lock().unwrap().note(freq_hz, &code, false, ms);
            }
            Event::Concluded(k) => {
                // Trunk Recorder's layout: <shortName>/<year>/<month>/<day>/, local time; or the system's filename format.
                let r = &k.record;
                let offset = (self.local_offset)(r.start_time);
                let rules = self.recordings.get(k.call.system as usize);
                let format = rules.map_or("", |r| r.filename_format.as_str());
                let rel = if format.trim().is_empty() {
                    let path = filename::default_path(&k.short_name, &k.base_name, r.start_time, offset);
                    // A call per transmission: two may begin in the same second on one channel.
                    if rules.is_some_and(|r| !r.conversation_mode) { filename::numbered(&path, r.call_num) } else { path }
                } else {
                    // (A format's tokens are the record's field names.)
                    filename::render(format, &serde_json::to_value(r).unwrap_or_default(), k.call.system, offset)
                };
                let body = Body::Concluded { length_s: k.audio.len() as f64 / 8000.0, signal_db: r.signal, noise_db: r.noise, snr_db: r.snr, clean_pct: r.clean_voice_pct, ended: r.end_reason };
                let r = self.call_record(Level::Info, &k.call, body);
                self.records.push(r);
                out.push(Output::File { rel, wav: trunk_core::wav::encode(&k.audio, 8000), cleaning: k.cleaning, frames: k.frames, record: k.record, call: k.call });
            }
            // Once a run for each frequency and call sign: the platform takes it into the config.
            Event::CallSign { system, freq_hz, call_sign } => {
                let short = self.system_name(system).to_string();
                self.share.call_sign(&short, freq_hz, &call_sign);
                if self.call_signs.get(&(system, freq_hz)) != Some(&call_sign) {
                    self.call_signs.insert((system, freq_hz), call_sign.clone());
                    let name = self.system_name(system).to_string();
                    self.records.push(Record::text(Level::Info, Some(self.log_system(system, None)), format!("{:.4} MHz is call sign {call_sign} (base station ID)", freq_hz as f64 / 1e6)));
                    out.push(Output::CallSign { short_name: name, freq_hz: freq_hz as f64, call_sign });
                }
            }
            Event::TonePattern(t) => {
                let name = self.system_name(t.system).to_string();
                let pattern = trunk_core::trunk::record::tone_pattern(&t.pattern, t.src, t.signals.clone());
                let named = t.signals.iter().map(|s| format!("{name}:{s}")).collect::<Vec<_>>().join(", ");
                // Its talkgroup named as its call is (a conventional channel's by its row).
                let tag = if t.alpha_tag.is_empty() { String::new() } else { format!(" {}", t.alpha_tag) };
                let text = format!("TG {}{tag}: {}{}", t.talkgroup, pattern.text, if named.is_empty() { String::new() } else { format!(" = {named}") });
                self.records.push(Record::text(Level::Info, Some(self.log_system(t.system, t.site)), text.clone()));
                self.log.push(LogLine { time_s: t.time_s, kind: "tonePattern".into(), text, site: self.site_name(t.site), system: Some(name.clone()), ..Default::default() });
                if self.plugin_topics.tone_patterns {
                    let alpha_tag = t.alpha_tag.clone();
                    let time = (self.wall(t.time_s) * 1000.0).round() / 1000.0;
                    let ev = trunk_recorder_plugin::TonePatternEvent { short_name: name, system_id: self.system_id(t.system).0, site: self.site_name(t.site), site_id: self.site_id(t.site), call_num: t.call_id as u64, talkgroup: t.talkgroup, alpha_tag, src_tag: self.unit_tag(t.system, t.src), decrypted: t.decrypted, time, pattern };
                    out.push(Output::Plugin(HostMessage::TonePattern(ev)));
                }
            }
            Event::UnitAlias { system, unit, alias, talkgroup } => {
                let name = self.system_name(system).to_string();
                self.records.push(Record::text(Level::Info, Some(self.log_system(system, None)), format!("Unit {unit} is \"{alias}\" (TG {talkgroup})")));
                self.log.push(LogLine { time_s: self.engine.status().now_s, kind: "alias".into(), text: format!("Unit {unit} is \"{alias}\" (TG {talkgroup})"), system: Some(name), ..Default::default() });
                self.unit_event(system, None, unit, Some(talkgroup).filter(|&tg| tg != 0), false, self.engine.status().now_s, UnitWhat::Alias { text: alias }, out);
            }
            Event::UnitPosition { system, unit, lat, lon, talkgroup } => {
                // (Each transmission may move it: a trace line, as control messages are.)
                let name = self.system_name(system).to_string();
                let text = if talkgroup == 0 { format!("Unit {unit} at {lat:.5}, {lon:.5}") } else { format!("Unit {unit} at {lat:.5}, {lon:.5} (TG {talkgroup})") };
                self.records.push(Record::text(Level::Trace, Some(self.log_system(system, None)), text.clone()));
                if self.logging(&name) {
                    self.log.push(LogLine { time_s: self.engine.status().now_s, kind: "position".into(), text, system: Some(name), ..Default::default() });
                }
                self.unit_event(system, None, unit, Some(talkgroup).filter(|&tg| tg != 0), false, self.engine.status().now_s, UnitWhat::Position { lat, lon }, out);
            }
            Event::Duplicate { call, kept } => {
                let tag = call.talkgroup_info.as_ref().map_or(String::new(), |t| format!(" {}", t.alpha_tag));
                let (kept_at, also_at) = (self.site_name(kept.site), self.site_name(call.site));
                let text = format!("TG {}{tag} was heard on sites {kept_at} and {also_at}: saved {kept_at}'s copy", call.talkgroup);
                self.records.push(Record::text(Level::Info, Some(self.log_system(call.system, call.site)), text.clone()));
                self.log.push(LogLine { time_s: call.start_s, kind: "duplicate".into(), text, system: Some(self.system_name(call.system).to_string()), site: also_at, ..Default::default() });
            }
            Event::CopyStart(c) => {
                let short = self.system_name(c.system).to_string();
                self.share.copy(&short, &c);
                let r = match c.reason {
                    _ if c.recording => {
                        let kind = c.voice.mode().label();
                        let slot = c.voice.slot_shown();
                        self.call_record(Level::Info, &c, Body::Recording { kind, slot })
                    }
                    Some(why) => {
                        let level = match why {
                            NotRecorded::NoSource => Level::Error,
                            NotRecorded::NoRecorder => Level::Warning,
                            _ => Level::Info,
                        };
                        self.call_record(level, &c, Body::NotRecording(why))
                    }
                    None => self.call_record(Level::Debug, &c, Body::Text("Following (not recorded)".into())),
                };
                self.records.push(r);
            }
            Event::CopyEnd(_) => {}
            Event::CallStart(c) => {
                let short = self.system_name(c.system).to_string();
                self.share.call(&short, c.talkgroup);
                if self.plugin_topics.calls {
                    out.push(Output::Plugin(HostMessage::CallStart(self.call_info(&c))));
                }
            }
            Event::NotSaved(u) => self.lost(LostCall { call: u.call, record: u.record, why: u.why, detail: None, frames: Some((u.frames, u.bad_frames)) }, out),
            Event::CallEnd(c) => {
                if self.plugin_topics.calls {
                    out.push(Output::Plugin(HostMessage::CallEnd(self.call_info(&c))));
                }
                // Followed, and never recorded for want of a radio (calls passed over on purpose aren't lost).
                if let Some(why) = c.reason.filter(|r| !c.recording && matches!(r, NotRecorded::NoSource | NotRecorded::NoRecorder)) {
                    out.push(Output::Message(ToClient::CallDropped(DroppedCall::of(&self.unrecorded_record(&c), None, CallLoss::NotRecorded(why), None))));
                }
            }
            Event::CallUpdate(c) => {
                if self.plugin_topics.call_updates {
                    out.push(Output::Plugin(HostMessage::CallUpdate(self.call_info(&c))));
                }
            }
        }
    }

    /// A call lost: recorded, and not kept (the engine's verdict, or the platform's: its files couldn't
    /// be written). The one exit for every such call: capture rules hear it (`call.not_saved`), the log
    /// says it, interfaces are told ([`ToClient::CallDropped`]). (The engine counts it, by site and why:
    /// its own in [`Event::NotSaved`], the platform's by [`Session::lost_by_platform`].)
    fn lost(&mut self, l: LostCall, out: &mut Vec<Output>) {
        let LostCall { call, record, why, detail, frames } = l;
        if self.want_facts {
            let mut facts = CallFacts::from(&record);
            // (On the air, not the audio saved.)
            facts.call_length = (record.stop_time_ms - record.start_time_ms).max(0) as f64 / 1000.0;
            facts.not_saved = why.key().to_string();
            (facts.frames, facts.bad_frames) = frames.unwrap_or_default();
            out.push(Output::Fact { on: "call.not_saved", facts: facts.facts() });
        }
        let r = self.call_record(Level::Info, &call, Body::Dropped(why));
        self.records.push(r);
        let mut d = DroppedCall::of(&record, usize::try_from(record.source_num).ok().and_then(|i| self.cfg.sources.get(i)).map(|s| s.id), CallLoss::NotSaved(why), detail);
        (d.voice_frames, d.bad_frames) = (frames.map(|f| f.0), frames.map(|f| f.1));
        out.push(Output::Message(ToClient::CallDropped(d)));
    }

    /// A call the engine saved, and the platform couldn't keep: counted with the engine's own, then
    /// lost as they are ([`Session::lost`]).
    pub fn lost_by_platform(&mut self, l: LostCall, out: &mut Vec<Output>) {
        self.engine.count_not_saved(&l.call, l.why);
        self.lost(l, out);
    }

    /// A call's audio is on disk (`bytes`, as a WAV), filed at `path` with its record's `call_num`
    /// `call_num`: what a saved call counts, now it is one.
    pub fn saved(&mut self, call: &Call, call_num: u64, path: &str, bytes: u64) {
        if let Some(code) = heard_code(call) {
            self.meas.shared().heard.lock().unwrap().note(call.freq_hz, &code, true, self.wall_of(call.start_s, call.start_s) * 1000.0);
        }
        let name = self.system_name(call.system).to_string();
        self.meas.call_saved(&name, self.system_id(call.system), call_num, path, bytes);
    }

    /// The record a call never recorded has, as far as it goes: what it is, where and when, and no
    /// radio (`source_num` −1). What a lost call says of itself ([`DroppedCall::of`]).
    fn unrecorded_record(&self, c: &Call) -> trunk_recorder_plugin::CallRecord {
        let (site, errors) = (self.site_name(c.site), trunk_core::trunk::frames::FrameErrors::default());
        let info = trunk_core::trunk::record::ConcludeInfo {
            short_name: self.system_name(c.system),
            system_type: self.cfg.call_systems().get(c.system as usize).map_or_else(Default::default, |s| s.kind),
            system_id: self.system_id(c.system),
            site: &site,
            site_id: trunk_core::trunk::SiteId(self.site_id(c.site)),
            epoch_ms_at_zero: self.engine.wall_epoch_at(c.start_s),
            audio_seconds: 0.0,
            errors: &errors,
            sound: Default::default(),
            tones: &[],
            patterns: &[],
            signals: &[],
            on: Default::default(),
            end_s: c.last_update_s,
            units: None,
            unit_tags: None,
            freq_error_hz: 0,
            reception: Default::default(),
            first_s: None,
            call_num: None,
            first_talker: None,
            seams: &[],
        };
        let mut r = trunk_core::trunk::record::call_record(c, &info).0;
        (r.source_num, r.recorder_num) = (-1, -1);
        r
    }

    /// The system an event is counted for in the stats.
    fn event_system(&self, ev: &Event) -> Option<u16> {
        match ev {
            Event::Message { site, .. } => Some(self.system_of(*site)),
            Event::CallStart(c) | Event::CallEnd(c) | Event::CopyEnd(c) => Some(c.system),
            Event::NotSaved(u) => Some(u.call.system),
            Event::Concluded(k) => Some(k.call.system),
            Event::Duplicate { call, .. } => Some(call.system),
            Event::TonePattern(t) => Some(t.system),
            _ => None,
        }
    }

    fn status_message(&self, load: f64) -> ToClient {
        let st = self.engine.status();
        let sources: Vec<Value> = self
            .cfg
            .sources
            .iter()
            .zip(self.engine.sources())
            .zip(&self.stats)
            .enumerate()
            .map(|(i, ((s, sc), ss))| {
                let ss = ss.lock().unwrap();
                let label = s.label();
                let tune = st.sources.get(i).copied().unwrap_or_default();
                // An error long past isn't news (its count stays).
                let recent = ss.last_error.as_ref().filter(|_| ss.last_error_s == 0.0 || self.meas.now() - ss.last_error_s < ERROR_SHOWN_S);
                let (key, device) = self.meas.source_key(i);
                json!({ "index": i, "id": s.id, "label": label, "centerHz": sc.center_hz, "rateHz": sc.rate_hz, "rateMeasured": ss.rate_measured, "gainSet": ss.gain_set,
                        // The radio it opened: which, when it names none (the first found).
                        "opened": ss.opened,
                        // Its series' key and the radio it goes by, once known.
                        "key": key, "device": device,
                        // Its samples lost: in all, and by where (LossKind).
                        "dropped": ss.lost.total(), "lost": ss.lost,
                        // How its decoding kept up over the last window: how busy its thread was, its queue at its fullest, the longest wait.
                        "decodingPct": ss.reading.and_then(Reading::decoding_pct).map(|p| (p * 10.0).round() / 10.0),
                        "queuePct": ss.reading.and_then(|r| r.queue_pct(ss.room)).map(|p| (p * 10.0).round() / 10.0),
                        "waitedMs": ss.reading.filter(|_| ss.room > 0).map(|r| r.peak.waited_ms.round()),
                        "errors": ss.errors, "lastError": recent, "lastErrorS": recent.filter(|_| ss.last_error_s > 0.0).map(|_| ss.last_error_s.round()), "ended": ss.ended,
                        // Down (failed, no samples since): since when, and when it's tried again (none: not, or now).
                        "downS": ss.down.map(|d| d.since_s.round()), "retryS": ss.down.and_then(|d| d.retry_s).filter(|&t| t > self.meas.now()).map(f64::round),
                        "released": ss.released,
                        "errorPpm": tune.error_ppm, "tunePpm": tune.applied_ppm, "tuneSeeded": tune.seeded,
                        // The ppm that removes the error: it was measured against the ppm this run opened the radio with.
                        "ppmApply": tune.error_ppm.map(|e| ppm_removing(s, e)),
                        // The settings it runs with: Setup's may have changed since Start.
                        "settings": s,
                        "voiceChannels": tune.voice_channels,
                        // Nothing listed needs it and no call has used it: it can probably go.
                        "unused": self.listed.get(i) == Some(&0) && tune.voice_channels == 0,
                        "clockPpm": ss.clock.ppm().map(|p| (p * 100.0).round() / 100.0) })
            })
            .collect();
        // Each running site, as its control channel describes it.
        let site_json = |y: &trunk_core::trunk::SiteStatus| {
            json!({
                "index": y.site, "siteId": y.site_id.0, "key": y.key, "name": y.site_name, "nowS": y.now_s, "controlChannelHz": y.control_channel_hz, "source": y.source,
                "identity": identity_json(&y.identity),
                "good": y.good, "bad": y.bad, "modulation": if y.modulation.is_empty() { None } else { Some(y.modulation) },
                "activeCalls": y.active_calls, "recording": y.recording, "callsConcluded": y.calls_concluded,
                "mismatch": y.mismatch,
                "controlElsewhereHz": y.control_elsewhere_hz,
                "adjacent": y.adjacent,
                "callsigns": y.callsigns.iter().map(|(c, hz)| json!({ "callSign": c, "freqHz": if *hz == 0 { None } else { Some(hz) } })).collect::<Vec<_>>(),
                "radioClock": self.radio_clock(y).map(|r| json!({ "offsetMs": (r.offset_ms * 10.0).round() / 10.0, "at": r.at_s.round(), "valid": r.valid })),
            })
        };
        // Each system being recorded (trunked or conventional), its running sites in order.
        let systems: Vec<Value> = st
            .systems
            .iter()
            .map(|v| {
                json!({
                    "index": v.system, "id": self.system_id(v.system).0, "key": metrics::system_key(&v.short_name), "shortName": v.short_name, "share": self.share.status_json(&v.short_name), "enabled": self.engine.system_enabled(v.system),
                    "activeCalls": v.active_calls, "recording": v.recording, "conventionalOpen": v.conventional_open, "callsConcluded": v.calls_concluded,
                    "sites": st.sites.iter().filter(|y| y.system == v.system).map(site_json).collect::<Vec<_>>(),
                })
            })
            .collect();
        let calls = self
            .engine
            .active_calls()
            .iter()
            .map(|c| {
                let mut v = call_view(c, self.system_name(c.system), self.patched(c).iter().map(tg_view).collect());
                let site = self.site_name(c.site);
                if !site.is_empty() {
                    v["site"] = json!(site);
                }
                let twins: Vec<String> = self.engine.twins(c.id).iter().map(|&(_, at)| self.site_name(Some(at))).collect();
                if !twins.is_empty() {
                    v["alsoOn"] = json!(twins);
                }
                v
            })
            .collect();
        let call_systems = self.cfg.call_systems();
        let status = json!({
            "nowS": st.now_s,
            "activeCalls": st.active_calls, "recording": st.recording, "channelsOpen": st.channels_open, "conventionalOpen": st.conventional_open,
            "callsConcluded": st.calls_concluded,
            "systems": systems,
            // Every system's short name, and its id, by the number its calls and audio carry.
            "systemNames": call_systems.iter().map(|s| s.short_name).collect::<Vec<_>>(),
            "systemIds": call_systems.iter().map(|s| s.id).collect::<Vec<_>>(),
        });
        ToClient::Status { status, sources, load, calls }
    }
}

/// A stored call's history entry (`concluded`, `history`, protocol.ts
/// `CallEntry`): where it is under the recordings folder, and its record.
pub fn call_entry(rel: &str, record: &trunk_recorder_plugin::CallRecord) -> Value {
    json!({ "path": rel, "record": record })
}

/// A site's identity as messages carry it: the config's [`crate::config::SiteIdentity`]
/// (`{nac, wacn, sysId, rfss, site, colorCode, network, ran}`, a field not stated yet left out).
pub(crate) fn identity_json(id: &Identity) -> Value {
    json!(id.to_site())
}

/// The name a site's band plan is kept under ([`trunk_core::trunk::SiteKey::file_stem`]).
pub fn bandplan_key(sys: &trunk_core::trunk::SystemConfig, s: &trunk_core::trunk::SiteConfig) -> String {
    sys.site_key(s).file_stem()
}

fn call_view(c: &Call, system_name: &str, patched: Vec<Value>) -> Value {
    json!({
        "id": c.id,
        "system": c.system,
        "systemName": system_name,
        "talkgroup": c.talkgroup,
        // Conventional digital: the talkgroup the air named.
        "talkgroupOta": c.talkgroup_ota,
        "unitToUnit": c.unit_to_unit,
        "alphaTag": c.talkgroup_info.as_ref().map_or("", |t| t.alpha_tag.as_str()),
        "freqHz": c.freq_hz,
        // (As its system numbers it: TETRA 1–4.)
        "slot": c.voice.slot_shown(),
        "analog": c.voice.analog(),
        "nxdn": c.voice.nxdn().map(|r| r.name()),
        "ran": c.ran,
        // "151.4 Hz" or "D023N".
        "tone": c.tone.map(|h| h.tone.label()),
        "state": if c.recording { "recording" } else { "monitoring" },
        "reason": c.reason,
        "encrypted": c.encrypted,
        "decrypted": c.decrypted,
        "emergency": c.emergency,
        "startS": c.start_s,
        "sources": c.sources.iter().map(|s| s.src).collect::<Vec<_>>(),
        "patched": patched,
    })
}


/// Talkgroups of system `system` with their names ([`NameBook::tg`]).
fn named(names: &NameBook, system: SystemId, tgs: impl IntoIterator<Item = u32>) -> Vec<TalkgroupName> {
    tgs.into_iter().map(|talkgroup| TalkgroupName { talkgroup, alpha_tag: names.alpha_tag(system, talkgroup) }).collect()
}

/// A named talkgroup as the interface shows it (its `TalkgroupName`).
fn tg_view(t: &TalkgroupName) -> Value {
    json!({ "talkgroup": t.talkgroup, "alphaTag": t.alpha_tag })
}

/// [`named`], as the interface shows them: number and alpha tag ("": none).
fn tg_names(names: &NameBook, system: SystemId, tgs: impl IntoIterator<Item = u32>) -> Vec<Value> {
    named(names, system, tgs).iter().map(tg_view).collect()
}

/// A system's `decodeDetail` beyond its channels: each running site's
/// watched detail ([`WatchedDetail`]), and the system's patches
/// (each site hears them: once each).
fn decode_sites(engine: &Engine, names: &NameBook, system: &str) -> (Vec<Value>, Vec<Value>) {
    let (mut sites, mut patches) = (Vec::new(), Vec::<Value>::new());
    let id = engine.systems().iter().find(|s| s.short_name == system).map_or_else(Default::default, |s| s.id);
    for y in engine.status().sites.iter().filter(|y| y.short_name == system) {
        let watched = WatchedDetail::of(&y.protocol, &|tg| names.alpha_tag(id, tg));
        sites.push(json!({ "index": y.site, "name": y.site_name, "watched": watched }));
        for (sg, members) in &y.patches {
            let p = json!({ "supergroup": tg_names(names, id, [*sg])[0], "members": tg_names(names, id, members.iter().copied()) });
            if !patches.iter().any(|h| h["supergroup"] == p["supergroup"]) {
                patches.push(p);
            }
        }
    }
    (sites, patches)
}

/// A watched site's detail (DMR, NXDN, LTR), one shape whatever its protocol: what it says of itself, its
/// frequencies (what each is now, its number, its calls) and its channel table. The Decode page's, and a
/// capture's record of what the site had learned.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchedDetail {
    /// The kind of site its protocol says it is ("DMR Tier III", "NXDN Type-C", "LTR-Net"); None: not known yet.
    pub kind: Option<&'static str>,
    /// What it says of itself, in order: "CC 14", "Rest LSN 2 (463.3750)", "Keyed".
    pub facts: Vec<Fact>,
    /// What its frequencies are numbered by ("Channel", "Repeater", "LCN").
    pub number: &'static str,
    /// Calls a frequency carries at once: DMR's two slots, else one.
    pub slots: usize,
    pub carriers: Vec<WatchedCarrier>,
    /// Number → frequency: from the config, or learned from the air.
    pub channels: Vec<WatchedChannel>,
    /// Numbers a call was named on whose frequency isn't known yet.
    pub unknown: Vec<u32>,
    /// DMR Tier III / Capacity Max: its System Identity Code (its model, how it splits into the network and site
    /// the identity carries, and which category of radio may use the site).
    pub sys_code: Option<SysCodeView>,
}

/// One thing a site says of itself: a label, its value (none: a flag), and a frequency it names.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freq_hz: Option<u64>,
}

impl Fact {
    fn of(label: &'static str, value: Option<impl ToString>) -> Fact {
        Fact { label, value: Some(value.map_or("?".into(), |v| v.to_string())), freq_hz: None }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchedCarrier {
    pub freq_hz: u64,
    /// What it is now: "control" (sending control blocks), "rest" (Capacity Plus's and XPT's), "heard" (an LTR
    /// repeater's words lately); none.
    pub role: Option<&'static str>,
    /// Its number ([`WatchedDetail::number`]), and whether that was learned from the air.
    pub number: Option<u32>,
    pub learned: bool,
    /// Its own code where it isn't the site's ("CC 3", "RAN 4").
    pub other: Option<String>,
    /// Each slot's call now.
    pub calls: Vec<Option<CarrierCall>>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchedChannel {
    pub number: u32,
    pub freq_hz: u64,
    pub configured: bool,
}

/// A call on a frequency now: its talkgroup (with its alpha tag, "": none) and who is talking (0: not named yet).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CarrierCall {
    pub talkgroup: u32,
    pub alpha_tag: String,
    pub source: u32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct SysCodeView {
    pub code: u16,
    pub model: &'static str,
    pub category: &'static str,
}

impl WatchedDetail {
    /// Site status `p`'s detail; none for a site not watched. `name`: a talkgroup's alpha tag.
    pub fn of(p: &ProtocolStatus, name: &dyn Fn(u32) -> String) -> Option<WatchedDetail> {
        let on_air = |c: Option<(u32, u32)>| c.map(|(t, source)| CarrierCall { talkgroup: t, alpha_tag: name(t), source });
        let channels = |c: &[trunk_core::trunk::message::ChannelEntry]| c.iter().map(|c| WatchedChannel { number: c.number, freq_hz: c.hz, configured: c.configured }).collect::<Vec<_>>();
        // A carrier's number, by the channel table: (number, learned).
        let numbered = |c: &[trunk_core::trunk::message::ChannelEntry], hz: u64| c.iter().find(|e| e.hz == hz).map(|e| (e.number, !e.configured));
        let differs = |what: &str, own: Option<u8>, site: Option<u8>| match (own, site) {
            (Some(o), Some(s)) if o != s => Some(format!("{what} {o}")),
            _ => None,
        };
        match p {
            ProtocolStatus::Dmr(d) => {
                let mut facts = vec![Fact::of("CC", d.color_code)];
                if let Some((lsn, hz)) = d.rest {
                    facts.push(Fact { freq_hz: (hz > 0).then_some(hz), ..Fact::of("Rest LSN", Some(lsn)) });
                }
                if d.keyed {
                    facts.push(Fact { label: "Keyed", value: None, freq_hz: None });
                }
                Some(WatchedDetail {
                    kind: d.variant.map(|v| v.name()),
                    facts,
                    number: "Channel",
                    slots: 2,
                    carriers: d
                        .carriers
                        .iter()
                        .map(|c| {
                            let (number, learned) = numbered(&d.channels, c.hz).unzip();
                            WatchedCarrier {
                                freq_hz: c.hz,
                                role: c.control.then_some(if d.rest.is_some() { "rest" } else { "control" }),
                                number,
                                learned: learned.unwrap_or(false),
                                other: differs("CC", c.color_code, d.color_code),
                                calls: c.slots.iter().map(|&s| on_air(s)).collect(),
                            }
                        })
                        .collect(),
                    channels: channels(&d.channels),
                    unknown: Vec::new(),
                    sys_code: d.sys_code.map(|c| SysCodeView { code: c.0, model: c.model(), category: c.category() }),
                })
            }
            ProtocolStatus::Nxdn(n) => {
                let type_d = n.kind == trunk_core::nxdn::trunking::Kind::TypeD;
                let mut facts = vec![Fact::of("Rate", n.rate.map(|r| r.name().to_uppercase()))];
                if let Some((_, sys, site)) = n.location {
                    facts.extend([Fact::of("SysID", Some(format!("{sys:X}"))), Fact::of("Site", Some(site))]);
                }
                facts.push(Fact::of("RAN", n.ran));
                if let Some((base, step)) = n.dfa {
                    facts.push(Fact { freq_hz: Some(base), ..Fact::of("DFA step", Some(format!("{} kHz", step as f64 / 1000.0))) });
                }
                Some(WatchedDetail {
                    kind: Some(n.kind.name()),
                    facts,
                    number: if type_d { "Repeater" } else { "Channel" },
                    slots: 1,
                    carriers: n
                        .carriers
                        .iter()
                        .map(|c| {
                            let (number, learned) = if type_d { (c.repeater.map(u32::from), None) } else { numbered(&n.channels, c.hz).unzip() };
                            WatchedCarrier { freq_hz: c.hz, role: c.control.then_some("control"), number, learned: learned.unwrap_or(false), other: differs("RAN", c.ran, n.ran), calls: vec![on_air(c.call)] }
                        })
                        .collect(),
                    channels: channels(&n.channels),
                    unknown: n.unknown.clone(),
                    sys_code: None,
                })
            }
            ProtocolStatus::Ltr(l) => Some(WatchedDetail {
                kind: l.flavor.map(|f| f.name()),
                facts: l.site.map(|s| Fact::of("Site", Some(s))).into_iter().collect(),
                number: "LCN",
                slots: 1,
                carriers: l
                    .carriers
                    .iter()
                    .map(|c| {
                        let (number, learned) = numbered(&l.channels, c.hz).map_or((c.lcn, None), |(n, learned)| (Some(n), Some(learned)));
                        WatchedCarrier { freq_hz: c.hz, role: c.heard.then_some("heard"), number, learned: learned.unwrap_or(false), other: None, calls: vec![on_air(c.call)] }
                    })
                    .collect(),
                channels: channels(&l.channels),
                unknown: l.unknown.clone(),
                sys_code: None,
            }),
            ProtocolStatus::P25 | ProtocolStatus::SmartNet | ProtocolStatus::Edacs | ProtocolStatus::Tetra => None,
        }
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    /// A live clock fed `secs` of 1 MS/s samples, handed over every 100 ms
    /// with 20 ms (+ up to 8 ms) of latency, plus `extra` samples beyond the
    /// wall time at `jump_at` s; steered every 100 ms. The offsets set.
    fn run(secs: f64, ppm: f64, jump_at: f64, extra: u64) -> (Vec<(f64, bool)>, ClockFit) {
        let mut c = ClockFit { live: true, ..Default::default() };
        let (mut set, mut t, mut x) = (Vec::new(), 0.0, 12345u64);
        while t < secs {
            t += 0.1;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            c.samples = (t * 1e6 * (1.0 + ppm * 1e-6)) as u64 + if t > jump_at { extra } else { 0 };
            c.observe(1000.0 * (t + 0.02 + (x % 8000) as f64 / 1e6), 0.0, 1e6, Delivery::Steady);
            if let Some(s) = c.steer(1e6) {
                set.push(s);
            }
        }
        (set, c)
    }

    #[test]
    fn crystal_drift_is_followed_without_steps() {
        let (set, c) = run(600.0, 20.0, f64::INFINITY, 0);
        assert!(set.iter().all(|&(_, step)| !step));
        // The offset: the least latency, less the 20 ppm the samples run ahead.
        let last = set.last().unwrap().0;
        assert!((last - (0.02 - 20e-6 * 600.0)).abs() < 0.001, "{last}");
        // (Its rate settles over minutes: the loop slows as it locks, against the host's jitter.)
        assert!((c.ppm().unwrap() - 20.0).abs() < 2.5, "{:?}", c.ppm());
    }

    #[test]
    fn samples_gained_or_lost_are_re_anchored() {
        // 2 s of samples more than the wall clock allows at 30 s (a stalled
        // radio's backlog after its quiet was filled in): one step, no loss.
        let (set, c) = run(60.0, 0.0, 30.0, 2_000_000);
        let steps: Vec<f64> = set.iter().filter(|s| s.1).map(|s| s.0).collect();
        assert_eq!(steps.len(), 1, "{set:?}");
        assert!((steps[0] - (0.02 - 2.0)).abs() < 0.01, "{steps:?}");
        assert_eq!(c.unreported, 0);
    }
}

#[cfg(test)]
mod shortfall_tests {
    use super::*;

    /// A radio over the network at 2.4 MS/s for `secs`: its blocks of 131,072 made by a crystal
    /// `ppm` off, `missing` of them (a share) never coming, the rest 20 ms (+ up to 15 ms) after they
    /// were made, and `delay_s` more from `delay_at` s on. Its clock fit's samples found missing, s
    /// of them, and its crystal as it says it.
    fn run(secs: f64, ppm: f64, missing: f64, delay_at: f64, delay_s: f64) -> (f64, Option<f64>) {
        let rate = 2_400_000.0;
        let mut c = ClockFit { live: true, shortfall: Some(Shortfall::default()), ..Default::default() };
        let (block, mut made, mut lost, mut x) = (131_072u64, 0u64, 0.0, 12345u64);
        loop {
            made += block;
            let t = made as f64 / (rate * (1.0 + ppm * 1e-6));
            if t > secs {
                break;
            }
            // Every so many blocks one never comes.
            lost += missing;
            if lost >= 1.0 {
                lost -= 1.0;
                continue;
            }
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            c.samples += block;
            let at = t + 0.02 + (x % 15_000) as f64 / 1e6 + if t >= delay_at { delay_s } else { 0.0 };
            c.observe(at * 1000.0, 0.0, rate, Delivery::Link);
        }
        (c.unreported as f64 / rate, c.ppm())
    }

    /// The field report: a SpyServer's samples 3 % short, steadily, nobody saying so. Its clock took
    /// it for a crystal 30,000 ppm slow and counted nothing. Now it's counted, less what a crystal
    /// could be (0.1 %), from the second span on; and its crystal isn't said to be that.
    #[test]
    fn a_steady_shortfall_is_counted() {
        let (missing_s, ppm) = run(600.0, 0.0, 0.03, f64::INFINITY, 0.0);
        // (Counted as each span closes: not the first span's, which there's nothing before to
        // compare with, nor that of the span still open.)
        let per_s = 0.03 - CRYSTAL_PPM * 1e-6;
        let (least, most) = ((600.0 - 2.0 * SHORTFALL_SPAN_S) * per_s, (600.0 - SHORTFALL_SPAN_S) * per_s);
        assert!((least * 0.99..=most).contains(&missing_s), "found {missing_s:.2} s missing, not {least:.2} to {most:.2}");
        assert_eq!(ppm, None, "not a crystal's");
    }

    /// A crystal tens of ppm off, jitter, and a delay that lasts (300 ms; 2 s, which the clock
    /// re-anchors to): no samples missing; its crystal said.
    #[test]
    fn a_crystal_and_a_delay_are_not_a_shortfall() {
        for (ppm, delay_s) in [(-80.0, 0.0), (50.0, 0.3), (-80.0, 2.0)] {
            let (missing_s, said) = run(600.0, ppm, 0.0, 200.0, delay_s);
            assert_eq!(missing_s, 0.0, "{ppm} ppm, {delay_s} s later");
            assert!(said.is_some_and(|p| p.abs() < CRYSTAL_PPM), "{ppm} ppm said as {said:?}");
        }
    }

    /// A small shortfall, under what a crystal could be, isn't told from one: not counted.
    #[test]
    fn a_shortfall_a_crystal_could_be_is_not_counted() {
        assert_eq!(run(600.0, 0.0, 0.0005, f64::INFINITY, 0.0).0, 0.0);
    }
}

#[cfg(test)]
mod unreported_tests {
    use super::*;

    /// An RTL-SDR's stream: 54.6 ms blocks at 2.4 MS/s, arriving up to 8 ms
    /// late, its crystal 60 ppm slow; after `lose_at` s, `lose_s` of samples
    /// simply aren't there. Returns the samples found lost unreported.
    fn run(secs: f64, lose_at: f64, lose_s: f64) -> u64 {
        let rate = 2_400_000.0;
        let mut c = ClockFit { live: true, ..Default::default() };
        let (block, mut sent, mut lost, mut x) = (131_072u64, 0u64, false, 12345u64);
        let mut found = 0;
        loop {
            // Wall time the block's last sample was made at (60 ppm slow), plus the device's missing stretch.
            let mut t = (sent + block) as f64 / (rate * (1.0 - 60e-6));
            if lost {
                t += lose_s;
            }
            if t > secs {
                break;
            }
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let jitter = (x % 8000) as f64 / 1e6;
            sent += block;
            c.samples += block;
            c.observe((t + 0.05 + jitter) * 1000.0, 0.0, rate, Delivery::Steady);
            found += std::mem::take(&mut c.unreported);
            if !lost && t >= lose_at {
                lost = true;
            }
        }
        found
    }

    #[test]
    fn drift_and_jitter_are_no_loss() {
        assert_eq!(run(600.0, f64::INFINITY, 0.0), 0);
    }

    #[test]
    fn samples_missing_are_found() {
        let n = run(180.0, 90.0, 0.02);
        let want = (0.02 * 2_400_000.0) as u64;
        assert!(n.abs_diff(want) < want / 10, "found {n} of {want} lost");
    }
}

#[cfg(test)]
mod loss_tests {
    use super::*;
    use trunk_core::Complex32;

    const RATE: f64 = 10e6;

    fn lost(driver: u64, queue: u64, unreported: u64) -> Lost {
        Lost { driver, queue, unreported }
    }

    /// Nothing lost and decoding's thread mostly idle: nothing to say. Close to its limit (busy
    /// time or its queue's fill): said, as information.
    #[test]
    fn a_quiet_minute_says_nothing_unless_decoding_is_near_its_limit() {
        assert_eq!(minute_summary("Source 1", RATE, lost(0, 0, 0), Some(34.0), Some(3.0), 12.0, None), None);
        let (level, text) = minute_summary("Source 1", RATE, lost(0, 0, 0), Some(92.0), Some(10.0), 40.0, None).unwrap();
        assert_eq!(level, Level::Info);
        assert_eq!(text, "Source 1: nothing lost in the last minute, but decoding kept its thread busy 92 % of the time, its queue was up to 10 % full, blocks waited up to 40 ms: close to dropping samples");
        let (_, text) = minute_summary("Source 1", RATE, lost(0, 0, 0), Some(50.0), Some(60.0), 1400.0, None).unwrap();
        assert!(text.contains("its queue was up to 60 % full"), "{text}");
    }

    /// The field report this is for: an Airspy at 10 MS/s losing 150 ms every 3 s, which nobody
    /// reported. Said as what the clock shows, its likely causes, and how decoding kept up beside
    /// it: not as proof of where they went.
    #[test]
    fn samples_nobody_reported_point_at_likely_causes() {
        let (level, text) = minute_summary("Source 1", RATE, lost(0, 0, 20 * 1_500_000), Some(41.0), Some(1.2), 9.0, None).unwrap();
        assert_eq!(level, Level::Warning);
        assert_eq!(
            text,
            "Source 1: 3000 ms of samples lost in the last minute (3000 ms not reported, found against the clock); decoding kept its thread busy 41 % of the time, its queue was up to 1 % full, blocks waited up to 9 ms — nobody reported them; found as its sample clock fell behind the computer's: often the USB bus (a hub, the cable, the port, other devices on it) or the computer too busy to collect them in time; for a radio over the network, its server or the link dropping them; a driver that undercounts its losses looks the same"
        );
    }

    /// Mixed losses: every kind stays listed, and the biggest share's likely cause is said as
    /// most of it, not all; kinds tied for the biggest share are all named.
    #[test]
    fn mixed_losses_list_every_kind_and_qualify_the_cause() {
        let (_, text) = minute_summary("S", RATE, lost(10_000, 500_000, 20_000), Some(99.0), Some(100.0), 2600.0, None).unwrap();
        assert!(text.contains("(1 ms reported by its driver, 50 ms for want of room in the queue to its decoder, 2 ms not reported, found against the clock)"), "{text}");
        assert!(text.ends_with("— most of it: decoding fell behind: a lower sample rate, fewer channels on this radio or a faster computer"), "{text}");
        // Mostly unreported, with the queue's loss beside it: the queue isn't ruled out.
        let (_, text) = minute_summary("S", RATE, lost(0, 100_000, 3_000_000), Some(70.0), Some(100.0), 2600.0, None).unwrap();
        assert!(text.contains("(10 ms for want of room in the queue to its decoder, 300 ms not reported, found against the clock)"), "{text}");
        assert!(text.contains("its queue was up to 100 % full"), "{text}");
        assert!(text.contains("— most of it: nobody reported them;"), "{text}");
        // A tie for the biggest share: both causes, neither as "most of it".
        let (_, text) = minute_summary("S", RATE, lost(500_000, 500_000, 20_000), Some(99.0), Some(100.0), 2600.0, None).unwrap();
        assert!(text.contains("(50 ms reported by its driver, 50 ms for want of room in the queue to its decoder, 2 ms not reported, found against the clock)"), "{text}");
        assert!(
            text.ends_with("— equal shares: its driver reported them: its buffers overflowed (the thread reading the radio ran late) or USB transfers failed; and decoding fell behind: a lower sample rate, fewer channels on this radio or a faster computer"),
            "{text}"
        );
        assert!(!text.contains("most of it"), "{text}");
        // One kind: its cause, unqualified.
        let (_, text) = minute_summary("S", RATE, lost(650_000, 0, 0), Some(20.0), Some(2.0), 3.0, None).unwrap();
        assert!(text.contains("(65 ms reported by its driver)"), "{text}");
        assert!(text.ends_with("— its driver reported them: its buffers overflowed (the thread reading the radio ran late) or USB transfers failed"), "{text}");
        // Not measured (a source the session feeds itself): said so, no queue figures.
        // A radio over the network: its samples late, said as information when nothing else is, beside
        // losses when there are any; under the line (a retransmit), not said.
        assert_eq!(minute_summary("S", RATE, lost(0, 0, 0), Some(20.0), Some(2.0), 3.0, Some(240.0)), None);
        assert_eq!(
            minute_summary("S", RATE, lost(0, 0, 0), Some(20.0), Some(2.0), 3.0, Some(640.4)),
            Some((Level::Info, "S: nothing lost in the last minute, but its samples came up to 640 ms late, the network or its server holding them up (late, not lost)".into()))
        );
        let (_, text) = minute_summary("S", RATE, lost(0, 0, 0), Some(92.0), Some(2.0), 3.0, Some(640.0)).unwrap();
        assert!(text.ends_with("close to dropping samples; and its samples came up to 640 ms late, the network or its server holding them up (late, not lost)"), "{text}");
        let (level, text) = minute_summary("S", RATE, lost(650_000, 0, 0), Some(20.0), Some(2.0), 3.0, Some(640.0)).unwrap();
        assert!(level == Level::Warning && text.contains("blocks waited up to 3 ms; its samples came up to 640 ms late"), "{text}");
        let (_, text) = minute_summary("S", RATE, lost(0, 0, 10_000), None, None, 0.0, None).unwrap();
        assert!(text.contains("; decoding time not measured — nobody reported them;"), "{text}");
    }

    /// The decode rate is the messages over the air time: a Capacity Plus site that goes quiet
    /// isn't judged as decoding nothing, but when it's next on the air long enough; one that
    /// always sends, over every second as before.
    #[test]
    fn the_decode_rate_is_judged_over_the_air() {
        let y = |now_s, air_s, good| trunk_core::trunk::SiteStatus { now_s, air_s, good, ..Default::default() };
        let mut at = (f64::NAN, 0.0, 0);
        assert_eq!(decode_rate(&mut at, &y(100.0, 0.0, 0)), None, "the first: counting starts");
        // Always sending: 10 s of clock is 10 s of air.
        assert_eq!(decode_rate(&mut at, &y(105.0, 5.0, 150)), None, "not 10 s yet");
        assert_eq!(decode_rate(&mut at, &y(110.0, 10.0, 300)), Some((30.0, 300)));
        // Quiet for 60 s, 1 s of air in it: nothing to judge (it was 0.2 a second of the clock).
        assert_eq!(decode_rate(&mut at, &y(170.0, 11.0, 312)), None);
        // On the air again: judged over its air alone.
        assert_eq!(decode_rate(&mut at, &y(180.0, 18.0, 480)), Some((22.5, 180)), "180 over its 8 s of air");
        // Its counts start again (another control channel): afresh.
        assert_eq!(decode_rate(&mut at, &y(190.0, 28.0, 10)), None);
        assert_eq!(at, (190.0, 28.0, 10));
    }

    /// A share says where each talkgroup row came from, as the list's row says, whatever is
    /// done to it: one named by hand is the user's; one only ignored is still its source's.
    #[test]
    fn talkgroup_rows_keep_their_origins_for_shares() {
        use trunk_core::trunk::{Origin, OriginKind};
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 858000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "id": 1, "shortName": "dcfd", "type": "p25", "sites": [{ "name": "north", "controlChannelsHz": [857_987_500.0] }] }]
        }))
        .unwrap();
        let id = cfg.systems[0].id;
        let mut rows = trunk_core::trunk::parse_rows("Decimal,Alpha Tag\n101,Fire\n102,EMS\n");
        rows[0].origin = Some(Origin { kind: OriginKind::RadioReference, name: String::new(), at: 1 });
        let names: crate::config::NameLists = [(id, crate::config::SystemNames { talkgroups: rows.clone(), ..Default::default() })].into();
        let mut s = Session::new(cfg, &names, EPOCH, &|_| None, |_| 0).unwrap();
        let origin = |s: &Session, n: u32| s.tg_origins.get(&id).and_then(|o| o.get(&n).copied());
        assert_eq!((origin(&s, 101), origin(&s, 102)), (Some(OriginKind::RadioReference), None));
        rows[1].origin = Some(Origin { kind: OriginKind::File, name: "dcfd.csv".into(), at: 2 });
        s.set_talkgroups(id, &rows);
        assert_eq!(origin(&s, 102), Some(OriginKind::File));
        let edits: [(u32, &[(&str, &str)], Option<OriginKind>); 6] = [
            (101, &[("Ignore", "x")], Some(OriginKind::RadioReference)),
            (101, &[("Alpha Tag", "Fire"), ("Ignore", "")], Some(OriginKind::RadioReference)),
            (102, &[("Ignore", "x")], Some(OriginKind::File)),
            (101, &[("Alpha Tag", "Fire Dispatch")], Some(OriginKind::Edited)),
            (102, &[("Description", "Ambulances"), ("Ignore", "")], Some(OriginKind::Edited)),
            (103, &[("Alpha Tag", "Police")], Some(OriginKind::Edited)),
        ];
        for (n, cells, want) in edits {
            let row = trunk_core::trunk::edit_rows(&mut rows, n, cells, &Origin::edited(3));
            assert_eq!(row.as_ref().and_then(|r| r.origin.as_ref()).map(|o| o.kind), want, "{n} {cells:?}: the list's row");
            s.set_talkgroup(id, n, row);
            assert_eq!(origin(&s, n), want, "{n} {cells:?}: the share's");
        }
        s.set_talkgroup(id, 101, None);
        assert_eq!(origin(&s, 101), None);
    }

    /// Plugins are told the decode rate as it was last judged over the air, the figure the log
    /// and the dashboard have: not messages per second of the clock, which a quiet site reads as 0.
    #[test]
    fn plugins_get_the_decode_rate_judged_over_the_air() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 858000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "shortName": "dcfd", "type": "p25", "sites": [{ "name": "north", "controlChannelsHz": [857_987_500.0] }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        assert_eq!(s.plugin_status().systems[0].decode_rate, 0.0, "not judged yet");
        s.decode_rates = vec![Some(22.53)];
        assert_eq!(s.plugin_status().systems[0].decode_rate, 22.5);
        // Its radio stops sending (its clock stands still while ours runs): once that's 10 s, the
        // rate last judged is no longer told, so a plugin sees the control channel lost.
        s.rate_at = vec![(0.0, 0.0, 0)];
        s.forget_stopped(1_000.0);
        s.forget_stopped(9_000.0);
        assert_eq!(s.plugin_status().systems[0].decode_rate, 22.5, "stopped under 10 s: as judged");
        s.forget_stopped(11_000.0);
        assert_eq!(s.plugin_status().systems[0].decode_rate, 0.0);
        assert!(s.rate_at[0].0.is_nan(), "judged afresh once samples come again");
    }

    fn records(out: &[Output], level: Level) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Output::Log(Record { level: l, body: Body::Text(t), .. }) if *l == level => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn live_session() -> (Session, Feeder) {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        (s, f)
    }

    const EPOCH: f64 = 1.75e12;

    /// The minute's loss warning, if the poll at `at_ms` (from the epoch) said one: samples lost.
    /// (Not the information a minute that lost nothing may give, that decoding was near its limit:
    /// how busy decoding is here depends on the build and the machine, not on these tests' clock.)
    fn minute_at(s: &mut Session, at_ms: f64) -> Option<String> {
        let mut out = Vec::new();
        s.poll(EPOCH + at_ms, &mut out);
        records(&out, Level::Warning).into_iter().find(|t| t.contains("last minute"))
    }

    fn status(s: &Session) -> Value {
        match s.status_message(0.0) {
            ToClient::Status { sources, .. } => sources[0].clone(),
            _ => unreachable!(),
        }
    }

    /// A scanner feed as a capture of one has it (16 kb/s MP3 over HTTPS): 0.68 s of audio at a
    /// time, sent after 1.6, 0.42, 0.43, 0.43 and 0.52 s in turn, 8000 samples a second on average,
    /// for `secs`; its feeder's idle every 50 ms and the session's poll every 500 ms, as the
    /// runtime's are. The worst its delivered rate was off once it was measured (a share; none: it
    /// wasn't), and the samples filled in for quiet.
    fn feed_bursty(s: &mut Session, f: &Feeder, from_ms: f64, secs: f64) -> (Option<f64>, u64) {
        let chunk = vec![0.0f32; 5440];
        let gaps = [1600.0, 420.0, 430.0, 430.0, 520.0];
        let (mut worst, mut next, mut k, mut t) = (None::<f64>, from_ms, 0, from_ms);
        while t < from_ms + secs * 1000.0 {
            if t >= next {
                f.push_audio(&chunk, 1, 0, EPOCH + t);
                next += gaps[k % gaps.len()];
                k += 1;
            }
            f.idle(EPOCH + t);
            if (t as u64) % 500 == 0 {
                s.poll(EPOCH + t, &mut Vec::new());
                let r = status(s)["rateMeasured"].as_f64().unwrap();
                if r > 0.0 {
                    worst = Some(worst.unwrap_or(0.0).max((r / 8000.0 - 1.0).abs()));
                }
            }
            t += 50.0;
        }
        let st = s.stats[0].lock().unwrap();
        (worst, st.clock.samples - st.samples)
    }

    /// A stream's audio comes in bursts, late but whole: its pauses aren't filled in with silence
    /// (which would put seconds of it into its calls and run its clock ahead), and its delivered
    /// rate, measured over 30 s, is not taken for off. Down for longer than a pause, it is filled in.
    #[test]
    fn a_streams_bursts_are_not_gaps() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "stream", "url": "https://feeds.example.com/123" }],
            "conventional": [{ "shortName": "feed", "channels": [{ "talkgroup": 1, "name": "Dispatch" }] }]
        })).unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        assert_eq!(s.stats[0].lock().unwrap().delivery, Delivery::Bursty);
        let (worst, filled) = feed_bursty(&mut s, &f, 0.0, 120.0);
        assert_eq!(filled, 0, "no silence for a pause");
        assert_eq!(s.stats[0].lock().unwrap().late_ms, None, "its audio comes seconds apart by design: no link delay said");
        let worst = worst.expect("its rate measured");
        assert!(worst < crate::problems::RATE_OFF, "off by {:.1} %", worst * 100.0);
        // Down 8 s (its reader gives up after 10): silence for what passed its 5 s.
        for t in (0..8000).step_by(50) {
            f.idle(EPOCH + 120_000.0 + t as f64);
        }
        let st = s.stats[0].lock().unwrap();
        assert!((st.clock.samples - st.samples).abs_diff(40_000) <= 400, "{}", st.clock.samples - st.samples);
    }

    /// A radio's blocks every 55 ms, then nothing for 1.5 s: it's filled in after 1 s, as ever.
    #[test]
    fn a_radios_quiet_second_is_filled_in() {
        let (_, f) = live_session();
        let block = vec![Complex32::new(0.0, 0.0); 131_072];
        let mut t = 0.0;
        while t < 2000.0 {
            f.push_iq(&block, 0, EPOCH + t);
            f.idle(EPOCH + t);
            t += 55.0;
        }
        for k in 0..30 {
            f.idle(EPOCH + t + k as f64 * 50.0);
        }
        let s = f.stats.lock().unwrap();
        assert!(s.clock.samples > s.samples, "filled in");
    }

    /// An RTL-SDR's blocks, 131,072 samples at 2.4 MS/s, for 60 s, every one 300 ms later than the
    /// last from 30 s on, and the samples the clock found lost unreported. On USB a lasting delay
    /// means samples lost; over the network ([`Delivery::Link`]) it is TCP holding them up (a
    /// retransmit, a queue on the way), not samples lost: SpyServer and SoapyRemote say when their
    /// server dropped any, and rtl_tcp can't.
    #[test]
    fn a_network_radios_delay_is_not_samples_lost() {
        let delayed = |address: &str| {
            let cfg: Config = serde_json::from_value(json!({
                "sources": [{ "type": "rtlsdr", "serial": "", "address": address, "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
                "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
            }))
            .unwrap();
            let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
            let f = s.feeder(0);
            let block = vec![Complex32::new(0.0, 0.0); 131_072];
            let (mut sent, mut t) = (0u64, 0.0);
            while t < 60_000.0 {
                sent += block.len() as u64;
                t = sent as f64 / 2400.0 + 20.0 + if t >= 30_000.0 { 300.0 } else { 0.0 };
                f.push_iq(&block, 0, EPOCH + t);
                f.idle(EPOCH + t);
            }
            let st = s.stats[0].lock().unwrap();
            (st.delivery, st.lost.unreported)
        };
        let (delivery, lost) = delayed("");
        assert_eq!(delivery, Delivery::Steady);
        assert!(lost.abs_diff(720_000) < 72_000, "on USB, 300 ms lost: {lost}");
        assert_eq!(delayed("pi.local"), (Delivery::Link, 0), "behind rtl_tcp, only late");
    }

    /// An RTL-SDR behind rtl_tcp, its blocks 20 ms after they were made, its server out for `out_ms`
    /// from 10 s on and connected to again ([`Feeder::reopened`]); its feeder idle every 50 ms, as the
    /// runtime's is. Its clock's count less the samples it received: what was filled in.
    fn reconnected(out_ms: f64) -> u64 {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "address": "pi.local", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        // (Said before its first samples, as a radio that failed to open says it: nothing to fill.)
        f.reopened();
        let block = vec![Complex32::new(0.0, 0.0); 131_072];
        // Samples made since the start, and when the next block's last is made, ms.
        let (mut made, mut t, mut back) = (0u64, 0.0, false);
        while t < 20_000.0 {
            made += block.len() as u64;
            let next = made as f64 / 2400.0;
            // The idle ticks up to its arrival.
            while t + 50.0 < next + 20.0 {
                t += 50.0;
                f.idle(EPOCH + t);
            }
            t = next + 20.0;
            if (10_000.0..10_000.0 + out_ms).contains(&next) {
                continue;
            }
            if next >= 10_000.0 && !std::mem::replace(&mut back, true) {
                f.reopened();
            }
            f.push_iq(&block, 0, EPOCH + t);
        }
        let st = s.stats[0].lock().unwrap();
        assert_eq!(st.lost.total(), 0, "silence filled in, not samples lost");
        st.clock.samples - st.samples
    }

    /// What a network radio missed while its server was connected to again is filled in when its
    /// samples come again, so they go on at the time they were made: a reconnect shorter than its 5 s
    /// quiet spell had none (its clock left that far behind until it re-anchored), a longer one only
    /// what passed 5 s. A radio opened the first time fills in nothing.
    #[test]
    fn a_network_radios_reconnect_is_filled_in() {
        for out_ms in [3400.0, 7000.0] {
            let filled = reconnected(out_ms);
            let want = (out_ms * 2400.0) as u64;
            assert!(filled.abs_diff(want) <= 131_072, "out {out_ms} ms: filled {filled}, want about {want}");
        }
        assert_eq!(reconnected(0.0), 0, "never out: nothing filled in");
    }

    /// Said opened again before its first samples (a server not up yet, connected to on the next
    /// try), then on the air, its blocks up to 15 ms late: no gap, so nothing filled in between them.
    #[test]
    fn a_reopen_before_its_first_samples_fills_nothing() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "address": "pi.local", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        f.reopened();
        let block = vec![Complex32::new(0.0, 0.0); 131_072];
        for k in 1..=100u64 {
            // (The second 15 ms late: what a reopen left said would fill in.)
            let jitter = [9.0, 0.0, 15.0, 3.0][k as usize % 4];
            f.push_iq(&block, 0, EPOCH + (k * 131_072) as f64 / 2400.0 + 20.0 + jitter);
        }
        let st = s.stats[0].lock().unwrap();
        assert_eq!(st.clock.samples - st.samples, 0);
    }

    /// A stream connected to again: its server sends what it kept of the last seconds, which is what
    /// it missed, so nothing is filled in before it (only a quiet spell past its 5 s is).
    #[test]
    fn a_streams_reconnect_fills_nothing() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "stream", "url": "https://feeds.example.com/123" }],
            "conventional": [{ "shortName": "feed", "channels": [{ "talkgroup": 1, "name": "Dispatch" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        let chunk = vec![0.0f32; 4000];
        f.push_audio(&chunk, 1, 0, EPOCH + 500.0);
        f.reopened();
        // 4 s on (under its 5 s quiet), the server's last seconds at once.
        f.push_audio(&chunk, 1, 0, EPOCH + 4500.0);
        let st = s.stats[0].lock().unwrap();
        assert_eq!(st.clock.samples - st.samples, 0);
    }

    /// How late a network radio's samples came, a second at a time (`<source>/lateMs`): an RTL-SDR's
    /// blocks 20 ms after they were made, held up 300 ms by TCP at 20 s (the blocks made meanwhile
    /// come at once, as a retransmit lets them through), its meter reported each second. The
    /// seconds' figures, from 10 s on. A radio on USB says nothing of it.
    fn late_by_second(address: &str) -> Vec<Option<f64>> {
        struct G(Option<f64>);
        impl trunk_core::metrics::Sink for G {
            fn counter(&mut self, _: &str, _: u64) {}
            fn gauge(&mut self, n: &str, v: f64) {
                if n == "lateMs" {
                    self.0 = Some(v);
                }
            }
        }
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "address": address, "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        let block = vec![Complex32::new(0.0, 0.0); 131_072];
        let (mut made, mut second, mut out) = (0u64, 0u64, Vec::new());
        while second < 25 {
            made += block.len() as u64;
            let at = made as f64 / 2400.0;
            let arrives = if (20_000.0..20_300.0).contains(&at) { 20_300.0 } else { at } + 20.0;
            f.push_iq(&block, 0, EPOCH + arrives);
            if at >= (second + 1) as f64 * 1000.0 {
                second += 1;
                let mut g = G(None);
                f.meter.lock().unwrap().report(&mut g, false);
                if second > 10 {
                    out.push(g.0);
                }
            }
        }
        out
    }

    #[test]
    fn a_network_radios_late_samples_are_measured() {
        let late = late_by_second("pi.local");
        assert_eq!(late.len(), 15);
        // The seconds the link held them up (the meter's reports fall among them): the first of
        // them 300 ms late, less the part of a block (55 ms) made after it began; the rest less.
        let (first, rest) = (late[9].expect("measured"), late[10].expect("measured"));
        assert!((240.0..=300.0).contains(&first) && rest > 100.0 && rest < first, "{late:?}");
        // The others: on time, give or take the clock following them.
        assert!(late.iter().enumerate().filter(|&(i, _)| i != 9 && i != 10).all(|(_, l)| l.is_some_and(|l| l < 15.0)), "{late:?}");
        assert!(late_by_second("").iter().all(Option::is_none), "a radio on USB: not said");
    }

    /// A SpyServer's samples 3 % short for 4 minutes, nobody saying so: counted as unreported in its
    /// status, and no crystal error said for it (its clock's rate isn't its crystal's). Only a radio over
    /// the network is looked at so: a radio on USB counts its shortfall as its clock steps, and a
    /// stream's audio has no crystal.
    #[test]
    fn a_network_radios_shortfall_is_counted_not_called_its_crystal() {
        let session = |source: Value| {
            // (A stream's channel is its audio, not a frequency.)
            let channel = if source["type"] == "stream" { json!({ "talkgroup": 1, "name": "Dispatch" }) } else { json!({ "freqHz": 155200000, "mode": "fm", "name": "Fire" }) };
            let cfg: Config = serde_json::from_value(json!({
                "sources": [source],
                "conventional": [{ "shortName": "conv", "channels": [channel] }]
            }))
            .unwrap();
            Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap()
        };
        let looked_at = |s: &Session| s.stats[0].lock().unwrap().clock.shortfall.is_some();
        assert!(!looked_at(&session(json!({ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000 }))), "on USB");
        assert!(!looked_at(&session(json!({ "type": "stream", "url": "https://feeds.example.com/123" }))), "a stream");
        let mut s = session(json!({ "type": "spyserver", "address": "pi.local", "centerHz": 155000000, "rateHz": 2500000 }));
        assert!(looked_at(&s));
        let f = s.feeder(0);
        let block = vec![Complex32::new(0.0, 0.0); 125_000];
        // 20 blocks a second, every 33rd never coming.
        for k in 1..=(240 * 20) {
            if k % 33 != 0 {
                f.push_iq(&block, 0, EPOCH + k as f64 * 50.0 + 20.0);
            }
        }
        s.poll(EPOCH + 240_100.0, &mut Vec::new());
        let src = status(&s);
        let lost_s = src["lost"]["unreported"].as_f64().unwrap() / 2_500_000.0;
        assert!(lost_s > 4.0, "{src}");
        assert_eq!(src["clockPpm"], Value::Null, "{src}");
    }

    /// A network radio held up 600 ms by TCP at 30 s: its minute's summary says how late, as
    /// information (nothing was lost), and the next minute, on time, says nothing.
    #[test]
    fn a_network_radios_large_delay_is_logged() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "address": "pi.local", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        let f = s.feeder(0);
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 131_072];
        let (mut made, mut said) = (0u64, Vec::new());
        for minute in 1..=2 {
            while (made as f64 / 2400.0) < minute as f64 * 60_000.0 + 500.0 {
                made += block.len() as u64;
                let at = made as f64 / 2400.0;
                f.push_iq(&block, 0, EPOCH + if (30_000.0..30_600.0).contains(&at) { 30_600.0 } else { at } + 20.0);
            }
            let mut out = Vec::new();
            s.poll(EPOCH + minute as f64 * 60_000.0 + 1000.0, &mut out);
            said.push(records(&out, Level::Info).into_iter().find(|t| t.contains("last minute")));
        }
        let first = said[0].as_deref().expect("the minute's summary");
        assert!(first.starts_with("Source 1") && first.contains("nothing lost in the last minute, but its samples came up to 5") && first.contains("ms late, the network or its server holding them up"), "{first}");
        // (It may say that decoding was near its limit: these tests feed faster than the air.)
        assert!(said[1].as_deref().is_none_or(|t| !t.contains("late")), "on time: nothing said of it: {said:?}");
    }

    /// A live radio fed from its own thread: the queue's share of what's lost kept apart from
    /// the driver's, the queue's fill and the longest wait, summed up in the log at the minute's
    /// end and in the status.
    #[test]
    fn a_feeder_counts_losses_by_where_and_how_full_its_queue_was() {
        let (mut s, f) = live_session();
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 1_200_000];
        f.push_iq(&block, 0, EPOCH + 500.0);
        // 36,000 lost before the next block (15 ms): 24,000 of them for want of room in the queue,
        // which held 64 of its 256 blocks as the next went in, 300 ms after its driver handed it over.
        f.took(64, 256, Duration::from_millis(300));
        f.queue_lost(24_000);
        f.push_iq(&block, 36_000, EPOCH + 1015.0);
        assert_eq!(minute_at(&mut s, 30_000.0), None, "not a minute yet");
        let minute = minute_at(&mut s, 61_000.0).expect("the minute's summary");
        assert!(minute.contains("15 ms of samples lost in the last minute (5 ms reported by its driver, 10 ms for want of room in the queue to its decoder)"), "{minute}");
        assert!(minute.contains("its queue was up to 25 % full, blocks waited up to 300 ms"), "{minute}");
        assert!(minute.contains("most of it: decoding fell behind"), "{minute}");
        // The status: totals by where, and the rate window that just closed (30 s to 61 s: nothing
        // came in it, so its decoding thread was idle, if any time passed between the two polls).
        let src = status(&s);
        assert_eq!((src["dropped"].clone(), src["lost"].clone()), (json!(36_000), json!({ "driver": 12_000, "queue": 24_000, "unreported": 0 })));
        assert_eq!((src["queuePct"].clone(), src["waitedMs"].clone()), (json!(25.0), json!(300.0)));
        assert!(src["decodingPct"].as_f64().is_none_or(|p| p == 0.0), "{src}");
        // Samples in the next window: some busy time; nothing queued or waiting.
        f.push_iq(&block, 0, EPOCH + 1515.0);
        s.poll(EPOCH + 67_000.0, &mut Vec::new());
        let src = status(&s);
        assert!(src["decodingPct"].as_f64().is_some_and(|p| p >= 0.0), "{src}");
        assert_eq!((src["queuePct"].clone(), src["waitedMs"].clone()), (json!(0.0), json!(0.0)));
        // The next minute lost nothing: no loss warning. (It may say, as information, that decoding was near
        // its limit: how busy it was depends on the build and the machine.)
        assert_eq!(minute_at(&mut s, 122_000.0), None);
    }

    /// The stats' values a poll gave, by name.
    fn stats_of(out: &[Output]) -> serde_json::Map<String, Value> {
        out.iter()
            .find_map(|o| match o {
                Output::Message(m @ ToClient::Stats { .. }) => m.to_value()["values"].as_object().cloned(),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Losses by where reach the stats too (`src/<name>/dropped/<kind>`, beside the total), so a
    /// past hour can be looked at; and they're told in the log once, in the minute's summary,
    /// not as each shortfall is found.
    #[test]
    fn losses_by_where_are_in_the_stats_and_told_once_a_minute() {
        let (mut s, f) = live_session();
        // (Its series are kept once its radio is known: what they go by.)
        s.source_opened(0, OpenedRadio { serial: "00000201".into(), model: String::new() });
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 240_000];
        f.push_iq(&block, 0, EPOCH + 100.0);
        // 48,000 the sample clock found missing, as ClockFit hands them over (unreported_tests:
        // how it finds them), 12,000 the driver reported, 24,000 for want of room in the queue.
        f.stats.lock().unwrap().clock.unreported = 48_000;
        f.push_iq(&block, 0, EPOCH + 200.0);
        f.queue_lost(24_000);
        f.push_iq(&block, 36_000, EPOCH + 4_150.0);
        let mut out = Vec::new();
        s.poll(EPOCH + 5_000.0, &mut out);
        assert!(records(&out, Level::Warning).is_empty(), "nothing told before the minute: {:?}", records(&out, Level::Warning));
        let v = stats_of(&out);
        let at = |kind: &str| v.iter().find(|(k, _)| k.starts_with("src/") && k.ends_with(&format!("/dropped/{kind}"))).and_then(|(_, n)| n.as_f64());
        let (driver, queue) = (at("driver").expect("driver"), at("queue").expect("queue"));
        let unreported = at("unreported").expect("unreported");
        assert!(queue > 0.0 && (queue / driver - 2.0).abs() < 1e-6 && (unreported / driver - 4.0).abs() < 1e-6, "{v:?}");
        assert_eq!(status(&s)["lost"], json!({ "driver": 12_000, "queue": 24_000, "unreported": 48_000 }));
        let minute = minute_at(&mut s, 61_000.0).expect("the minute's summary");
        assert!(minute.contains("(5 ms reported by its driver, 10 ms for want of room in the queue to its decoder, 20 ms not reported, found against the clock)"), "{minute}");
    }

    /// The load (the status's, and `eng/load`) is the busiest decoding thread's share of the last
    /// window: the same figure as that source's own `decodingPct`.
    #[test]
    fn the_load_is_the_busiest_threads_share_of_its_window() {
        let (mut s, f) = live_session();
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 24_000];
        for k in 1..=60u32 {
            f.push_iq(&block, 0, EPOCH + f64::from(k) * 100.0);
            if k % 5 == 0 {
                s.poll(EPOCH + f64::from(k) * 100.0, &mut Vec::new());
            }
        }
        // Busy for most of the window's time: 4 of the 5 s since the window began (and the work
        // pushing took), whatever this machine is.
        f.busy().add(Duration::from_millis(4_000));
        let mut out = Vec::new();
        s.poll(EPOCH + 12_000.0, &mut out);
        let pct = status(&s)["decodingPct"].as_f64().expect("measured");
        assert!(pct > 0.0, "{pct}");
        assert!((s.load - pct / 100.0).abs() < 0.001, "load {} against {pct} %", s.load);
        let mut out = Vec::new();
        s.poll(EPOCH + 13_500.0, &mut out);
        let load = stats_of(&out)["eng/load"].as_f64().expect("eng/load");
        assert!((load - s.load).abs() < 0.01, "eng/load {load} against {}", s.load);
    }

    /// A thread kept busy reads busy at every status, not only when its own window closes: the
    /// caller's window (nothing times it natively) and windows closing at other times don't stand
    /// in for it (0.6.0's Decoding load fell to 0 % every 5 s).
    #[test]
    fn the_load_holds_between_its_windows() {
        let (mut s, f) = live_session();
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 12_000];
        let mut least = f64::MAX;
        for k in 1..=60u32 {
            let t = EPOCH + f64::from(k) * 500.0;
            f.push_iq(&block, 0, t);
            // Busy for most of each half second.
            f.busy().add(Duration::from_millis(400));
            s.poll(t, &mut Vec::new());
            if k > 20 {
                least = least.min(s.load);
            }
        }
        assert!(least > 0.5, "the load fell to {least}");
    }

    /// The queue's share is counted with the samples it belongs to, under one lock: a summary or
    /// status read between the decoding thread hearing of it and counting the block never sees
    /// it without them (driver loss going down, then fictitious driver loss next minute).
    #[test]
    fn a_read_between_shed_and_the_block_sees_neither() {
        let (mut s, f) = live_session();
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 1_200_000];
        f.push_iq(&block, 0, EPOCH + 500.0);
        // 10 ms the driver reported.
        f.push_iq(&block, 24_000, EPOCH + 1010.0);
        let minute = minute_at(&mut s, 61_000.0).expect("minute 1");
        assert!(minute.contains("(10 ms reported by its driver)"), "{minute}");
        // The queue's 12,000 told, its block not yet taken: the next minute sees none of it.
        f.queue_lost(12_000);
        assert_eq!(minute_at(&mut s, 122_000.0), None, "nothing new yet");
        assert_eq!((status(&s)["dropped"].clone(), status(&s)["lost"]["queue"].clone()), (json!(24_000), json!(0)));
        // Now taken: the queue's, and nothing more of the driver's.
        f.push_iq(&block, 12_000, EPOCH + 1515.0);
        let minute = minute_at(&mut s, 183_000.0).expect("minute 3");
        assert!(minute.contains("(5 ms for want of room in the queue to its decoder)"), "{minute}");
        assert!(!minute.contains("reported by its driver"), "{minute}");
        assert_eq!((status(&s)["dropped"].clone(), status(&s)["lost"]["queue"].clone()), (json!(36_000), json!(12_000)));
    }

    /// A block that takes longer than a status window counts in each window it spans, as far as it
    /// had got: read mid-way, the work under way is in. (Credited only when done, as before, the
    /// first window here read 0 % and the second 160 %.) Fixed instants: no timing of this machine.
    #[test]
    fn work_across_a_window_boundary_counts_in_each_window() {
        let b = Busy::default();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut w = Window::default();
        w.open(Some(&b), at(0));
        b.begin_at(at(1));
        let r1 = w.close(Some(&b), at(5));
        b.end_at(at(9));
        let r2 = w.close(Some(&b), at(10));
        assert_eq!((r1.decoding_pct(), r2.decoding_pct()), (Some(80.0), Some(80.0)));
        assert_eq!(b.total_at(at(10)), Duration::from_secs(8));
        // Work done and work under way together, and idle time between.
        b.begin_at(at(12));
        b.end_at(at(13));
        b.begin_at(at(14));
        let r3 = w.close(Some(&b), at(15));
        assert_eq!(r3.decoding_pct(), Some(40.0));
        // Windows in a row add up to the time they span (the minute's of the status's): 10 s of 15.
        let mut minute = r1;
        minute.add(r2);
        minute.add(r3);
        assert!((minute.decoding_pct().unwrap() - 200.0 / 3.0).abs() < 1e-9);
        // Not timed, or no time between: no share.
        assert_eq!(Window::default().close(None, at(15)).decoding_pct(), None);
        assert_eq!(w.close(Some(&b), at(15)).decoding_pct(), None);
    }

    /// Heavy loss doesn't make decoding look busier than it was: its share is of the time that
    /// passed, so filling in a second the driver lost (work for the thread) against a millisecond
    /// that arrived stays within 100 %. (Per sample received, it read over 100 % wherever filling
    /// in took more than that millisecond.)
    #[test]
    fn decoding_share_stays_within_the_time_that_passed_despite_heavy_loss() {
        let (mut s, f) = live_session();
        s.poll(EPOCH, &mut Vec::new());
        let block = vec![Complex32::new(0.0, 0.0); 2_400];
        f.push_iq(&block, 0, EPOCH + 1.0);
        // The rate window begins here (its first block in, 599 ms ago).
        s.poll(EPOCH + 600.0, &mut Vec::new());
        // A second the driver reported lost (filled in), then 1 ms more: 2,400 samples arrived.
        f.push_iq(&block, 2_400_000, EPOCH + 1002.0);
        s.poll(EPOCH + 7_000.0, &mut Vec::new());
        let pct = status(&s)["decodingPct"].as_f64().expect("measured");
        assert!((0.0..=100.0).contains(&pct), "{pct} % of the time");
        let minute = minute_at(&mut s, 61_000.0).expect("the minute's summary");
        assert!(minute.contains("(1000 ms reported by its driver)"), "{minute}");
        let busy: f64 = minute.split("busy ").nth(1).and_then(|t| t.split(' ').next()).and_then(|n| n.parse().ok()).expect("a share");
        assert!(busy <= 100.0, "{minute}");
    }
}

#[cfg(test)]
mod wall_tests {
    use super::*;
    use trunk_core::Complex32;

    /// What plugins are told of a call up across a wall clock correction:
    /// all its times by the epoch it began under, so a talker who came on
    /// after the correction is still where it was in the call.
    #[test]
    fn a_calls_live_times_keep_the_epoch_it_began_under() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let epoch = 1.75e12;
        let mut s = Session::new(cfg, &Default::default(), epoch, &|_| None, |_| 0).unwrap();
        // 2 s of samples: the engine's time is 2 s.
        s.push_iq(0, &vec![Complex32::new(0.0, 0.0); 4_800_000], 0, epoch + 2000.0);
        let mut out = Vec::new();
        s.poll(epoch + 2000.0, &mut out);
        assert!(s.engine.status().now_s >= 1.9, "{}", s.engine.status().now_s);
        assert!(s.correct_wall_clock(10_000.0));
        // Begun at 1 s, under the old epoch; a second talker at 2.5 s, after the correction.
        let src = |src: u32, time_s: f64| trunk_core::trunk::calls::CallSource { src, time_s, ..Default::default() };
        let call = Call { start_s: 1.0, sources: vec![src(7, 1.0), src(9, 2.5)], ..Default::default() };
        let info = s.call_info(&call);
        assert_eq!(info.start_time, 1_750_000_001.0);
        assert_eq!(info.sources.iter().map(|x| x.time).collect::<Vec<_>>(), [1_750_000_001.0, 1_750_000_002.5]);
        // One begun after it is by the new epoch.
        let later = Call { start_s: 3.0, sources: vec![src(7, 3.0)], ..Default::default() };
        assert_eq!(s.call_info(&later).start_time, 1_750_000_013.0);
        // Unit events, status and the like: by the epoch at their own time.
        assert_eq!(s.wall(3.0), 1_750_000_013.0);
        assert_eq!(s.wall(0.5), 1_750_000_000.5);
    }

    /// The status' `systemNames` and `systemIds` name the same systems, by the number calls and audio
    /// carry: the ones recorded, trunked first, whatever their ids and places in the config.
    #[test]
    fn the_status_names_and_numbers_the_same_systems() {
        let p25 = |id: u32, name: &str, on: bool| json!({ "id": id, "shortName": name, "enabled": on, "sites": [{ "id": id, "controlChannelsHz": [851000000] }] });
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [p25(9, "wmata", true), p25(2, "off", false), p25(3, "dcfd", true)],
            "conventional": [{ "id": 4, "shortName": "conv", "channels": [{ "freqHz": 851200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let ToClient::Status { status, .. } = s.status_message(0.0) else { unreachable!() };
        assert_eq!(status["systemNames"], json!(["wmata", "dcfd", "conv"]));
        assert_eq!(status["systemIds"], json!([9, 3, 4]));
        for (i, id) in status["systemIds"].as_array().unwrap().iter().enumerate() {
            assert_eq!(json!(s.system_id(i as u16)), *id, "what its audio goes by");
        }
    }

    /// A system switched off while recording: the status says so, and it's switched on again. One
    /// not in this run can't be (the next Start has it).
    #[test]
    fn a_system_switched_off_says_so_in_the_status() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "id": 4, "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let enabled = |s: &Session| match s.status_message(0.0) {
            ToClient::Status { status, .. } => status["systems"].as_array().unwrap().iter().map(|v| (v["shortName"].clone(), v["enabled"].clone())).collect::<Vec<_>>(),
            _ => unreachable!(),
        };
        assert_eq!(enabled(&s), [(json!("conv"), json!(true))]);
        s.set_system_enabled(SystemId(4), false).unwrap();
        assert_eq!(enabled(&s), [(json!("conv"), json!(false))], "still the run's: its card says Not recording");
        s.set_system_enabled(SystemId(4), true).unwrap();
        assert_eq!(enabled(&s), [(json!("conv"), json!(true))]);
        assert!(s.set_system_enabled(SystemId(9), true).unwrap_err().contains("next Start"));
    }

    /// A radio released while recording: the status says so until it's resumed.
    #[test]
    fn a_released_radio_says_so_in_the_status() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let released = |s: &Session| match s.status_message(0.0) {
            ToClient::Status { sources, .. } => sources[0]["released"].clone(),
            _ => unreachable!(),
        };
        assert_eq!(released(&s), json!(false));
        s.source_released(0, true);
        assert_eq!(released(&s), json!(true));
        s.source_released(0, false);
        assert_eq!(released(&s), json!(false));
        s.source_released(5, true);
    }
}

#[cfg(test)]
mod patch_tests {
    use super::*;

    /// A patched call names the talkgroups patched with its own (its own aside, which the call
    /// names), to plugins and to the interface alike: one list, by the system's talkgroups ("": none).
    #[test]
    fn a_calls_patched_talkgroups_are_named() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let named = |number: u32, tag: &str| trunk_core::trunk::Talkgroup { number, alpha_tag: tag.into(), ..Default::default() };
        let system = s.system_id(0);
        s.set_talkgroup(system, 202, Some(trunk_core::trunk::TalkgroupRow { tg: named(202, "EMS"), ..Default::default() }));
        let patched = Call { talkgroup: 101, talkgroup_info: Some(named(101, "Fire Dispatch")), patched_talkgroups: vec![101, 202, 303], ..Default::default() };
        let info = s.call_info(&patched);
        assert_eq!(info.patched_talkgroups, [101, 202, 303]);
        assert_eq!(info.talkgroup_tag, "Fire Dispatch");
        assert_eq!(info.patched, [TalkgroupName { talkgroup: 202, alpha_tag: "EMS".into() }, TalkgroupName { talkgroup: 303, alpha_tag: String::new() }]);
        // The interface's call lists the same ones.
        let view = call_view(&patched, "conv", s.patched(&patched).iter().map(tg_view).collect());
        assert_eq!(view["patched"], json!([{ "talkgroup": 202, "alphaTag": "EMS" }, { "talkgroup": 303, "alphaTag": "" }]));
        // On the wire a talkgroup with no name has no `alpha_tag`.
        assert_eq!(serde_json::to_value(&info).unwrap()["patched"], json!([{ "talkgroup": 202, "alpha_tag": "EMS" }, { "talkgroup": 303 }]));
        let alone = Call { talkgroup: 101, talkgroup_info: Some(named(101, "Fire Dispatch")), ..Default::default() };
        assert!(s.call_info(&alone).patched.is_empty(), "not patched: none");
        // Its talkgroup a radio: a live call says so, as its record does.
        let private = Call { unit_to_unit: true, ..alone.clone() };
        for (c, uu) in [(&alone, false), (&private, true)] {
            assert_eq!((s.call_info(c).unit_to_unit, call_view(c, "conv", vec![])["unitToUnit"].as_bool()), (uu, Some(uu)));
        }
    }
}

#[cfg(test)]
mod tone_tests {
    use super::*;

    /// A tone on a conventional channel names its talkgroup as its call does
    /// (by the channel's row): in the log, the dashboard's feed and plugins' event.
    #[test]
    fn a_tone_names_its_talkgroup_everywhere_it_goes() {
        use trunk_core::dsp::inband::{pattern::{Pattern, PatternKind}, Origin};
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.plugin_topics.tone_patterns = true;
        let pattern = Pattern { kind: PatternKind::TwoTone, hz: vec![470.5, 1034.7], lengths: vec![1.0, 3.0], digits: String::new(), knox: false, cycles: 0, format: Some("Quick Call II"), start: 0, len: 0, origin: Origin::Audio };
        let heard = trunk_core::trunk::PatternHeard { system: 0, site: None, call_id: 7, talkgroup: 1, alpha_tag: "Fire Dispatch".into(), src: 0, pattern, signals: vec!["FD_PAGE".into()], decrypted: false, time_s: 1.0 };
        let mut out = Vec::new();
        s.handle(Event::TonePattern(heard), &mut out);
        assert!(s.log.iter().any(|l| l.kind == "tonePattern" && l.text.starts_with("TG 1 Fire Dispatch: ")), "{:?}", s.log);
        let plugin = out.iter().find_map(|o| match o { Output::Plugin(HostMessage::TonePattern(e)) => Some(e.alpha_tag.clone()), _ => None });
        assert_eq!(plugin.as_deref(), Some("Fire Dispatch"));
        let feed = out.iter().find_map(|o| match o { Output::Message(ToClient::MonitorEvent(b)) => b.get("alphaTag").cloned(), _ => None });
        assert_eq!(feed, Some(json!("Fire Dispatch")));
    }

    /// A conventional system of one channel, for the runs below.
    fn wood() -> Config {
        serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap()
    }

    /// A run started again on what outlives it (the platform's [`Shared`]: the radio registry, the
    /// monitor, and with them the plugins and the web, which keep a call by its number) numbers its
    /// calls on from the last run's, never from 1 again (#406). A session of its own (a replay, the
    /// browser build) numbers from 1.
    #[test]
    fn a_restarted_run_numbers_its_calls_on_from_the_last() {
        let shared = Shared::new();
        let run = || Session::on(shared.clone(), wood(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let first = run();
        let a: Vec<_> = (0..3).map(|_| first.engine.call_ids().next()).collect();
        drop(first);
        let b = run().engine.call_ids().next();
        assert!(a.iter().all(|&a| b > a), "the second run's first call {b} after the first's {a:?}");
        assert_eq!(Session::new(wood(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap().engine.call_ids().next(), 1);
    }

    /// #406 as reported: a tone heard on a call an earlier run didn't keep stays in the registry
    /// (it outlives the run); the next run's call isn't that call, so the tone isn't filed with it,
    /// its ▶ doesn't play it, and its path doesn't go to the store. Only the tone heard on the call
    /// that was saved is.
    #[test]
    fn a_restarted_run_files_no_tone_with_an_earlier_runs_call() {
        use trunk_core::dsp::inband::{pattern::{Pattern, PatternKind}, Origin};
        let shared = Shared::new();
        let run = || Session::on(shared.clone(), wood(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let tone = |call_id, talkgroup| {
            let pattern = Pattern { kind: PatternKind::TwoTone, hz: vec![470.5, 1034.7], lengths: vec![1.0, 3.0], digits: String::new(), knox: false, cycles: 0, format: None, start: 0, len: 0, origin: Origin::Audio };
            Event::TonePattern(trunk_core::trunk::PatternHeard { system: 0, site: None, call_id, talkgroup, alpha_tag: String::new(), src: 0, pattern, signals: vec![], decrypted: false, time_s: 1.0 })
        };
        let mut out = Vec::new();
        let mut first = run();
        let unkept = first.engine.call_ids().next();
        first.handle(tone(unkept, 2), &mut out);
        drop(first);
        let mut second = run();
        let kept = second.engine.call_ids().next();
        second.handle(tone(kept, 1), &mut out);
        let call = Call { id: kept, talkgroup: 1, freq_hz: 155_200_000, start_s: 99.0, last_update_s: 104.0, ..Default::default() };
        second.saved(&call, kept as u64, "wood/2026/12/13/1-1765600000_155200000.0.wav", 1000);
        let changes = shared.radio.lock().unwrap().take_changes();
        let filed: Vec<_> = changes.iter().flat_map(|(_, c)| c.tone_paths.iter().map(|(_, tg, path)| (*tg, path.as_str()))).collect();
        assert_eq!(filed, [(1, "wood/2026/12/13/1-1765600000_155200000.0.wav")], "only the tone heard on the saved call (TG 1), not the first run's (TG 2)");
    }

    /// A call lost says so once, with why: recorded and not kept (with what it
    /// had), or never recorded for want of a radio; one passed over on purpose doesn't.
    #[test]
    fn a_lost_call_is_said_once_with_why() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "id": 5, "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let call = |id, reason| Call { id, talkgroup: 1, freq_hz: 155_200_000, start_s: 1.0, last_update_s: 16.0, reason, ..Default::default() };
        let record = trunk_recorder_plugin::CallRecord { call_num: 7, short_name: "wood".into(), talkgroup: 1, freq: 155_200_000, start_time_ms: 1_000, stop_time_ms: 16_000, source_num: 0, recorder_num: 0, ..Default::default() };
        let unsaved = trunk_core::trunk::Unsaved { call: Call { recording: true, ..call(7, None) }, call_num: 7, why: trunk_core::trunk::NotSaved::Silent, record, frames: 0, bad_frames: 0 };
        let mut out = Vec::new();
        s.handle(Event::NotSaved(unsaved), &mut out);
        s.handle(Event::CallEnd(call(8, Some(NotRecorded::NoRecorder))), &mut out);
        s.handle(Event::CallEnd(call(9, Some(NotRecorded::Encrypted))), &mut out);
        let dropped: Vec<Value> = out.iter().filter_map(|o| match o { Output::Message(m @ ToClient::CallDropped(_)) => Some(m.to_value()), _ => None }).collect();
        assert_eq!(dropped.len(), 2, "the encrypted grant isn't lost: {dropped:?}");
        let pick = |v: &Value| (v["callNum"].clone(), v["system"].clone(), v["stage"].clone(), v["why"].clone(), v["lengthS"].clone());
        assert_eq!(pick(&dropped[0]), (json!(7), json!("wood"), json!("notSaved"), json!("silent"), json!(15.0)));
        assert_eq!((&dropped[0]["source"], &dropped[0]["voiceFrames"], dropped[0].get("site")), (&json!(5), &json!(0), None), "what it had (its source by id, not its place); a conventional call has no site");
        assert_eq!(pick(&dropped[1]), (json!(8), json!("wood"), json!("notRecorded"), json!("noRecorder"), json!(15.0)));
        assert_eq!((dropped[1].get("source"), dropped[1].get("voiceFrames")), (None, None), "never recorded");
    }

    /// A call the platform couldn't keep is lost as the engine's are: capture rules hear it, the log
    /// says it, interfaces are told, and it is counted once, by its channel and why, with its system's
    /// figure the sum.
    #[test]
    fn a_call_the_platform_lost_is_lost_as_the_engines_are() {
        use trunk_core::metrics::Sink;
        #[derive(Default)]
        struct Counters(std::collections::BTreeMap<String, u64>);
        impl Sink for Counters {
            fn counter(&mut self, name: &str, total: u64) {
                self.0.insert(name.to_string(), total);
            }
            fn gauge(&mut self, _: &str, _: f64) {}
        }
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.want_facts = true;
        let call = Call { id: 7, talkgroup: 1, freq_hz: 155_200_000, start_s: 1.0, last_update_s: 16.0, recording: true, ..Default::default() };
        let record = trunk_recorder_plugin::CallRecord { call_num: 7, short_name: "wood".into(), talkgroup: 1, freq: 155_200_000, start_time_ms: 1_000, stop_time_ms: 16_000, call_length: 4.0, ..Default::default() };
        let mut out = Vec::new();
        s.lost_by_platform(LostCall { call: call.clone(), record: record.clone(), why: NotSaved::WriteFailed, detail: Some("Disk full".into()), frames: None }, &mut out);
        s.lost_by_platform(LostCall { call, record, why: NotSaved::NoData, detail: None, frames: None }, &mut out);
        s.flush(&mut out);
        let facts: Vec<&Value> = out.iter().filter_map(|o| match o { Output::Fact { on: "call.not_saved", facts } => Some(facts), _ => None }).collect();
        assert_eq!(facts.len(), 2);
        assert_eq!((&facts[0]["call"]["not_saved"], &facts[0]["call"]["call_length"], &facts[0]["call"]["audio_s"]), (&json!("writeFailed"), &json!(15.0), &json!(4.0)), "on the air, and the audio it had");
        let logged: Vec<&Body> = out.iter().filter_map(|o| match o { Output::Log(r) if matches!(r.body, Body::Dropped(_)) => Some(&r.body), _ => None }).collect();
        assert_eq!(logged, [&Body::Dropped(NotSaved::WriteFailed), &Body::Dropped(NotSaved::NoData)]);
        let dropped: Vec<Value> = out.iter().filter_map(|o| match o { Output::Message(m @ ToClient::CallDropped(_)) => Some(m.to_value()), _ => None }).collect();
        assert_eq!((dropped[0]["why"].clone(), dropped[0]["detail"].clone(), dropped[1]["why"].clone()), (json!("writeFailed"), json!("Disk full"), json!("noData")));
        let mut c = Counters::default();
        s.engine.report(&[Some(String::from("src"))], &mut c);
        let get = |k: &str| c.0.get(k).copied();
        assert_eq!((get("sys/wood/ch/155200000/notSaved/why/writeFailed"), get("sys/wood/ch/155200000/notSaved/why/noData")), (Some(1), Some(1)), "counted where it was heard");
        assert_eq!((get("sys/wood/notSaved"), get("sys/wood/notSaved/why/writeFailed"), get("sys/wood/notSaved/why/noData")), (Some(2), Some(1), Some(1)), "its system's is the sum");
    }

    /// A source that failed says when its samples come, once, how long after its first failure, and whether
    /// it had sent any before; not one resumed (that's said), nor one that never failed. While it's down,
    /// its status says since when and when it's tried again, and the log line when; the error itself
    /// is the error alone.
    #[test]
    fn a_source_back_after_failing_says_so() {
        const EPOCH: f64 = 1.75e12;
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "name": "County" }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), EPOCH, &|_| None, |_| 0).unwrap();
        // What the log says by `at` s; `samples`: some came.
        let by = |s: &mut Session, at: f64, samples: bool| {
            if samples {
                s.push_iq(0, IqSlice::U8(&[128; 4096]), 0, EPOCH + at * 1000.0);
            }
            let mut out = Vec::new();
            s.poll(EPOCH + at * 1000.0, &mut out);
            out.into_iter().filter_map(|o| if let Output::Log(r) = o { Some(r) } else { None }).filter(|r| format!("{r:?}").contains("connected")).collect::<Vec<_>>()
        };
        let back = |x: &str| vec![Record::text(Level::Info, None, format!("Source 1 (County): connected {x}"))];
        let status = |s: &Session| {
            let v = s.status_message(0.0).to_value();
            let src = &v["sources"][0];
            (src["downS"].clone(), src["retryS"].clone(), src["lastError"].clone())
        };
        s.source_error(0, "not there", None);
        assert_eq!(by(&mut s, 1.0, false), []);
        assert_eq!(by(&mut s, 4.0, true), back("after 3 s"), "failed from the start: not again");
        assert_eq!(by(&mut s, 5.0, true), [], "once");
        assert_eq!(status(&s).0, json!(null), "up");
        s.source_error(0, "dropped", Some(Duration::from_secs(4)));
        let t = EPOCH / 1000.0 + 5.0;
        assert_eq!(status(&s), (json!(t), json!(t + 4.0), json!("dropped")), "down since, tried again at, the error alone");
        let said: Vec<_> = s.records.iter().map(|r| format!("{r:?}")).filter(|r| r.contains("dropped")).collect();
        assert!(said.iter().any(|r| r.contains("Source 1 (County): dropped; trying again in 4 s")), "{said:?}");
        assert_eq!(by(&mut s, 6.0, false), []);
        s.source_error(0, "not there", Some(Duration::from_secs(8)));
        assert_eq!(by(&mut s, 50.0, false), []);
        assert_eq!(status(&s).0, json!(t), "from its first failure in a row");
        assert_eq!(status(&s).1, json!(null), "its try is past: being tried");
        // Its problem lasts while it's down, however long the tries between take; once back, a minute after its last error.
        let error = |s: &Session| s.meas.problems().iter().any(|p| p.what.kind() == "radioError");
        assert_eq!(by(&mut s, 120.0, false), []);
        assert!(error(&s), "not back yet");
        assert_eq!(by(&mut s, 126.0, true), back("again after 2 min"), "from the first failure");
        assert_eq!(by(&mut s, 128.0, true), []);
        assert!(!error(&s), "back");
        s.source_error(0, "dropped", None);
        assert_eq!(by(&mut s, 130.0, false), []);
        s.source_released(0, true);
        s.source_released(0, false);
        assert_eq!(by(&mut s, 140.0, true), [], "resumed");
    }

    /// A source's series go by the radio it opened, known as it opens: two that say one serial go by
    /// their numbers; one resumed onto another radio goes by that one, its meter's totals from 0.
    #[test]
    fn a_source_goes_by_the_radio_it_opened() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "id": 4, "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000 }, { "id": 9, "type": "rtlsdr", "serial": "", "centerHz": 158000000, "rateHz": 2400000 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let keys = |s: &Session| (s.source_key(0), s.source_key(1));
        let opened = |serial: &str| OpenedRadio { serial: serial.into(), model: "Blog V4".into() };
        assert_eq!(keys(&s), (None, None), "not opened: not known");
        s.source_opened(0, opened("00000001"));
        assert_eq!(keys(&s), (Some("src/rtlsdr-00000001".into()), None));
        s.meas.meter(0).push_iq(IqSlice::U8(&[255, 0]));
        s.source_opened(1, opened("00000001"));
        assert_eq!(keys(&s), (Some("src/4".into()), Some("src/9".into())), "one serial: by their numbers");
        assert_eq!(s.meas.meter(0).samples, 0, "its series start afresh");
        s.source_opened(1, opened("00000300"));
        assert_eq!(keys(&s), (Some("src/rtlsdr-00000001".into()), Some("src/rtlsdr-00000300".into())), "resumed onto another radio");
        let status = s.status_message(0.0).to_value();
        assert_eq!((&status["sources"][1]["key"], &status["sources"][1]["device"]), (&json!("src/rtlsdr-00000300"), &json!({ "kind": "rtlsdr", "serial": "00000300" })));
    }

    /// A share that keeps failing is a problem of its system's in the `stats` message, a suggestion, and an
    /// event; taken, it's gone.
    #[test]
    fn a_share_that_keeps_failing_is_its_systems_problem() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 855000000, "rateHz": 2400000 }],
            "systems": [{ "id": 4, "shortName": "dcfd", "type": "p25", "enabled": true, "share": true, "sites": [{ "enabled": true, "controlChannelsHz": [855200000] }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let mut t = 1.75e12;
        let mut told = |s: &mut Session| {
            let mut out = Vec::new();
            for _ in 0..12 {
                t += 1000.0;
                s.poll(t, &mut out);
            }
            let (mut now, mut events) = (Value::Null, Vec::new());
            for m in out.iter().filter_map(|o| if let Output::Message(m) = o { Some(m) } else { None }) {
                match m {
                    ToClient::Stats { problems, .. } => now = json!(problems.iter().filter(|p| p.what.kind() == "updateFailing").collect::<Vec<_>>()),
                    ToClient::MonitorEvent(b) if b["problem"]["what"]["kind"] == "updateFailing" => events.push(format!("{} {}", b["kind"].as_str().unwrap(), b["system"].as_str().unwrap())),
                    _ => {}
                }
            }
            (now, events)
        };
        for _ in 0..2 {
            s.share_done("dcfd", 1.75e12, Err("HTTP 500".into()));
        }
        assert_eq!(told(&mut s), (json!([]), vec![]));
        s.share_done("dcfd", 1.75e12, Err("HTTP 500".into()));
        let (now, events) = told(&mut s);
        assert_eq!((&now[0]["about"], &now[0]["level"], &now[0]["what"]), (&json!({ "of": "system", "id": 4 }), &json!("info"), &json!({ "kind": "updateFailing", "service": "directory", "error": "HTTP 500" })));
        assert_eq!(events, ["problem dcfd"]);
        s.share_done("dcfd", 1.75e12, Ok(None));
        assert_eq!(told(&mut s), (json!([]), vec!["problemGone dcfd".to_string()]));
    }

    /// An RTL-SDR whose samples hardly move (the corpus capture at 25 dB:
    /// ±3 counts) has its `gainLow` problem after a minute, an event once it's news; turned up, it
    /// goes. Clipping is still its own. A gain the tuner vouches for is neither.
    #[test]
    fn a_source_too_quiet_for_a_minute_is_an_event() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        // (Its series and events go by the radio it opens.)
        s.source_opened(0, OpenedRadio { serial: "00000201".into(), model: String::new() });
        let iq = |counts: u8| (0..4096).map(|i| if i % 2 == 0 { 128 + counts } else { 127 - counts }).collect::<Vec<u8>>();
        let mut t = 1.75e12;
        // (Its meter and ticks alone: a second of 2.4 MS/s through the engine each would be slow.)
        let mut seconds = |s: &mut Session, b: &[u8], n: usize| {
            let mut kinds = Vec::new();
            for _ in 0..n {
                t += 1000.0;
                s.meas.meter(0).push_iq(IqSlice::U8(b));
                s.meas.set_now(t / 1000.0);
                let mut out = Vec::new();
                let facts = source_facts(&s.cfg, &s.engine, &s.stats, t / 1000.0);
                s.meas.tick(t, 0.0, &s.engine, &|_, _| (String::new(), String::new()), decode_sites, &|| facts.clone(), &Vec::new, &mut out);
                kinds.extend(out.iter().filter_map(|o| match o {
                    Output::Message(ToClient::MonitorEvent(b)) => Some((format!("{}:{}", b["kind"].as_str().unwrap_or(""), b["problem"]["what"]["kind"].as_str().unwrap_or("")), b["problem"]["what"].get("peakDb").cloned())),
                    _ => None,
                }));
            }
            kinds
        };
        let quiet = |kind: &str| (format!("{kind}:gainLow"), Some(json!(-31.0)));
        assert_eq!(seconds(&mut s, &iq(3), 75), [quiet("problem")]);
        let recent = s.meas.shared().monitor.lock().unwrap().recent();
        assert_eq!((&recent[0]["problem"]["about"], &recent[0]["title"], &recent[0]["device"]), (&json!({ "of": "source", "id": s.cfg.sources[0].id }), &json!("Source 1"), &json!({ "kind": "rtlsdr", "serial": "00000201" })), "by its number, named as it was, and its radio");
        assert_eq!(seconds(&mut s, &iq(20), 60).into_iter().map(|k| k.0).collect::<Vec<_>>(), ["problemGone:gainLow"], "gone, as it last was");
        let rails: Vec<u8> = (0..4096).map(|i| if i % 2 == 0 { 255 } else { 0 }).collect();
        assert_eq!(seconds(&mut s, &rails, 12).first().map(|k| k.0.as_str()), Some("problem:clipping"));
        // The gain tuner found none better: as quiet again, its gain isn't low (on the dashboard either).
        s.gain_tuned(Some(s.cfg.sources[0].id));
        assert!(seconds(&mut s, &iq(3), 75).iter().all(|k| !k.0.ends_with("gainLow")));
        assert!(s.meas.problems().is_empty(), "{:?}", s.meas.problems());
        s.gain_tuned(None);
        assert_eq!(seconds(&mut s, &iq(3), 11), [quiet("problem")]);
    }

    /// Only the systems a plugin takes the frames of keep them: the engine is told each one's as they change.
    #[test]
    fn frames_are_kept_for_the_systems_asked_for() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [
                { "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "p25", "name": "Fire Dispatch" }] },
                { "shortName": "iron", "channels": [{ "freqHz": 155400000, "mode": "p25", "name": "Police" }] }
            ]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let kept = |s: &mut Session| {
            s.set_keep_frames();
            s.engine.systems().iter().map(|c| c.keep_frames).collect::<Vec<_>>()
        };
        assert_eq!(kept(&mut s), [false, false]);
        s.plugin_topics.frames = [s.system_id(1)].into();
        assert_eq!(kept(&mut s), [false, true]);
        s.plugin_topics.frames.clear();
        assert_eq!(kept(&mut s), [false, false]);
    }

    /// Live voice's frames are built only while plugins take topic `voice` or
    /// interfaces listen with it, and go to interfaces only in the second case.
    #[test]
    fn live_voice_is_built_for_whoever_takes_it() {
        use trunk_recorder_plugin::{Codec, FrameKind, VoiceFrame};
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
        let audio = LiveAudio { call_id: 7, system: 0, talkgroup: 1, unit: 0, samples: vec![0.0; 160], frames: vec![frame], decrypted: false };
        let live = |s: &mut Session| {
            let mut out = Vec::new();
            s.handle(Event::Audio(audio.clone()), &mut out);
            out.into_iter().find_map(|o| match o { Output::Audio { voice, voice_listened, .. } => Some((voice.is_some(), voice_listened)), _ => None }).unwrap()
        };
        assert_eq!(live(&mut s), (false, false), "nobody takes it");
        s.plugin_topics.voice = true;
        assert_eq!(live(&mut s), (true, false), "plugins only");
        s.plugin_topics.voice = false;
        s.set_topics(crate::stats::Topics::new([Topic::Voice.name()]));
        assert_eq!(live(&mut s), (true, true), "an interface listens with voice");
    }

    /// A radio's control channel events are built only while plugins take
    /// topic `unit` or an interface subscribes to it, and go to each that does.
    #[test]
    fn unit_events_go_to_whoever_takes_them() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 858000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "shortName": "dcfd", "type": "p25", "sites": [{ "name": "north", "controlChannelsHz": [857_987_500.0] }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let aff = trunk_core::trunk::Message { kind: trunk_core::trunk::MessageType::Affiliation, source: 1234, talkgroup: 101, ..Default::default() };
        let sent = |s: &mut Session| {
            let mut out = Vec::new();
            s.handle(Event::Message { site: 0, msg: aff.clone() }, &mut out);
            let topic = out.iter().find_map(|o| match o { Output::Topic { topic, msg: ToClient::UnitEvent { event } } => Some((topic.clone(), event.clone())), _ => None });
            let plugin = out.iter().find_map(|o| match o { Output::Plugin(HostMessage::Unit(e)) => Some(e.clone()), _ => None });
            (topic, plugin)
        };
        let (topic, plugin) = sent(&mut s);
        assert!(topic.is_none() && plugin.is_none(), "nobody takes them");
        s.plugin_topics.units = true;
        let (topic, plugin) = sent(&mut s);
        assert!(topic.is_none() && plugin.is_some(), "plugins only");
        s.plugin_topics.units = false;
        s.set_topics(crate::stats::Topics::new([Topic::Unit.name()]));
        let (topic, plugin) = sent(&mut s);
        let (topic, e) = topic.expect("to the topic");
        assert!(plugin.is_none());
        assert_eq!((topic.as_str(), e.short_name.as_str(), e.site.as_str(), e.what.key(), e.unit, e.talkgroup), ("unit", "dcfd", "north", "affiliation", 1234, Some(101)));
    }

    /// Where a talkgroup and a radio were heard is kept for a system of several sites, by site id;
    /// a system of one site keeps nothing more than it did.
    #[test]
    fn only_a_system_of_several_sites_keeps_where_it_was_heard() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 858000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [
                { "shortName": "one", "type": "p25", "sites": [{ "name": "north", "controlChannelsHz": [857_987_500.0] }] },
                { "shortName": "many", "type": "p25", "sites": [{ "name": "east", "controlChannelsHz": [858_237_500.0] }, { "name": "west", "controlChannelsHz": [858_487_500.0] }] }
            ]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        assert_eq!((s.sited(Some(0)), s.sited(Some(1)).is_some(), s.sited(Some(2)).is_some(), s.sited(None)), (None, true, true, None));
        let mut out = Vec::new();
        for site in 0..3u16 {
            let system = s.system_of(site);
            s.handle(Event::Message { site, msg: trunk_core::trunk::Message { kind: trunk_core::trunk::MessageType::Affiliation, source: 1000 + site as i64, talkgroup: 101, ..Default::default() } }, &mut out);
            let call = trunk_core::trunk::Call { system, site: Some(site), talkgroup: 101, freq_hz: 860_000_000, reason: Some(trunk_core::trunk::calls::NotRecorded::NoSource), start_s: 0.0, last_update_s: 5.0, ..Default::default() };
            s.handle(Event::CallStart(call.clone()), &mut out);
            s.handle(Event::CopyEnd(call), &mut out);
        }
        let radio = s.meas.shared().radio.lock().unwrap();
        let reg = |i: u16| &radio.systems[&s.system_id(i)];
        let one = reg(0);
        assert!(one.tgs[&101].sites.is_empty() && one.units[&1000].aff_site.is_none() && one.freqs[&860_000_000].sites.is_empty(), "one site: nothing more kept");
        let many = reg(1);
        assert_eq!(many.freqs[&860_000_000].sites.iter().map(|x| x.0 .0).collect::<Vec<_>>(), [s.site_id(Some(1)), s.site_id(Some(2))]);
        assert_eq!(many.tgs[&101].sites.iter().map(|x| x.site).collect::<Vec<_>>(), [s.site_id(Some(1)), s.site_id(Some(2))].map(trunk_core::trunk::SiteId));
        assert_eq!(many.units[&1002].aff_site, Some(trunk_core::trunk::SiteId(s.site_id(Some(2)))));
        drop(radio);
        // Switched off, or writing as little as can be: nothing kept by site.
        s.cfg.storage.site_activity = false;
        assert_eq!(s.sited(Some(1)), None);
        s.cfg.storage = crate::config::StorageSettings { low_write: true, ..Default::default() };
        assert_eq!(s.sited(Some(1)), None);
    }

    /// What a radio does is one event, whichever part of the engine heard it: a control channel
    /// message, a position in a call's voice or a data message, an alias; an emergency alarm and
    /// a private call as the others. The `unit` topic has all of them as the registry does, and
    /// a message that isn't one (a group grant, a status) none.
    #[test]
    fn what_a_radio_does_is_one_event() {
        use trunk_core::trunk::{Message, MessageType};
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 858000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "systems": [{ "shortName": "dcfd", "type": "p25", "sites": [{ "name": "north", "controlChannelsHz": [857_987_500.0] }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.plugin_topics.units = true;
        let mut out = Vec::new();
        let msg = |kind, source, talkgroup, emergency| Event::Message { site: 0, msg: Message { kind, source, talkgroup, emergency, ..Default::default() } };
        for ev in [
            msg(MessageType::EmergencyAlarm, 77, 101, true),
            msg(MessageType::UuVGrant, 78, 79, false),
            msg(MessageType::Grant, 80, 101, false),
            msg(MessageType::Registration, 0, 0, false),
            Event::UnitPosition { system: 0, unit: 81, lat: 38.9, lon: -77.0, talkgroup: 101 },
            Event::UnitAlias { system: 0, unit: 82, alias: "ENGINE 1".into(), talkgroup: 0 },
        ] {
            s.handle(ev, &mut out);
        }
        let told: Vec<UnitEvent> = out.iter().filter_map(|o| match o { Output::Plugin(HostMessage::Unit(e)) => Some(e.clone()), _ => None }).collect();
        assert_eq!(told.iter().map(|e| (e.what.key(), e.unit)).collect::<Vec<_>>(), [("emergency_alarm", 77), ("private_call", 78), ("position", 81), ("alias", 82)], "a group grant, and a message of no radio, are none");
        assert_eq!((told[0].emergency, told[0].talkgroup, told[0].site.as_str()), (true, Some(101), "north"));
        assert_eq!((told[1].talkgroup, told[1].alpha_tag.as_str()), (Some(79), ""), "the radio called isn't a talkgroup");
        assert_eq!((&told[2].what, told[2].talkgroup, told[2].site.as_str()), (&UnitWhat::Position { lat: 38.9, lon: -77.0 }, Some(101), ""), "no one site tells a position");
        assert_eq!((&told[3].what, told[3].talkgroup), (&UnitWhat::Alias { text: "ENGINE 1".into() }, None));
        // The browsers' alias comes from it, as the topic's does.
        assert!(out.iter().any(|o| matches!(o, Output::Message(ToClient::UnitAlias { system, unit: 82, alias }) if system == "dcfd" && alias == "ENGINE 1")));
    }

    /// A tap's chunks go out named for their system; a stream is saved — one path from its
    /// first chunk to its last, beside the system's calls — only when a row of the config
    /// says so. The engine is told each system's taps: the rows' and the plugins'.
    #[test]
    fn a_taps_stream_is_saved_when_a_row_says_so() {
        use trunk_core::trunk::{Tap, TapChunk, TapSet};
        use trunk_recorder_plugin::TapData;
        let cfg = |taps: serde_json::Value| -> Config {
            serde_json::from_value(json!({
                "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
                "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }],
                "recording": { "taps": taps }
            }))
            .unwrap()
        };
        let chunk = |stream: u64, seq: u32, last: bool| TapChunk {
            tap: Tap::FmDiscriminator,
            stream,
            seq,
            first: seq == 0,
            last,
            offset: seq as u64 * 4,
            system: 0,
            system_id: 0,
            short_name: String::new(),
            freq_hz: 155.2e6,
            slot: 0,
            call_id: None,
            talkgroup: None,
            unit: None,
            voice_mode: None,
            decrypted: false,
            time: 0.0,
            data: TapData::Pcm { rate: 22_050, samples: vec![0; 4] },
            notes: Vec::new(),
        };
        let sent = |s: &mut Session, c: TapChunk| {
            let mut out = Vec::new();
            s.handle(Event::Tap { time_s: 10.0, chunk: c }, &mut out);
            out.into_iter().find_map(|o| match o { Output::Tap { chunk, save } => Some((chunk, save)), _ => None }).unwrap()
        };
        // No row: a plugin's alone. On in the engine, not saved.
        let mut s = Session::new(cfg(json!([])), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.set_taps();
        assert_eq!(s.taps, vec![TapSet::NONE]);
        s.plugin_topics.taps = TapSet::of([Tap::FmDiscriminator]);
        s.set_taps();
        assert_eq!(s.taps, vec![TapSet::of([Tap::FmDiscriminator])]);
        let (c, save) = sent(&mut s, chunk(1, 0, true));
        assert_eq!((c.short_name.as_str(), c.system_id, save), ("wood", s.system_id(0).0, None));
        assert!(c.time > 1.7e9);
        // A row: every chunk of the stream under the path its first was given.
        let mut s = Session::new(cfg(json!([{ "tap": "fm.discriminator" }])), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.set_taps();
        assert_eq!(s.taps, vec![TapSet::of([Tap::FmDiscriminator])]);
        let (c, first) = sent(&mut s, chunk(7, 0, false));
        let path = first.expect("saved");
        let start = c.time as i64;
        assert!(path.starts_with("wood/") && path.ends_with(&format!("/{start}_155200000-tap_7.fm.discriminator")), "{path}");
        assert_eq!(sent(&mut s, chunk(7, 1, false)).1.as_deref(), Some(path.as_str()));
        assert_eq!(sent(&mut s, chunk(7, 2, true)).1.as_deref(), Some(path.as_str()));
        assert!(s.tap_files.is_empty(), "forgotten at its end");
        // A row for another system alone: not this one's.
        let mut s = Session::new(cfg(json!([{ "tap": "fm.discriminator", "systems": [4_000_000] }])), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.set_taps();
        assert_eq!(s.taps, vec![TapSet::NONE]);
        assert_eq!(sent(&mut s, chunk(1, 0, true)).1, None);
    }
}
#[cfg(test)]
mod name_tests {
    use super::*;

    /// A talkgroup a conventional row names is named so where there's no call
    /// at hand (plugins' unit events, decodeDetail), as the Radio pages name
    /// it: the one lookup, not the system's talkgroups alone.
    #[test]
    fn a_conventional_rows_talkgroup_is_named_by_the_book() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "wood", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire Dispatch" }] }]
        }))
        .unwrap();
        let s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        assert_eq!(s.alpha_tag(0, 155_200), "Fire Dispatch");
        assert_eq!(tg_names(&s.meas.shared().names.lock().unwrap(), s.system_id(0), [155_200, 7]), [json!({ "talkgroup": 155_200, "alphaTag": "Fire Dispatch" }), json!({ "talkgroup": 7, "alphaTag": "" })]);
    }
}

#[cfg(test)]
mod watched_tests {
    use super::*;
    use trunk_core::dmr::trunking::{CarrierStatus, SiteStatus, SysCode, Variant};
    use trunk_core::trunk::message::ChannelEntry;

    /// A DMR site's detail in the one shape: its facts, the rest channel named so, a carrier's own colour code,
    /// both slots' calls, and its number from the channel table (learned).
    #[test]
    fn a_dmr_sites_detail_is_the_one_shape() {
        let d = SiteStatus {
            variant: Some(Variant::CapacityPlus),
            color_code: Some(1),
            sys_code: Some(SysCode(0xb013)),
            rest: Some((3, 463_375_000)),
            keyed: true,
            channels: vec![ChannelEntry { number: 2, hz: 463_375_000, configured: false }],
            carriers: vec![CarrierStatus { hz: 463_375_000, control: true, color_code: Some(3), slots: [Some((11, 5)), None] }],
        };
        let w = WatchedDetail::of(&ProtocolStatus::Dmr(d), &|tg| format!("TG {tg}")).unwrap();
        assert_eq!(serde_json::to_value(&w.facts).unwrap(), json!([{ "label": "CC", "value": "1" }, { "label": "Rest LSN", "value": "3", "freqHz": 463_375_000u64 }, { "label": "Keyed" }]));
        let c = &w.carriers[0];
        assert_eq!((c.role, c.number, c.learned, c.other.as_deref()), (Some("rest"), Some(2), true, Some("CC 3")));
        assert_eq!(c.calls, [Some(CarrierCall { talkgroup: 11, alpha_tag: "TG 11".into(), source: 5 }), None]);
        assert_eq!((w.kind, w.number, w.slots, w.sys_code.as_ref().map(|c| c.model)), (Some("DMR Capacity Plus"), "Channel", 2, Some("Large")));
        assert!(WatchedDetail::of(&ProtocolStatus::P25, &|_| String::new()).is_none());
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;

    /// A call changing as it runs (another radio talking) is told to plugins that take
    /// `call.update`, and only to them; a second site's copy of it isn't.
    #[test]
    fn a_calls_changes_reach_plugins_that_take_them() {
        let cfg: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire" }] }]
        }))
        .unwrap();
        let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        let mut call = trunk_core::trunk::Call { talkgroup: 1001, ..Default::default() };
        call.sources.push(trunk_core::trunk::CallSource { src: 1234567, time_s: 1.0, ..Default::default() });
        let updates = |s: &mut Session, c: &trunk_core::trunk::Call| {
            let mut out = Vec::new();
            s.handle(Event::CallUpdate(c.clone()), &mut out);
            out.into_iter().filter_map(|o| if let Output::Plugin(HostMessage::CallUpdate(c)) = o { Some(c) } else { None }).collect::<Vec<_>>()
        };
        assert!(updates(&mut s, &call).is_empty(), "no plugin asked");
        s.plugin_topics.call_updates = true;
        let got = updates(&mut s, &call);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].talkgroup, got[0].sources.iter().map(|x| x.unit).collect::<Vec<_>>()), (1001, vec![1234567]));
    }
}

//! Trunked systems above the radio(s) — Trunk Recorder's
//! monitor_messages() loop plus its recorders, for each system:
//!
//! ```text
//! source(s) u8 IQ → Channelizer per source
//!   control channel head → receiver bank → TSDU groups → TSBKs → P25Parser → CallManager
//!   CallManager → RecorderHost::record → a voice head on whichever source covers the
//!     frequency (with pre-roll) → receiver bank → VoiceTracker → audio
//!     (Phase 2 TDMA: H-DQPSK receiver → slot framer → TdmaTracker, one head
//!     for both slots)
//!   call end → Concluded (TR JSON + audio)
//! ```
//!
//! Several sources (dongles) feed every system: each system's control channel
//! runs on the source that covers it, each voice channel on the source that
//! covers its frequency. The systems share the sources and the recorder pool;
//! each has its own control channel, band plan, talkgroups and calls, and its
//! own time — its control channel's sample clock. A system may have several
//! sites ([`SystemConfig::sites`]), each its own [`Trunk`] with its own
//! control channel, sharing the system's talkgroups and rules; a call heard
//! on several sites is recorded on each and the best copy saved (see
//! [`super::multisite`]).
//!
//! Conventional channels (analog FM, P25) ride the same channelizers: see
//! [`super::conventional`]. A config may have trunked systems, conventional
//! channels, or both. Everything that happens is reported as [`Event`]s; the
//! engine does no I/O.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use num_complex::Complex32;

use super::calls::{Call, CallConfig, CallEnd, CallEvent, CallId, CallIds, CallManager, NotRecorded, NotSaved, Policy, RecorderHost, TalkgroupFilter};
use super::conventional::{ConvChannel, ConvConfig, ConvMode, ConvOut, Conventional};
use super::frames::after_fade;
use super::message::{AdjacentSite, Message, MessageType, Neighbours};
use super::multisite::{Held, Kept, LiveKey, MultiSite, Recent, Saving};
use trunk_recorder_plugin::{CallCopy, CopyFate};
use super::record::{save_call, RecordedOn, SaveContext};
use super::recorded::{Recorded, Seam};
use super::record::{Concluded, SaveRules};
use super::tally::{self, FrameCount};
use super::talkgroups::Talkgroups;

use super::wall::WallEpoch;
use super::tape::{ControlTape, Tapes, VoiceTape};
use super::taps::{OnAir, Streams, TapChunk, TapSet};
use super::voice::TrackerOut;
use super::units::{UnitAlias, UnitAliases, UnitNameRow, UnitTags};
use super::identity::{IdField, Identity};
use super::control::{self, CarrierPlan, ControlChannel, Protocol, ProtocolStatus, Step};
use super::voice::{self, ChannelQuality, CipherId, CodecTables, Decoding, Slots, VoiceDecoder, VoiceKind, VoiceParams, VoiceSpec, SLOTS};
use crate::alias::Alias;
use trunk_recorder_plugin::SystemKind;
use crate::dsp::inband::pattern::{Pattern, PatternKind};
use crate::dsp::inband::signal::{matching, Signal};
use crate::dsp::audio_in::{AudioIn, Stereo};
use crate::dsp::iq_slice::IqSlice;
use crate::dsp::{ChannelWidth, Channelizer, Front, HeadId, NoiseFloor, MIN_CHANNEL_RATE};
use crate::finder::{self, Finder, Wants};
use crate::mbe;
use crate::metrics::{self, Scoped, Sink};
use crate::p25::alias::AliasLc;
use crate::p25::crypt::Keyring;
use crate::p25::diversity::BankConfig;
use crate::dsp::fm::ChannelFilter;
use crate::smartnet::Bandplan;

/// A SmartNet system (its control channels are SmartNet, not P25).
#[derive(Clone, Debug)]
pub struct SmartnetConfig {
    pub bandplan: Bandplan,
    /// Voice mode of a talkgroup whose grant was never heard: analog FM?
    pub analog_default: bool,
}

/// Analog voice squelch: carrier this far above the noise floor, dB.
const ANALOG_SQUELCH_DB: f64 = 6.0;

/// Samples of a stream's silence [`Engine::push_gap`] pushes at a time.
const GAP_CHUNK: u64 = 32768;
/// Default guard band at each edge of a source, Hz: channels this close to
/// the band's edge aren't used (the SDR's anti-alias roll-off is there).
pub const DEFAULT_GUARD_HZ: f64 = 75_000.0;
/// No good control message for this long → hunt to the next control channel.
const CC_HUNT_S: f64 = 5.0;
/// A site whose control channel is on another carrier than the one received (TETRA's main carrier):
/// when it couldn't be received there, how long until it's tried again, s.
const MAIN_RETRY_S: f64 = 300.0;
/// ... which is another carrier's frequency, and not the same one's put a little off, this far away, Hz.
const MAIN_APART_HZ: u64 = 10_000;
/// AutoTune measures a control channel only with something good from it this recently, s.
const MEASURE_GOOD_S: f64 = 1.0;
/// A control channel that falls silent between calls is on the air this long after a block
/// heard, good or lost, s ([`SiteStatus::air_s`]): a DMR call's embedded link control comes
/// every 360 ms.
const AIR_HOLD_S: f64 = 1.0;

#[derive(Clone, Debug, Default)]
pub struct SourceConfig {
    /// Its id: what a call's copy names the radio it was recorded on by ([`CallCopy::source_id`]).
    pub id: SourceId,
    pub center_hz: f64,
    pub rate_hz: f64,
    /// Correct channels for the frequency error measured on its control
    /// channels and its calls' voice (Trunk Recorder's autoTune). Measured either way.
    pub auto_tune: bool,
    /// Left unused at each edge, Hz (see [`DEFAULT_GUARD_HZ`]).
    pub guard_hz: f64,
    /// It gives audio, demodulated already (an internet stream), not a radio's IQ: it has no
    /// band, so no frequency is on it, and its conventional channels are the rows with none
    /// ([`ConvChannel::heard_on`]); `rate_hz` is the audio's ([`crate::dsp::audio_in`]).
    pub audio: bool,
}

impl SourceConfig {
    /// How far from its centre a channel may be, Hz (a stream's: none).
    pub fn usable_half_width(&self) -> f64 {
        if self.audio { 0.0 } else { usable_half_width(self.rate_hz, self.guard_hz) }
    }

    /// Whether, tuned where it is, it reaches a channel at `hz` (a stream reaches none).
    pub fn reaches(&self, hz: f64) -> bool {
        !self.audio && (hz - self.center_hz).abs() <= self.usable_half_width()
    }
}

/// How far from a source's centre a channel may be, Hz: half its bandwidth
/// less the guard band (never under a quarter of the bandwidth).
pub fn usable_half_width(rate_hz: f64, guard_hz: f64) -> f64 {
    (rate_hz / 2.0 - guard_hz.max(0.0)).max(rate_hz / 4.0)
}

/// The sources a system or a conventional channel may be received on, by
/// position in [`EngineConfig::sources`]: any (the default), or only those
/// listed (none, when the radios it names aren't there).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Pins(Option<Vec<usize>>);

impl Pins {
    pub fn any() -> Pins {
        Pins(None)
    }
    pub fn only(sources: Vec<usize>) -> Pins {
        Pins(Some(sources))
    }
    pub fn allows(&self, source: usize) -> bool {
        self.0.as_ref().is_none_or(|v| v.contains(&source))
    }
    /// The first of `n` sources it allows that `reaches`: where a channel
    /// opens. Every choice of a source for a frequency is this one — the
    /// engine's, conventional channels', placing sources, Setup's.
    pub fn first(&self, n: usize, reaches: impl Fn(usize) -> bool) -> Option<usize> {
        (0..n).find(|&i| self.allows(i) && reaches(i))
    }
}


/// A system's number in the config, the same across renames and runs: what
/// what's kept of it outside a run (its calls in the store, its names, its
/// plugins' delays) goes by. 0: none given (a system built in code, as in tests).
/// Within a run the engine knows its systems by their place (`Call::system`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SystemId(pub u32);

impl From<SystemId> for i64 {
    fn from(id: SystemId) -> i64 {
        i64::from(id.0)
    }
}

impl std::fmt::Display for SystemId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A site's number in the config, as [`SystemId`] is a system's: the same
/// across renames and runs, never given twice (any system's sites), so it
/// alone says which site. 0: none given. Within a run the engine knows sites
/// by their place (`Call::site`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SiteId(pub u32);

impl std::fmt::Display for SiteId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A source's number in the config, as [`SiteId`] is a site's: the same
/// across edits (a serial, an address, a move in the list) and runs, never
/// given twice, so it alone says which source. What a source's series,
/// events, saved tune and `receiveOn` are kept by; its label and title are
/// only what it is called. 0: none given. Within a run the engine knows
/// sources by their place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub u32);

impl std::fmt::Display for SourceId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A system: what it decides about its calls, once for all of it, and where
/// they come from — its sites, each a control channel to follow, or (none)
/// the conventional channels that name it ([`ConvChannel::system`]). A call
/// heard on several of its sites is one call ([`super::multisite`]).
#[derive(Clone, Debug)]
pub struct SystemConfig {
    /// Its number in the config ([`SystemId`]).
    pub id: SystemId,
    /// Its folder and record name (Trunk Recorder's shortName), as at Start.
    pub short_name: String,
    pub calls: CallConfig,
    pub save: SaveRules,
    /// The most a tone's level may vary, dB, and still be one: a patched analog feed's tones fade
    /// and dip more than a native P25 channel's (the detector's default:
    /// [`crate::dsp::inband::audio::TONE_STEADY_DB`]). Its trunked and conventional calls alike.
    pub tone_steady_db: f32,
    /// How its decoded voice sounds.
    pub sound: mbe::Sound,
    pub talkgroups: Talkgroups,
    /// The talkgroups it records ([`Policy::picked`]); empty: every one.
    pub picked: TalkgroupFilter,
    /// Its own names for its radios (the unit names file).
    pub unit_tags: UnitTags,
    /// Its encryption keys (P25): voice it has the key for is decrypted.
    pub keys: Option<Arc<Keyring>>,
    /// The signal taps on for its channels ([`super::taps`]).
    pub taps: TapSet,
    /// Its calls keep their vocoder frames, to be saved with ([`Concluded::frames`]).
    pub keep_frames: bool,
    /// Trunked: its sites (one at least). Conventional: none.
    pub sites: Vec<SiteConfig>,
    /// The tone signals it sends, by id.
    pub signals: Vec<Signal>,
    /// The sources its channels may be received on.
    pub pins: Pins,
    /// Multi-site: the site (by name) to keep calls from when their
    /// talkgroup's row names none ([`Trunk::preferred_for`]).
    pub preferred_site: String,
}

impl SystemConfig {
    /// A trunked system of these sites, with default rules.
    pub fn trunked(short_name: &str, sites: Vec<SiteConfig>) -> Self {
        SystemConfig { sites, ..Self::conventional(short_name) }
    }

    /// A conventional system (no sites), with default rules.
    pub fn conventional(short_name: &str) -> Self {
        SystemConfig {
            id: SystemId::default(),
            short_name: short_name.into(),
            calls: CallConfig::default(),
            save: SaveRules::default(),
            tone_steady_db: crate::dsp::inband::audio::TONE_STEADY_DB,
            sound: mbe::Sound::default(),
            talkgroups: Talkgroups::default(),
            picked: TalkgroupFilter::default(),
            unit_tags: UnitTags::default(),
            keys: None,
            taps: TapSet::NONE,
            keep_frames: false,
            sites: Vec::new(),
            signals: Vec::new(),
            pins: Pins::any(),
            preferred_site: String::new(),
        }
    }

    pub fn is_conventional(&self) -> bool {
        self.sites.is_empty()
    }

    /// What its call managers go by while recording (both can change then).
    pub fn policy(&self) -> Policy<'_> {
        Policy { talkgroups: &self.talkgroups, picked: &self.picked, can_decrypt: self.keys.as_ref().is_some_and(|k| !k.is_empty()) }
    }

    /// What its voice channels are decoded with, trunked or conventional: its sound, keys, taps and
    /// tone steadiness, with the receivers, analog tuning and codec tables of the channel's radio.
    pub fn decoding(&self, bank: BankConfig, analog: crate::dsp::AnalogTuning, codecs: CodecTables) -> Decoding {
        Decoding { sound: self.sound, bank, analog, keys: self.keys.clone(), taps: self.taps, keep_frames: self.keep_frames, tone_steady_db: self.tone_steady_db, codecs }
    }

    /// How its site `site` is named outside the engine.
    pub fn site_key<'a>(&'a self, site: &'a SiteConfig) -> SiteKey<'a> {
        SiteKey { system: &self.short_name, site: &site.name }
    }
}

/// How a site is named outside the engine: its system's short name, and
/// its own name when that is another (a system of one site usually has
/// none of its own). Every name for a site — its stats, its files, its log
/// lines — comes from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiteKey<'a> {
    pub system: &'a str,
    pub site: &'a str,
}

impl<'a> SiteKey<'a> {
    /// Its own name, when it has one other than its system's.
    pub fn own_name(&self) -> Option<&'a str> {
        Some(self.site).filter(|s| !s.is_empty() && *s != self.system)
    }

    /// Where its control channel's stats go: `sys/<system>`, or
    /// `sys/<system>/site/<site>` for a site with a name of its own.
    pub fn stats_key(&self) -> String {
        let sys = metrics::system_key(self.system);
        self.own_name().map_or_else(|| sys.clone(), |s| format!("{sys}/site/{}", metrics::key_part(s)))
    }

    /// The name its files (band plan) are kept under: `<system>`, or `<system>.<site>`.
    pub fn file_stem(&self) -> String {
        self.own_name().map_or_else(|| self.system.to_string(), |s| format!("{}.{s}", self.system))
    }
}

/// `<system>`, or `<system>/<site>` (log lines).
impl std::fmt::Display for SiteKey<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.own_name() {
            Some(s) => write!(f, "{}/{s}", self.system),
            None => f.write_str(self.system),
        }
    }
}

/// One site of a trunked system: a control channel to follow.
#[derive(Clone, Debug)]
pub struct SiteConfig {
    /// Its number in the config ([`SiteId`]).
    pub id: SiteId,
    /// Its name, unique in its system (left empty, the engine gives it its
    /// system's short name): the talkgroup file's Preferred Site, its band
    /// plan's file.
    pub name: String,
    pub control_channels: Vec<f64>,
    /// Receivers for its control and voice channels (the modulation).
    pub bank: BankConfig,
    /// Only follow a control channel whose identity agrees (a field left
    /// None matches anything) — keeps a site off a neighbour's control channel.
    pub expect: Identity,
    /// Its trunking protocol (P25 by default).
    pub protocol: Protocol,
}

impl Default for SiteConfig {
    fn default() -> Self {
        SiteConfig { id: SiteId::default(), name: String::new(), control_channels: vec![], bank: BankConfig::default(), expect: Identity::default(), protocol: Protocol::P25 }
    }
}

/// Every site of `systems`, numbered as calls number them ([`Call::site`]):
/// each system's in turn, as (its system's number, the site).
pub fn sites(systems: &[SystemConfig]) -> impl Iterator<Item = (u16, &SiteConfig)> {
    systems.iter().enumerate().flat_map(|(i, s)| s.sites.iter().map(move |site| (i as u16, site)))
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// The systems, trunked and conventional: [`Call::system`] indexes
    /// them, and [`Call::site`] their sites in order ([`sites`]).
    pub systems: Vec<SystemConfig>,
    pub sources: Vec<SourceConfig>,
    /// Seconds of air a voice channel replays from before its grant.
    pub preroll_s: f64,
    /// Recorders shared by every system.
    pub max_recorders: usize,
    /// Wall-clock epoch ms at sample-clock time 0.
    pub epoch_ms_at_zero: f64,
    /// Receivers for conventional P25 channels.
    pub bank: BankConfig,
    /// Conventional channels, energy-detected on whichever source covers them.
    pub conventional: Vec<ConvChannel>,
    pub conv: ConvConfig,
    /// Keep what each channel receives ([`super::tape`]): off, it costs nothing.
    pub tapes: bool,
    /// Save a call heard on several sites of one system once ([`super::multisite`]).
    pub drop_duplicates: bool,
    /// The codec tables that don't come with the app, shared with whoever looks for them: a voice
    /// whose codec has none isn't recorded ([`NotRecorded::NoDecoder`]) until they're found.
    pub codecs: CodecTables,
    /// The sequence its calls are numbered from: by default its own, from 1. The app hands each run
    /// the one it keeps for as long as it runs, so a run started again doesn't number a call as one
    /// before it was (#406: what outlives a run, the radio registry's tones or a plugin, kept the
    /// earlier call by its number and took the new one for it).
    pub call_ids: CallIds,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            systems: vec![],
            sources: vec![],
            preroll_s: 1.0,
            max_recorders: 32,
            epoch_ms_at_zero: 0.0,
            bank: BankConfig::default(),
            conventional: vec![],
            conv: ConvConfig::default(),
            tapes: false,
            drop_duplicates: true,
            codecs: CodecTables::default(),
            call_ids: CallIds::default(),
        }
    }
}

/// How much an [`Event::Note`] matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteLevel {
    /// What the system said of itself, or what was learned.
    Info,
    /// Something wrong (another system's control channel, a channel not in the table).
    Warning,
}

/// A recording call's live audio, as heard: its PCM, the vocoder frames that
/// was made from, and who was talking.
#[derive(Clone, Debug)]
pub struct LiveAudio {
    pub call_id: CallId,
    pub system: u16,
    pub talkgroup: u32,
    /// Who is talking (0: not known).
    pub unit: u32,
    /// 8 kHz.
    pub samples: Vec<f32>,
    /// The vocoder frames it was made from (none: analog).
    pub frames: Vec<super::frames::VoiceFrame>,
    /// The call is encrypted on the air, so this is of a cipher we hold the key for.
    pub decrypted: bool,
}

impl LiveAudio {
    /// Voice of call `call_id` of `system` (`call`: its copy, None when it's gone already), trunked or conventional;
    /// `recorded_decrypted`: its recording found it decrypted ([`Call::decrypted_voice`]). Fail closed: digital voice
    /// of a call that's gone is not known to be clear, and isn't given to a plugin as if it were.
    pub fn of(call_id: CallId, system: u16, call: Option<&Call>, samples: Vec<f32>, frames: Vec<super::frames::VoiceFrame>, recorded_decrypted: bool) -> LiveAudio {
        let decrypted = call.map_or(!frames.is_empty(), |c| c.decrypted_voice(recorded_decrypted));
        let (talkgroup, unit) = call.map_or((0, 0), |c| (c.talkgroup, c.talker().map_or(0, |s| s.src)));
        LiveAudio { call_id, system, talkgroup, unit, samples, frames, decrypted }
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    /// A transmission on a frequency nobody asked for ([`Engine::find_signals`]).
    Found(finder::Heard),
    /// Site `site` tuned a control channel.
    ControlChannel { site: u16, freq_hz: u64 },
    /// A control channel message of site `site`.
    Message { site: u16, msg: Message },
    /// Something worth a log line about system `system` (its site `site`,
    /// for what a control channel did): news (a colour code, a channel
    /// learned) or, as a warning, something wrong.
    Note { system: u16, site: Option<u16>, level: NoteLevel, text: String },
    /// A part of the engine panicked and was reset, recording going on ([`crate::panics`]).
    Reset(crate::panics::Reset),
    /// A call began, changed or ended: once, however many sites it's heard
    /// on ([`MultiSite`]): from its first copy's start to its last one's end,
    /// under the first's id.
    CallStart(Call),
    CallUpdate(Call),
    CallEnd(Call),
    /// One site's copy of a call began or ended (for the log, a voice channel's use).
    CopyStart(Call),
    CopyEnd(Call),
    Audio(LiveAudio),
    /// System `system` (any of its sites) heard a radio's talker alias it didn't know (or knew by another name).
    UnitAlias { system: u16, unit: u32, alias: String, talkgroup: u32 },
    /// A frequency of system `system` is identified by this FCC call sign
    /// (Motorola's base station ID: a control channel's for one of its
    /// channels, or a voice channel's for itself). Each time it's heard anew.
    CallSign { system: u16, freq_hz: u64, call_sign: String },
    /// A radio gave a GPS position (decimal degrees); talkgroup 0 for standalone data.
    UnitPosition { system: u16, unit: u32, lat: f64, lon: f64, talkgroup: u32 },
    Concluded(Concluded),
    /// A piece of a signal tap's stream ([`super::taps`]), short of what the host knows (the
    /// system's name, the time of day). `time_s`: sample-clock seconds.
    Tap { time_s: f64, chunk: TapChunk },
    /// A recorded call wasn't saved: no audio, or less than its system's minimum.
    NotSaved(super::record::Unsaved),
    /// Multi-site: `call` was another site's copy of `kept` (saved instead).
    Duplicate { call: Call, kept: Call },
    /// A conventional transmission no channel row took (it had another
    /// code, or none where every row has one): its frequency and code.
    ConvSkipped { freq_hz: u64, code: String },
    /// A call's tones made a pattern (a page, an alert, digits, a Morse ID),
    /// as soon as nothing can add to it: a second after its last tone.
    TonePattern(PatternHeard),
}

/// A tone pattern heard on a call, and the system's signals it is.
#[derive(Clone, Debug)]
pub struct PatternHeard {
    pub system: u16,
    /// Trunked: the site whose copy of the call it was heard on.
    pub site: Option<u16>,
    pub call_id: CallId,
    pub talkgroup: u32,
    /// The talkgroup's name, as the call has it ("": none). A conventional channel's comes from
    /// its row, which the system's talkgroup list doesn't hold.
    pub alpha_tag: String,
    /// The radio talking where it starts (0: not known).
    pub src: u32,
    pub pattern: Pattern,
    /// The ids of the system's signals it is ([`SystemConfig::signals`]).
    pub signals: Vec<String>,
    /// Heard in voice decrypted with the system's keys.
    pub decrypted: bool,
    /// Sample-clock seconds.
    pub time_s: f64,
}

/// One site's state, for the interface.
#[derive(Clone, Debug, Default)]
pub struct SiteStatus {
    /// The number its calls carry (`Call::site`). Sites without a control
    /// channel are left out of [`Status::sites`], so this isn't always the
    /// position there.
    pub site: u16,
    /// Its system's number (`Call::system`), id and short name.
    pub system: u16,
    pub system_id: SystemId,
    pub short_name: String,
    /// The site's name and id ([`SiteConfig::name`], [`SiteConfig::id`]).
    pub site_name: String,
    pub site_id: SiteId,
    /// Its series' key ([`SiteKey::stats_key`]).
    pub key: String,
    /// Its protocol, as calls name it ([`Protocol::kind`]).
    pub kind: SystemKind,
    /// Its control channel's clock.
    pub now_s: f64,
    pub control_channel_hz: Option<u64>,
    /// The source its control channel is received on (none: hunting with none open).
    pub source: Option<usize>,
    /// The sources its calls' copies have been recorded on this run, in order ([`tally::CopyTally::radios`]):
    /// with `source`, the radios the site is heard on.
    pub voice_sources: Vec<usize>,
    pub identity: Identity,
    pub good: u64,
    pub bad: u64,
    /// Seconds its control channel was on the air, so far: the decode rate is `good` over it.
    /// All of them for one that sends all the time; for one that falls silent between calls
    /// ([`super::control::ControlChannel::quiet_s`]: Capacity Plus, XPT, LTR), those within
    /// a second (`AIR_HOLD_S`) of a block heard, good or lost, so a quiet site isn't decoding badly.
    pub air_s: f64,
    /// What `good` and `bad` count ([`super::control::ControlChannel::blocks`]).
    pub blocks: &'static str,
    /// Its control channel's symbol rate, when it counts the air its blocks account for.
    pub symbol_rate: Option<u32>,
    /// The identity fields its protocol states.
    pub id_fields: &'static [IdField],
    pub modulation: &'static str,
    pub active_calls: usize,
    pub recording: usize,
    pub calls_concluded: u64,
    /// The control channel is another site's (see [`SiteConfig::expect`]).
    pub mismatch: Option<String>,
    /// What's received is one of the site's other carriers: where it says its control channel is,
    /// Hz, while that can't be received (no source covers it, or it doesn't decode).
    pub control_elsewhere_hz: Option<u64>,
    /// Neighbouring sites its control channel announces.
    pub adjacent: Vec<AdjacentSite>,
    /// The FCC call signs its control channel's base station IDs say
    /// (Motorola's MOT_BSI_GRANT), each with the channel it's for, Hz: a
    /// site's licenses can be several, one a channel. Never another site's.
    pub callsigns: Vec<(String, u64)>,
    /// The system's own clock, as its control channel last said it (P25's
    /// SYNC_BCST): when it was heard, on the engine's clock (s), the time
    /// the system said then, Unix ms, and whether it vouched for it. Never
    /// another site's.
    pub system_time: Option<(f64, i64, bool)>,
    /// Patches standing now: (supergroup, the talkgroups patched into it).
    pub patches: Vec<(u32, Vec<u32>)>,
    /// A trunked DMR site: its kind, rest channel, channel table, carriers.
    pub protocol: ProtocolStatus,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    /// The first source's sample clock.
    pub now_s: f64,
    pub sites: Vec<SiteStatus>,
    pub active_calls: usize,
    /// Recorders in use (trunked calls; conventional channels don't use the pool).
    pub recording: usize,
    pub channels_open: usize,
    /// Conventional channels with a head open (a signal on them now).
    pub conventional_open: usize,
    pub calls_concluded: u64,
    /// Each system being recorded (a trunked one with a site running, a
    /// conventional one with channels), in order; its sites are in `sites`.
    pub systems: Vec<SystemStatus>,
    /// Each source's frequency error, as measured and as corrected, and its voice channels.
    pub sources: Vec<SourceReport>,
    /// What's left off after its decoding panicked ([`crate::panics::Resets`]), until recording
    /// starts again.
    pub left_off: Vec<LeftOff>,
}

/// A part of the run left off after its decoding panicked ([`crate::panics::Resets`], [`Status::left_off`]).
#[derive(Clone, Debug, PartialEq)]
pub enum LeftOff {
    /// A site: its control channel.
    Site(SiteId),
    /// A trunked system's voice channel or a conventional channel: its system's number and its
    /// frequency, Hz.
    Channel { system: u16, freq_hz: f64 },
}

/// A system being recorded, trunked or conventional, as [`Engine::status`] reports it.
#[derive(Clone, Debug, Default)]
pub struct SystemStatus {
    /// Its number (`Call::system`) and short name.
    pub system: u16,
    pub short_name: String,
    pub active_calls: usize,
    /// Recorders its trunked calls use.
    pub recording: usize,
    /// Its conventional frequencies with a signal on them now.
    pub conventional_open: usize,
    pub calls_concluded: u64,
}

/// One channel the engine listens to, as the dashboard shows it ([`Engine::channels`]).
#[derive(Clone, Debug)]
pub struct ChannelSnapshot {
    /// The system it is for, and its site (none: a conventional channel).
    pub system: u16,
    pub site: Option<u16>,
    pub freq_hz: u64,
    pub source: usize,
    pub kind: ChannelKind,
    /// The power in the channel and the noise floor under it, dBFS per FFT bin.
    pub power_db: f64,
    pub noise_db: f64,
    /// How far above the channel the carrier is, Hz, when a receiver can tell.
    pub offset_hz: Option<f32>,
    /// How well its receiver hears it.
    pub quality: ChannelQuality,
    /// Calls on it now.
    pub calls: usize,
    /// A conventional channel: its rows' names, each once.
    pub names: Vec<String>,
    /// A conventional channel: its open threshold, dB over the noise floor, and whether it's learned
    /// ([`super::auto_squelch`]).
    pub squelch: Option<(f64, bool)>,
    /// A conventional channel: the code its rows record by, when they share one.
    pub access: Option<String>,
}


/// What a channel is to the engine ([`ChannelSnapshot`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChannelKind {
    /// A site's control channel (a DMR site's: the one control is on now).
    #[default]
    Control,
    /// Another carrier a DMR / NXDN site's channels are watched on.
    Carrier,
    Voice,
    /// A conventional frequency, and how it is received.
    Conventional(ConvMode),
}

impl ChannelKind {
    /// As the dashboard names it.
    pub fn name(self) -> &'static str {
        match self {
            ChannelKind::Control => "control",
            ChannelKind::Carrier => "carrier",
            ChannelKind::Voice => "voice",
            ChannelKind::Conventional(_) => "conventional",
        }
    }
}

/// A channel [`Engine::channels`] measures on its source, and what the engine knows of it.
#[derive(Default)]
struct Want {
    system: u16,
    site: Option<u16>,
    hz: f64,
    /// A stream's channel: which of its audio (its `hz` is none).
    pick: Option<Stereo>,
    src: usize,
    kind: ChannelKind,
    /// Half its width, when that may fill a slice of the noise floor ([`ChannelWidth::wide`]).
    wide: Option<f64>,
    offset_hz: Option<f32>,
    quality: ChannelQuality,
    calls: usize,
    names: Vec<String>,
    access: Option<String>,
    /// Conventional: its open threshold, dB, and whether it's learned.
    squelch: Option<(f64, bool)>,
}

/// A channel whose level [`Engine::report`] measures: its series' key (a control channel's
/// `…/cc`), source and frequency; conventional, whether it's open.
struct Leveled {
    key: String,
    src: usize,
    hz: f64,
    pick: Option<Stereo>,
    open: Option<bool>,
    /// As [`Want::wide`].
    wide: Option<f64>,
}

/// Half the width a channel's power is measured over, Hz.
const CC_HALF_HZ: f64 = 3000.0;

/// A source's frequency error (Trunk Recorder's autoTune report), and what it was used for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SourceReport {
    /// Its running score, ppm, against the source's ppm as set (+ = signals
    /// come in high): setting the source's ppm to `ppm − error_ppm` removes it
    /// (as Setup suggests). The median of its last measurements, control
    /// channels' and calls' together. None until one was measured.
    pub error_ppm: Option<f64>,
    /// The correction applied to channels opened now, ppm (0 without autoTune).
    pub applied_ppm: f64,
    /// The correction comes from an earlier run's score (nothing measured yet).
    pub seeded: bool,
    /// Voice channels opened on it this run, and conventional calls begun on it.
    pub voice_channels: u64,
}

/// Measurements kept, control channels' and calls' together (Trunk Recorder
/// keeps the last 20). Their median is the score: a mis-lock or an
/// off-frequency transmitter doesn't move it, drift does.
const TUNE_KEEP: usize = 20;
/// A call counts once it lasted this long, s.
const TUNE_CALL_MIN_S: f64 = 1.0;
/// A control channel is measured this often, s.
const TUNE_EVERY_S: f64 = 10.0;
/// A P25 control channel is reopened at the corrected frequency when it is
/// off by more than this, Hz, but not more often than every TUNE_RETUNE_S.
const TUNE_RETUNE_HZ: f64 = 150.0;
const TUNE_RETUNE_S: f64 = 200.0;

/// Where a source puts its channels: its centre, and the AutoTune
/// correction they are placed with. A channel keeps the one it was placed
/// with; what its receiver measures is on top of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tuning {
    pub center_hz: f64,
    pub ppm: f64,
}

impl Tuning {
    /// Where `hz` is from the centre, corrected, Hz.
    pub fn offset(&self, hz: f64) -> f64 {
        hz * (1.0 + self.ppm * 1e-6) - self.center_hz
    }
    /// The frequency `offset_hz` from the centre, corrected, Hz: [`Tuning::offset`] back.
    pub fn hz(&self, offset_hz: f64) -> f64 {
        (self.center_hz + offset_hz) / (1.0 + self.ppm * 1e-6)
    }
    /// A carrier heard `off` Hz above a channel on `hz` placed with this:
    /// how far it is from `hz` against the ppm set, corrected or not, Hz.
    pub fn error_hz(&self, hz: f64, off: f64) -> f64 {
        off + self.ppm * 1e-6 * hz
    }
}

struct Source {
    /// Every source's settings (the engine's one copy), and which this is.
    cfgs: Arc<[SourceConfig]>,
    index: usize,
    /// Its channelizer (a radio's), or its audio (a stream's).
    front: Front,
    /// Its noise floor, kept up block by block ([`SourceRx::decode_block`]) where something watches the band
    /// all the time: conventional channels. None: nothing does, and it's measured when asked for ([`Source::noise`]).
    watched: Option<NoiseFloor>,
    /// Recent frequency errors measured on it, ppm: its control channels'
    /// (every TUNE_EVERY_S) and its calls' (one each).
    errors: VecDeque<f64>,
    /// The score an earlier run left, ppm, until something is measured.
    seed: Option<f64>,
    /// The correction new channels get, ppm.
    tune_ppm: f64,
    /// Voice channels opened on it this run, and conventional calls begun on it.
    voice_channels: u64,
    /// Being fed silence for samples that never came ([`Engine::push_gap`]).
    in_gap: bool,
    /// u8 IQ: an I byte whose Q comes in the next buffer (a gap between leaves it there).
    half: Option<u8>,
    /// Real samples: the first of a pair whose second comes in the next buffer (a gap between
    /// leaves it there).
    half_real: Option<i16>,
    /// Added to its sample clock to give the engine's clock
    /// ([`Engine::set_clock_offset`]), s.
    clock_offset_s: f64,
}

impl Source {
    fn new(cfgs: &Arc<[SourceConfig]>, index: usize, history_s: f64) -> Source {
        let c = &cfgs[index];
        let front = if c.audio { Front::Audio(AudioIn::new(history_s)) } else { Front::Air(Channelizer::new(c.rate_hz, MIN_CHANNEL_RATE, history_s)) };
        Source { cfgs: cfgs.clone(), index, front, watched: None, errors: VecDeque::new(), seed: None, tune_ppm: 0.0, voice_channels: 0, in_gap: false, half: None, half_real: None, clock_offset_s: 0.0 }
    }
    /// Its settings.
    fn cfg(&self) -> &SourceConfig {
        &self.cfgs[self.index]
    }
    /// A frequency error measured on it (a control channel, a call), ppm.
    fn measured(&mut self, ppm: f64) {
        if !ppm.is_finite() || ppm.abs() > 50.0 {
            return;
        }
        self.errors.push_back(ppm);
        if self.errors.len() > TUNE_KEEP {
            self.errors.pop_front();
        }
        self.retune();
    }
    fn retune(&mut self) {
        if self.cfg().auto_tune {
            self.tune_ppm = self.error_ppm().or(self.seed).unwrap_or(0.0);
        }
    }
    /// The running score: the median of the measurements kept.
    fn error_ppm(&self) -> Option<f64> {
        let mut x: Vec<f64> = self.errors.iter().copied().collect();
        x.sort_by(f64::total_cmp);
        let n = x.len();
        (n > 0).then(|| (x[(n - 1) / 2] + x[n / 2]) / 2.0)
    }
    /// A channel `w` wide at `hz`, corrected; what [`Channelizer::add_wide_head`] gives, and its rate (a narrow
    /// one's: the channelizer's own).
    fn add_head(&mut self, hz: f64, w: ChannelWidth, preroll_s: f64) -> (HeadId, Vec<Complex32>, u64, f64) {
        let offset = self.offset(hz);
        let (head, pre, start) = self.chz_mut().add_wide_head(offset, w.cutoff_hz, preroll_s, w.min_rate);
        (head, pre, start, self.chz().rate_for(w.min_rate))
    }
    /// Its time on the engine's clock: its sample clock, plus its offset.
    fn time(&self) -> f64 {
        self.front.sample_position() as f64 / self.front.fs() + self.clock_offset_s
    }
    /// Its channelizer: a radio's, which every trunked channel is on (a stream's
    /// band reaches no frequency: [`SourceConfig::usable_half_width`]).
    fn chz(&self) -> &Channelizer {
        self.front.air().expect("a channel on a frequency is on a radio")
    }
    fn chz_mut(&mut self) -> &mut Channelizer {
        self.front.air_mut().expect("a channel on a frequency is on a radio")
    }
    /// `power` of it ([`Front::power`], [`NoiseFloor`]) in dBFS: a radio's per FFT bin, a stream's audio's.
    fn dbfs(&self, power: f64) -> f64 {
        self.front.air().map_or_else(|| 10.0 * (power + 1e-14).log10(), |c| metrics::bin_dbfs(power, c.fft_size()))
    }
    /// A channel's power and the noise under it, dBFS: a radio's over ±[`CC_HALF_HZ`] at `hz`
    /// (`wide`: [`NoiseFloor::under`]), a stream's audio `pick`.
    fn level(&self, noise: &NoiseFloor, hz: f64, pick: Option<Stereo>, wide: Option<f64>) -> (f64, f64) {
        let Some(p) = self.front.power(self.offset(hz), CC_HALF_HZ, pick) else { return (f64::NEG_INFINITY, f64::NEG_INFINITY) };
        (self.dbfs(p), self.dbfs(noise.under(self.nominal(hz), wide, pick)))
    }
    /// Its noise floor: as kept up, else as it is now.
    fn noise(&self) -> Cow<'_, NoiseFloor> {
        self.watched.as_ref().map_or_else(|| Cow::Owned(NoiseFloor::now(&self.front)), Cow::Borrowed)
    }
    /// A channel's offset from the tuned centre as set: where the noise under it is looked up, so AutoTune's
    /// correction, moving, doesn't take one at a slice's edge from slice to slice.
    fn nominal(&self, hz: f64) -> f64 {
        hz - self.cfg().center_hz
    }
    /// Where it puts channels now.
    fn tuning(&self) -> Tuning {
        Tuning { center_hz: self.cfg().center_hz, ppm: self.tune_ppm }
    }
    /// A channel's offset from the tuned centre, corrected.
    fn offset(&self, hz: f64) -> f64 {
        self.tuning().offset(hz)
    }
}

struct Channel {
    /// The site whose grant opened it.
    site: u16,
    head: HeadId,
    /// The call on each TDMA slot (Phase 1: slot 0), and what those with none decoded.
    slots: Slots<OnSlot>,
    voice: Box<dyn VoiceDecoder>,
    freq_hz: f64,
    /// Where it was placed.
    tuning: Tuning,
    /// Its power, and the noise floor under it when it opened ([`Reception`]).
    meter: ChannelFilter,
    noise: f64,
    /// What it received ([`EngineConfig::tapes`]).
    tape: Option<VoiceTape>,
    /// Its signal taps' streams.
    streams: Streams,
    /// How its receiver was made (made afresh after a panic, keys as last set).
    spec: VoiceSpec,
}

impl Channel {
    /// The channel is closing: its taps' streams end.
    fn close_taps(&mut self, out: &mut Vec<TapChunk>) {
        let Channel { streams, slots, voice, .. } = self;
        let calls = &slots.calls;
        streams.close(|slot| on_slot(calls, &**voice, slot), out);
    }
}

/// The call on a channel's slot and its talkgroup (with no call, the one the voice channel names), for a tap's chunk.
/// (Its talker is the call's to say: [`Core::emit_taps`].)
fn on_slot(calls: &[Option<OnSlot>; SLOTS], voice: &dyn VoiceDecoder, slot: u8) -> OnAir {
    let slot = (slot as usize % SLOTS) as u8;
    let c = calls[slot as usize];
    OnAir { call_id: c.map(|c| c.id), talkgroup: c.map(|c| c.talkgroup).or_else(|| voice.air(slot).talkgroup), unit: None, voice_mode: voice.resolved().and_then(VoiceKind::mode) }
}

/// A call on a voice channel's slot, and the talkgroup it was granted for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OnSlot {
    id: CallId,
    talkgroup: u32,
}

impl OnSlot {
    fn of(c: &Call) -> Self {
        OnSlot { id: c.id, talkgroup: c.talkgroup }
    }
}

/// A call taking a recorder of the pool.
struct Recording {
    rec: Recorded,
    /// Its slot in the recorder pool (reused once free), and the source it is on.
    on: RecordedOn,
    /// Some of its voice was decrypted: kept here as well as on the call, which may be gone by the time the voice
    /// arrives (a call that expires in the same block), so the audio and the saved call are still known for what they are.
    decrypted: bool,
    /// TETRA: its call's usage marker ([`Call::marker`]; kept here too, for the same reason), and the one its
    /// slot's voice is under now ([`TrackerOut::Marker`]; None: not said since it came onto its channel).
    marker: Option<u8>,
    under: Option<u8>,
    /// That was another than its call's when it was said: another call's voice.
    anothers: bool,
}

impl Recording {
    /// TETRA: its slot's voice is under usage marker `under` from here on, its call's own being `marker` now (None: its
    /// call gone, or never given one). Whether that takes the slot from the call: it had its own voice there until now.
    fn voice_under(&mut self, under: u8, marker: Option<u8>) -> bool {
        let own = self.marker.is_some() && self.under == self.marker;
        self.marker = marker.or(self.marker);
        self.under = Some(under);
        self.anothers = self.marker.is_some_and(|m| m != under);
        own && self.anothers
    }

    /// Its slot's voice is another call's, its call's usage marker being `marker` now.
    fn anothers_voice(&mut self, marker: Option<u8>) -> bool {
        // (Its call may be given that marker since. Given another, what it was hearing is still its own.)
        self.anothers = self.anothers && (marker.is_none() || marker != self.under);
        self.anothers
    }
}

/// A control channel's decoding, shared by its site (which follows what
/// it decodes) and the sources its carriers are on (which feed it).
type Cc = Arc<Mutex<Box<dyn ControlChannel>>>;

/// A control channel carrier on a source: each block its head's output is
/// decoded ([`ControlChannel::push`]) before the system follows the steps.
struct Tap {
    /// Kept when [`EngineConfig::tapes`] (set by [`SourceRx::set_tap`]).
    tape: Option<ControlTape>,
    site: u16,
    /// Its number among the system's carriers (0 for a hunted control channel).
    carrier: usize,
    /// Its frequency.
    freq_hz: f64,
    head: HeadId,
    cc: Cc,
    at: TapTime,
}

/// Where a tap's samples sit on the system's clock.
#[derive(Clone, Copy)]
enum TapTime {
    /// A hunted control channel opened at `start_s`, when its source's clock offset was `offset_s`.
    Hunt { start_s: f64, offset_s: f64 },
    /// A watched carrier whose head began at source sample `start`.
    Watch { start: u64 },
}

/// One source's radio side: its channelizer and everything that decodes its
/// channels each block — voice channels, control channel carriers. Behind a
/// lock of its own, so each source can decode on a thread of its own while
/// the calls are followed in one place ([`Core`]).
struct SourceRx {
    /// Keep tapes of its control channels ([`EngineConfig::tapes`]).
    keep_tapes: Tapes,
    src: Source,
    /// Keyed by (site, frequency): sites never share a voice channel.
    /// (A `BTreeMap`: channels run in one order, run after run.)
    channels: BTreeMap<(u16, u64), Channel>,
    /// In (site, carrier) order.
    taps: Vec<Tap>,
    /// What each site's control channel tells its voice channels (Phase 2: the scrambler key, once it gave it).
    voice_params: Vec<VoiceParams>,
    tout: Vec<(usize, TrackerOut)>,
    /// Its voice channels' panics, by (site, frequency): kept as channels close and open again
    /// on the frequency, so one left off stays off ([`SysHost::open_channel`]).
    resets: BTreeMap<(u16, u64), crate::panics::Resets>,
    /// Finds signals nobody asked for ([`Engine::find_signals`]); none: not wanted, or left off after its panics.
    finder: Option<Finder>,
    finder_resets: crate::panics::Resets,
}

/// What one voice channel's decoding of a block came to, for the calls.
#[derive(Default)]
struct VoiceResult {
    /// (site, call, output), in the order produced.
    routed: Vec<(u16, CallId, TrackerOut)>,
    /// A call's channel power and the noise under it while it carried voice.
    reception: Vec<(CallId, f64, f64)>,
    /// A call's voice frequency error, Hz from nominal.
    freq_error: Vec<(CallId, f64)>,
    /// Its signal taps' chunks.
    tapped: Vec<TapChunk>,
}

/// A control channel carrier's samples from one block: its site, carrier,
/// head, control channel, samples, their first's air time, and their rate.
/// A control channel carrier's samples for a block: its `iq` at `rate`, the first at air time `t0`
/// (for a block [`Channelizer::skipped`], none: `skipped` of them went by).
struct CarrierTap {
    site: u16,
    carrier: usize,
    head: HeadId,
    cc: Cc,
    iq: Vec<Complex32>,
    t0: f64,
    rate: f64,
    skipped: Option<usize>,
}

/// A block of one source, decoded: what its voice channels heard (by
/// channel, in key order) and its control channels' carriers' samples.
struct BlockDsp {
    voice: Vec<VoiceResult>,
    taps: Vec<CarrierTap>,
    /// The source's time at the block's end, its clock offset, and whether it was a gap: samples
    /// that never came ([`Engine::push_gap`]), whose time goes by with nothing heard or measured.
    time: f64,
    in_gap: bool,
    /// The transmissions its [`Finder`] heard.
    found: Vec<finder::Heard>,
}

/// A source's control channels' decoding of a block: per site, its steps
/// and samples, and what else its trunk follows each block, read under the
/// control channel's lock with the decoding (so the trunk needn't take it).
struct CcResult {
    site: u16,
    /// Its decoder panicked (what it said): the site starts afresh ([`Core::after_block`]).
    failed: Option<String>,
    /// The (first) carrier's head.
    head: Option<HeadId>,
    steps: Vec<Step>,
    /// What each step tells the site's voice channels ([`ControlChannel::voice_params`] of its identity).
    params: Vec<VoiceParams>,
    samples: u64,
    notes: Vec<(NoteLevel, String)>,
    /// Watching: the carrier control is on now; hunting: the one the site says it's on.
    control_hz: Option<u64>,
    /// Messages decoded and failed, so far.
    counts: (u64, u64),
    /// How long it may be off the air ([`ControlChannel::quiet_s`]; 0: it sends all the time).
    quiet_s: f64,
    /// How far off the control channel comes in, Hz (AutoTune).
    offset_hz: Option<f32>,
    /// The identity fields it states now ([`ControlChannel::identity_fields`]: DMR's
    /// depend on what it turns out to be).
    id_fields: &'static [IdField],
    /// The block was a gap ([`BlockDsp::in_gap`]): its time isn't the control channel's to be judged by.
    gap: bool,
}

impl SourceRx {
    /// Decode a channel's latest head output (or flush it): its outputs routed to its calls' slots.
    fn decode_channel(&mut self, key: (u16, u64), flush: bool) -> Option<VoiceResult> {
        let SourceRx { src, channels, voice_params, tout, .. } = self;
        let ch = channels.get_mut(&key)?;
        let iq: &[Complex32] = if flush { &[] } else { src.chz().output(ch.head).unwrap_or(&[]) };
        let params = voice_params.get(ch.site as usize).copied().unwrap_or_default();
        tout.clear();
        // (A whole block of gap: its time goes by, with nothing decoded.)
        let skipped = if flush { None } else { src.front.skipped(ch.head) };
        match skipped {
            Some(n) => Radio::skip_channel(ch, n, &params, tout),
            None => Radio::run_channel(ch, iq, &params, tout, flush),
        }
        let mut r = VoiceResult::default();
        // Reception: the channel's power while it carries a call's voice.
        let voiced = |slot: usize| tout.iter().any(|(s, o)| *s % SLOTS == slot && matches!(o, TrackerOut::Audio(..) | TrackerOut::AnalogAudio(_)));
        let on_air: [bool; SLOTS] = std::array::from_fn(voiced);
        if !iq.is_empty() && on_air.contains(&true) {
            let p = ch.meter.meter(iq) as f64;
            for (slot, c) in ch.slots.calls.iter().enumerate() {
                if let Some(c) = c.filter(|_| on_air[slot]) {
                    r.reception.push((c.id, p, ch.noise));
                }
            }
        }
        Radio::route(ch, tout, skipped.unwrap_or(iq.len()), &mut r.routed, &mut r.tapped);
        if let Some(off) = ch.voice.offset_hz() {
            let err = ch.tuning.error_hz(ch.freq_hz, off as f64);
            for c in ch.slots.calls.iter().flatten() {
                r.freq_error.push((c.id, err));
            }
        }
        Some(r)
    }

    /// [`SourceRx::decode_channel`], and if it panics its receiver is made afresh from here on (its
    /// calls go on, missing this block). Once its frequency is left off ([`crate::panics::Resets`])
    /// the channel closes instead, as one whose frequency carries another kind of call now does:
    /// its calls end when their timeout comes, and no call is recorded there again this run.
    fn decode_channel_safely(&mut self, key: (u16, u64), flush: bool) -> Option<VoiceResult> {
        let why = match crate::panics::caught(|| self.decode_channel(key, flush)) {
            Ok(v) => return v,
            Err(why) => why,
        };
        self.tout.clear();
        let t0 = self.src.front.sample_position() as f64 / self.src.cfg().rate_hz + self.src.clock_offset_s;
        let ch = self.channels.get_mut(&key)?;
        if self.resets.entry(key).or_default().panicked(None, Some(ch.site), &crate::panics::channel(ch.freq_hz), &why) {
            ch.spec.t0 = t0;
            ch.voice = voice::build(&ch.spec);
        } else if let Some(ch) = self.channels.remove(&key) {
            self.src.chz_mut().remove_head(ch.head);
        }
        None
    }

    /// A block ran: decode its voice channels; take its carriers' samples for their control channels.
    /// A whole block of gap ([`Channelizer::skipped`]) has none: its time goes by for each of them
    /// ([`VoiceDecoder::skipped`]; a carrier's time from then on starts that much later).
    fn decode_block(&mut self) -> BlockDsp {
        let keys: Vec<(u16, u64)> = self.channels.keys().copied().collect();
        let voice = keys.into_iter().filter_map(|k| self.decode_channel_safely(k, false)).collect();
        let (rate, fs, offset) = (self.src.front.output_rate(), self.src.cfg().rate_hz, self.src.clock_offset_s);
        let block = self.src.front.air().map_or(0, Channelizer::block_len);
        let taps = self
            .taps
            .iter_mut()
            .map(|t| {
                let skipped = self.src.front.skipped(t.head);
                if skipped.is_some() {
                    match &mut t.at {
                        TapTime::Hunt { start_s, .. } => *start_s += block as f64 / fs,
                        TapTime::Watch { start } => *start += block as u64,
                    }
                }
                let iq = self.src.chz().output(t.head).map(|v| v.to_vec()).unwrap_or_default();
                let t0 = match t.at {
                    TapTime::Hunt { start_s, offset_s } => start_s + (offset - offset_s),
                    TapTime::Watch { start } => start as f64 / fs + offset,
                };
                if let Some(tape) = &mut t.tape {
                    // (A tape keeps the air's time: a skipped block is silence on it.)
                    match skipped {
                        Some(n) => tape.push(&vec![Complex32::default(); n], t0 - n as f64 / self.src.chz().head_rate(t.head).unwrap_or(rate)),
                        None => tape.push(&iq, t0),
                    }
                }
                CarrierTap { site: t.site, carrier: t.carrier, head: t.head, cc: t.cc.clone(), iq, t0, rate: self.src.chz().head_rate(t.head).unwrap_or(rate), skipped }
            })
            .collect();
        let in_gap = self.src.in_gap || self.src.front.air().is_some_and(Channelizer::skipped);
        if let Some(floor) = self.src.watched.as_mut().filter(|_| !in_gap) {
            floor.hear(&self.src.front);
        }
        let found = if in_gap { Vec::new() } else { self.find() };
        BlockDsp { voice, taps, time: self.src.time(), in_gap, found }
    }

    /// The block, to its finder: the transmissions heard. One that panics is made afresh, till it's left off.
    fn find(&mut self) -> Vec<finder::Heard> {
        let SourceRx { src, finder, finder_resets, .. } = self;
        let tuning = src.tuning();
        let (Some(f), Some(chz)) = (finder.as_mut(), src.front.air_mut()) else { return Vec::new() };
        let Err(why) = crate::panics::caught(|| f.on_block(chz, tuning, &src.cfgs[..=src.index])) else { return f.take() };
        let wants = f.wants();
        if let Some(f) = finder.take() {
            f.remove(chz);
        }
        if finder_resets.panicked(None, None, "Finding signals", &why) {
            *finder = Some(Finder::new(chz, wants, 1));
        }
        Vec::new()
    }

    fn set_tap(&mut self, mut tap: Tap) {
        if self.keep_tapes.on() {
            tap.tape = Some(ControlTape::new(tap.site, tap.carrier, tap.freq_hz, self.src.front.air().and_then(|c| c.head_rate(tap.head)).unwrap_or(self.src.front.output_rate())));
        }
        self.taps.retain(|t| (t.site, t.carrier) != (tap.site, tap.carrier));
        let at = self.taps.partition_point(|t| (t.site, t.carrier) < (tap.site, tap.carrier));
        self.taps.insert(at, tap);
    }

    fn remove_taps(&mut self, site: u16) {
        self.taps.retain(|t| t.site != site);
    }
}

impl BlockDsp {
    /// Its control channels' samples decoded, each control channel under its own lock.
    fn decode_control(&mut self) -> Vec<CcResult> {
        let mut out: Vec<CcResult> = Vec::new();
        for CarrierTap { site, carrier, head, cc, iq, t0, rate, skipped } in self.taps.drain(..) {
            let mut steps = Vec::new();
            // (Skipped: the site's clock moves on by them all the same.)
            let n = skipped.unwrap_or(iq.len()) as u64;
            let got = {
                let mut cc = cc.held();
                crate::panics::caught(|| {
                    if skipped.is_none() {
                        cc.push(carrier, &iq, t0, rate, &mut steps);
                    }
                    (steps.iter().map(|st| cc.voice_params(&st.identity)).collect::<Vec<_>>(), cc.take_notes(), cc.control_hz(), cc.counts(), cc.quiet_s(), cc.offset_hz(), cc.identity_fields())
                })
            };
            let (params, notes, control_hz, counts, quiet_s, offset_hz, id_fields) = match got {
                Ok(got) => got,
                Err(why) => {
                    out.retain(|r| r.site != site);
                    out.push(CcResult { failed: Some(why), ..CcResult::empty(site) });
                    continue;
                }
            };
            match out.last_mut().filter(|r| r.site == site) {
                // (Its decoder panicked on an earlier carrier: what follows is of no use.)
                Some(r) if r.failed.is_some() => {}
                Some(r) => {
                    r.steps.extend(steps);
                    r.params.extend(params);
                    r.notes.extend(notes);
                    r.samples += n;
                    (r.control_hz, r.counts, r.quiet_s, r.offset_hz, r.id_fields) = (control_hz, counts, quiet_s, offset_hz, id_fields);
                }
                None => out.push(CcResult { site, failed: None, head: Some(head), steps, params, samples: n, notes, control_hz, counts, quiet_s, offset_hz, id_fields, gap: self.in_gap }),
            }
        }
        out
    }
}

impl CcResult {
    /// Nothing decoded, of site `site`.
    fn empty(site: u16) -> Self {
        CcResult { site, failed: None, head: None, steps: Vec::new(), params: Vec::new(), samples: 0, notes: Vec::new(), control_hz: None, counts: (0, 0), quiet_s: 0.0, offset_hz: None, id_fields: &[], gap: false }
    }
}

/// The radio side every site shares: the sources (each behind its lock),
/// the recordings and the recorder pool. Kept apart from the sites' call
/// managers so both can be borrowed at once.
struct Radio {
    rx: Arc<Vec<Mutex<SourceRx>>>,
    /// The sources' settings (each source's own, without its lock).
    cfgs: Arc<[SourceConfig]>,
    /// Each system's sources ([`SystemConfig::pins`]), by system.
    pins: Vec<Pins>,
    recordings: HashMap<CallId, Recording>,
    free_nums: Vec<u32>,
    next_num: u32,
    max_recorders: usize,
    preroll_s: f64,
    /// [`EngineConfig::codecs`].
    codecs: CodecTables,
    /// Where closed channels' tapes go ([`EngineConfig::tapes`]).
    tape_sink: Tapes,
    /// Audio / info produced by the voice channels, as (site, call, output), applied after.
    pending: Vec<(u16, CallId, TrackerOut)>,
    /// The voice channels' signal taps' chunks, reported after ([`Event::Tap`]).
    tapped: Vec<TapChunk>,
    /// Calls followed without a recorder now ([`Call::followed`]): a
    /// recorder's worth of room is kept for recordings.
    followed: usize,
}

impl Radio {
    /// The source `system` receives a channel at `hz` on.
    fn source_for(&self, system: usize, hz: f64) -> Option<usize> {
        let any = Pins::any();
        self.pins.get(system).unwrap_or(&any).first(self.cfgs.len(), |i| self.cfgs[i].reaches(hz))
    }

    fn rx(&self, source: usize) -> MutexGuard<'_, SourceRx> {
        self.rx[source].held()
    }

    /// AutoTune: a call heard on `source` with this frequency error, Hz,
    /// scores it once it lasted (a trunked call; a conventional one on a
    /// channel asked to, [`ConvChannel::tune_ref`]).
    fn score_call(&self, source: usize, call: &Call, freq_error_hz: Option<f64>) {
        let lasted = call.freq_hz > 0 && call.last_update_s - call.start_s >= TUNE_CALL_MIN_S;
        if let (Some(hz), Some(r), true) = (freq_error_hz, self.rx.get(source), lasted) {
            r.held().src.measured(hz / call.freq_hz as f64 * 1e6);
        }
    }

    /// What a voice channel's block came to: its calls' reception and frequency error, its outputs to apply.
    fn take(&mut self, v: VoiceResult) {
        for (id, sig, noise) in v.reception {
            if let Some(r) = self.recordings.get_mut(&id) {
                r.rec.reception.signal(sig);
                r.rec.reception.noise(noise);
            }
        }
        self.pending.extend(v.routed);
        self.tapped.extend(v.tapped);
        for (id, err) in v.freq_error {
            if let Some(r) = self.recordings.get_mut(&id) {
                r.rec.freq_error(err);
            }
        }
    }

    /// Voice channels open, on every source (status and the dashboard's: each source's lock in turn).
    fn channel_count(&self) -> usize {
        self.rx.iter().map(|r| r.held().channels.len()).sum()
    }

    /// Run a channel's decoder over `iq` (then flush it, at the end of
    /// input), collecting what it produced as (slot, output).
    fn run_channel(ch: &mut Channel, iq: &[Complex32], params: &VoiceParams, tout: &mut Vec<(usize, TrackerOut)>, flush: bool) {
        let slots = ch.slots.calls.map(|c| c.is_some());
        if let Some(t) = &mut ch.tape {
            let squelch = t.spec.squelch;
            t.run(iq, *params, slots, squelch);
        }
        ch.voice.set_params(params);
        ch.voice.listen(ch.slots.calls.map(|c| c.map(|c| c.talkgroup)));
        let mut out = Vec::new();
        ch.voice.push(iq, &mut out);
        ch.slots.advance(iq.len());
        if flush {
            ch.voice.flush(&mut out);
        }
        tout.extend(out.into_iter().map(|v| (v.slot as usize, v.out)));
    }

    /// [`Radio::run_channel`] for `n` samples that never came (a whole block of gap): its receiver
    /// is told they went by ([`VoiceDecoder::skipped`]); its tape gets silence, keeping the air's time.
    fn skip_channel(ch: &mut Channel, n: usize, params: &VoiceParams, tout: &mut Vec<(usize, TrackerOut)>) {
        let slots = ch.slots.calls.map(|c| c.is_some());
        if let Some(t) = &mut ch.tape {
            let squelch = t.spec.squelch;
            t.run(&vec![Complex32::default(); n], *params, slots, squelch);
        }
        let mut out = Vec::new();
        ch.voice.skipped(n, &mut out);
        ch.slots.advance(n);
        tout.extend(out.into_iter().map(|v| (v.slot as usize, v.out)));
    }

    /// Hand a channel's outputs for `n` samples to the calls on its slots (a slot's with
    /// none, kept for one put on it later). Its taps' pieces go to their streams instead,
    /// call or none: `tapped` takes the chunks they come to.
    fn route(ch: &mut Channel, tout: &mut Vec<(usize, TrackerOut)>, n: usize, pending: &mut Vec<(u16, CallId, TrackerOut)>, tapped: &mut Vec<TapChunk>) {
        for (slot, o) in tout.drain(..) {
            let Some(o) = ch.streams.sift(slot, o) else { continue };
            if let Some((c, o)) = ch.slots.sort(&*ch.voice, slot, o) {
                pending.push((ch.site, c.id, o));
            }
        }
        let Channel { streams, slots, voice, .. } = ch;
        let calls = &slots.calls;
        streams.flush(n, |slot| on_slot(calls, &**voice, slot), tapped);
    }
}

/// The receiver a voice channel opens with ([`voice::build`]; in a test that asks, one that panics).
fn new_voice(spec: &VoiceSpec) -> Box<dyn VoiceDecoder> {
    #[cfg(test)]
    if tests::VOICE_PANICS.get() {
        return Box::new(tests::PanicsVoice(spec.kind));
    }
    voice::build(spec)
}

/// The recorder host one site's call manager sees.
struct SysHost<'a> {
    radio: &'a mut Radio,
    site: u16,
    /// What its voice channels are decoded with: its analog calls demodulated as its control channel says
    /// ([`ControlChannel::analog`]), its system's keys and signal taps.
    decoding: Decoding,
}

impl SysHost<'_> {
    /// Open `call`'s voice channel on source `src` (a newer call on one
    /// already open takes its slot over, as in Trunk Recorder). `Err` when the
    /// frequency is left off after its decoding's panics ([`SourceRx::resets`]),
    /// or its pre-roll's decoding panicked now: no channel, and that panic
    /// counted against the frequency as any of its decoding's is.
    fn open_channel(&mut self, call: &Call, src: usize) -> Result<(), NotRecorded> {
        let r = &mut *self.radio;
        let kind = call.voice.kind();
        let slot = call.voice.slot().map_or(0, |s| s as usize % SLOTS);
        let key = (self.site, call.freq_hz);
        let mut guard = r.rx[src].held();
        let rx = &mut *guard;
        if rx.resets.get(&key).is_some_and(|n| n.left_off()) {
            return Err(NotRecorded::DecoderFailed);
        }
        if let Some(ch) = rx.channels.get_mut(&key) {
            if ch.voice.kind() == kind {
                // What the slot already heard of it.
                r.pending.extend(ch.slots.put(slot, OnSlot::of(call), Some(call.talkgroup)).map(|o| (self.site, call.id, o)));
                return Ok(());
            }
            // The frequency carries another kind of call now (P25 Dynamic
            // Dual Mode: Phase 1 then Phase 2; SmartNet: analog then
            // digital): a channel of that kind instead. The calls on the old
            // one are over; they end when their timeout comes.
            let mut old = rx.channels.remove(&key).unwrap();
            rx.src.chz_mut().remove_head(old.head);
            old.close_taps(&mut r.tapped);
            keep_tape(&r.tape_sink, &mut old);
        }
        let s = &mut rx.src;
        s.voice_channels += 1;
        let width = kind.width();
        let tuning = s.tuning();
        let (head, pre, start_sample, rate) = s.add_head(call.freq_hz as f64, width, r.preroll_s);
        // The noise under the channel: its analog squelch is this far above it, and reception.
        let floor = s.noise().under(s.nominal(call.freq_hz as f64), width.wide(), None).max(1e-30);
        let noise = s.chz().noise_in_band(floor, ChannelFilter::noise_bandwidth());
        let squelch = s.chz().threshold(floor, ChannelFilter::noise_bandwidth(), ANALOG_SQUELCH_DB);
        let spec = VoiceSpec::for_channel(kind, rate, start_sample as f64 / s.cfg().rate_hz + s.clock_offset_s, call.freq_hz as f64, squelch, &self.decoding);
        let voice = new_voice(&spec);
        let tape = r.tape_sink.on().then(|| VoiceTape::new(spec.clone(), call.freq_hz as f64, Some(r.preroll_s)));
        let mut slots = Slots::new((r.preroll_s * rate) as u64);
        slots.calls[slot] = Some(OnSlot::of(call));
        let streams = Streams::new(self.decoding.taps, call.system, call.freq_hz as f64, rate);
        let mut ch = Channel { site: self.site, head, slots, voice, freq_hz: call.freq_hz as f64, tuning, meter: ChannelFilter::new(rate), noise, tape, streams, spec };
        // Pre-roll: decode the replayed air now (a panic: no channel, the call not recorded).
        let params = rx.voice_params.get(self.site as usize).copied().unwrap_or_default();
        rx.tout.clear();
        let SourceRx { tout, .. } = &mut *rx;
        let ran = crate::panics::caught(|| {
            Radio::run_channel(&mut ch, &pre, &params, tout, false);
            Radio::route(&mut ch, tout, pre.len(), &mut r.pending, &mut r.tapped);
        });
        match ran {
            Ok(()) => {
                rx.channels.insert(key, ch);
                Ok(())
            }
            Err(why) => {
                rx.src.chz_mut().remove_head(ch.head);
                rx.resets.entry(key).or_default().panicked(None, Some(self.site), &crate::panics::channel(ch.freq_hz), &why);
                // (What it routed to the call before the panic goes with it.)
                r.pending.retain(|(_, id, _)| *id != call.id);
                Err(NotRecorded::DecoderFailed)
            }
        }
    }

    /// The source a recording of `call` takes its voice channel from: one
    /// that covers its frequency, its voice one we decode.
    fn source_to_record(&self, call: &Call) -> Result<usize, NotRecorded> {
        if !self.decoding.decodes(call.voice.codec()) {
            return Err(NotRecorded::NoDecoder);
        }
        self.radio.source_for(call.system as usize, call.freq_hz as f64).ok_or(NotRecorded::NoSource)
    }

    /// Record `call`: its voice channel opened, a recorder of the pool.
    fn take_recorder(&mut self, call: &Call) -> Result<(), NotRecorded> {
        let src = self.source_to_record(call)?;
        self.open_channel(call, src)?;
        let r = &mut *self.radio;
        let recorder_num = r.free_nums.pop().unwrap_or_else(|| {
            r.next_num += 1;
            r.next_num - 1
        });
        r.recordings.insert(
            call.id,
            Recording {
                // Analog: who is talking, by the unit IDs it sends.
                rec: Recorded::new(self.decoding.inband(call.voice.analog(), false)).keeping_frames(self.decoding.keep_frames),
                on: RecordedOn { recorder: recorder_num, source: src },
                decrypted: false,
                marker: call.marker,
                under: None,
                anothers: false,
            },
        );
        Ok(())
    }
}

impl RecorderHost for SysHost<'_> {
    fn record(&mut self, call: &Call) -> Result<(), NotRecorded> {
        if self.radio.recordings.len() >= self.radio.max_recorders {
            return Err(NotRecorded::NoRecorder);
        }
        self.take_recorder(call)
    }

    fn record_continued(&mut self, old: &Call, new: &Call) -> Result<(), NotRecorded> {
        self.take_recorder(new)?;
        // (On the same slot: what its voice is under is known.)
        let under = self.radio.recordings.get(&old.id).and_then(|r| r.under);
        if let Some(r) = self.radio.recordings.get_mut(&new.id) {
            r.under = under;
        }
        Ok(())
    }

    fn relocate(&mut self, was: &Call, moved: &Call) -> Result<(), NotRecorded> {
        // A recording lives under its call id, not its channel, so a call the
        // site moved keeps its recorder and its audio so far: give up the old
        // channel, open the new one. (Neither step touches the recording or its
        // recorder number; `was` is recording, so `release` clears its slot.)
        // The new channel can be another radio's: its recording says so, and
        // where its audio went on there (its call record's `freqList`).
        let src = self.source_to_record(moved)?;
        self.release(was);
        if let Some(r) = self.radio.recordings.get_mut(&moved.id) {
            r.on.source = src;
            (r.under, r.anothers) = (None, false);
            r.rec.seams.push(Seam { left_hz: was.freq_hz, at_sample: r.rec.audio.len(), at_s: moved.last_update_s });
        }
        self.open_channel(moved, src)
    }

    fn follow(&mut self, call: &Call) -> bool {
        // Only with a recorder's worth of room to spare, and only where its voice channel says who talks.
        let r = &*self.radio;
        if !call.voice.kind().says_who_talks() || r.recordings.len() + r.followed >= r.max_recorders {
            return false;
        }
        let Some(src) = r.source_for(call.system as usize, call.freq_hz as f64) else {
            return false;
        };
        if self.open_channel(call, src).is_err() {
            return false;
        }
        self.radio.followed += 1;
        true
    }

    fn release(&mut self, call: &Call) {
        // (A call never given a channel — not recorded, not followed — needs no source's lock.)
        if call.followed {
            self.radio.followed = self.radio.followed.saturating_sub(1);
        } else if !call.recording {
            return;
        }
        let key = (self.site, call.freq_hz);
        let Some(src) = self.radio.source_for(call.system as usize, call.freq_hz as f64) else { return };
        let sink = self.radio.tape_sink.clone();
        let mut rx = self.radio.rx(src);
        let Some(ch) = rx.channels.get_mut(&key) else { return };
        for c in ch.slots.calls.iter_mut() {
            if c.is_some_and(|c| c.id == call.id) {
                *c = None;
            }
        }
        let mut tapped = Vec::new();
        if ch.slots.calls.iter().all(Option::is_none) {
            let mut ch = rx.channels.remove(&key).unwrap();
            rx.src.chz_mut().remove_head(ch.head);
            ch.close_taps(&mut tapped);
            keep_tape(&sink, &mut ch);
        }
        drop(rx);
        self.radio.tapped.extend(tapped);
    }
}

/// A channel that closed: its tape to the host.
fn keep_tape(sink: &Tapes, ch: &mut Channel) {
    sink.keep(ch.tape.take());
}

/// How a site listens, decided once when it starts from its protocol's
/// [`CarrierPlan`].
enum Listening {
    /// Not (yet): no control channel inside a source.
    Off,
    /// One control channel at a time, through the site's list.
    Hunting(Hunt),
    /// Every carrier at once (a DMR / NXDN site).
    Watching(Vec<Carrier>),
}

/// The control channel a hunting site has open.
struct Hunt {
    /// The control channels' width ([`CarrierPlan::Hunt`]).
    width: ChannelWidth,
    /// Which of the control channels a source covers it is.
    index: usize,
    /// It is instead the carrier that one said control is on, opened then.
    main_s: Option<f64>,
    source: usize,
    head: HeadId,
    /// When it opened, and the samples decoded since: the site's clock.
    start_s: f64,
    samples: u64,
    /// Its source's clock offset when it opened (time since is samples
    /// since, plus how much the offset moved).
    offset_s: f64,
    /// AutoTune: where it was placed, and when the site last reopened one
    /// at a correction.
    tuning: Tuning,
    retuned_s: f64,
}

/// A carrier a watching site listens to.
struct Carrier {
    hz: f64,
    width: ChannelWidth,
    source: usize,
    head: HeadId,
    /// The source sample its head began at.
    start: u64,
    /// AutoTune: where it was placed (it stays there: its receiver follows the offset).
    tuning: Tuning,
}

/// One site of a trunked system: its control channel, parser (band plan) and
/// calls. What its system decides (talkgroups, rules, keys) is its system's
/// ([`System`]), passed in where it's needed.
struct Trunk {
    cfg: SiteConfig,
    /// Its place in the engine's sites (`Call::site`), and its system's number (`Call::system`).
    site: u16,
    system: u16,
    calls: CallManager,
    /// Its protocol's control channel decoding ([`super::control`]), shared with the taps on its carriers' sources.
    cc: Cc,
    /// How it listens: one control channel at a time, or every carrier.
    listening: Listening,
    /// The control channel's frequency (watching: the carrier control is on now).
    cc_hz: Option<u64>,
    last_good_s: f64,
    now_s: f64,
    good: u64,
    bad: u64,
    /// Its control channel's air time so far ([`SiteStatus::air_s`]); counted to `air_at_s`
    /// (NaN: not yet); when a block, good or lost, was last heard.
    air_s: f64,
    air_at_s: f64,
    heard_s: f64,
    concluded: u64,
    identity: Identity,
    /// Why this control channel is not ours, while it isn't.
    mismatch: Option<String>,
    /// The site's control channel is on this carrier, which can't be received ([`SiteStatus::control_elsewhere_hz`]).
    elsewhere: Option<u64>,
    /// The last carrier it said its control channel was on that was tried, and when.
    main_tried: Option<(u64, f64)>,
    adjacent: Neighbours,
    /// The call signs its base station IDs say, by the channel (Hz) each is for.
    callsigns: std::collections::BTreeMap<u64, String>,
    /// Its system's time, last said ([`SiteStatus::system_time`]).
    system_time: Option<(f64, i64, bool)>,
    /// What its protocol says of itself: the identity fields its site lock goes by
    /// (as its control channel last said), and whether a control channel is
    /// reopened at a correction.
    id_fields: &'static [IdField],
    reopens: bool,
    /// What its control channel tells its voice channels (each source has a copy).
    voice_params: VoiceParams,
    /// How far off the control channel came in at the last block, Hz (AutoTune).
    cc_offset_hz: Option<f32>,
    /// AutoTune: when the control channel was last measured.
    measured_s: f64,
    /// Terminators' link control, as talker aliases see it: encrypted,
    /// clear, alias fragments; then Phase 2 alias messages ([`AliasLc`]).
    alias_lc: [u64; 4],
    /// The talkgroups whose terminators' link control was heard encrypted (noted once each).
    lc_protected_tgs: BTreeSet<u32>,
    /// How many times its control channel decoder panicked and was made afresh.
    resets: crate::panics::Resets,
}

impl Trunk {
    fn host<'a>(&self, radio: &'a mut Radio, sys: &SystemConfig) -> SysHost<'a> {
        let decoding = sys.decoding(self.cfg.bank, self.cc().analog(), radio.codecs.clone());
        SysHost { radio, site: self.site, decoding }
    }

    /// A note about this site.
    fn note(&self, level: NoteLevel, text: String) -> Event {
        Event::Note { system: self.system, site: Some(self.site), level, text }
    }

    /// This site is the one to keep `tg`'s calls from: the one its row in the
    /// talkgroup file names (by its name, or by its NAC or RFSS and site
    /// number), else (a row naming none, or no row) the system's preferred site.
    fn preferred_for(&self, tg: Option<&super::talkgroups::Talkgroup>, system_site: &str) -> bool {
        let (site, n) = match tg {
            Some(tg) if !tg.preferred_site.is_empty() || tg.preferred_nac != 0 => (tg.preferred_site.as_str(), tg.preferred_nac),
            _ => (system_site, 0),
        };
        let id = &self.identity;
        let by_name = !site.is_empty() && site.eq_ignore_ascii_case(&self.cfg.name);
        let by_number = n != 0 && (id.nac().is_some_and(|x| x as u32 == n) || id.site().is_some_and(|s| id.rfss().unwrap_or(0) * 10000 + s == n));
        by_name || by_number
    }

    /// Start listening as its protocol says: the first control channel, or every carrier.
    fn start(&mut self, radio: &mut Radio, sys: &SystemConfig, events: &mut Vec<Event>) -> Result<(), String> {
        let plan = self.cc().plan();
        match plan {
            CarrierPlan::Hunt { width } if !self.cfg.control_channels.is_empty() => self.tune(radio, sys, width, 0, events),
            CarrierPlan::Watch { carriers, width, note } if !carriers.is_empty() => self.watch(radio, sys, &carriers, width, note, events),
            _ => Ok(()),
        }
    }

    /// Stop (its system switched off while the run goes on, or its decoding panicked): its calls
    /// end (`why`), and it listens to nothing ([`Trunk::unlisten`]). [`Trunk::start`] opens it again.
    fn stop(&mut self, radio: &mut Radio, sys: &SystemConfig, why: CallEnd, call_events: &mut Vec<CallEvent>) {
        let mut host = self.host(radio, sys);
        self.calls.end_all(why, &mut host, call_events);
        self.unlisten(radio);
        self.cc_hz = None;
        self.cc_offset_hz = None;
    }

    /// What it listens to now (a hunt, or the carriers it watches) taken off their sources, heads
    /// and taps: it listens to nothing. What it was listening to, as it was.
    fn unlisten(&mut self, radio: &mut Radio) -> Listening {
        let was = std::mem::replace(&mut self.listening, Listening::Off);
        let heads: Vec<(usize, HeadId)> = match &was {
            Listening::Hunting(h) => vec![(h.source, h.head)],
            Listening::Watching(carriers) => carriers.iter().map(|c| (c.source, c.head)).collect(),
            Listening::Off => vec![],
        };
        for (src, head) in heads {
            let mut rx = radio.rx(src);
            rx.src.chz_mut().remove_head(head);
            rx.remove_taps(self.site);
        }
        was
    }

    /// Its control channel decoding, for what isn't asked every block
    /// (starting, a new control channel, status, the dashboard's figures):
    /// each block's results come in its [`CcResult`], read by the source's
    /// thread under the lock it decodes with. (Not held across a source's
    /// lock: sources take the two the other way round while they decode.)
    fn cc(&self) -> MutexGuard<'_, Box<dyn ControlChannel>> {
        self.cc.held()
    }

    /// Whether it is receiving: a control channel open, or carriers watched.
    fn running(&self) -> bool {
        !matches!(self.listening, Listening::Off)
    }

    /// The source its control channel is received on (none: searching).
    fn control_source(&self) -> Option<usize> {
        self.carrier().map(|(src, _)| src)
    }

    /// Half its control channel's width, when that may fill a slice of the noise profile ([`ChannelWidth::wide`]).
    fn wide(&self) -> Option<f64> {
        match &self.listening {
            Listening::Hunting(h) => h.width.wide(),
            Listening::Watching(carriers) => carriers.first()?.width.wide(),
            Listening::Off => None,
        }
    }

    /// Where its control channel is now, hunted or watched: its source and frequency (none: searching).
    fn carrier(&self) -> Option<(usize, f64)> {
        match &self.listening {
            // Watching (DMR, NXDN, EDACS): the carrier it's on.
            Listening::Watching(carriers) => carriers.iter().find(|c| Some(c.hz.round() as u64) == self.cc_hz).map(|c| (c.source, c.hz)),
            _ => self.hunted(),
        }
    }

    /// Hunting: the control channel open, its source and frequency.
    fn hunted(&self) -> Option<(usize, f64)> {
        match (&self.listening, self.cc_hz) {
            (Listening::Hunting(h), Some(hz)) => Some((h.source, hz as f64)),
            _ => None,
        }
    }

    /// Hunting: open the control channel `index` (of those a source covers).
    fn tune(&mut self, radio: &mut Radio, sys: &SystemConfig, width: ChannelWidth, index: usize, events: &mut Vec<Event>) -> Result<(), String> {
        let list: Vec<(f64, usize)> = self.cfg.control_channels.iter().filter_map(|&f| radio.source_for(self.system as usize, f).map(|s| (f, s))).collect();
        if list.is_empty() {
            return Err(format!("{}: no control channel falls inside a source's bandwidth — move the center frequency.", sys.short_name));
        }
        let index = index % list.len();
        let (hz, src) = list[index];
        self.open(radio, width, index, (hz, src), false, events);
        Ok(())
    }

    /// Hunting: open a control channel at `hz` on source `src`: the one `index` is, or (`main`) the
    /// carrier that one says control is on.
    fn open(&mut self, radio: &mut Radio, width: ChannelWidth, index: usize, (hz, src): (f64, usize), main: bool, events: &mut Vec<Event>) {
        // (When it last reopened at a correction, from one control channel to the next.)
        let mut retuned_s = 0.0;
        if let Listening::Hunting(old) = self.unlisten(radio) {
            retuned_s = old.retuned_s;
        }
        let retune = self.cc_hz.is_some();
        let (hunt, rate) = {
            let mut rx = radio.rx(src);
            let s = &mut rx.src;
            let (head, _, _, rate) = s.add_head(hz, width, 0.0);
            let hunt = Hunt { width, index, main_s: main.then_some(self.now_s), source: src, head, start_s: self.now_s, samples: 0, offset_s: s.clock_offset_s, tuning: s.tuning(), retuned_s };
            rx.set_tap(Self::hunt_tap(self.site, &self.cc, &hunt, hz));
            (hunt, rate)
        };
        self.listening = Listening::Hunting(hunt);
        self.measured_s = self.now_s;
        self.cc_hz = Some(hz.round() as u64);
        self.last_good_s = self.now_s;
        self.cc().restart(rate);
        if retune {
            // Another control channel may be another site: learn it afresh.
            self.identity = Identity::default();
            self.cc().forget_site();
            self.mismatch = None;
            self.adjacent.clear();
            self.callsigns.clear();
            self.system_time = None;
        }
        events.push(Event::ControlChannel { site: self.site, freq_hz: hz.round() as u64 });
    }

    /// Hunting: what's received says the site's control channel is on another carrier, `main`: go
    /// there. When that can't be received, say so, once: what's received has no calls to follow.
    fn move_to_main(&mut self, radio: &mut Radio, main: u64, events: &mut Vec<Event>) {
        let (Listening::Hunting(h), Some(hz)) = (&self.listening, self.cc_hz) else { return };
        // (Not known to be ours yet, or told of; a call going on is seen out.)
        let ours = self.mismatch.is_none() && (self.id_fields.is_empty() || self.identity.confirms(&self.cfg.expect, self.id_fields));
        let tried = self.main_tried.is_some_and(|(m, at)| m == main && self.now_s - at < MAIN_RETRY_S);
        if !ours || tried || h.main_s.is_some() || !self.calls.calls.is_empty() {
            return;
        }
        self.main_tried = Some((main, self.now_s));
        let (at, to) = (hz as f64 / 1e6, main as f64 / 1e6);
        match radio.source_for(self.system as usize, main as f64) {
            Some(src) => {
                let (width, index) = (h.width, h.index);
                if self.elsewhere != Some(main) {
                    events.push(self.note(NoteLevel::Info, format!("{at:.4} MHz is another carrier of the site: its control channel is on {to:.4} MHz, trying that")));
                }
                self.open(radio, width, index, (main as f64, src), true, events);
            }
            None => self.control_elsewhere(main, format!("{at:.4} MHz is another carrier of the site: its control channel is on {to:.4} MHz, which no source covers. No calls can be followed."), events),
        }
    }

    /// The site's control channel, on `main`, can't be received: `why`, said once.
    fn control_elsewhere(&mut self, main: u64, why: String, events: &mut Vec<Event>) {
        if self.elsewhere.replace(main) != Some(main) {
            events.push(self.note(NoteLevel::Warning, why));
        }
    }

    /// Hunting: its control channel's tap.
    fn hunt_tap(site: u16, cc: &Cc, h: &Hunt, freq_hz: f64) -> Tap {
        Tap { tape: None, site, carrier: 0, freq_hz, head: h.head, cc: cc.clone(), at: TapTime::Hunt { start_s: h.start_s, offset_s: h.offset_s } }
    }

    /// Watching: heads on the sources that cover each carrier.
    fn watch(&mut self, radio: &mut Radio, sys: &SystemConfig, carriers: &[f64], width: ChannelWidth, note: String, events: &mut Vec<Event>) -> Result<(), String> {
        let mut heads = Vec::new();
        let mut outside = Vec::new();
        for &hz in carriers {
            let Some(src) = radio.source_for(self.system as usize, hz) else {
                outside.push(format!("{:.5}", hz / 1e6));
                continue;
            };
            let mut rx = radio.rx(src);
            let s = &mut rx.src;
            let (head, _, start, _) = s.add_head(hz, width, 0.0);
            heads.push(Carrier { hz, width, source: src, head, start, tuning: s.tuning() });
        }
        if !outside.is_empty() {
            let name = self.cc().name();
            return Err(format!("{}: {} frequencies outside every source's bandwidth: {} MHz — move a center frequency.", sys.short_name, name, outside.join(", ")));
        }
        for (i, c) in heads.iter().enumerate() {
            radio.rx(c.source).set_tap(Tap { tape: None, site: self.site, carrier: i, freq_hz: c.hz, head: c.head, cc: self.cc.clone(), at: TapTime::Watch { start: c.start } });
        }
        self.listening = Listening::Watching(heads);
        self.measured_s = self.now_s;
        events.push(self.note(NoteLevel::Info, note));
        Ok(())
    }

    /// A block ran on `source` and its carriers on it were decoded (`cc`):
    /// follow what they say. `time`: the source's time after the block.
    fn on_block(&mut self, radio: &mut Radio, sys: &SystemConfig, source: usize, time: f64, cc: CcResult, events: &mut Vec<Event>, call_events: &mut Vec<CallEvent>) {
        match &self.listening {
            Listening::Hunting(_) => self.on_block_hunting(radio, sys, source, cc, events, call_events),
            Listening::Watching(_) => self.on_block_watching(radio, sys, source, time, cc, events, call_events),
            Listening::Off => {}
        }
    }

    fn on_block_hunting(&mut self, radio: &mut Radio, sys: &SystemConfig, source: usize, mut cc: CcResult, events: &mut Vec<Event>, call_events: &mut Vec<CallEvent>) {
        let Listening::Hunting(h) = &self.listening else { return };
        // (Another source's samples: decoded as it moved to this one. What it noted is still the site's.)
        if h.source != source || cc.head != Some(h.head) {
            events.extend(std::mem::take(&mut cc.notes).into_iter().map(|(level, text)| self.note(level, text)));
            return;
        }
        let Listening::Hunting(h) = &mut self.listening else { return };
        let (rate, offset) = {
            let rx = radio.rx(source);
            (rx.src.front.air().and_then(|c| c.head_rate(h.head)).unwrap_or(rx.src.front.output_rate()), rx.src.clock_offset_s)
        };
        h.samples += cc.samples;
        let moved = offset - h.offset_s;
        let before = self.now_s;
        self.now_s = h.start_s + h.samples as f64 / rate + moved;
        let (index, width, main_s) = (h.index, h.width, h.main_s);
        let gap = cc.gap;
        if gap {
            self.paused(self.now_s - before);
        }
        self.cc_offset_hz = cc.offset_hz;
        let main = cc.control_hz.filter(|&m| self.cc_hz.is_some_and(|hz| hz.abs_diff(m) >= MAIN_APART_HZ));
        let on_main = cc.control_hz.is_some() && main.is_none();
        self.follow(radio, sys, cc, events, call_events);
        if on_main && self.mismatch.is_none() {
            self.elsewhere = None;
        }
        if self.now_s - self.last_good_s > CC_HUNT_S && (self.cfg.control_channels.len() > 1 || main_s.is_some()) {
            // The carrier control was said to be on: back to the one that said so, to be told of if it never decoded.
            let (main_hz, decoded) = (self.cc_hz.unwrap_or(0), main_s.is_none_or(|s| self.last_good_s > s));
            let next = if main_s.is_some() { index } else { index + 1 };
            if decoded {
                // (It did decode, and was lost: worth trying again at once.)
                self.main_tried = None;
            }
            let _ = self.tune(radio, sys, width, next, events);
            if !decoded {
                let why = format!("The site's control channel, {:.4} MHz, doesn't decode. No calls can be followed on its other carriers.", main_hz as f64 / 1e6);
                self.control_elsewhere(main_hz, why, events);
            }
        } else if let Some(main) = main {
            self.move_to_main(radio, main, events);
        } else if self.now_s - self.measured_s >= TUNE_EVERY_S && !gap {
            self.measure(radio);
        }
        let mut host = self.host(radio, sys);
        self.calls.tick(self.now_s, &mut host, call_events);
    }

    fn on_block_watching(&mut self, radio: &mut Radio, sys: &SystemConfig, source: usize, time: f64, cc: CcResult, events: &mut Vec<Event>, call_events: &mut Vec<CallEvent>) {
        let Listening::Watching(carriers) = &self.listening else { return };
        if !carriers.iter().any(|c| c.source == source) {
            return;
        }
        let before = self.now_s;
        self.now_s = self.now_s.max(time);
        let gap = cc.gap;
        if gap {
            self.paused(self.now_s - before);
        }
        // Where the control channel is now (Capacity Plus: the rest channel moves).
        if let Some(hz) = cc.control_hz.filter(|&h| Some(h) != self.cc_hz) {
            self.cc_hz = Some(hz);
            events.push(Event::ControlChannel { site: self.site, freq_hz: hz });
        }
        // (Alive is what a step says, once it's known to be this system's: follow().)
        self.cc_offset_hz = cc.offset_hz;
        self.follow(radio, sys, cc, events, call_events);
        if self.now_s - self.measured_s >= TUNE_EVERY_S && !gap {
            self.measure(radio);
        }
        let mut host = self.host(radio, sys);
        self.calls.tick(self.now_s, &mut host, call_events);
    }

    /// Follow what the control channel decoded, step by step: the site lock
    /// first (another site's grants aren't followed, and until every locked
    /// field has been heard nothing is), then the call manager.
    fn follow(&mut self, radio: &mut Radio, sys: &SystemConfig, cc: CcResult, events: &mut Vec<Event>, call_events: &mut Vec<CallEvent>) {
        for (level, text) in cc.notes {
            events.push(self.note(level, text));
        }
        // The site lock: on the fields its protocol states (none: no lock).
        self.id_fields = cc.id_fields;
        let fields = self.id_fields;
        let lock = !fields.is_empty();
        for (st, p) in cc.steps.into_iter().zip(cc.params) {
            self.identity = st.identity;
            for m in &st.msgs {
                self.adjacent.hear(m);
            }
            if let Some(m) = st.msgs.iter().rev().find(|m| m.system_time_ms.is_some()) {
                self.system_time = m.system_time_ms.map(|(ms, valid)| (m.time_s, ms, valid));
            }
            for m in st.msgs.iter().filter(|m| m.kind == MessageType::BaseStationId) {
                if let Some(c) = m.callsign.as_ref().filter(|_| m.freq_hz > 0) {
                    if self.callsigns.insert(m.freq_hz, c.clone()).as_ref() != Some(c) {
                        events.push(Event::CallSign { system: self.system, freq_hz: m.freq_hz, call_sign: c.clone() });
                    }
                }
            }
            if lock {
                let conflict = self.identity.conflict(&self.cfg.expect, fields);
                if conflict != self.mismatch {
                    if let Some(c) = &conflict {
                        let hz = self.cc_hz.unwrap_or(0) as f64 / 1e6;
                        events.push(self.note(NoteLevel::Warning, format!("Control channel {hz:.5} MHz is not this system: {c}")));
                    }
                    self.mismatch = conflict;
                }
            }
            events.extend(st.msgs.iter().cloned().map(|msg| Event::Message { site: self.site, msg }));
            if self.mismatch.is_some() {
                // Another system's (or site's) grants: not ours to follow — and
                // it doesn't count as a good control channel, so we hunt on.
                continue;
            }
            if st.good {
                self.last_good_s = self.now_s;
            }
            if lock && !self.identity.confirms(&self.cfg.expect, fields) {
                // Not yet known to be ours (the site comes every few seconds):
                // hold the grants — a call still going is granted again.
                continue;
            }
            // A location report the control channel carried (DMR data: a radio between calls).
            for p in st.msgs.iter().filter_map(|m| m.position) {
                events.extend(CallManager::position(self.system, &mut self.calls.calls, &p, call_events));
            }
            // What the voice channels need from it (Phase 2's scrambler key), to every source's copy as it changes.
            let was = self.voice_params;
            self.voice_params.update(&p);
            if self.voice_params != was {
                for rx in radio.rx.iter() {
                    rx.held().voice_params[self.site as usize] = self.voice_params;
                }
            }
            let mut host = self.host(radio, sys);
            self.calls.handle(&st.msgs, self.now_s, sys.policy(), &mut host, call_events);
            self.calls.heard_of(&st.heard, self.now_s);
            // The control channel said it's encrypted: its transmission then is, as its voice's link control would say.
            for id in std::mem::take(&mut self.calls.said_encrypted) {
                if let Some(r) = radio.recordings.get_mut(&id) {
                    r.rec.tx.mark_encrypted(self.now_s);
                }
            }
            // A call the site moved back to a channel it had just left.
            for b in std::mem::take(&mut self.calls.bounced) {
                events.push(self.note(NoteLevel::Warning, b.to_string()));
            }
        }
        self.count_air(cc.quiet_s == 0.0, cc.counts != (self.good, self.bad));
        (self.good, self.bad) = cc.counts;
    }

    /// It is locked (the dashboard's light, the lost and regained problems, the gain tuner):
    /// never on another system's control channel; with something good from it within
    /// [`control::LOCKED_S`]; or, one that falls silent between calls, off the air (no block,
    /// good or lost, for [`AIR_HOLD_S`]) under its `quiet_s` once it has decoded. A quiet
    /// Capacity Plus site isn't lost; one that never decoded, or keys up and doesn't decode, is.
    fn locked(&self) -> bool {
        self.locked_by(self.cc().quiet_s())
    }
    fn locked_by(&self, quiet_s: f64) -> bool {
        let off_air_s = self.now_s - self.heard_s;
        let quiet = quiet_s > 0.0 && self.good > 0 && off_air_s >= AIR_HOLD_S && off_air_s < quiet_s + AIR_HOLD_S;
        self.mismatch.is_none() && (self.now_s - self.last_good_s < control::LOCKED_S || quiet)
    }

    /// Its control channel's air time ([`SiteStatus::air_s`]), on to now: all of it for one
    /// that sends all the time; else up to [`AIR_HOLD_S`] past the last block heard
    /// (`heard`: one was, since the last count).
    /// `dt` of its control channel's time was a gap ([`BlockDsp::in_gap`]): samples that never
    /// came, not air that didn't decode. What judges the control channel by its time leaves it
    /// out: not hunted away from for it ([`CC_HUNT_S`]), not unlocked ([`Trunk::locked`]), not
    /// counted as its air ([`SiteStatus::air_s`], what its decode rate is over). Calls go on
    /// timing out in it, as time went on.
    fn paused(&mut self, dt: f64) {
        let dt = dt.max(0.0);
        self.last_good_s += dt;
        self.heard_s += dt;
        self.air_at_s += dt;
    }

    fn count_air(&mut self, continuous: bool, heard: bool) {
        if !self.air_at_s.is_nan() {
            let end = if continuous { self.now_s } else { self.now_s.min(self.heard_s + AIR_HOLD_S) };
            self.air_s += (end - self.air_at_s).max(0.0);
        }
        if heard {
            self.heard_s = self.now_s;
        }
        self.air_at_s = self.now_s;
    }

    /// AutoTune: how far off the control channel comes in (while it decodes),
    /// into its source's average. A hunted control channel well off the
    /// correction is reopened at it, when its protocol allows; a watched
    /// carrier stays where it was opened.
    fn measure(&mut self, radio: &mut Radio) {
        let now = self.now_s;
        let Some(hz) = self.cc_hz else { return };
        self.measured_s = now;
        if now - self.last_good_s > MEASURE_GOOD_S {
            return;
        }
        let (Some(off), reopens) = (self.cc_offset_hz, self.reopens) else { return };
        let hz = hz as f64;
        let h = match &mut self.listening {
            Listening::Hunting(h) => h,
            Listening::Watching(carriers) => {
                if let Some(c) = carriers.iter().find(|c| c.hz.round() == hz) {
                    radio.rx(c.source).src.measured(c.tuning.error_hz(hz, off as f64) / hz * 1e6);
                }
                return;
            }
            Listening::Off => return,
        };
        let mut rx = radio.rx(h.source);
        let s = &mut rx.src;
        s.measured(h.tuning.error_hz(hz, off as f64) / hz * 1e6);
        let off_by = s.offset(hz) - h.tuning.offset(hz);
        if reopens && off_by.abs() > TUNE_RETUNE_HZ && now - h.retuned_s >= TUNE_RETUNE_S {
            s.chz_mut().remove_head(h.head);
            let (head, _, _, rate) = s.add_head(hz, h.width, 0.0);
            h.head = head;
            h.tuning = s.tuning();
            h.retuned_s = now;
            h.start_s = now;
            h.samples = 0;
            h.offset_s = s.clock_offset_s;
            let tap = Self::hunt_tap(self.site, &self.cc, h, hz);
            rx.set_tap(tap);
            drop(rx);
            self.cc().restart(rate);
        }
    }

    fn status(&self, radio: &Radio, sys: &SystemConfig) -> SiteStatus {
        // (One lock at a time: a temporary guard lasts the whole expression.)
        let (modulation, blocks, symbol_rate, protocol) = {
            let c = self.cc();
            (c.modulation(), c.blocks(), c.symbol_rate(), c.status())
        };
        SiteStatus {
            site: self.site,
            system: self.system,
            system_id: sys.id,
            short_name: sys.short_name.clone(),
            site_name: self.cfg.name.clone(),
            site_id: self.cfg.id,
            key: sys.site_key(&self.cfg).stats_key(),
            kind: self.cfg.protocol.kind(),
            now_s: self.now_s,
            control_channel_hz: self.cc_hz,
            source: self.control_source(),
            voice_sources: self.calls.tally.radios(),
            identity: self.identity.clone(),
            good: self.good,
            bad: self.bad,
            air_s: self.air_s,
            blocks,
            symbol_rate,
            id_fields: self.id_fields,
            modulation,
            active_calls: self.calls.calls.len(),
            recording: self.calls.calls.iter().filter(|c| radio.recordings.contains_key(&c.id)).count(),
            calls_concluded: self.concluded,
            mismatch: self.mismatch.clone(),
            control_elsewhere_hz: self.elsewhere,
            adjacent: self.adjacent.list(),
            callsigns: if self.mismatch.is_none() { self.callsigns.iter().map(|(&hz, c)| (c.clone(), hz)).collect() } else { vec![] },
            system_time: self.system_time.filter(|_| self.mismatch.is_none()),
            patches: self.calls.patches.active(),
            protocol,
        }
    }
}

/// A system while recording: its config (talkgroups and keys as last set),
/// its radios' talker aliases, how many of its calls were saved.
struct System {
    cfg: SystemConfig,
    aliases: UnitAliases,
    concluded: u64,
    /// Its switch (`enabled`, [`Engine::set_system_enabled`]): off while the run goes on, its sites
    /// listen to nothing, its conventional channels don't open (the one switch they read too) and
    /// its calls have ended.
    enabled: bool,
}

/// Everything the engine follows calls with (behind [`Engine`]'s lock).
struct Core {
    systems: Vec<System>,
    radio: Radio,
    /// Every site of every trunked system, numbered as [`sites`] numbers them.
    trunks: Vec<Trunk>,
    conv: Conventional,
    /// Call ids, shared by every system (the conventional calls draw theirs here; they live in `conv`).
    call_ids: CallIds,
    conv_out: Vec<ConvOut>,
    /// Copies of one call on several sites.
    multisite: MultiSite,
    /// The copies saved lately, a copy of another call weighed against them too.
    recent: Recent,
    /// (system, ALGID, key ID) of keys found to decrypt to noise, told once.
    wrong_keys: BTreeSet<(u16, u8, u16)>,
    now_s: f64,
    events: Vec<Event>,
    call_events: Vec<CallEvent>,
    /// Wall-clock epoch ms at sample-clock time 0, as it has moved
    /// ([`EngineConfig::epoch_ms_at_zero`] at first; [`Engine::set_wall_epoch`]).
    wall: WallEpoch,
    /// One copy of a call heard on several sites ([`EngineConfig::drop_duplicates`]).
    drop_duplicates: bool,
    /// The rate control channels are decoded at (a site's decoder made afresh: [`Core::after_block`]).
    cc_rate: f64,
}

impl Core {
    fn new(mut cfg: EngineConfig) -> Result<Self, String> {
        // Every conventional channel's system exists (a default one, "conv", if none was given).
        let need = cfg.conventional.iter().map(|c| c.system + 1).max().unwrap_or(0);
        if need > cfg.systems.len() + 1 {
            return Err(format!("A conventional channel names system {}, which isn't there.", need - 1));
        }
        if need > cfg.systems.len() {
            cfg.systems.push(SystemConfig::conventional("conv"));
        }
        if let Some(c) = cfg.conventional.iter().find(|c| !cfg.systems[c.system].is_conventional()) {
            return Err(format!("Conventional channel {} is in {}, a trunked system.", crate::mhz(c.freq_hz), cfg.systems[c.system].short_name));
        }
        if cfg.sources.is_empty() {
            return Err("no sources configured".into());
        }
        if cfg.systems.iter().all(|s| s.sites.iter().all(|s| s.control_channels.is_empty())) && cfg.conventional.is_empty() {
            return Err("Add a control channel or a conventional channel.".into());
        }
        // A short name is a system's identity (its folder, its talker aliases,
        // its plugin settings); a site's name is its own within its system.
        let mut names = std::collections::HashSet::new();
        for sys in cfg.systems.iter_mut() {
            if !names.insert(sys.short_name.clone()) {
                return Err(format!("Two systems are named \"{}\" — each needs its own short name.", sys.short_name));
            }
            let mut seen = std::collections::HashSet::new();
            for site in sys.sites.iter_mut() {
                if site.name.is_empty() {
                    site.name = sys.short_name.clone();
                }
                if !seen.insert(site.name.clone()) {
                    return Err(format!("Two sites of {} are named \"{}\" — each needs its own name.", sys.short_name, site.name));
                }
            }
        }
        let history = cfg.preroll_s.max(cfg.conv.preroll_s).max(0.1);
        let tape_sink = Tapes::default();
        tape_sink.set(cfg.tapes);
        let mut conv = Conventional::new(&cfg.conventional, &cfg.sources, cfg.conv, cfg.bank)?;
        conv.tape_sink = tape_sink.clone();
        // (The engine's one copy of the sources' settings, shared.)
        let cfgs: Arc<[SourceConfig]> = std::mem::take(&mut cfg.sources).into();
        let mut sources: Vec<Source> = (0..cfgs.len()).map(|i| Source::new(&cfgs, i, history)).collect();
        for s in sources.iter_mut().filter(|s| conv.on_source(s.index)) {
            s.watched = Some(NoiseFloor::new(s.cfg().audio, s.cfg().rate_hz));
        }
        let rate = sources.iter().find_map(|s| s.front.air()).map_or(MIN_CHANNEL_RATE, Channelizer::output_rate);
        let ids = cfg.call_ids.clone();
        let n_sites = sites(&cfg.systems).count();
        let rx = sources
            .into_iter()
            .map(|src| Mutex::new(SourceRx { keep_tapes: tape_sink.clone(), src, channels: BTreeMap::new(), taps: Vec::new(), voice_params: vec![VoiceParams::default(); n_sites], tout: Vec::new(), resets: BTreeMap::new(), finder: None, finder_resets: Default::default() }))
            .collect();
        let mut radio = Radio {
            rx: Arc::new(rx),
            cfgs: cfgs.clone(),
            pins: cfg.systems.iter().map(|s| s.pins.clone()).collect(),
            recordings: HashMap::new(),
            free_nums: Vec::new(),
            next_num: 0,
            max_recorders: cfg.max_recorders,
            preroll_s: cfg.preroll_s,
            codecs: cfg.codecs.clone(),
            tape_sink,
            pending: Vec::new(),
            tapped: Vec::new(),
            followed: 0,
        };
        let mut events = Vec::new();
        let mut trunks = Vec::new();
        for (i, (system, sc)) in sites(&cfg.systems).enumerate() {
            let sys = &cfg.systems[system as usize];
            let mut t = Trunk {
                site: i as u16,
                system,
                calls: CallManager::with_ids(sys.calls, i as u16, system, ids.clone()),
                cc: Arc::new(Mutex::new(control::build(sc, rate))),
                listening: Listening::Off,
                cc_hz: None,
                last_good_s: 0.0,
                now_s: 0.0,
                good: 0,
                bad: 0,
                air_s: 0.0,
                air_at_s: f64::NAN,
                heard_s: f64::NEG_INFINITY,
                concluded: 0,
                identity: Identity::default(),
                mismatch: None,
                elsewhere: None,
                main_tried: None,
                adjacent: Default::default(),
                callsigns: Default::default(),
                system_time: None,
                id_fields: &[],
                reopens: false,
                voice_params: VoiceParams::default(),
                cc_offset_hz: None,
                measured_s: 0.0,
                alias_lc: [0; 4],
                lc_protected_tgs: BTreeSet::new(),
                resets: Default::default(),
                cfg: sc.clone(),
            };
            let (hold_s, repeats, repeat_s, id_fields, reopens) = {
                let c = t.cc();
                (c.patch_hold_s(), c.repeats_grants(), c.repeat_s(), c.identity_fields(), c.reopens())
            };
            (t.calls.patches.hold_s, t.id_fields, t.reopens) = (hold_s, id_fields, reopens);
            t.calls.holds_repeats(repeats, repeat_s);
            t.start(&mut radio, sys, &mut events)?;
            trunks.push(t);
        }
        let systems = std::mem::take(&mut cfg.systems).into_iter().map(|cfg| System { cfg, aliases: UnitAliases::default(), concluded: 0, enabled: true }).collect();
        Ok(Core {
            systems,
            radio,
            trunks,
            conv,
            call_ids: ids,
            conv_out: Vec::new(),
            multisite: MultiSite::default(),
            recent: Recent::default(),
            wrong_keys: BTreeSet::new(),
            now_s: 0.0,
            events,
            call_events: Vec::new(),
            wall: WallEpoch::new(cfg.epoch_ms_at_zero),
            drop_duplicates: cfg.drop_duplicates,
            cc_rate: rate,
        })
    }

    /// System `system` switched off or on (`on`) while the others go on. Off: its calls end (and
    /// are saved as at a Stop), its sites and conventional channels close, and nothing of it opens
    /// until it's on again. On: its sites hunt (or watch) as at the start; Err (it stays off): a
    /// site couldn't start. Its radios stay open either way: the other systems may use them, and a
    /// radio is let go of by releasing it.
    fn set_system_enabled(&mut self, system: u16, on: bool) -> Result<(), String> {
        let s = self.systems.get_mut(system as usize).ok_or_else(|| format!("no system {system} in this run"))?;
        if s.enabled == on {
            return Ok(());
        }
        s.enabled = on;
        if on {
            let mut result = Ok(());
            for t in self.trunks.iter_mut().filter(|t| t.system == system) {
                t.now_s = t.now_s.max(self.now_s);
                t.last_good_s = t.now_s;
                if let Err(e) = t.start(&mut self.radio, &self.systems[system as usize].cfg, &mut self.events) {
                    result = Err(e);
                }
            }
            if result.is_err() {
                let _ = self.set_system_enabled(system, false);
            }
            return result;
        }
        let mut out = std::mem::take(&mut self.conv_out);
        let heads = self.conv.switch_off(system as usize, self.now_s, &self.call_ids, &|i| &self.systems[i].cfg, &mut out);
        for (src, head) in heads {
            if let Some(chz) = self.radio.rx(src).src.front.air_mut() {
                chz.remove_head(head);
            }
        }
        for t in self.trunks.iter_mut().filter(|t| t.system == system) {
            t.stop(&mut self.radio, &self.systems[system as usize].cfg, CallEnd::Stopped, &mut self.call_events);
        }
        self.apply_pending();
        self.emit_call_events();
        self.emit_taps();
        self.emit_conv(out);
        Ok(())
    }

    /// The systems' configs, as they are now.
    fn system_configs(&self) -> Vec<SystemConfig> {
        self.systems.iter().map(|s| s.cfg.clone()).collect()
    }

    /// Preload site `site`'s band plan saved by [`Engine::bandplan`] (a
    /// grant heard before the next IDEN broadcast can then be followed at once).
    pub fn load_bandplan(&mut self, site: usize, s: &str) {
        if let Some(t) = self.trunks.get_mut(site) {
            t.cc().load_bandplan(s);
        }
    }
    /// A site's band plan to save: P25's IDEN tables; DMR's logical channel → frequency table.
    pub fn bandplan(&self, site: usize) -> String {
        self.trunks.get(site).map_or_else(String::new, |t| t.cc().bandplan())
    }

    /// Preload the talker aliases (Trunk Recorder's unitTagsOTA CSV) of system `system` (a call's).
    pub fn load_units(&mut self, system: u16, csv: &str) {
        if let Some(s) = self.systems.get_mut(system as usize) {
            s.aliases = UnitAliases::parse_csv(csv);
        }
    }
    /// (system, CSV) of each system's talker aliases that learned something since the last call.
    pub fn units_changed(&mut self) -> Vec<(u16, String)> {
        self.systems.iter_mut().enumerate().filter_map(|(i, s)| s.aliases.take_changed().then(|| (i as u16, s.aliases.to_csv()))).collect()
    }
    /// A radio's talker alias on system `system` (a call's).
    pub fn unit_alias(&self, system: u16, unit: u32) -> Option<&str> {
        self.systems.get(system as usize)?.aliases.get(unit)
    }
    /// A radio's name on system `system`, as a call's JSON gives it (its
    /// `tag`): the units file's or its talker alias, as the system says.
    pub fn unit_name(&self, system: u16, unit: u32) -> Option<String> {
        let s = self.systems.get(system as usize)?;
        UnitTags::name(Some(&s.cfg.unit_tags), Some(&s.aliases), unit)
    }

    /// A key decrypted voice to noise on `system` (on its site `site`): say so, once a key and system.
    fn wrong_key(told: &mut BTreeSet<(u16, u8, u16)>, events: &mut Vec<Event>, system: u16, site: Option<u16>, c: CipherId, talkgroup: Option<u32>) {
        if told.insert((system, c.algid, c.keyid)) {
            let on = talkgroup.map_or(String::new(), |tg| format!(" (talkgroup {tg})"));
            let text = format!("Key ID {:#06X} ({}) decrypts this system's voice{on} to noise: it isn't the key the radios use", c.keyid, crate::p25::crypt::algid_name(c.algid));
            events.push(Event::Note { system, site, level: NoteLevel::Warning, text });
        }
    }

    /// Note a talker alias heard on a call of `system` (on its site `site`).
    fn learn_alias(&mut self, system: u16, site: Option<u16>, a: Alias, call_tg: Option<u32>) {
        let tg = a.talkgroup.or(call_tg);
        let (now_s, wacn, sys_id) = match site.and_then(|s| self.trunks.get(s as usize)) {
            Some(t) => (t.now_s, t.identity.wacn(), t.identity.sys_id()),
            None => (self.now_s, None, None),
        };
        let hex = |v: Option<u32>, w: usize| v.map_or(String::new(), |v| format!("{v:0w$x}"));
        let learned = UnitAlias {
            alias: a.alias.clone(),
            source: a.source.to_string(),
            time: (self.wall.ms(now_s, now_s) / 1000.0) as i64,
            wacn: hex(wacn, 5),
            sys: hex(sys_id, 3),
            talkgroup: tg,
        };
        if self.systems.get_mut(system as usize).is_some_and(|s| s.aliases.learn(a.unit, learned)) {
            self.events.push(Event::UnitAlias {
                system,
                unit: a.unit,
                alias: a.alias,
                talkgroup: tg.unwrap_or(0),
            });
        }
    }

    /// Calls in progress (recording or monitoring), each site's copy, trunked then conventional.
    pub fn active_calls(&self) -> Vec<Call> {
        self.trunks.iter().flat_map(|t| t.calls.calls.iter()).chain(self.conv.calls()).cloned().collect()
    }

    /// Calls in progress, one each however many sites they're heard on, as told.
    pub fn calls_in_progress(&self) -> Vec<Call> {
        self.multisite.calls(&self.active_calls())
    }

    /// Everything that happened since the last call.
    pub fn drain_events(&mut self) -> Vec<Event> {
        self.note_resets();
        std::mem::take(&mut self.events)
    }

    /// The parts reset on this thread after a panic, told.
    fn note_resets(&mut self) {
        for mut r in crate::panics::take_resets() {
            r.system = r.system.or_else(|| r.site.and_then(|s| self.trunks.iter().find(|t| t.site == s)).map(|t| t.system));
            self.events.push(Event::Reset(r));
        }
    }

    /// What [`Engine::channels`] measures on the sources, with what only the
    /// engine knows of each: control channels and carriers, then conventional channels.
    fn channel_plan(&self) -> (Vec<Want>, Vec<Want>) {
        let mut control = Vec::new();
        for t in &self.trunks {
            // Watching every carrier (a DMR site): each, the control one marked.
            if let Listening::Watching(carriers) = &t.listening {
                let (offset_hz, quality) = {
                    let c = t.cc();
                    (c.offset_hz(), c.quality())
                };
                for c in carriers {
                    let want = Want { system: t.system, site: Some(t.site), hz: c.hz, src: c.source, kind: ChannelKind::Carrier, wide: c.width.wide(), ..Default::default() };
                    // (The control carrier's receiver is the one measured.)
                    control.push(if Some(c.hz.round() as u64) == t.cc_hz { Want { kind: ChannelKind::Control, offset_hz, quality, ..want } } else { want });
                }
                continue;
            }
            let Some((src, hz)) = t.hunted() else { continue };
            let (offset_hz, quality) = {
                let c = t.cc();
                (c.offset_hz(), c.quality())
            };
            control.push(Want { system: t.system, site: Some(t.site), hz, src, kind: ChannelKind::Control, wide: t.wide(), offset_hz, quality, ..Default::default() });
        }
        let conv = self
            .conv
            .channels()
            .map(|c| Want {
                wide: None,
                system: c.system as u16,
                site: None,
                hz: c.freq_hz,
                pick: c.pick,
                src: c.source,
                kind: ChannelKind::Conventional(c.mode),
                offset_hz: c.offset_hz,
                quality: c.quality,
                calls: c.calls,
                names: c.names.iter().map(|n| n.to_string()).collect(),
                access: c.access,
                squelch: Some((c.squelch_db, c.squelch_auto)),
            })
            .collect();
        (control, conv)
    }

    /// [`Engine::report`]'s part only the engine knows: each trunked system's
    /// calls, each site's control channel decoding and copies of calls, each
    /// conventional channel's, and the engine's counts. Returns the channels
    /// whose level the sources measure ([`Leveled`]).
    fn report_systems(&self, sink: &mut dyn Sink) -> Vec<Leveled> {
        let mut levels = Vec::new();
        // Calls per trunked system, all its sites'.
        for (i, s) in self.systems.iter().enumerate().filter(|(_, s)| !s.cfg.is_conventional()) {
            let calls = self.trunks.iter().filter(|t| t.system as usize == i).flat_map(|t| t.calls.calls.iter());
            let (active, recording) = calls.fold((0, 0), |(a, r), c| (a + 1, r + self.radio.recordings.contains_key(&c.id) as usize));
            let mut k = Scoped::new(sink, metrics::system_key(&s.cfg.short_name));
            k.gauge("active", active as f64);
            k.gauge("recording", recording as f64);
        }
        // A system's calls not kept: its sites' and channels' together.
        for (i, s) in self.systems.iter().enumerate() {
            let sites = self.trunks.iter().filter(|t| t.system as usize == i).map(|t| &t.calls.tally);
            let channels = self.conv.channels().filter(|c| c.system == i).map(|c| c.tally);
            tally::report_not_saved(sites.chain(channels), &mut Scoped::new(sink, metrics::system_key(&s.cfg.short_name)));
        }
        for t in self.trunks.iter() {
            let key = self.systems[t.system as usize].cfg.site_key(&t.cfg).stats_key();
            let mut k = Scoped::new(sink, key.clone());
            t.calls.tally.report(&mut k);
            if !t.running() {
                continue;
            }
            let mut al = Scoped::new(&mut k, "aliasLc");
            for (name, n) in ["protected", "clear", "fragment", "mac"].iter().zip(t.alias_lc) {
                al.counter(name, n);
            }
            let mut cc = Scoped::new(&mut k, "cc");
            cc.counter("good", t.good);
            cc.counter("bad", t.bad);
            cc.counter("onAirMs", (t.air_s * 1000.0) as u64);
            cc.gauge("locked", t.locked() as u8 as f64);
            // What its protocol measures (framing, eye opening, deviation…).
            t.cc().report(&mut cc);
            // Its level, on the carrier it's on (hunted or watched).
            if let Some((src, hz)) = t.carrier() {
                levels.push(Leveled { key: format!("{key}/cc"), src, hz, pick: None, open: None, wide: t.wide() });
            }
        }
        for c in self.conv.channels() {
            let key = metrics::channel_key(&self.systems[c.system].cfg.short_name, c.freq_hz);
            let mut k = Scoped::new(sink, key.clone());
            c.tally.report(&mut k);
            k.gauge("open", c.open as u8 as f64);
            levels.push(Leveled { key, src: c.source, hz: c.freq_hz, pick: c.pick, open: Some(c.open), wide: None });
        }
        sink.gauge("eng/recording", self.radio.recordings.len() as f64);
        sink.gauge("eng/channels", (self.radio.channel_count() + self.conv.open_count()) as f64);
        sink.gauge("eng/recorders", self.radio.max_recorders as f64);
        levels
    }

    /// Replace the talkgroup table of system `system` (a call's) while
    /// recording: calls from now on go by it (an Ignore flag set, a tag
    /// fixed). False when there's no such system.
    pub fn set_talkgroups(&mut self, system: u16, talkgroups: Talkgroups) -> bool {
        let Some(s) = self.systems.get_mut(system as usize) else { return false };
        s.cfg.talkgroups = talkgroups;
        true
    }

    /// Talkgroup `number` of system `system` is now `row` (none: not in its file).
    pub fn set_talkgroup(&mut self, system: u16, number: u32, row: Option<super::Talkgroup>) -> bool {
        let Some(s) = self.systems.get_mut(system as usize) else { return false };
        match row {
            Some(t) => s.cfg.talkgroups.insert(number, t),
            None => s.cfg.talkgroups.remove(&number),
        };
        true
    }

    /// The names system `system` gives its radios, in its
    /// mode: calls from now on are named by them. False when there's no such system.
    pub fn set_unit_names(&mut self, system: u16, rows: &[UnitNameRow]) -> bool {
        let Some(s) = self.systems.get_mut(system as usize) else { return false };
        s.cfg.unit_tags = UnitTags::new(rows, s.cfg.unit_tags.mode);
        true
    }

    /// The encryption keys of system `system`: its voice
    /// channels decrypt with them, those open now from their next encryption
    /// sync (with none, at once). False when there's no such system.
    pub fn set_keys(&mut self, system: u16, keys: Option<Arc<Keyring>>) -> bool {
        let system = system as usize;
        if system >= self.systems.len() {
            return false;
        }
        self.systems[system].cfg.keys = keys.clone();
        // Channels already open (one is reused by the next call on its frequency) change too:
        // unlocking reaches them, and locking takes the keys from them at once.
        let sites: Vec<u16> = self.trunks.iter().filter(|t| t.system as usize == system).map(|t| t.site).collect();
        for r in self.radio.rx.iter() {
            for ch in r.held().channels.iter_mut().filter(|((s, _), _)| sites.contains(s)).map(|(_, c)| c) {
                ch.voice.set_keys(keys.clone());
                ch.spec.keys = keys.clone();
            }
        }
        self.conv.set_system_keys(system, keys.as_ref());
        true
    }

    pub fn status(&self) -> Status {
        let sites: Vec<SiteStatus> = self.trunks.iter().filter(|t| t.running()).map(|t| t.status(&self.radio, &self.systems[t.system as usize].cfg)).collect();
        Status {
            now_s: self.now_s,
            active_calls: sites.iter().map(|s| s.active_calls).sum::<usize>() + self.conv.calls().count(),
            recording: self.radio.recordings.len(),
            channels_open: self.radio.channel_count() + self.conv.open_count(),
            conventional_open: self.conv.open_count(),
            calls_concluded: self.systems.iter().map(|s| s.concluded).sum(),
            systems: self.system_status(&sites),
            sites,
            // ([`Engine::status`] fills these in, from the sources.)
            sources: Vec::new(),
            left_off: self.left_off(),
        }
    }

    /// What's left off after its panics: sites, then voice channels (by their site's system), then
    /// conventional channels.
    fn left_off(&self) -> Vec<LeftOff> {
        let sites = self.trunks.iter().filter(|t| t.resets.left_off()).map(|t| LeftOff::Site(t.cfg.id));
        let mut voice: Vec<LeftOff> = Vec::new();
        for r in self.radio.rx.iter() {
            for (&(site, hz), _) in r.held().resets.iter().filter(|(_, n)| n.left_off()) {
                voice.extend(self.trunks.get(site as usize).map(|t| LeftOff::Channel { system: t.system, freq_hz: hz as f64 }));
            }
        }
        let conv = self.conv.left_off().map(|(system, freq_hz)| LeftOff::Channel { system: system as u16, freq_hz });
        sites.chain(voice).chain(conv).collect()
    }

    /// Each system being recorded: its sites' calls (`sites`, those
    /// running), its conventional channels', and its calls saved.
    fn system_status(&self, sites: &[SiteStatus]) -> Vec<SystemStatus> {
        let mut out: Vec<SystemStatus> = Vec::new();
        let mut add = |system: u16, calls: usize, recording: usize, open: bool| {
            let i = match out.iter().position(|v| v.system == system) {
                Some(i) => i,
                None => {
                    let sys = &self.systems[system as usize];
                    out.push(SystemStatus { system, short_name: sys.cfg.short_name.clone(), calls_concluded: sys.concluded, ..Default::default() });
                    out.len() - 1
                }
            };
            out[i].active_calls += calls;
            out[i].recording += recording;
            out[i].conventional_open += open as usize;
        };
        for y in sites {
            add(y.system, y.active_calls, y.recording, false);
        }
        for c in self.conv.channels() {
            add(c.system as u16, c.calls, 0, c.open);
        }
        // A system stopped while the run goes on is still the run's (its card says so).
        for (i, _) in self.systems.iter().enumerate().filter(|(_, s)| !s.enabled) {
            add(i as u16, 0, 0, false);
        }
        out.sort_by_key(|v| v.system);
        out
    }

    /// End of input: release what the receivers still hold and end every call.
    pub fn finish(&mut self) {
        for t in self.trunks.iter_mut() {
            let cc = {
                let mut c = t.cc();
                let mut steps = Vec::new();
                c.flush(&mut steps);
                let params = steps.iter().map(|st| c.voice_params(&st.identity)).collect();
                CcResult { site: t.site, failed: None, head: None, steps, params, samples: 0, notes: c.take_notes(), control_hz: c.control_hz(), counts: c.counts(), quiet_s: c.quiet_s(), offset_hz: c.offset_hz(), id_fields: c.identity_fields(), gap: false }
            };
            t.follow(&mut self.radio, &self.systems[t.system as usize].cfg, cc, &mut self.events, &mut self.call_events);
        }
        // (Every source's channels in one key order, as they always ran.)
        let mut keys: Vec<((u16, u64), usize)> = Vec::new();
        for (src, r) in self.radio.rx.iter().enumerate() {
            keys.extend(r.held().channels.keys().map(|&k| (k, src)));
        }
        keys.sort();
        for (k, src) in keys {
            let v = self.radio.rx(src).decode_channel_safely(k, true);
            if let Some(v) = v {
                self.radio.take(v);
            }
        }
        self.apply_pending();
        let mut tapped = Vec::new();
        for r in self.radio.rx.iter() {
            r.held().channels.values_mut().for_each(|ch| {
                ch.close_taps(&mut tapped);
                keep_tape(&self.radio.tape_sink, ch)
            });
        }
        self.radio.tapped.extend(tapped);
        self.emit_taps();
        for t in self.trunks.iter_mut() {
            let mut host = t.host(&mut self.radio, &self.systems[t.system as usize].cfg);
            t.calls.end_all(CallEnd::Stopped, &mut host, &mut self.call_events);
        }
        self.emit_call_events();
        self.emit_taps();
        let mut out = std::mem::take(&mut self.conv_out);
        self.conv.finish(self.now_s, &self.call_ids, &|i| &self.systems[i].cfg, &mut out);
        self.emit_conv(out);
    }

    /// Report what the conventional channels did.
    fn emit_conv(&mut self, mut out: Vec<ConvOut>) {
        for o in out.drain(..) {
            match o {
                ConvOut::Call(e) => self.call_event(e),
                ConvOut::Event(e) => self.events.push(e),
                ConvOut::End { call, rec, on, tune_ref } => {
                    self.conv.copy_end(&call, FrameCount::of(&rec.frames.errors), call.recording.then_some(on.source));
                    // (A call not recorded — an ignored talkgroup, say — took in no audio: nothing to save, nothing to score.)
                    let held = call.recording.then(|| {
                        if tune_ref {
                            self.radio.score_call(on.source, &call, rec.freq_error_hz());
                        }
                        Held::ended(call.clone(), rec, on, self.min_transmission_s(call.system))
                    });
                    let told = self.save(&call, held);
                    self.events.push(Event::CopyEnd(call));
                    self.events.extend(told);
                }
                ConvOut::Alias(system, a) => self.learn_alias(system, None, a, None),
                ConvOut::Patterns { call, heard, decrypted, now_s } => self.tone_patterns(&call, heard, decrypted, now_s),
                ConvOut::WrongKey(system, c) => Self::wrong_key(&mut self.wrong_keys, &mut self.events, system, None, c, None),
            }
        }
        self.conv_out = out;
    }

    /// A block of `source` was decoded — its voice channels (`dsp`), its
    /// control channels' carriers (`cc`, in system order): follow it.
    fn after_block(&mut self, source: usize, dsp: BlockDsp, cc: Vec<CcResult>) {
        // Voice channels on this source, then its control channels. What
        // the voice channels heard (and channels just opened heard in their
        // pre-roll) reaches the calls after both, once, at this block's time.
        for v in dsp.voice {
            self.radio.take(v);
        }
        self.events.extend(dsp.found.into_iter().map(Event::Found));
        let mut cc = cc.into_iter().peekable();
        for t in self.trunks.iter_mut() {
            while cc.next_if(|r| r.site < t.site).is_some() {}
            let Some(r) = cc.next_if(|r| r.site == t.site) else { continue };
            let sys = &self.systems[t.system as usize].cfg;
            let Some(why) = r.failed else {
                t.on_block(&mut self.radio, sys, source, dsp.time, r, &mut self.events, &mut self.call_events);
                continue;
            };
            // Its control channel decoder panicked: the site starts afresh, its calls ended (a band
            // plan learned again from the air); once left off it stays stopped.
            let listening = !matches!(t.listening, Listening::Off);
            t.stop(&mut self.radio, sys, CallEnd::DecoderFailed, &mut self.call_events);
            *t.cc() = control::build(&t.cfg, self.cc_rate);
            if t.resets.panicked(Some(t.system), Some(t.site), "Control channel decoding", &why) && listening {
                if let Err(e) = t.start(&mut self.radio, sys, &mut self.events) {
                    self.events.push(t.note(NoteLevel::Warning, e));
                }
            }
        }
        self.apply_pending();
        if source == 0 {
            self.now_s = dsp.time;
        }
        if !self.conv.is_empty() {
            let mut out = std::mem::take(&mut self.conv_out);
            {
                let mut rx = self.radio.rx[source].held();
                let tuning = rx.src.tuning();
                let src = &mut rx.src;
                // (A source with none of its channels isn't watched.)
                if let Some(noise) = &src.watched {
                    self.conv.on_block(source, &mut src.front, noise, dsp.time, dsp.in_gap, tuning, &self.call_ids, &|i| Some(&self.systems[i]).filter(|s| s.enabled).map(|s| &s.cfg), &mut out);
                    // (Each call, not each time its squelch opened: noise opens it too.)
                    src.voice_channels += out.iter().filter(|o| matches!(o, ConvOut::Call(CallEvent::Start(_)))).count() as u64;
                }
            }
            self.emit_conv(out);
        }
        self.apply_pending();
        self.emit_call_events();
        self.emit_taps();
    }

    /// Report the voice channels' signal taps' chunks, each under its call's id (not its copy's) and with its talker.
    /// (One of a call begun in this pass waits, with those after it, until the call has been told:
    /// only then is its conversation known.)
    fn emit_taps(&mut self) {
        let begun = |c: &TapChunk| c.call_id.is_some_and(|id| self.call_events.iter().any(|e| matches!(e, CallEvent::Start(call) if call.id == id)));
        let ready = self.radio.tapped.iter().position(begun).unwrap_or(self.radio.tapped.len());
        for mut chunk in self.radio.tapped.drain(..ready) {
            if let Some(id) = chunk.call_id {
                chunk.unit = self.trunks.iter().flat_map(|t| &t.calls.calls).find(|c| c.id == id).and_then(|c| c.talker()).map(|s| s.src).filter(|&u| u != 0);
                chunk.call_id = Some(self.multisite.call_of(id));
            }
            self.events.push(Event::Tap { time_s: self.now_s, chunk });
        }
    }

    /// Route what the voice trackers produced to their calls.
    fn apply_pending(&mut self) {
        self.emit_taps();
        let mut heard = Vec::new();
        // Calls that went on as new ones in this pass (what's queued for them is the new ones').
        let mut went_on: Vec<(CallId, CallId)> = Vec::new();
        for (site, id, o) in std::mem::take(&mut self.radio.pending) {
            let mut id = went_on.iter().find(|w| w.0 == id).map_or(id, |w| w.1);
            let Some(t) = self.trunks.get_mut(site as usize) else { continue };
            let system = t.system;
            let now = t.now_s;
            // TETRA: voice under another usage marker than its call's is another call's, and isn't taken. Once the
            // call has had its own, the site has given its slot away: it's over. (Before, it's the end of the
            // slot's last call.)
            if let Some(r) = self.radio.recordings.get_mut(&id) {
                let own = || t.calls.calls.iter().find(|c| c.id == id).and_then(|c| c.marker);
                if let TrackerOut::Marker(under) = o {
                    if r.voice_under(under, own()) {
                        let mut host = t.host(&mut self.radio, &self.systems[system as usize].cfg);
                        t.calls.slot_given_away(id, &mut host, &mut self.call_events);
                    }
                    continue;
                }
                if r.anothers && matches!(o, TrackerOut::Audio(..) | TrackerOut::Ended) && r.anothers_voice(own()) {
                    continue;
                }
            }
            // Conversation mode off: the transmission's terminator ends its call; the channel is kept for the next.
            if let TrackerOut::Ended = o {
                if self.radio.recordings.get(&id).is_some_and(|r| !r.rec.audio.is_empty()) {
                    let mut host = t.host(&mut self.radio, &self.systems[system as usize].cfg);
                    if let Some(next) = t.calls.terminated(id, now, &mut host, &mut self.call_events) {
                        went_on.push((id, next));
                    }
                }
                continue;
            }
            // Audio on a channel kept after a terminator: the next transmission, a call now.
            if matches!(o, TrackerOut::Audio(..) | TrackerOut::AnalogAudio(_))
                && let Some(c) = t.calls.tell(id, now)
            {
                self.call_events.push(CallEvent::Start(c));
            }
            // Conversation mode off: audio again after a gap (not a fade) is a new transmission, and a call of its own.
            if matches!(o, TrackerOut::Audio(..) | TrackerOut::AnalogAudio(_)) && self.radio.recordings.get(&id).is_some_and(|r| !r.rec.audio.is_empty()) {
                let faded = if let TrackerOut::Audio(_, f) = &o { after_fade(std::slice::from_ref(f)) } else { false };
                let mut host = t.host(&mut self.radio, &self.systems[system as usize].cfg);
                if let Some(next) = t.calls.next_transmission(id, now, faded, &mut host, &mut self.call_events) {
                    went_on.push((id, next));
                    id = next;
                }
            }
            // Its voice channel names another talkgroup: the call is over (on a system whose grants and voice number them alike).
            if let TrackerOut::Talkgroup(group) = o {
                if t.cfg.protocol.voice_names_grants() {
                    let mut host = t.host(&mut self.radio, &self.systems[system as usize].cfg);
                    t.calls.voice_named(id, group, &mut host, &mut self.call_events);
                }
                continue;
            }
            // The call it's for, found once (gone already: it expired in this same block).
            let mut call = t.calls.calls.iter_mut().find(|c| c.id == id);
            let live = call.as_deref().map(LiveKey::of).filter(|_| self.drop_duplicates);
            let rec = self.radio.recordings.get_mut(&id);
            match o {
                o @ (TrackerOut::Audio(..) | TrackerOut::AnalogAudio(_)) => {
                    let Some(rec) = rec else { continue };
                    let (samples, frame) = match o {
                        TrackerOut::Audio(samples, frame) => (samples, Some(frame)),
                        TrackerOut::AnalogAudio(samples) => (samples, None),
                        _ => unreachable!(),
                    };
                    let frames: Vec<_> = frame.into_iter().collect();
                    let played = match call.as_deref_mut() {
                        Some(c) => {
                            c.note_audio(now);
                            let v = CallManager::heard(c, &mut rec.rec, &samples, &frames, now);
                            if v.changed {
                                self.call_events.push(CallEvent::Update(c.clone()));
                            }
                            if !v.patterns.is_empty() {
                                heard.push((c.clone(), v.patterns, c.decrypted_voice(rec.decrypted), now));
                            }
                            v.live
                        }
                        None => {
                            rec.rec.push(&samples, &frames, now);
                            !rec.rec.tx.current_dropped()
                        }
                    };
                    if played && live.is_none_or(|key| self.multisite.audio_lead(key, site, now)) {
                        // (By its call's id, as the calls in progress are: not this copy's.)
                        self.events.push(Event::Audio(LiveAudio::of(self.multisite.call_of(id), system, call.as_deref(), samples, frames, rec.decrypted)));
                    }
                }
                TrackerOut::Info { source, flags } => match call {
                    Some(c) => {
                        if CallManager::note_info(c, rec.map(|r| &mut r.rec.tx), source, flags, now) {
                            self.call_events.push(CallEvent::Update(c.clone()));
                        }
                    }
                    // (Gone already: its recording still drops an encrypted transmission.)
                    None if flags.encrypted => {
                        if let Some(rec) = rec {
                            rec.rec.tx.mark_encrypted(now);
                        }
                    }
                    None => {}
                },
                TrackerOut::Clear => {
                    if let Some(rec) = rec {
                        rec.rec.tx.mark_clear(now);
                    }
                }
                TrackerOut::Cipher(cipher) => {
                    if let Some(c) = call {
                        if c.note_cipher(cipher) {
                            self.call_events.push(CallEvent::Update(c.clone()));
                        }
                    }
                }
                TrackerOut::WrongKey(c) => {
                    let tg = call.map(|c| c.talkgroup);
                    Self::wrong_key(&mut self.wrong_keys, &mut self.events, system, Some(site), c, tg);
                }
                TrackerOut::Decrypted => {
                    let tx = rec.map(|r| {
                        r.decrypted = true;
                        &mut r.rec.tx
                    });
                    match call {
                        Some(c) => {
                            if CallManager::note_decrypted(c, tx, now) {
                                self.call_events.push(CallEvent::Update(c.clone()));
                            }
                        }
                        None => {
                            if let Some(tx) = tx {
                                tx.mark_decrypted(now);
                            }
                        }
                    }
                }
                TrackerOut::Filler(n) => {
                    if let Some(rec) = rec {
                        rec.rec.frames.filler(n, 0);
                    }
                }
                // (Only conventional FM asks for it.)
                TrackerOut::Subaudible(_) => {}
                // (Handled above.)
                // (A tap's piece went to its stream: [`Radio::route`].)
                TrackerOut::Marker(_) | TrackerOut::Talkgroup(_) | TrackerOut::Ended | TrackerOut::Tap(_) => {}
                TrackerOut::Position(p) => self.events.extend(CallManager::position(system, call, &p, &mut self.call_events)),
                TrackerOut::Alias(a) => {
                    let tg = call.map(|c| c.talkgroup);
                    self.learn_alias(system, Some(site), a, tg);
                }
                TrackerOut::BaseStationId(call_sign) => {
                    if let Some(c) = call {
                        self.events.push(Event::CallSign { system, freq_hz: c.freq_hz, call_sign });
                    }
                }
                TrackerOut::AliasLc(sign) => {
                    let tg = call.map_or(0, |c| c.talkgroup);
                    t.alias_lc[sign as usize] += 1;
                    if sign == AliasLc::Protected && t.lc_protected_tgs.insert(tg) {
                        let text = format!("Talkgroup {tg}: link control is encrypted, so its radios' talker aliases can't be read");
                        self.events.push(t.note(NoteLevel::Info, text));
                    }
                }
            }
        }
        for (call, patterns, decrypted, now) in heard {
            self.tone_patterns(&call, patterns, decrypted, now);
        }
    }

    /// Patterns a call's tones made, as news (each with who sent it, and
    /// the system's signals it is): from the site a multi-site talkgroup's
    /// live audio comes from. A lone beep is no news (speech taken for a
    /// tone, a tone in the background) unless it's one of the signals: a
    /// beep's, or a long tone's heard a little short.
    fn tone_patterns(&mut self, call: &Call, heard: Vec<(Pattern, u32)>, decrypted: bool, now: f64) {
        if call.site.is_some_and(|site| !self.multisite.leads(LiveKey::of(call), site, now)) {
            return;
        }
        let signals: &[Signal] = self.systems.get(call.system as usize).map_or(&[], |s| &s.cfg.signals);
        for (pattern, src) in heard {
            let signals: Vec<String> = matching(signals, &pattern, call.talkgroup).map(String::from).collect();
            if pattern.kind == PatternKind::Beep && signals.is_empty() {
                continue;
            }
            self.events.push(Event::TonePattern(PatternHeard {
                system: call.system,
                site: call.site,
                call_id: self.multisite.call_of(call.id),
                talkgroup: call.talkgroup,
                alpha_tag: call.talkgroup_info.as_ref().map_or(String::new(), |t| t.alpha_tag.clone()),
                src,
                pattern,
                signals,
                decrypted,
                time_s: now,
            }));
        }
    }

    fn emit_call_events(&mut self) {
        for ev in std::mem::take(&mut self.call_events) {
            self.call_event(ev);
        }
    }

    /// What a copy did, and what that tells of its call.
    fn call_event(&mut self, ev: CallEvent) {
        match ev {
            CallEvent::Start(c) => {
                let told = self.multisite.start(&c, self.drop_duplicates && c.site.is_some());
                self.events.push(Event::CopyStart(c));
                self.events.extend(told);
            }
            CallEvent::Update(c) => {
                self.events.extend(self.multisite.update(&c));
            }
            CallEvent::End(c) => {
                let told = self.conclude(&c);
                self.events.push(Event::CopyEnd(c));
                self.events.extend(told);
            }
            // A channel kept after a terminator that no transmission followed: never told, nothing to save.
            CallEvent::Discard(c) => {
                if let Some(r) = self.radio.recordings.remove(&c.id) {
                    self.radio.free_nums.push(r.on.recorder);
                }
            }
        }
    }

    /// The other sites' copies of call `id` still going or held, as (call, site).
    pub fn twins(&self, id: CallId) -> Vec<(CallId, u16)> {
        self.multisite.twins(id)
    }

    /// AutoTune: start source `source` from an earlier run's score, ppm,
    /// until it measures its own.
    pub fn seed_tune(&mut self, source: usize, ppm: f64) {
        if let Some(r) = self.radio.rx.get(source) {
            if ppm.is_finite() && ppm.abs() <= 50.0 {
                let s = &mut r.held().src;
                s.seed = Some(ppm);
                s.retune();
            }
        }
    }

    /// A call ended: save it, or (multi-site) the best of its copies once the last one ends. What that tells.
    fn conclude(&mut self, call: &Call) -> Option<Event> {
        let (mut rest, mut decoded, mut radio) = (Vec::new(), FrameCount::default(), None);
        let held = self.radio.recordings.remove(&call.id).map(|mut r| {
            // What it ended on: news now, before the call is trimmed.
            let news = r.rec.finish();
            rest = r.rec.talkers(&call.sources, news.patterns);
            self.radio.free_nums.push(r.on.recorder);
            // AutoTune: every call (each site's copy, encrypted ones too).
            self.radio.score_call(r.on.source, call, r.rec.freq_error_hz());
            decoded = FrameCount::of(&r.rec.frames.errors);
            radio = Some(r.on.source);
            // (A call whose record never learned it was decrypted, because it was already gone when the news came, is saved
            // as the decrypted call it is.)
            let mut call = call.clone();
            if r.decrypted {
                call.encrypted = true;
                call.decrypted = true;
            }
            // (Trimmed now, so copies of a multi-site call are ranked by the audio they'd be saved with.)
            let min_tx_s = self.min_transmission_s(call.system);
            Held::ended(call, r.rec, r.on, min_tx_s)
        });
        // Its site's copies: every one, saved or not, with all it decoded.
        if let Some(t) = call.site.and_then(|s| self.trunks.get_mut(s as usize)) {
            t.calls.tally.copy_end(call, decoded, radio);
        }
        // (As it is saved: decrypted, though its record learned so only after it had gone.)
        let decrypted = held.as_ref().map_or(call, |h| &h.call).decrypted_voice(false);
        self.tone_patterns(call, rest, decrypted, call.last_audio_s);
        self.save(call, held)
    }

    /// Copy `call` ended, trunked or conventional (`held`: its recording, None when it wasn't recorded): saved
    /// with its call's other copies once the last has ended ([`MultiSite::conclude`]), and any other call's that
    /// may be saved now. What that tells.
    fn save(&mut self, call: &Call, held: Option<Held>) -> Option<Event> {
        let (trunks, systems) = (&self.trunks, &self.systems);
        let prefers = |c: &Call| {
            let system_site = systems.get(c.system as usize).map_or("", |s| s.cfg.preferred_site.as_str());
            c.site.and_then(|s| trunks.get(s as usize)).is_some_and(|t| t.preferred_for(c.talkgroup_info.as_ref(), system_site))
        };
        let (ready, told) = self.multisite.conclude(call, held, prefers);
        // Calls released together (a busy talkgroup's, held while another site's copies went on) are weighed
        // best first, so a copy cut short is found held by a whole one ([`MultiSite::conclude`]); but what each
        // tells is told, written and sent on in the order they began ([`Saving::began_s`], the order
        // `MultiSite` saves a talkgroup's calls in): a plugin that plays calls as they come (Broadcastify) would
        // play a page's answer before the page.
        let from = self.events.len();
        let mut each = Vec::new();
        for saving in ready {
            let (began_s, at) = (saving.began_s, self.events.len());
            self.save_copies(saving);
            each.push((began_s, at - from..self.events.len() - from));
        }
        each.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut tail: Vec<Option<Event>> = self.events.drain(from..).map(Some).collect();
        for (_, r) in each {
            self.events.extend(tail[r].iter_mut().filter_map(Option::take));
        }
        told
    }

    /// System `system`'s shortest transmission kept, s (its save rules').
    fn min_transmission_s(&self, system: u16) -> f64 {
        self.systems.get(system as usize).map_or(0.0, |s| s.cfg.save.min_transmission_s)
    }

    /// A call's copies: best first, each saved unless one saved holds it (Kept::holds), of this call or another
    /// lately (Recent: sites whose calls begin out of step group a copy with the wrong one); those are duplicates.
    /// (None kept: each was reported not saved.) The copies share the first's start and the best's first
    /// talker, in their transmission_id.
    fn save_copies(&mut self, Saving { call: call_num, copies, why, .. }: Saving) {
        let first_s = copies.iter().map(|h| h.call.start_s).fold(f64::INFINITY, f64::min);
        let first_talker = copies.first().and_then(|h| h.talkers().first().copied());
        let mut kept: Vec<Kept> = Vec::new();
        // Lost only when no copy was kept or held by another call: then once, as its best copy was.
        let (mut unsaved, mut held_elsewhere) = (None, false);
        // Every copy, as each saved one's record tells them (once all are judged), and those saved.
        let (mut told, mut saved) = (Vec::new(), Vec::new());
        for (i, h) in copies.into_iter().enumerate() {
            let site = h.call.site.and_then(|s| self.trunks.get(s as usize)).map_or((SiteId::default(), ""), |t| (t.cfg.id, t.cfg.name.as_str()));
            let source = self.radio.cfgs.get(h.on.source).map_or_else(SourceId::default, |c| c.id);
            let ours = kept.iter().find(|k| k.holds(&h)).map(|k| (k.call.clone(), None));
            // (Duplicates kept, [`EngineConfig::drop_duplicates`] off: no copy is held by another call's.)
            let lately = if self.drop_duplicates { self.recent.holding(&h).map(|k| (k.call.clone(), Some(k.call_num))) } else { None };
            let dup = ours.or(lately);
            match dup {
                Some((kept, of)) => {
                    held_elsewhere = true;
                    let copy = h.copy(site.0, site.1, source, CopyFate::Duplicate, None);
                    // (Held by another call's copy: told on that call, while its record is still to be sent.)
                    if !of.is_some_and(|n| self.tell_on_saved(n, &copy)) {
                        told.push(copy);
                    }
                    self.events.push(Event::Duplicate { call: h.call, kept })
                }
                None => {
                    let k = Kept::saved_for(&h, call_num);
                    let mut copy = h.copy(site.0, site.1, source, if i == 0 { why } else { CopyFate::OwnAudio }, None);
                    match self.write_call(h, Some(first_s), Some(call_num), first_talker) {
                        Ok(c) => {
                            kept.push(k);
                            saved.extend(c);
                        }
                        Err(u) => {
                            copy.not_saved = Some(u.why);
                            unsaved.get_or_insert(u);
                        }
                    }
                    told.push(copy);
                }
            }
        }
        for mut c in saved {
            c.record.copies = told.clone();
            self.concluded(c);
        }
        if let Some(u) = unsaved.filter(|_| kept.is_empty() && !held_elsewhere) {
            self.not_saved(*u);
        }
        for k in kept {
            self.recent.push(k);
        }
    }

    /// Copy `copy`, a duplicate of a copy saved for call `call_num`, added to that call's records not yet
    /// taken (saved in the same step: [`MultiSite::conclude`] holds them together). Whether any took it.
    fn tell_on_saved(&mut self, call_num: CallId, copy: &CallCopy) -> bool {
        let mut told = false;
        for e in &mut self.events {
            if let Event::Concluded(k) = e
                && k.record.call_num == call_num as u64
            {
                k.record.copies.push(copy.clone());
                told = true;
            }
        }
        told
    }

    /// A finished call's record and audio, to be told ([`Core::concluded`]) once its copies are
    /// judged (none: no such system, nothing to say of it); `Err` when not kept (silent, encrypted,
    /// or shorter than its system's minimum), for the caller to report ([`Core::not_saved`]) if the
    /// call is lost. `first_s`: when the first of its copies began, `call_num`: its call's id,
    /// `first_talker`: the one its transmission_id names (multi-site).
    fn write_call(&mut self, h: Held, first_s: Option<f64>, call_num: Option<CallId>, first_talker: Option<u32>) -> Result<Option<Concluded>, Box<super::record::Unsaved>> {
        let (site, system) = (h.call.site, h.call.system);
        let Some(sys) = self.systems.get(system as usize) else { return Ok(None) };
        let trunk = site.and_then(|s| self.trunks.get(s as usize));
        // One epoch for all of a call's times (and its copies'): the one it began under.
        let epoch_ms = self.wall.at(first_s.unwrap_or(h.call.start_s));
        let saved = save_call(
            h,
            &SaveContext {
                rules: sys.cfg.save,
                keep_encrypted: sys.cfg.calls.record_encrypted,
                short_name: &sys.cfg.short_name,
                system_type: trunk.map_or(SystemKind::Conventional, |t| t.cfg.protocol.kind()),
                system_id: sys.cfg.id,
                site: trunk.map_or("", |t| &t.cfg.name),
                site_id: trunk.map_or_else(SiteId::default, |t| t.cfg.id),
                epoch_ms_at_zero: epoch_ms,
                units: Some(&sys.aliases),
                unit_tags: Some(&sys.cfg.unit_tags).filter(|t| !t.is_empty() || t.mode != Default::default()),
                signals: &sys.cfg.signals,
                sound: sys.cfg.sound,
                first_s,
                call_num,
                first_talker,
            },
        );
        saved.map(Some).map_err(Box::new)
    }

    /// Call `k` saved: counted where it was heard, and told ([`Event::Concluded`]).
    fn concluded(&mut self, k: Concluded) {
        if let Some(sys) = self.systems.get_mut(k.call.system as usize) {
            sys.concluded += 1;
        }
        if let Some(t) = k.call.site.and_then(|s| self.trunks.get_mut(s as usize)) {
            t.concluded += 1;
        }
        self.events.push(Event::Concluded(k));
    }

    /// Call `u` was lost: recorded and not kept. Counted, and told ([`Event::NotSaved`]).
    fn not_saved(&mut self, u: super::record::Unsaved) {
        self.count_not_saved(&u.call, u.why);
        self.events.push(Event::NotSaved(u));
    }

    /// Count call `c`, recorded where it was heard (its site, or its conventional channel), as
    /// not kept for `why`: the one count, by site or channel and why, that a system's is the sum of.
    fn count_not_saved(&mut self, c: &Call, why: NotSaved) {
        match c.site.and_then(|s| self.trunks.get_mut(s as usize)) {
            Some(t) => t.calls.tally.not_saved(why),
            None => self.conv.not_saved(c, why),
        }
    }
}

/// The engine: trunked systems' and conventional channels' calls, from
/// sources' samples. A handle — clones share one engine — so each source can
/// be fed from a thread of its own ([`Engine::push_iq`], [`Engine::push_audio`],
/// [`Engine::push_gap`]) while another reads events and status: each block is
/// decoded under its source's own lock (the channelizer, the voice channels
/// and control channel carriers on it), then followed under the engine's.
/// Fed from one thread, it runs exactly as it always did.
#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
}

struct Shared {
    /// Why the engine stopped following its sources, if it did ([`Engine::broken`]).
    broken: OnceLock<String>,
    core: Mutex<Core>,
    rx: Arc<Vec<Mutex<SourceRx>>>,
    sources: Arc<[SourceConfig]>,
    /// The systems as configured (talkgroups and keys as last set).
    systems: Mutex<Arc<Vec<SystemConfig>>>,
    /// Each site's system.
    site_systems: Vec<u16>,
}

// (Each source can be fed from a thread of its own.)
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Engine>();
};

impl Engine {
    pub fn new(cfg: EngineConfig) -> Result<Self, String> {
        let core = Core::new(cfg)?;
        let systems = Arc::new(core.system_configs());
        let site_systems = sites(&systems).map(|(system, _)| system).collect();
        let shared = Shared { broken: OnceLock::new(), rx: core.radio.rx.clone(), sources: core.radio.cfgs.clone(), systems: Mutex::new(systems), site_systems, core: Mutex::new(core) };
        Ok(Engine { shared: Arc::new(shared) })
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        if self.shared.core.is_poisoned() {
            let _ = self.shared.broken.set("a panic left the engine's state half changed".into());
        }
        self.shared.core.held()
    }

    /// Why the engine stopped following its sources, if it did: a panic in it outside the parts
    /// reset where they failed (a channel's voice, a site's control channel, a call's tones). Its
    /// state can't be trusted after that: the platform starts recording afresh.
    pub fn broken(&self) -> Option<String> {
        self.shared.broken.get().cloned()
    }

    /// `f`, unless the engine is broken; a panic in it breaks it ([`Engine::broken`]).
    fn guarded<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        if self.shared.broken.get().is_some() {
            return None;
        }
        crate::panics::caught(f).map_err(|e| self.shared.broken.set(e)).ok()
    }

    /// Preload site `site`'s band plan saved by [`Engine::bandplan`] (a
    /// grant heard before the next IDEN broadcast can then be followed at once).
    pub fn load_bandplan(&self, site: usize, s: &str) {
        self.core().load_bandplan(site, s)
    }
    /// A site's band plan to save: P25's IDEN tables; DMR's logical channel → frequency table.
    pub fn bandplan(&self, site: usize) -> String {
        self.core().bandplan(site)
    }
    /// Preload the talker aliases (Trunk Recorder's unitTagsOTA CSV) of system `system` (a call's).
    pub fn load_units(&self, system: u16, csv: &str) {
        self.core().load_units(system, csv)
    }
    /// (system, CSV) of each talker alias table that learned something since the last call.
    pub fn units_changed(&self) -> Vec<(u16, String)> {
        self.core().units_changed()
    }
    /// A radio's talker alias on system `system` (a call's).
    pub fn unit_alias(&self, system: u16, unit: u32) -> Option<String> {
        self.core().unit_alias(system, unit).map(str::to_string)
    }
    /// A radio's name on system `system`, as a call's JSON gives it.
    pub fn unit_name(&self, system: u16, unit: u32) -> Option<String> {
        self.core().unit_name(system, unit)
    }

    pub fn sources(&self) -> &[SourceConfig] {
        &self.shared.sources
    }

    /// The sequence its calls are numbered from ([`EngineConfig::call_ids`]): clones share it.
    pub fn call_ids(&self) -> CallIds {
        self.shared.core.lock().unwrap_or_else(PoisonError::into_inner).call_ids.clone()
    }

    /// The systems, as configured (with the talkgroups and keys last set);
    /// their sites are numbered as [`sites`] numbers them.
    pub fn systems(&self) -> Arc<Vec<SystemConfig>> {
        self.shared.systems.held().clone()
    }

    /// Calls in progress (recording or monitoring), trunked then conventional.
    pub fn active_calls(&self) -> Vec<Call> {
        self.core().active_calls()
    }

    /// Calls in progress, one each however many sites they're heard on, as told.
    pub fn calls_in_progress(&self) -> Vec<Call> {
        self.core().calls_in_progress()
    }
    /// Everything that happened since the last call.
    pub fn drain_events(&self) -> Vec<Event> {
        self.core().drain_events()
    }
    /// A call the engine saved was lost after all (its files couldn't be written; nothing was
    /// decoded from a data-only one): counted with the ones the engine lost itself.
    pub fn count_not_saved(&self, c: &Call, why: NotSaved) {
        self.core().count_not_saved(c, why)
    }
    /// Power spectrum (dBFS, fft-shifted) of a source's latest block — for the waterfall.
    pub fn spectrum(&self, source: usize, bins: usize) -> Vec<f32> {
        self.shared.rx.get(source).and_then(|r| r.held().src.front.air().map(|c| c.power_spectrum(bins))).unwrap_or_default()
    }
    /// A source's noise floor across its band ([`NoiseFloor::profile`]: 64 equal slices, fewer at a low
    /// rate, the first at −fs/2), dBFS per FFT bin — the waterfall's floor. A stream has none.
    pub fn noise_profile(&self, source: usize) -> Vec<f64> {
        let Some(r) = self.shared.rx.get(source) else { return Vec::new() };
        let r = r.held();
        if r.src.front.air().is_none() {
            return Vec::new();
        }
        r.src.noise().profile().iter().map(|&v| r.src.dbfs(v)).collect()
    }

    /// Every channel listened to now — control channels, voice channels,
    /// conventional channels — with its power and the floor under it. About
    /// a millisecond's work: for the dashboard, once a second at most. (What
    /// only the engine knows is taken first; each source is then measured
    /// under its own lock alone, so decoding never waits on the engine's.)
    pub fn channels(&self) -> Vec<ChannelSnapshot> {
        let (control, conv) = self.core().channel_plan();
        let snap = |s: &Source, noise: &NoiseFloor, w: &Want| {
            let (power_db, noise_db) = s.level(noise, w.hz, w.pick, w.wide);
            ChannelSnapshot {
                system: w.system,
                site: w.site,
                freq_hz: w.hz.round() as u64,
                source: w.src,
                kind: w.kind,
                power_db,
                noise_db,
                offset_hz: w.offset_hz,
                quality: w.quality,
                calls: w.calls,
                names: w.names.clone(),
                access: w.access.clone(),
                squelch: w.squelch,
            }
        };
        let (mut control_out, mut conv_out): (Vec<Option<ChannelSnapshot>>, Vec<Option<ChannelSnapshot>>) = (control.iter().map(|_| None).collect(), conv.iter().map(|_| None).collect());
        let mut voice = Vec::new();
        for (src, r) in self.shared.rx.iter().enumerate() {
            let r = r.held();
            let noise = r.src.noise();
            for (w, o) in control.iter().zip(control_out.iter_mut()).chain(conv.iter().zip(conv_out.iter_mut())).filter(|(w, _)| w.src == src) {
                *o = Some(snap(&r.src, &noise, w));
            }
            for ch in r.channels.values() {
                let system = self.shared.site_systems[ch.site as usize];
                let w = Want { system, site: Some(ch.site), hz: ch.freq_hz, src, kind: ChannelKind::Voice, wide: ch.voice.kind().width().wide(), offset_hz: ch.voice.offset_hz(), quality: ch.voice.quality(), calls: ch.slots.calls.iter().flatten().count(), ..Default::default() };
                voice.push(snap(&r.src, &noise, &w));
            }
        }
        let mut out: Vec<ChannelSnapshot> = control_out.into_iter().flatten().chain(voice).chain(conv_out.into_iter().flatten()).collect();
        out.sort_by_key(|c| c.freq_hz);
        out.dedup_by_key(|c| (c.freq_hz, c.system, c.site));
        out
    }

    /// What the engine has measured, for the dashboard's history: per source
    /// (its series key in `source_keys`: [`metrics::source_keys`]; none known yet, none reported) its
    /// noise floor and frequency error; per
    /// trunked system its control channel's decoding and demodulation, and
    /// its calls now. See [`crate::metrics`]. (The engine's lock and each
    /// source's are taken one at a time.)
    pub fn report(&self, source_keys: &[Option<String>], sink: &mut dyn Sink) {
        for (i, r) in self.shared.rx.iter().enumerate() {
            let Some(key) = source_keys.get(i).cloned().flatten() else { continue };
            let r = r.held();
            let s = &r.src;
            let mut k = Scoped::new(sink, key);
            if s.front.sample_position() > 0 {
                k.gauge("noise", s.dbfs(s.noise().typical()));
            }
            if let Some(e) = s.error_ppm() {
                k.gauge("ppm", e);
            }
            k.gauge("tune", s.tune_ppm);
        }
        let levels = self.core().report_systems(sink);
        // Each channel's level, and the floor under it.
        for l in levels {
            let r = self.shared.rx[l.src].held();
            let s = &r.src;
            if s.front.sample_position() == 0 {
                continue;
            }
            let (sig, noise) = s.level(&s.noise(), l.hz, l.pick, l.wide);
            let mut k = Scoped::new(sink, l.key);
            k.gauge("noise", noise);
            match l.open {
                // A control channel sends without a pause; a conventional one, while open.
                None | Some(true) => {
                    k.gauge("signal", sig);
                    k.gauge("snr", sig - noise);
                }
                Some(false) => k.gauge("closed", sig),
            }
        }
    }
    /// Replace the talkgroup table of system `system` (a call's; trunked
    /// or conventional): calls from now on go by it. False when there's no such system.
    pub fn set_talkgroups(&self, system: u16, talkgroups: Talkgroups) -> bool {
        let mut c = self.core();
        let ok = c.set_talkgroups(system, talkgroups);
        *self.shared.systems.held() = Arc::new(c.system_configs());
        ok
    }
    /// One talkgroup of system `system` ([`Engine::set_talkgroups`] for one row).
    pub fn set_talkgroup(&self, system: u16, number: u32, row: Option<super::Talkgroup>) -> bool {
        let mut c = self.core();
        let ok = c.set_talkgroup(system, number, row);
        *self.shared.systems.held() = Arc::new(c.system_configs());
        ok
    }
    /// The names system `system` gives its radios ([`Engine::set_unit_names`]).
    pub fn set_unit_names(&self, system: u16, rows: &[UnitNameRow]) -> bool {
        let mut c = self.core();
        let ok = c.set_unit_names(system, rows);
        *self.shared.systems.held() = Arc::new(c.system_configs());
        ok
    }
    /// The encryption keys of system `system` (a call's; trunked or
    /// conventional). False when there's no such system.
    /// The signal taps on for system `system`'s channels: those opened from now on.
    pub fn set_taps(&self, system: u16, taps: TapSet) {
        let mut c = self.core();
        if let Some(s) = c.systems.get_mut(system as usize) {
            s.cfg.taps = taps;
        }
        *self.shared.systems.held() = Arc::new(c.system_configs());
    }
    /// Whether system `system`'s calls keep their vocoder frames ([`Concluded::frames`]): those begun from now on.
    pub fn keep_frames(&self, system: u16, on: bool) {
        let mut c = self.core();
        if let Some(s) = c.systems.get_mut(system as usize) {
            s.cfg.keep_frames = on;
        }
        *self.shared.systems.held() = Arc::new(c.system_configs());
    }
    pub fn set_keys(&self, system: u16, keys: Option<Arc<Keyring>>) -> bool {
        let mut c = self.core();
        let ok = c.set_keys(system, keys);
        *self.shared.systems.held() = Arc::new(c.system_configs());
        ok
    }
    /// [`EngineConfig::codecs`]: these, shared with whoever looks for them; channels opened from
    /// now on decode with whatever they hold then.
    pub fn share_codecs(&self, codecs: CodecTables) {
        self.core().radio.codecs = codecs;
    }
    pub fn status(&self) -> Status {
        let mut st = self.core().status();
        st.sources = self
            .shared
            .rx
            .iter()
            .map(|r| {
                let s = &r.held().src;
                SourceReport { error_ppm: s.error_ppm(), applied_ppm: s.tune_ppm, seeded: s.seed.is_some() && s.errors.is_empty(), voice_channels: s.voice_channels }
            })
            .collect();
        st
    }
    /// The other sites' copies of call `id` still going or held, as (call, site).
    pub fn twins(&self, id: CallId) -> Vec<(CallId, u16)> {
        self.core().twins(id)
    }
    /// AutoTune: start source `source` from an earlier run's score, ppm, until it measures its own.
    pub fn seed_tune(&self, source: usize, ppm: f64) {
        self.core().seed_tune(source, ppm)
    }
    /// System `system` (a call's number) switched off or on (`on`, its `enabled`) while the
    /// others go on. Off: its calls end as at the end of input, and its control and conventional
    /// channels close. On: it starts as it did. Its radios stay open. Err: no such system, or (it
    /// stays off) it couldn't start: no control channel inside any source.
    pub fn set_system_enabled(&self, system: u16, on: bool) -> Result<(), String> {
        self.core().set_system_enabled(system, on)
    }
    /// Whether system `system` is on ([`Engine::set_system_enabled`]); one not in the run isn't.
    pub fn system_enabled(&self, system: u16) -> bool {
        self.core().systems.get(system as usize).is_some_and(|s| s.enabled)
    }
    /// End of input: release what the receivers still hold and end every call.
    pub fn finish(&self) {
        self.core().finish()
    }

    /// The voice channels' tapes finished since last asked ([`EngineConfig::tapes`]).
    pub fn take_voice_tapes(&self) -> Vec<VoiceTape> {
        let tapes = self.core().radio.tape_sink.clone();
        tapes.take()
    }

    /// Tape channels from now on, or stop ([`EngineConfig::tapes`], as it runs):
    /// a control channel's tape starts now, a voice channel's with its next call.
    pub fn keep_tapes(&self, on: bool) {
        let tapes = self.core().radio.tape_sink.clone();
        tapes.set(on);
        for r in self.shared.rx.iter() {
            let mut r = r.held();
            let rate = r.src.front.output_rate();
            for t in r.taps.iter_mut() {
                t.tape = if on { t.tape.take().or_else(|| Some(ControlTape::new(t.site, t.carrier, t.freq_hz, rate))) } else { None };
            }
            if !on {
                r.channels.values_mut().for_each(|ch| ch.tape = None);
            }
        }
    }

    /// Find signals nobody asked for from now on ([`crate::finder`]), `wants` saying what is wanted of each;
    /// none: don't, and nothing of it runs.
    pub fn find_signals(&self, wants: Option<Wants>) {
        for r in self.shared.rx.iter() {
            let mut r = r.held();
            let SourceRx { src, finder, .. } = &mut *r;
            // (A stream has no band to look at.)
            let Some(chz) = src.front.air_mut() else { continue };
            if let Some(f) = finder.take() {
                f.remove(chz);
            }
            *finder = wants.clone().map(|w| Finder::new(chz, w, 1));
        }
    }

    /// What the control channels have received lately ([`EngineConfig::tapes`]).
    pub fn control_tapes(&self) -> Vec<ControlTape> {
        self.shared.rx.iter().flat_map(|r| r.held().taps.iter().filter_map(|t| t.tape.clone()).collect::<Vec<_>>()).collect()
    }

    /// Source `source`'s sample clock is this far behind the engine's
    /// clock, s: added to every time taken from its samples from now on.
    /// Every clock here is a sample count; a source's runs slow or fast by
    /// its crystal's error, starts late by the time it took to open, and
    /// jumps when samples are lost. The platform measures it against the
    /// wall clock (trunk-app's `Session` does) and sets it: in small steps
    /// for drift, at once for a jump. 0 by default (replays).
    pub fn set_clock_offset(&self, source: usize, offset_s: f64) {
        if let Some(r) = self.shared.rx.get(source) {
            r.held().src.clock_offset_s = offset_s;
        }
    }

    /// The wall clock (Unix ms) at the engine's time 0 is `epoch_ms` from
    /// now on: the host's wall clock was corrected since Start ([`WallEpoch`]).
    /// Calls up now keep the epoch they began under. False when it moved by
    /// too little to matter.
    pub fn set_wall_epoch(&self, epoch_ms: f64) -> bool {
        let mut core = self.shared.core.held();
        let now_s = core.now_s;
        core.wall.set(now_s, epoch_ms)
    }

    /// The wall-clock epoch (Unix ms) in effect at engine time `t_s`: Unix ms
    /// of a time `s` of a call begun at `t_s` is this plus `s * 1000`.
    pub fn wall_epoch_at(&self, t_s: f64) -> f64 {
        self.shared.core.held().wall.at(t_s)
    }

    /// The offset [`set_clock_offset`](Self::set_clock_offset) last set, s.
    pub fn clock_offset(&self, source: usize) -> f64 {
        self.shared.rx.get(source).map_or(0.0, |r| r.held().src.clock_offset_s)
    }

    /// A block of `source` ran: its control channels decoded (each under
    /// its own lock), then everything followed under the engine's.
    fn follow_block(&self, source: usize, mut dsp: BlockDsp) {
        let Some(cc) = self.guarded(|| dsp.decode_control()) else { return };
        let mut core = self.core();
        self.guarded(|| core.after_block(source, dsp, cc));
        core.note_resets();
    }

    /// Feed source `source` `len` samples: `step` takes those from `off` on, under its lock (how many it
    /// took, and whether a block ran; None: it can't take them), and each block is followed as it runs.
    fn feed(&self, source: usize, len: usize, mut step: impl FnMut(&mut SourceRx, usize) -> Option<(usize, bool)>) {
        let rx = &self.shared.rx[source];
        let mut off = 0;
        while off < len {
            let (used, block) = {
                let mut r = rx.held();
                let Some(Some((used, ran))) = self.guarded(|| step(&mut r, off)) else { return };
                let Some(block) = self.guarded(|| ran.then(|| r.decode_block())) else { return };
                (used, block)
            };
            off += used;
            if let Some(b) = block {
                self.follow_block(source, b);
            }
            if used == 0 {
                break;
            }
        }
    }

    /// Feed a source's samples, in any format ([`IqSlice`]), any length.
    pub fn push_iq<'a>(&self, source: usize, s: impl Into<IqSlice<'a>>) {
        match s.into() {
            IqSlice::U8(b) => self.push_pairs(source, b, |s| &mut s.half, |c, d| c.feed(IqSlice::U8(d))),
            IqSlice::Real16(v) => self.push_pairs(source, v, |s| &mut s.half_real, |c, d| c.feed(IqSlice::Real16(d))),
            s => self.feed(source, s.values(), |r, off| Some(r.src.chz_mut().feed(s.skip(off)))),
        }
    }

    /// Feed a source's samples that go in pairs (u8 I and Q, real samples two to an I/Q slot),
    /// any length: one left from the last buffer (`half`) goes with this one's first, so a
    /// buffer of odd length doesn't put every pair after it out of step.
    fn push_pairs<T: Copy>(&self, source: usize, data: &[T], half: fn(&mut Source) -> &mut Option<T>, feed: fn(&mut Channelizer, &[T]) -> (usize, bool)) {
        let rx = &self.shared.rx[source];
        let mut data = data;
        let first = {
            let mut r = rx.held();
            let mut block = None;
            if let (Some(a), Some(&b)) = (*half(&mut r.src), data.first()) {
                *half(&mut r.src) = None;
                block = self.guarded(|| feed(r.src.chz_mut(), &[a, b]).1.then(|| r.decode_block())).flatten();
                data = &data[1..];
            }
            if data.len() % 2 == 1 {
                *half(&mut r.src) = data.last().copied();
                data = &data[..data.len() - 1];
            }
            block
        };
        if let Some(b) = first {
            self.follow_block(source, b);
        }
        self.feed(source, data.len(), |r, off| Some(feed(r.src.chz_mut(), &data[off..])));
    }

    /// A source's samples are real ones from now on ([`Channelizer::take_real`]): said before
    /// the first are fed, or any gap before them, which is then filled with real samples too.
    pub fn real_samples(&self, source: usize) {
        if let Some(c) = self.shared.rx[source].held().src.front.air_mut() {
            self.guarded(|| c.take_real());
        }
    }

    /// Feed a stream's audio ([`SourceConfig::audio`]): at [`crate::dsp::fm::AUDIO_RATE`], `channels`
    /// interleaved (1: mono, 2: left and right). Its blocks run as a radio's do.
    pub fn push_audio(&self, source: usize, audio: &[f32], channels: usize) {
        self.feed(source, audio.len(), |r, off| {
            let gap = r.src.in_gap;
            let Front::Audio(a) = &mut r.src.front else { return None };
            Some(a.feed(&audio[off..], channels, gap))
        });
    }

    /// `n` samples of `source` that never arrived — the driver dropped them,
    /// or the radio went quiet (unplugged, wedged) — fed as silence. Every
    /// clock here is a sample count, so this is what keeps a source's clock,
    /// and with it call times, timeouts and the matching of calls across
    /// sources, in step with the air. Conventional channels neither learn
    /// their noise floor from the silence nor open on it. A radio's gap is its
    /// channelizer's faint gap noise ([`Channelizer::feed_gap`]), block by block
    /// as its samples would have been, but a whole block of it costs the channels'
    /// work alone: filling for lost samples costs far less than the samples did, so
    /// decoding that fell behind isn't put further behind by each loss. (A stream's:
    /// silence.)
    pub fn push_gap(&self, source: usize, n: u64) {
        self.shared.rx[source].held().src.in_gap = true;
        if self.shared.sources[source].audio {
            let quiet = vec![0.0f32; n.min(GAP_CHUNK) as usize];
            let mut left = n;
            while left > 0 {
                let k = left.min(GAP_CHUNK) as usize;
                self.push_audio(source, &quiet[..k], 1);
                left -= k as u64;
            }
        } else {
            let n = n as usize;
            self.feed(source, n, |r, off| r.src.front.air_mut().map(|c| c.feed_gap(n - off)));
        }
        self.shared.rx[source].held().src.in_gap = false;
    }
}

/// A lock taken whatever a panic left it as: the engine's parts are reset where they panic, and
/// once [`Engine::broken`] its state is only read till it's started afresh.
trait Unpoisoned<T> {
    fn held(&self) -> MutexGuard<'_, T>;
}

impl<T> Unpoisoned<T> for Mutex<T> {
    fn held(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::calls::{CallEnd, Voice};
    use crate::loudness::Normalize;

    /// An engine with one stream (a source of audio) and conventional `rows` on it, of system `sys`.
    fn on_a_stream(sys: SystemConfig, rows: Vec<ConvChannel>) -> Engine {
        let stream = SourceConfig { rate_hz: crate::dsp::fm::AUDIO_RATE, audio: true, ..Default::default() };
        Engine::new(EngineConfig { systems: vec![sys], sources: vec![stream], conventional: rows, ..Default::default() }).unwrap()
    }

    /// `s` seconds of a `hz` tone at `dbfs` (its power: a sine's peak is 3 dB over).
    fn tone(hz: f32, dbfs: f32, s: f64) -> Vec<f32> {
        let a = (2.0 * 10f32.powf(dbfs / 10.0)).sqrt();
        (0..(s * 8000.0) as usize).map(|i| a * (std::f32::consts::TAU * hz * i as f32 / 8000.0).sin()).collect()
    }

    fn stream_row(tg: u32) -> ConvChannel {
        ConvChannel { talkgroup: Some(tg), ..ConvChannel::new(0.0, ConvMode::Fm) }
    }

    /// A conventional system's tone steadiness reaches its calls' tone detector (by its system's
    /// rules, as its keys do): a tone that sways by 10 dB, never level for
    /// long, is kept at the default (12 dB) and missed where its system allows only 6.
    #[test]
    fn a_conventional_systems_tone_steadiness_reaches_its_calls() {
        let tones = |db: f32| {
            let e = on_a_stream(SystemConfig { tone_steady_db: db, ..SystemConfig::conventional("feed") }, vec![stream_row(7)]);
            let mut audio = tone(1000.0, -80.0, 3.0);
            // Down 10 dB and back each 0.4 s.
            audio.extend((0..8800).map(|i| {
                let s = i as f32 / 8000.0;
                let fade = 10f32.powf(-10.0 * (0.5 - 0.5 * (std::f32::consts::TAU * s / 0.4).cos()) / 20.0);
                0.4 * fade * (std::f32::consts::TAU * 2375.0 * i as f32 / 8000.0).sin()
            }));
            audio.extend(tone(1000.0, -80.0, 6.0));
            e.push_audio(0, &audio, 1);
            let calls = concluded(&e.drain_events()).into_iter().map(|c| c.record.tones.len()).collect::<Vec<_>>();
            calls
        };
        assert_eq!(tones(crate::dsp::inband::audio::TONE_STEADY_DB), [1], "the default: the swaying tone is kept");
        assert_eq!(tones(6.0), [0], "its system allows only 6 dB: it's missed");
    }

    /// A stream's row makes calls as a frequency's: voice over its quiet opens one, filed under
    /// its TG Number, of its voice and no more (the quiet before it but a pre-roll's worth, the
    /// quiet after it cut), over once the call timeout has gone by.
    #[test]
    fn a_stream_makes_calls() {
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        let mut audio = tone(1000.0, -80.0, 3.0);
        audio.extend(tone(1000.0, -20.0, 2.0));
        audio.extend(tone(1000.0, -80.0, 6.0));
        e.push_audio(0, &audio, 1);
        let ev = e.drain_events();
        let calls = concluded(&ev);
        assert_eq!(calls.len(), 1, "one call");
        let c = &calls[0];
        assert_eq!((c.call.talkgroup, c.call.freq_hz, c.call.voice), (7, 0, Voice::Fm));
        let secs = c.audio.len() as f64 / 8000.0;
        assert!((2.0..2.7).contains(&secs), "its voice, and little of the quiet: {secs} s");
        assert!((c.call.start_s - 3.0).abs() < 0.4, "it began when the voice did: {}", c.call.start_s);
        assert_eq!(e.status().sources[0].voice_channels, 1, "the source carried it, as it does a trunked call");
    }

    /// A conventional system switched off mid-call: the call ends then, saved, and its channel
    /// opens on nothing more until it's switched on again.
    #[test]
    fn a_conventional_system_switched_off_ends_its_call_and_opens_on_nothing() {
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        let mut audio = tone(1000.0, -80.0, 3.0);
        audio.extend(tone(1000.0, -20.0, 2.0));
        e.push_audio(0, &audio, 1);
        assert!(concluded(&e.drain_events()).is_empty(), "still up");
        e.set_system_enabled(0, false).unwrap();
        assert!(!e.system_enabled(0));
        assert_eq!(concluded(&e.drain_events()).len(), 1, "the call ended with it");
        e.push_audio(0, &tone(1000.0, -20.0, 2.0), 1);
        e.push_audio(0, &tone(1000.0, -80.0, 6.0), 1);
        assert!(concluded(&e.drain_events()).is_empty(), "nothing opens while it's off");
        e.set_system_enabled(0, true).unwrap();
        assert!(e.system_enabled(0));
        let mut audio = tone(1000.0, -20.0, 2.0);
        audio.extend(tone(1000.0, -80.0, 6.0));
        e.push_audio(0, &audio, 1);
        assert_eq!(concluded(&e.drain_events()).len(), 1, "on again, it records");
    }

    /// The quiet floor is the feed's own: a feed quiet at −100 dBFS opens on voice at −88; one
    /// with a steady background at −50 opens on nothing of it, then on voice above it.
    #[test]
    fn a_streams_floor_is_its_own() {
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        let mut audio = tone(1000.0, -100.0, 3.0);
        audio.extend(tone(1000.0, -88.0, 1.0));
        audio.extend(tone(1000.0, -100.0, 5.0));
        e.push_audio(0, &audio, 1);
        assert_eq!(concluded(&e.drain_events()).len(), 1, "a quiet feed");
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        e.push_audio(0, &tone(300.0, -50.0, 10.0), 1);
        assert!(concluded(&e.drain_events()).is_empty(), "its background is no call");
        let mut voice = tone(1000.0, -20.0, 1.5);
        voice.iter_mut().zip(tone(300.0, -50.0, 1.5)).for_each(|(v, b)| *v += b);
        voice.extend(tone(300.0, -50.0, 6.0));
        e.push_audio(0, &voice, 1);
        assert_eq!(concluded(&e.drain_events()).len(), 1, "voice over it is");
    }

    /// A stereo stream's rows each record their own side: the side with nothing on it records nothing.
    #[test]
    fn a_stereo_streams_rows_each_hear_a_side() {
        use crate::dsp::audio_in::Stereo;
        let rows = vec![ConvChannel { stereo: Stereo::Left, ..stream_row(1) }, ConvChannel { stereo: Stereo::Right, ..stream_row(2) }];
        let e = on_a_stream(SystemConfig::conventional("feed"), rows);
        let left: Vec<f32> = [tone(1000.0, -80.0, 3.0), tone(1000.0, -20.0, 2.0), tone(1000.0, -80.0, 6.0)].concat();
        let right = tone(1000.0, -80.0, 11.0);
        let lr: Vec<f32> = left.iter().zip(&right).flat_map(|(&l, &r)| [l, r]).collect();
        e.push_audio(0, &lr, 2);
        let tgs: Vec<u32> = concluded(&e.drain_events()).iter().map(|c| c.call.talkgroup).collect();
        assert_eq!(tgs, [1]);
    }

    /// A stream that drops mid-call: its gap is time going by, not audio, so the call ends.
    #[test]
    fn a_streams_gap_ends_its_call() {
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        e.push_audio(0, &[tone(1000.0, -80.0, 3.0), tone(1000.0, -20.0, 1.0)].concat(), 1);
        e.push_gap(0, 8000 * 6);
        let ev = e.drain_events();
        let calls = concluded(&ev);
        assert_eq!(calls.len(), 1);
        assert!(calls[0].audio.len() < 8000 * 2, "the gap isn't in it");
    }

    /// A stream's calls are listened to for the system's signals, as a frequency's are.
    #[test]
    fn a_stream_pages_its_systems_signal() {
        use crate::dsp::inband::{pattern::PatternKind, signal::Signal};
        let mut sys = SystemConfig::conventional("feed");
        sys.signals = vec![Signal { id: "STATION_1".into(), pattern: PatternKind::TwoTone, hz: vec![788.5, 879.0], digits: String::new(), knox: false, extra_pct: 0.0, talkgroups: Vec::new() }];
        let e = on_a_stream(sys, vec![stream_row(7)]);
        let page = [tone(1000.0, -80.0, 2.0), tone(788.5, -13.0, 1.0), tone(879.0, -13.0, 3.0), tone(1000.0, -80.0, 6.0)].concat();
        e.push_audio(0, &page, 1);
        let heard: Vec<Vec<String>> = e.drain_events().into_iter().filter_map(|x| if let Event::TonePattern(p) = x { Some(p.signals) } else { None }).collect();
        assert!(heard.iter().any(|s| s == &["STATION_1"]), "{heard:?}");
    }

    /// A lone beep is told when it's one of the system's signals, as its call's JSON names it: a 1 s
    /// alert heard a little short (#491), or a beep that is one. Any other is no news.
    #[test]
    fn a_beep_that_is_a_signal_is_told() {
        use crate::dsp::inband::{pattern::PatternKind, signal::Signal};
        let signal = |id: &str, pattern, hz| Signal { id: id.into(), pattern, hz: vec![hz], digits: String::new(), knox: false, extra_pct: 0.0, talkgroups: Vec::new() };
        let mut sys = SystemConfig::conventional("feed");
        sys.signals = vec![signal("ALERT", PatternKind::Long, 1010.0), signal("CHIRP", PatternKind::Beep, 1500.0)];
        let e = on_a_stream(sys, vec![stream_row(7)]);
        // What's told of a call that carries one tone, and the signals its JSON lists.
        let heard = |hz: f32, s: f64| {
            e.push_audio(0, &[tone(1000.0, -80.0, 2.0), tone(hz, -13.0, s), tone(1000.0, -80.0, 6.0)].concat(), 1);
            let ev = e.drain_events();
            let told: Vec<(PatternKind, Vec<String>)> = ev.iter().filter_map(|x| if let Event::TonePattern(p) = x { Some((p.pattern.kind, p.signals.clone())) } else { None }).collect();
            let listed = concluded(&ev).iter().map(|c| c.record.signals.clone()).collect::<Vec<_>>().concat();
            (told, listed)
        };
        let is = |kind, id: &str| (vec![(kind, vec![id.to_string()])], vec![id.to_string()]);
        assert_eq!(heard(1010.0, 1.4), is(PatternKind::Long, "ALERT"));
        assert_eq!(heard(1010.0, 0.92), is(PatternKind::Beep, "ALERT"), "heard a little short");
        assert_eq!(heard(1500.0, 0.5), is(PatternKind::Beep, "CHIRP"));
        assert_eq!(heard(1010.0, 0.5), (vec![], vec![]), "too short to be the alert");
        assert_eq!(heard(1200.0, 0.92), (vec![], vec![]), "nobody's");
    }

    /// Rows on one stream told apart by their CTCSS tones, as rows on a frequency are: a feed that
    /// keeps the tone under its voice files each transmission under its row.
    #[test]
    fn a_streams_rows_split_by_tone() {
        use crate::dsp::inband::subaudible::Tone;
        let row = |tg, t: &str| ConvChannel { access: Some(super::super::conventional::Access::Tone(Tone::parse(t).unwrap().unwrap())), ..stream_row(tg) };
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![row(1, "100.0"), row(2, "151.4")]);
        let mut tx = tone(1000.0, -20.0, 2.0);
        tx.iter_mut().zip(tone(151.4, -30.0, 2.0)).for_each(|(v, t)| *v += t);
        e.push_audio(0, &[tone(1000.0, -80.0, 3.0), tx, tone(1000.0, -80.0, 6.0)].concat(), 1);
        let tgs: Vec<u32> = concluded(&e.drain_events()).iter().map(|c| c.call.talkgroup).collect();
        assert_eq!(tgs, [2]);
    }

    /// A row with no frequency and no stream to be heard on is refused; a stream reaches no frequency.
    #[test]
    fn a_stream_is_only_its_rows() {
        let e = Engine::new(EngineConfig { systems: vec![SystemConfig::conventional("feed")], sources: vec![SourceConfig { center_hz: 155e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], conventional: vec![stream_row(7)], ..Default::default() });
        assert!(e.err().is_some_and(|m| m.contains("no stream source")), "no stream");
        let e = Engine::new(EngineConfig { systems: vec![SystemConfig::conventional("feed")], sources: vec![SourceConfig { rate_hz: 8000.0, audio: true, ..Default::default() }], conventional: vec![ConvChannel::new(155.1e6, ConvMode::Fm)], ..Default::default() });
        assert!(e.err().is_some_and(|m| m.contains("outside every source")), "a frequency on a stream");
        let e = Engine::new(EngineConfig { systems: vec![SystemConfig::conventional("feed")], sources: vec![SourceConfig { rate_hz: 8000.0, audio: true, ..Default::default() }], conventional: vec![ConvChannel { talkgroup: Some(1), ..ConvChannel::new(0.0, ConvMode::P25) }], ..Default::default() });
        assert!(e.err().is_some_and(|m| m.contains("FM or AM")), "digital on a stream");
    }

    #[test]
    fn pins_choose_the_first_allowed_source_that_reaches() {
        // Sources 0 and 1 reach 851 MHz; source 2 doesn't.
        let reaches = |i: usize| i < 2;
        assert_eq!(Pins::any().first(3, reaches), Some(0), "unpinned: the first that reaches it");
        assert_eq!(Pins::only(vec![1]).first(3, reaches), Some(1), "pinned to the second");
        assert_eq!(Pins::only(vec![1, 2]).first(3, reaches), Some(1));
        assert_eq!(Pins::only(vec![2]).first(3, reaches), None, "pinned to a source that doesn't reach it");
        assert_eq!(Pins::only(vec![7]).first(3, reaches), None, "a source that isn't there");
        assert_eq!(Pins::only(vec![]).first(3, reaches), None, "none: not any");
    }

    fn tuned_source(auto_tune: bool) -> Source {
        let cfg = SourceConfig { center_hz: 770e6, rate_hz: 2.4e6, auto_tune, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() };
        Source::new(&Arc::from(vec![cfg]), 0, 0.1)
    }

    /// The score is the median of the last measurements: a few far off
    /// (a mis-lock) don't move it, drift does; without AutoTune nothing is corrected.
    #[test]
    fn autotune_scores_the_median_of_its_last_measurements() {
        let mut s = tuned_source(true);
        for ppm in [3.6, 3.62, 3.64, 12.0, 3.66, -9.0, 3.68] {
            s.measured(ppm);
        }
        assert_eq!(s.tune_ppm, 3.64);
        for _ in 0..30 {
            s.measured(3.0);
        }
        assert_eq!((s.errors.len(), s.tune_ppm), (TUNE_KEEP, 3.0), "the last 20");
        s.measured(f64::NAN);
        s.measured(80.0);
        assert_eq!(s.errors.len(), TUNE_KEEP, "nothing absurd is kept");
        let mut off = tuned_source(false);
        off.measured(2.0);
        assert_eq!((off.error_ppm(), off.tune_ppm), (Some(2.0), 0.0));
    }

    /// An Airspy's first block can come with samples lost before it: said to be real first
    /// ([`Engine::real_samples`]), the gap is filled with real samples and the block goes on
    /// after it, its odd sample kept for the next.
    #[test]
    fn a_gap_before_the_first_real_samples_is_real_too() {
        let sys = SystemConfig::trunked("s", vec![SiteConfig { control_channels: vec![770.5e6], ..Default::default() }]);
        let e = Engine::new(EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 770e6, rate_hz: 2.4e6, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() }).unwrap();
        e.real_samples(0);
        e.push_gap(0, 100_000);
        e.push_iq(0, IqSlice::Real16(&[7; 65_537]));
        e.push_iq(0, IqSlice::Real16(&[7; 65_535]));
        assert!(e.broken().is_none(), "{:?}", e.broken());
        let r = e.shared.rx[0].held();
        assert!(r.src.front.air().is_some_and(Channelizer::is_real) && r.src.half_real.is_none());
    }

    /// A radio's gap moves its clock on as many samples would (its whole blocks are the gap
    /// noise's, with no FFT), and an odd byte from before it pairs with the samples after it.
    #[test]
    fn a_radios_gap_moves_its_time_on_as_samples_would() {
        let cfg = || {
            let sys = SystemConfig::trunked("s", vec![SiteConfig { control_channels: vec![770.5e6], ..Default::default() }]);
            EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 770e6, rate_hz: 2.4e6, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() }
        };
        let (a, b) = (Engine::new(cfg()).unwrap(), Engine::new(cfg()).unwrap());
        let bytes: Vec<u8> = (0..20_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let gap = 3 * 2_400_000;
        for e in [&a, &b] {
            e.push_iq(0, IqSlice::U8(&bytes));
        }
        a.push_gap(0, gap);
        b.push_iq(0, IqSlice::U8(&vec![128; 2 * gap as usize]));
        for e in [&a, &b] {
            e.push_iq(0, IqSlice::U8(&bytes));
        }
        let clock = |e: &Engine| {
            let r = e.shared.rx[0].held();
            (r.src.front.sample_position(), r.src.time().to_bits(), r.src.half)
        };
        assert!(a.broken().is_none() && b.broken().is_none());
        assert_eq!(clock(&a), clock(&b));
        assert_eq!(clock(&a).0, gap + 20_001);
    }

    /// An earlier run's score corrects until something is measured.
    #[test]
    fn autotune_starts_from_a_saved_score() {
        let sys = SystemConfig::trunked("s", vec![SiteConfig { control_channels: vec![770.5e6], ..Default::default() }]);
        let e = Engine::new(EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 770e6, rate_hz: 2.4e6, auto_tune: true, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() }).unwrap();
        e.seed_tune(0, 2.5);
        let t = e.status().sources[0];
        assert_eq!((t.applied_ppm, t.error_ppm, t.seeded), (2.5, None, true));
        e.shared.rx[0].held().src.measured(1.0);
        let t = e.status().sources[0];
        assert_eq!((t.applied_ppm, t.seeded), (1.0, false));
    }

    /// A conventional system is in the status as a trunked one is, and its
    /// channels say their mode and names (each once) for the dashboard.
    #[test]
    fn conventional_channels_report_their_mode_names_and_calls() {
        use super::super::conventional::{ConvChannel, ConvMode};
        let named = |n: &str| Some(super::super::talkgroups::Talkgroup { alpha_tag: n.into(), ..Default::default() });
        let pd = ConvChannel { talkgroup: Some(2), info: named("Town PD"), ..ConvChannel::new(155.2e6, ConvMode::P25) };
        let pd2 = ConvChannel { talkgroup: Some(3), info: named("Town PD"), access: Some(super::super::conventional::Access::P25 { nac: Some(0x131), tg: None }), ..ConvChannel::new(155.2e6, ConvMode::P25) };
        let pw = ConvChannel { talkgroup: Some(4), info: named("Town PW"), ..ConvChannel::new(155.4e6, ConvMode::Fm) };
        let e = Engine::new(EngineConfig {
            systems: vec![SystemConfig::conventional("town")],
            sources: vec![SourceConfig { center_hz: 155e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: vec![pd, pd2, pw],
            ..Default::default()
        })
        .unwrap();
        let st = e.status();
        assert_eq!(st.systems.len(), 1);
        let v = &st.systems[0];
        assert_eq!((v.system, v.short_name.as_str(), v.active_calls, v.conventional_open, v.calls_concluded), (0, "town", 0, 0, 0));
        let chans: Vec<_> = e.channels().into_iter().filter(|c| c.site.is_none()).map(|c| (c.freq_hz, c.kind, c.names, c.offset_hz)).collect();
        assert_eq!(chans, [(155_200_000, ChannelKind::Conventional(ConvMode::P25), vec!["Town PD".to_string()], None), (155_400_000, ChannelKind::Conventional(ConvMode::Fm), vec!["Town PW".to_string()], None)]);
    }

    /// An engine on one source, with a conventional channel (so it runs).
    fn plain_engine() -> Engine {
        use super::super::conventional::{ConvChannel, ConvMode};
        let ch = ConvChannel { talkgroup: Some(1), ..ConvChannel::new(155.2e6, ConvMode::Fm) };
        Engine::new(EngineConfig { sources: vec![SourceConfig { center_hz: 155e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], conventional: vec![ch], ..Default::default() }).unwrap()
    }

    /// u8 IQ in buffers of odd length: the same as in even ones (no I/Q swap).
    #[test]
    fn odd_length_buffers_keep_i_and_q_paired() {
        let bytes: Vec<u8> = (0..100_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let (even, odd) = (plain_engine(), plain_engine());
        even.push_iq(0, IqSlice::U8(&bytes[..100_000]));
        for chunk in bytes[..100_000].chunks(4097) {
            odd.push_iq(0, IqSlice::U8(chunk));
        }
        let pos = |e: &Engine| e.shared.rx[0].held().src.front.sample_position();
        assert_eq!(pos(&even), pos(&odd));
        assert_eq!(even.spectrum(0, 256), odd.spectrum(0, 256));
        // (Asking for more cells than bins is answered, not a panic.)
        assert!(even.spectrum(0, 1 << 20).iter().all(|&v| v == -120.0));
    }

    /// Site `i` follows `msgs` as its control channel decoded them, the engine's clock at `now_s`.
    fn follow(e: &mut Core, i: usize, msgs: &[Message], now_s: f64) {
        let Core { trunks, radio, events, call_events, systems, .. } = e;
        let t = &mut trunks[i];
        t.now_s = now_s;
        let step = Step { good: true, msgs: msgs.to_vec(), identity: t.identity.clone(), heard: Vec::new() };
        let cc = CcResult { site: t.site, failed: None, head: None, steps: vec![step], params: vec![VoiceParams::default()], samples: 0, notes: Vec::new(), control_hz: None, counts: (t.good, t.bad), quiet_s: 0.0, offset_hz: None, id_fields: t.id_fields, gap: false };
        t.follow(radio, &systems[t.system as usize].cfg, cc, events, call_events);
    }

    /// Site `i` follows `msgs`, taken in as they were on the air.
    fn handle(e: &mut Core, i: usize, msgs: &[Message]) {
        let now_s = msgs.iter().map(|m| m.time_s).fold(e.trunks[i].now_s, f64::max);
        follow(e, i, msgs, now_s);
    }

    /// Site `i`'s clock reads `now_s`: its quiet calls end.
    fn tick(e: &mut Core, i: usize, now_s: f64) {
        let Core { trunks, radio, call_events, systems, .. } = e;
        let mut host = trunks[i].host(radio, &systems[trunks[i].system as usize].cfg);
        trunks[i].calls.tick(now_s, &mut host, call_events);
    }

    thread_local! {
        /// Voice channels open with a [`PanicsVoice`] ([`new_voice`]).
        pub(super) static VOICE_PANICS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// A receiver that panics on what it's given (a bug on some air, #358's kind).
    pub(super) struct PanicsVoice(pub(super) VoiceKind);

    impl VoiceDecoder for PanicsVoice {
        fn kind(&self) -> VoiceKind {
            self.0
        }
        fn push(&mut self, _: &[Complex32], _: &mut Vec<voice::VoiceOut>) {
            panic!("a voice bug");
        }
        fn push_audio(&mut self, _: &[f32], _: &mut Vec<voice::VoiceOut>) {
            panic!("a voice bug");
        }
        fn skipped(&mut self, _: usize, _: &mut Vec<voice::VoiceOut>) {
            panic!("a voice bug");
        }
        fn offset_hz(&self) -> Option<f32> {
            None
        }
        fn quality(&self) -> ChannelQuality {
            ChannelQuality::default()
        }
    }

    /// A control channel decoder that panics on what it's given.
    struct PanicsControl(CarrierPlan);

    impl ControlChannel for PanicsControl {
        fn name(&self) -> &'static str {
            "panics"
        }
        fn plan(&self) -> CarrierPlan {
            self.0.clone()
        }
        fn push(&mut self, _: usize, _: &[Complex32], _: f64, _: f64, _: &mut Vec<Step>) {
            panic!("a control bug");
        }
        fn counts(&self) -> (u64, u64) {
            (0, 0)
        }
        fn blocks(&self) -> &'static str {
            ""
        }
        fn offset_hz(&self) -> Option<f32> {
            None
        }
        fn modulation(&self) -> &'static str {
            ""
        }
        fn status(&self) -> ProtocolStatus {
            ProtocolStatus::default()
        }
        fn quality(&self) -> ChannelQuality {
            ChannelQuality::default()
        }
    }

    /// A control channel decoder that decodes a good block from every push with samples in it,
    /// noting the air time of each push's first sample (`t0` and the samples pushed before it).
    struct Hears {
        plan: CarrierPlan,
        pushed: u64,
        good: u64,
        firsts: Arc<Mutex<Vec<f64>>>,
    }

    impl ControlChannel for Hears {
        fn name(&self) -> &'static str {
            "hears"
        }
        fn plan(&self) -> CarrierPlan {
            self.plan.clone()
        }
        fn restart(&mut self, _rate: f64) {
            self.pushed = 0;
        }
        fn push(&mut self, _: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Step>) {
            self.firsts.lock().unwrap().push(t0 + self.pushed as f64 / rate);
            self.pushed += iq.len() as u64;
            self.good += !iq.is_empty() as u64;
            out.push(Step { good: !iq.is_empty(), msgs: Vec::new(), identity: Identity::default(), heard: Vec::new() });
        }
        fn counts(&self) -> (u64, u64) {
            (self.good, 0)
        }
        fn blocks(&self) -> &'static str {
            ""
        }
        fn offset_hz(&self) -> Option<f32> {
            None
        }
        fn modulation(&self) -> &'static str {
            ""
        }
        fn status(&self) -> ProtocolStatus {
            ProtocolStatus::default()
        }
        fn quality(&self) -> ChannelQuality {
            ChannelQuality::default()
        }
    }

    /// Samples lost for 10 s ([`Engine::push_gap`]) on a site's control channel: its time goes on,
    /// but the gap isn't the control channel's to be judged by. It doesn't hunt to its other
    /// control channel (no good block for over [`CC_HUNT_S`]), stays locked, and the gap isn't
    /// counted as its air (what its decode rate is over); its decoder isn't fed the gap, and the
    /// samples after are timed where they were on the air.
    #[test]
    fn a_gap_isnt_held_against_a_control_channel() {
        let rate = 2_400_000.0;
        let e = Engine::new(one_site("s", |s| s.sites[0].control_channels.push(851.2125e6))).unwrap();
        let firsts: Arc<Mutex<Vec<f64>>> = Arc::default();
        {
            let core = e.core();
            let mut cc = core.trunks[0].cc();
            let plan = cc.plan();
            *cc = Box::new(Hears { plan, pushed: 0, good: 0, firsts: firsts.clone() });
        }
        let air = vec![Complex32::new(1e-3, 0.0); 2 * rate as usize];
        let status = |e: &Engine| {
            let core = e.core();
            let t = &core.trunks[0];
            let index = match &t.listening {
                Listening::Hunting(h) => h.index,
                _ => usize::MAX,
            };
            (index, t.locked(), t.air_s, t.now_s)
        };
        e.push_iq(0, &air[..]);
        let (index, locked, air_s, before) = status(&e);
        assert!(index == 0 && locked && (air_s - 2.0).abs() < 0.1, "before the gap: {:?}", status(&e));
        let pushes = firsts.lock().unwrap().len();
        e.push_gap(0, 10 * rate as u64);
        e.push_iq(0, &air[..]);
        let (index, locked, air_s, now_s) = status(&e);
        assert!((now_s - before - 12.0).abs() < 0.1, "its time went on by the gap: {now_s} after {before}");
        assert_eq!(index, 0, "hunted away from a control channel that was decoding");
        assert!(locked, "not locked after the gap");
        assert!((air_s - 4.0).abs() < 0.2, "the gap counted as air: {air_s} s");
        let firsts = firsts.lock().unwrap();
        // (The block or two where the gap starts run as any block; whole gap blocks aren't fed.)
        let block = e.shared.rx[0].held().src.chz().block_seconds();
        let fed: Vec<f64> = firsts[pushes..].to_vec();
        assert!(fed.len() < pushes + 5, "the gap was fed to the decoder: {} pushes after {pushes}", fed.len());
        let after = fed.iter().copied().find(|&t| t > before + 1.0).expect("samples after the gap");
        assert!((after - (before + 10.0)).abs() <= 2.0 * block, "the first samples after the gap timed at {after}, not {}", before + 10.0);
    }

    fn resets(ev: &[Event]) -> Vec<&crate::panics::Reset> {
        ev.iter().filter_map(|e| if let Event::Reset(r) = e { Some(r) } else { None }).collect()
    }

    /// A voice channel's receiver panics: made afresh, told; at its third panic the channel
    /// closes and its frequency is left off: in the status, and no call recorded there again.
    #[test]
    fn a_voice_channel_that_panics_is_made_afresh_then_left_off() {
        let mut e = Core::new(one_site("s", |_| ())).unwrap();
        let f = 851_500_000;
        let grant = |e: &mut Core, t: f64| handle(e, 0, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, voice: Voice::P25, ..Default::default() }]);
        grant(&mut e, 0.0);
        e.drain_events();
        let broken = |e: &mut Core| {
            e.radio.rx(0).channels.get_mut(&(0, f)).unwrap().voice = Box::new(PanicsVoice(VoiceKind::Fdma));
            let _ = e.radio.rx(0).decode_block();
        };
        broken(&mut e);
        let ev = e.drain_events();
        let r = resets(&ev);
        assert_eq!((r.len(), r[0].system, r[0].site), (1, Some(0), Some(0)), "{r:?}");
        assert!(r[0].text.contains("851.50000 MHz") && r[0].text.contains("a voice bug"), "{}", r[0].text);
        // Made afresh, it decodes on: no panic, the call still on it.
        let _ = e.radio.rx(0).decode_block();
        assert!(e.drain_events().iter().all(|e| !matches!(e, Event::Reset(_))));
        assert!(e.radio.rx(0).channels[&(0, f)].slots.calls[0].is_some());
        // The third time it closes, left off: the next grant after the call ends isn't recorded.
        broken(&mut e);
        broken(&mut e);
        assert_eq!(e.radio.channel_count(), 0);
        assert!(resets(&e.drain_events()).last().is_some_and(|r| r.text.contains("left off")));
        assert_eq!(e.status().left_off, [LeftOff::Channel { system: 0, freq_hz: f as f64 }]);
        tick(&mut e, 0, 60.0);
        grant(&mut e, 61.0);
        assert_eq!(e.radio.channel_count(), 0);
        assert_eq!(e.trunks[0].calls.calls.iter().map(|c| (c.recording, c.reason)).collect::<Vec<_>>(), [(false, Some(NotRecorded::DecoderFailed))]);
    }

    /// A voice channel's pre-roll panics as it opens: no channel and the call not recorded (not
    /// left "recording" with nothing to record it), each time counted against the frequency, so
    /// the third grant's panic leaves it off and later grants aren't tried.
    #[test]
    fn a_panic_opening_a_voice_channel_leaves_its_call_unrecorded_and_counts() {
        let mut e = Core::new(one_site("s", |_| ())).unwrap();
        let f = 851_500_000;
        let grant = |e: &mut Core, t: f64| handle(e, 0, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, voice: Voice::P25, ..Default::default() }]);
        VOICE_PANICS.set(true);
        for k in 0..4 {
            let t = k as f64 * 60.0;
            tick(&mut e, 0, t);
            grant(&mut e, t + 1.0);
            let ev = e.drain_events();
            let c = e.trunks[0].calls.calls.iter().find(|c| c.start_s >= t).expect("its call");
            assert_eq!((c.recording, c.reason, e.radio.channel_count(), e.radio.recordings.len()), (false, Some(NotRecorded::DecoderFailed), 0, 0), "grant {k}");
            // (Three panics; the fourth grant finds the frequency left off and isn't tried.)
            assert_eq!(resets(&ev).len(), usize::from(k < 3), "grant {k}: {:?}", resets(&ev));
        }
        VOICE_PANICS.set(false);
        assert_eq!(e.status().left_off, [LeftOff::Channel { system: 0, freq_hz: f as f64 }]);
    }

    /// A site's control channel decoder panics: the site starts afresh with a decoder of its
    /// own, told, and the engine goes on.
    #[test]
    fn a_control_channel_that_panics_starts_its_site_afresh() {
        let e = Engine::new(one_site("s", |_| ())).unwrap();
        {
            let core = e.core();
            let mut cc = core.trunks[0].cc();
            let plan = cc.plan();
            *cc = Box::new(PanicsControl(plan));
        }
        e.push_iq(0, &vec![Complex32::new(1e-4, 0.0); 240_000]);
        assert_ne!(e.core().trunks[0].cc().name(), "panics");
        let ev = e.drain_events();
        let r = resets(&ev);
        assert_eq!((r.len(), r[0].site), (1, Some(0)), "{r:?}");
        assert!(r[0].text.contains("a control bug"), "{}", r[0].text);
        assert_eq!(e.broken(), None);
        assert!(e.status().left_off.is_empty(), "started afresh");
    }

    /// Past its last reset a site is left off until recording starts again, and its status says so.
    #[test]
    fn a_site_left_off_after_its_panics_is_in_the_status() {
        let e = Engine::new(one_site("s", |_| ())).unwrap();
        let id = {
            let mut core = e.core();
            core.trunks[0].resets = crate::panics::Resets::last_chance();
            let plan = core.trunks[0].cc().plan();
            *core.trunks[0].cc() = Box::new(PanicsControl(plan));
            core.trunks[0].cfg.id
        };
        e.push_iq(0, &vec![Complex32::new(1e-4, 0.0); 240_000]);
        let st = e.status();
        assert_eq!(st.left_off, [LeftOff::Site(id)]);
        assert!(st.sites.is_empty(), "not running");
    }

    /// A conventional channel's receiver panics: the channel closes, its call ended and saved,
    /// told; the carrier still up, it opens afresh.
    #[test]
    fn a_conventional_channel_that_panics_closes() {
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        let mut audio = tone(1000.0, -80.0, 3.0);
        audio.extend(tone(1000.0, -20.0, 1.0));
        e.push_audio(0, &audio, 1);
        *e.core().conv.open_voice(0).expect("open") = Box::new(PanicsVoice(VoiceKind::Analog));
        e.push_audio(0, &tone(1000.0, -20.0, 1.0), 1);
        assert!(e.core().conv.open_voice(0).is_some(), "open afresh");
        let ev = e.drain_events();
        assert_eq!(resets(&ev).len(), 1, "{:?}", resets(&ev));
        assert_eq!(concluded(&ev).iter().map(|c| c.call.end).collect::<Vec<_>>(), [Some(CallEnd::DecoderFailed)]);
        assert_eq!(e.broken(), None);
        assert!(e.status().left_off.is_empty(), "opens afresh: not left off");
    }

    /// A panic outside the parts reset in place breaks the engine: it follows nothing more (no
    /// panic for the sources' threads), and says why.
    #[test]
    fn a_panic_anywhere_else_breaks_the_engine() {
        let e = on_a_stream(SystemConfig::conventional("feed"), vec![stream_row(7)]);
        assert_eq!(e.guarded(|| panic!("a core bug")), None::<()>);
        assert!(e.broken().is_some_and(|w| w.contains("a core bug")));
        e.push_audio(0, &tone(1000.0, -20.0, 1.0), 1);
        assert!(e.active_calls().is_empty());
    }

    /// One system of one site on 851.0125 MHz, on one source.
    fn one_site(short_name: &str, f: impl FnOnce(&mut SystemConfig)) -> EngineConfig {
        let mut sys = SystemConfig::trunked(short_name, vec![SiteConfig { control_channels: vec![851.0125e6], ..Default::default() }]);
        f(&mut sys);
        EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() }
    }

    /// Only a source with conventional channels has its noise floor kept up; another's is measured when it's asked for.
    #[test]
    fn a_noise_floor_is_kept_up_only_where_the_band_is_watched() {
        let mut cfg = one_site("s", |_| {});
        cfg.sources.push(SourceConfig { center_hz: 155e6, rate_hz: 1.2e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() });
        cfg.systems.push(SystemConfig::conventional("c"));
        cfg.conventional.push(ConvChannel { system: 1, ..ConvChannel::new(155.1e6, ConvMode::Fm) });
        let e = Core::new(cfg).unwrap();
        for (i, watched) in [(0, false), (1, true)] {
            let mut rx = e.radio.rx(i);
            assert_eq!(rx.src.watched.is_some(), watched, "source {i}");
            let mut iq = vec![Complex32::default(); (rx.src.cfg().rate_hz * 0.3) as usize];
            crate::nxdn::synth::add_noise(&mut iq, 0.1, &mut 7);
            let mut at = 0;
            while at < iq.len() {
                let (used, ran) = rx.src.chz_mut().feed(&iq[at..]);
                at += used;
                if ran {
                    rx.decode_block();
                }
            }
            assert!(rx.src.noise().typical() > 0.0, "source {i}: it has one when asked");
        }
    }

    /// A quiet Capacity Plus site is locked once it has decoded, for as long as it's quiet; not
    /// before, nor while it keys up and nothing good comes; and not an LTR site quiet past its
    /// idle bursts' spacing.
    #[test]
    fn a_quiet_site_is_locked_once_it_has_decoded() {
        let mut e = Core::new(one_site("s", |_| {})).unwrap();
        let t = &mut e.trunks[0];
        // Its clock at 100 s; when it last heard a block, last decoded one, and its good count.
        let mut at = |heard_s: f64, last_good_s: f64, good: u64, quiet_s: f64| {
            (t.now_s, t.heard_s, t.last_good_s, t.good) = (100.0, heard_s, last_good_s, good);
            t.locked_by(quiet_s)
        };
        assert!(at(99.5, 99.5, 50, 0.0), "decoding");
        assert!(!at(90.0, 90.0, 50, 0.0), "always sending, nothing for 10 s: lost");
        assert!(at(-5000.0, -5000.0, 50, f64::INFINITY), "Capacity Plus, quiet for hours: locked");
        assert!(!at(f64::NEG_INFINITY, 0.0, 0, f64::INFINITY), "never decoded: lost");
        assert!(!at(99.9, 90.0, 50, f64::INFINITY), "keyed up, nothing good for 10 s: lost");
        assert!(at(80.0, 80.0, 50, 30.0), "LTR, quiet 20 s: locked");
        assert!(!at(60.0, 60.0, 50, 30.0), "LTR, quiet 40 s: lost");
        e.trunks[0].mismatch = Some("another".into());
        assert!(!e.trunks[0].locked_by(f64::INFINITY), "another system's: never");
    }

    /// A control channel's air time (the decode rate's): every second of one that sends all the
    /// time; of one that falls silent between calls (Capacity Plus), the seconds it sent blocks
    /// in and `AIR_HOLD_S` after the last, not those it was quiet.
    #[test]
    fn a_quiet_control_channel_isnt_on_the_air() {
        let mut e = Core::new(one_site("s", |_| {})).unwrap();
        let mut at = |now_s, continuous, heard| {
            let t = &mut e.trunks[0];
            t.now_s = now_s;
            t.count_air(continuous, heard);
            t.air_s
        };
        assert_eq!(at(10.0, false, false), 0.0, "the first: counting starts");
        assert_eq!(at(10.5, false, true), 0.0, "quiet until the block heard");
        assert_eq!(at(11.0, false, true), 0.5, "blocks coming");
        assert_eq!(at(30.0, false, false), 1.5, "quiet: only the hold after the last block");
        assert_eq!(at(31.0, false, true), 1.5, "keyed again");
        assert_eq!(at(31.25, false, false), 1.75);
        assert_eq!(at(41.25, true, false), 11.75, "sending all the time: every second");
    }

    /// A control channel's messages come out after they were on the air (P25's diversity
    /// bank holds them 0.35 s): a call times out `callTimeoutS` after the engine took in its
    /// last update, not after that update's air time (#55).
    #[test]
    fn a_call_times_out_from_when_its_last_update_was_taken_in() {
        let mut e = Core::new(one_site("s", |s| s.calls.call_timeout_s = 1.0)).unwrap();
        let msg = |kind, t| Message { kind, time_s: t, talkgroup: 101, freq_hz: 851_500_000, ..Default::default() };
        follow(&mut e, 0, &[msg(MessageType::Grant, 0.0)], 0.45);
        follow(&mut e, 0, &[msg(MessageType::Update, 1.0)], 1.45);
        tick(&mut e, 0, 2.2);
        assert_eq!(e.trunks[0].calls.calls.len(), 1, "1.2 s after its last update was on the air, 0.75 s after it came in");
        tick(&mut e, 0, 2.5);
        assert!(e.trunks[0].calls.calls.is_empty(), "1.05 s after it came in");
    }

    /// A call split at `maxCallS` with every recorder in use goes on
    /// recorded: its new part takes over the old part's recorder and channel.
    #[test]
    fn a_split_call_keeps_its_recorder() {
        let cfg = EngineConfig { max_recorders: 1, ..one_site("s", |s| s.calls.max_call_s = 2.0) };
        let mut e = Core::new(cfg).unwrap();
        let f = 851_500_000;
        for t in [0.0, 1.0, 2.0] {
            handle(&mut e, 0, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, ..Default::default() }]);
            tick(&mut e, 0, t + 0.5);
        }
        let calls = &e.trunks[0].calls.calls;
        assert_eq!(calls.len(), 1);
        assert!(calls[0].recording && calls[0].start_s > 2.0, "{:?}", calls[0]);
        assert_eq!(e.radio.rx(0).channels[&(0, f)].slots.calls[0].map(|c| c.id), Some(calls[0].id), "the channel is still open, for the new part");
    }

    /// A site's voice channels beyond its control channel's source open on another: once its
    /// copies there end, the site says it's heard on both, each once, in order (a node health
    /// report's radios).
    #[test]
    fn a_site_says_the_sources_its_copies_were_recorded_on() {
        let mut cfg = one_site("s", |_| ());
        cfg.sources.push(SourceConfig { center_hz: 854e6, ..cfg.sources[0] });
        let mut e = Core::new(cfg).unwrap();
        let voice = |e: &Core| e.trunks[0].status(&e.radio, &e.systems[0].cfg).voice_sources;
        assert!(voice(&e).is_empty(), "no call yet");
        let grant = |tg: u32, f: u64, t: f64| Message { kind: MessageType::Grant, time_s: t, talkgroup: tg, freq_hz: f, ..Default::default() };
        handle(&mut e, 0, &[grant(101, 853_500_000, 0.0)]);
        assert!(voice(&e).is_empty(), "a copy counts when it ends");
        let end = |e: &mut Core, t: f64| {
            tick(e, 0, t);
            e.emit_call_events();
        };
        end(&mut e, 10.0);
        assert_eq!(voice(&e), [1], "beyond source 0: on source 1");
        handle(&mut e, 0, &[grant(102, 851_500_000, 10.1), grant(103, 853_600_000, 10.1)]);
        end(&mut e, 20.0);
        assert_eq!(voice(&e), [0, 1]);
        end(&mut e, 30.0);
        assert_eq!(voice(&e), [0, 1], "since recording started, not only now");
    }

    /// An encrypted call that isn't recorded is followed (its link control:
    /// who talks) while a recorder's worth of room is left; when it ends its
    /// channel closes and the room comes back.
    #[test]
    fn encrypted_calls_are_followed_while_there_is_room() {
        let cfg = EngineConfig { max_recorders: 2, ..one_site("s", |_| ()) };
        let mut e = Core::new(cfg).unwrap();
        let grant = |tg: u32, f: u64, t: f64, encrypted: bool| Message { kind: MessageType::Grant, time_s: t, talkgroup: tg, freq_hz: f, encrypted, ..Default::default() };
        handle(&mut e, 0, &[grant(101, 851_500_000, 0.0, true), grant(102, 851_600_000, 0.0, true), grant(103, 851_700_000, 0.0, true)]);
        let followed: Vec<(u32, bool)> = e.trunks[0].calls.calls.iter().map(|c| (c.talkgroup, c.followed)).collect();
        assert_eq!(followed, [(101, true), (102, true), (103, false)], "two followed (the room for two), the third not");
        assert_eq!((e.radio.followed, e.radio.channel_count()), (2, 2));
        // A clear call is still recorded (following never takes a recorder).
        handle(&mut e, 0, &[grant(104, 851_800_000, 0.1, false)]);
        assert!(e.trunks[0].calls.calls.iter().any(|c| c.talkgroup == 104 && c.recording));
        // The followed ones end: their channels close, the room is back.
        tick(&mut e, 0, 10.0);
        assert_eq!((e.radio.followed, e.radio.channel_count()), (0, 0));
        handle(&mut e, 0, &[grant(105, 851_900_000, 11.0, true)]);
        assert!(e.trunks[0].calls.calls.iter().any(|c| c.talkgroup == 105 && c.followed));
    }

    #[test]
    fn a_site_is_named_by_its_system_and_its_own_name_if_it_has_one() {
        let own = SiteKey { system: "dcfd", site: "south" };
        assert_eq!((own.stats_key(), own.file_stem(), own.to_string()), ("sys/dcfd/site/south".into(), "dcfd.south".into(), "dcfd/south".into()));
        for site in ["dcfd", ""] {
            let k = SiteKey { system: "dcfd", site };
            assert_eq!((k.own_name(), k.stats_key(), k.file_stem(), k.to_string()), (None, "sys/dcfd".into(), "dcfd".into(), "dcfd".into()));
        }
    }

    #[test]
    fn a_conventional_channel_names_a_conventional_system() {
        use super::super::conventional::{ConvChannel, ConvMode};
        let mut cfg = one_site("t", |_| ());
        cfg.conventional = vec![ConvChannel { system: 0, ..ConvChannel::new(851.3e6, ConvMode::Fm) }];
        assert!(Engine::new(cfg.clone()).err().unwrap().contains("a trunked system"));
        cfg.conventional[0].system = 1;
        cfg.systems.push(SystemConfig::conventional("c"));
        let e = Engine::new(cfg).unwrap();
        assert_eq!(e.systems().iter().map(|s| (s.short_name.as_str(), s.is_conventional())).collect::<Vec<_>>(), [("t", false), ("c", true)]);
    }

    #[test]
    fn sites_need_their_own_names_and_share_call_ids() {
        let src = vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }];
        let site = |s: &str| SiteConfig { name: s.into(), control_channels: vec![851.0125e6], ..Default::default() };
        let cfg = EngineConfig { systems: vec![SystemConfig::trunked("a", vec![site(""), site("a")])], sources: src.clone(), ..Default::default() };
        assert!(Engine::new(cfg).err().unwrap().contains("Two sites of a are named \"a\""));
        let cfg = EngineConfig { systems: vec![SystemConfig::trunked("a", vec![site(""), site("a2")]), SystemConfig::trunked("b", vec![site("")])], sources: src.clone(), ..Default::default() };
        assert_eq!(sites(&cfg.systems).map(|(n, s)| (n, s.name.as_str())).collect::<Vec<_>>(), [(0, ""), (0, "a2"), (1, "")], "sites are numbered system by system");
        let e = Engine::new(cfg).unwrap();
        let st = e.status();
        assert_eq!(st.sites.iter().map(|s| (s.site, s.system, s.site_name.as_str())).collect::<Vec<_>>(), [(0, 0, "a"), (1, 0, "a2"), (2, 1, "b")]);
        let cfg = EngineConfig { systems: vec![SystemConfig::trunked("a", vec![site("")]), SystemConfig::conventional("a")], sources: src, ..Default::default() };
        assert!(Engine::new(cfg).err().unwrap().contains("Two systems are named \"a\""));
        let ids = CallIds::default();
        let (x, y) = (ids.clone(), ids);
        assert_eq!([x.next(), y.next(), x.next()], [1, 2, 3]);
    }

    /// Two systems, each on a source of its own: "a" on 851 MHz (source 0), "b" on 770 MHz (source 1).
    fn two_systems() -> Core {
        let src = |hz: f64| SourceConfig { center_hz: hz, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() };
        let site = |cc: f64| SiteConfig { control_channels: vec![cc], ..Default::default() };
        let cfg = EngineConfig {
            systems: vec![SystemConfig::trunked("a", vec![site(851.0125e6)]), SystemConfig::trunked("b", vec![site(770.0125e6)])],
            sources: vec![src(851e6), src(770e6)],
            ..Default::default()
        };
        Core::new(cfg).unwrap()
    }

    fn grant(e: &mut Core, site: usize, t: f64, tg: u32, f: u64) {
        handle(e, site, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: tg, freq_hz: f, ..Default::default() }]);
    }

    /// Switching a system off ends its calls and closes its control channel; the other system
    /// goes on, and the radios stay open (another system's call on the off one's radio included).
    /// Switched on again, it hunts as at the start.
    #[test]
    fn a_system_switched_off_and_on_while_the_other_goes_on() {
        let mut e = two_systems();
        grant(&mut e, 0, 0.0, 101, 851_500_000);
        grant(&mut e, 1, 0.0, 201, 770_500_000);
        e.emit_call_events();
        e.drain_events();
        assert_eq!(e.radio.rx(0).channels.len(), 1);
        e.set_system_enabled(0, false).unwrap();
        let ended: Vec<u32> = e.drain_events().into_iter().filter_map(|x| if let Event::CopyEnd(c) = x { Some(c.talkgroup) } else { None }).collect();
        assert_eq!(ended, [101], "a's call ended, b's goes on");
        assert!(!e.trunks[0].running() && e.trunks[1].running());
        {
            let rx = e.radio.rx(0);
            assert!(rx.channels.is_empty() && rx.taps.is_empty(), "nothing of a's left on its source");
        }
        assert_eq!(e.trunks[1].calls.calls.len(), 1);
        // The radio stays open: b's call on a's source (pins: any) opens there.
        assert_eq!(e.radio.source_for(1, 851.5e6), Some(0));
        grant(&mut e, 1, 1.0, 202, 851_600_000);
        assert_eq!(e.radio.rx(0).channels.len(), 1, "b records on a's radio");
        // (Switching it off twice is switching it off once.)
        e.set_system_enabled(0, false).unwrap();
        e.set_system_enabled(0, true).unwrap();
        assert!(e.trunks[0].running() && e.trunks[0].control_source() == Some(0));
        assert!(e.set_system_enabled(7, false).is_err() && e.set_system_enabled(7, true).is_err(), "no such system");
    }

    /// Three sites grant TG 101: east and west of one system, far of another.
    /// East decodes `east_good` clean frames, west 100. What gets saved?
    fn two_sites(east_good: usize, prefer: &str, dedupe: bool) -> (Vec<Event>, [CallId; 3]) {
        two_sites_with(east_good, prefer, dedupe, 100, 0.0, "")
    }

    /// [`two_sites`], east's copy keeping audio for only `east_audio` of its
    /// frames, calls kept from `min_call_s`, and the systems preferring `system_prefers`.
    fn two_sites_with(east_good: usize, prefer: &str, dedupe: bool, east_audio: usize, min_call_s: f64, system_prefers: &str) -> (Vec<Event>, [CallId; 3]) {
        let (mut e, ids) = two_sites_core(east_good, prefer, dedupe, east_audio, min_call_s, system_prefers);
        (e.drain_events(), ids)
    }

    /// [`two_sites_with`]'s engine, its events not yet taken.
    fn two_sites_core(east_good: usize, prefer: &str, dedupe: bool, east_audio: usize, min_call_s: f64, system_prefers: &str) -> (Core, [CallId; 3]) {
        use super::super::frames::{Codec, VoiceFrame};
        let tgs: Talkgroups = [(101, super::super::talkgroups::Talkgroup { number: 101, preferred_site: prefer.into(), ..Default::default() })].into_iter().collect();
        let save = SaveRules { normalize: Normalize::Off, min_call_s, ..Default::default() };
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let sys = |name: &str, sites| SystemConfig { talkgroups: tgs.clone(), save, preferred_site: system_prefers.into(), ..SystemConfig::trunked(name, sites) };
        let cfg = EngineConfig {
            systems: vec![sys("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6)]), sys("md", vec![site("far", 851.4125e6)])],
            sources: vec![SourceConfig { id: SourceId(4), center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }],
            drop_duplicates: dedupe,
            ..Default::default()
        };
        let mut e = Core::new(cfg).unwrap();
        let mut ids = [0; 3];
        for (i, (t, f)) in [(0.0, 851_500_000), (0.4, 851_600_000), (0.2, 851_700_000)].into_iter().enumerate() {
            handle(&mut e, i, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, ..Default::default() }]);
            ids[i] = e.trunks[i].calls.calls[0].id;
        }
        e.emit_call_events();
        for (i, (good, audio)) in [(east_good, east_audio), (100, 100), (100, 100)].into_iter().enumerate() {
            let rec = e.radio.recordings.get_mut(&ids[i]).unwrap();
            for k in 0..100 {
                let kind = if k < good { mbe::Kind::Voice } else { mbe::Kind::Repeat };
                rec.rec.frames.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind, tone: None, lost: None, air: None });
                if k < audio {
                    rec.rec.audio.extend_from_slice(&[0.1; mbe::FRAME_SAMPLES]);
                }
            }
        }
        e.drain_events();
        // West ends last.
        for i in [0, 2, 1] {
            tick(&mut e, i, 10.0);
            e.emit_call_events();
        }
        (e, ids)
    }

    /// Each site counts its own copy of a call heard on two, with the frames it decoded,
    /// whichever copy is saved.
    #[test]
    fn each_site_counts_its_own_copy_and_its_frames() {
        let (e, _) = two_sites_core(80, "", true, 100, 0.0, "");
        let imbe = |site: usize| e.trunks[site].calls.tally.voice(super::super::frames::Codec::Imbe);
        for site in [0, 1, 2] {
            let t = &e.trunks[site].calls.tally;
            assert_eq!((t.started, t.recorded), (1, 1), "site {site}");
        }
        assert_eq!((imbe(0).frames, imbe(0).bad), (100, 20), "east's copy, not saved: its own frames");
        assert_eq!((imbe(1).frames, imbe(1).bad), (100, 0), "west's, saved");
        // As series, under each site's key.
        #[derive(Default)]
        struct Counters(std::collections::BTreeMap<String, u64>);
        impl Sink for Counters {
            fn counter(&mut self, name: &str, total: u64) {
                self.0.insert(name.to_string(), total);
            }
            fn gauge(&mut self, _: &str, _: f64) {}
        }
        let mut c = Counters::default();
        e.report_systems(&mut c);
        assert_eq!((c.0.get("sys/dc/site/east/calls/started"), c.0.get("sys/dc/site/east/voice/imbe/bad")), (Some(&1), Some(&20)));
        assert_eq!(c.0.get("sys/dc/site/west/voice/imbe/frames"), Some(&100));
    }

    /// A frequency that carried a Phase 1 call is granted for Phase 2 (P25
    /// Dynamic Dual Mode) before that call has timed out: the new call gets
    /// a Phase 2 channel, not the Phase 1 one.
    #[test]
    fn a_frequency_changing_mode_gets_a_channel_of_the_new_kind() {
        let mut e = Core::new(one_site("ddm", |_| ())).unwrap();
        let f = 851_500_000;
        fn grant(e: &mut Core, f: u64, t: f64, tg: u32, phase2: bool, slot: u8) {
            handle(e, 0, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: tg, freq_hz: f, voice: if phase2 { Voice::P25Tdma { slot } } else { Voice::P25 }, ..Default::default() }]);
        }
        grant(&mut e, f, 0.0, 101, false, 0);
        assert_eq!(e.radio.rx(0).channels[&(0, f)].voice.kind(), VoiceKind::Fdma);
        grant(&mut e, f, 1.0, 202, true, 1);
        let rx = e.radio.rx(0);
        let ch = &rx.channels[&(0, f)];
        assert_eq!(ch.voice.kind(), VoiceKind::Tdma);
        let tg202 = e.trunks[0].calls.calls.iter().find(|c| c.talkgroup == 202).unwrap().id;
        assert_eq!(ch.slots.calls.map(|c| c.map(|c| c.id)), [None, Some(tg202), None, None]);
        drop(rx);
        // The same kind again shares it, on its own slot.
        grant(&mut e, f, 1.5, 303, true, 0);
        assert_eq!(e.radio.channel_count(), 1);
        assert_eq!(e.radio.rx(0).channels[&(0, f)].slots.calls.map(|c| c.is_some()), [true, true, false, false]);
    }

    /// Decrypted voice for a call that expired in the same block is still known for what it is: not passed on as
    /// clear (a plugin that may not have decrypted calls must not get it), and the call is saved as decrypted.
    #[test]
    fn decrypted_voice_for_a_call_that_is_already_gone_is_not_taken_for_clear() {
        use crate::trunk::frames::{Codec, VoiceFrame};
        let mut e = Core::new(one_site("d", |_| ())).unwrap();
        handle(&mut e, 0, &[Message { kind: MessageType::Grant, time_s: 0.0, talkgroup: 101, freq_hz: 851_500_000, ..Default::default() }]);
        let call = e.trunks[0].calls.calls[0].clone();
        let id = call.id;
        let frame = || VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: crate::mbe::Kind::Voice, tone: None, lost: None, air: None };
        // The call is removed (by the control-channel tick) before the voice output is applied.
        e.trunks[0].calls.calls.clear();
        e.radio.pending.push((0, id, TrackerOut::Decrypted));
        e.radio.pending.push((0, id, TrackerOut::Audio(vec![0.0; 160], frame())));
        e.apply_pending();
        let audio: Vec<bool> = e.drain_events().iter().filter_map(|x| if let Event::Audio(a) = x { Some(a.decrypted) } else { None }).collect();
        assert_eq!(audio, [true], "its audio is not passed on as clear");
        // And the call, concluded from the snapshot taken before the news, is saved as decrypted.
        e.conclude(&call);
        let ev = e.drain_events();
        let k = ev.iter().find_map(|x| if let Event::Concluded(k) = x { Some(k) } else { None }).expect("the call is saved");
        assert!(k.record.to_json().contains("\"decrypted\":1"), "{}", k.record.to_json());
    }

    /// An encrypted transmission not decrypted isn't played live, trunked as conventional: it isn't saved either.
    #[test]
    fn encrypted_voice_not_decrypted_is_not_played_live() {
        use crate::trunk::frames::{Codec, VoiceFrame};
        let mut e = Core::new(one_site("d", |_| ())).unwrap();
        handle(&mut e, 0, &[Message { kind: MessageType::Grant, time_s: 0.0, talkgroup: 101, freq_hz: 851_500_000, ..Default::default() }]);
        let id = e.trunks[0].calls.calls[0].id;
        let frame = || VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: crate::mbe::Kind::Voice, tone: None, lost: None, air: None };
        let played = |e: &mut Core| e.drain_events().iter().filter(|x| matches!(x, Event::Audio(_))).count();
        e.radio.pending.push((0, id, TrackerOut::Audio(vec![0.0; 160], frame())));
        e.apply_pending();
        assert_eq!(played(&mut e), 1, "clear voice is played");
        e.radio.pending.push((0, id, TrackerOut::Info { source: Some(7), flags: super::super::calls::Flags { encrypted: true, ..Default::default() } }));
        e.radio.pending.push((0, id, TrackerOut::Audio(vec![0.0; 160], frame())));
        e.apply_pending();
        assert_eq!(played(&mut e), 0, "encrypted, not decrypted");
        e.radio.pending.push((0, id, TrackerOut::Decrypted));
        e.radio.pending.push((0, id, TrackerOut::Audio(vec![0.0; 160], frame())));
        e.apply_pending();
        assert_eq!(played(&mut e), 1, "decrypted");
    }

    fn saved(ev: &[Event]) -> Vec<CallId> {
        ev.iter().filter_map(|x| if let Event::Concluded(k) = x { Some(k.call.id) } else { None }).collect()
    }

    /// Conversation mode off, on a system whose sites differ: east keeps one
    /// channel through two talkers, west gives each its own. Each
    /// transmission is a call on both, saved once, its copies named alike.
    #[test]
    fn with_conversation_mode_off_each_transmission_is_saved_once() {
        use super::super::frames::{Codec, VoiceFrame};
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let mut sys = SystemConfig { save: SaveRules { normalize: Normalize::Off, ..Default::default() }, ..SystemConfig::trunked("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6)]) };
        sys.calls.conversation = false;
        let cfg = EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() };
        let mut e = Core::new(cfg).unwrap();
        let grant = |e: &mut Core, i: usize, t: f64, f: u64, src: i64| handle(e, i, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, source: src, ..Default::default() }]);
        // Voice on site `i`'s call on `f`, at `t`.
        let voice = |e: &mut Core, i: usize, f: u64, t: f64| {
            let id = e.trunks[i].calls.calls.iter().find(|c| c.freq_hz == f).unwrap().id;
            let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: mbe::Kind::Voice, tone: None, lost: None, air: None };
            e.trunks[i].now_s = t;
            e.radio.pending.push((i as u16, id, TrackerOut::Audio(vec![0.1; mbe::FRAME_SAMPLES * 5], frame)));
            e.apply_pending();
            e.emit_call_events();
        };
        let (east, west, west2) = (851_500_000, 851_600_000, 851_700_000);
        grant(&mut e, 0, 0.0, east, 7);
        grant(&mut e, 1, 0.2, west, 7);
        e.emit_call_events();
        for t in [0.5, 0.7, 0.9, 1.1] {
            voice(&mut e, 0, east, t);
            voice(&mut e, 1, west, t + 0.1);
        }
        // The next talker: east's channel carries on, west grants another.
        grant(&mut e, 0, 3.0, east, 9);
        grant(&mut e, 1, 3.1, west2, 9);
        e.emit_call_events();
        for t in [3.5, 3.7, 3.9] {
            voice(&mut e, 0, east, t);
            voice(&mut e, 1, west2, t + 0.1);
        }
        for i in [0, 1] {
            tick(&mut e, i, 20.0);
            e.emit_call_events();
        }
        let ev = e.drain_events();
        let mut saved: Vec<&Concluded> = ev.iter().filter_map(|x| if let Event::Concluded(k) = x { Some(k) } else { None }).collect();
        saved.sort_by(|a, b| a.call.start_s.total_cmp(&b.call.start_s));
        let dups: Vec<(&Call, &Call)> = ev.iter().filter_map(|x| if let Event::Duplicate { call, kept } = x { Some((call, kept)) } else { None }).collect();
        assert_eq!(saved.len(), 2, "one per transmission");
        assert_eq!(dups.len(), 2);
        let talkers = |k: &Concluded| k.call.sources.iter().map(|s| s.src).collect::<Vec<_>>();
        assert_eq!(saved.iter().map(|k| talkers(k)).collect::<Vec<_>>(), [vec![7], vec![9]]);
        assert_eq!(saved.iter().map(|k| k.record.transmission_id.as_str()).collect::<Vec<_>>(), ["dc-101-7-0", "dc-101-9-3100"], "the first copy's start");
        for (call, kept) in dups {
            assert!(call.site != kept.site && call.sources[0].src == kept.sources[0].src, "a copy of the same talker's, from the other site");
        }
    }

    /// Calls released together (east's one call held both of west's) are weighed best first, but written in
    /// the order they began: the second transmission, longer, isn't sent on before the first.
    #[test]
    fn calls_released_together_are_written_as_they_were_said() {
        use super::super::frames::{Codec, VoiceFrame};
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let mut sys = SystemConfig { save: SaveRules { normalize: Normalize::Off, ..Default::default() }, ..SystemConfig::trunked("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6)]) };
        sys.calls.conversation = false;
        let cfg = EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() };
        let mut e = Core::new(cfg).unwrap();
        let grant = |e: &mut Core, i: usize, t: f64, f: u64, src: i64| handle(e, i, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, source: src, ..Default::default() }]);
        // Voice on site `i`'s call on `f`, at `t`.
        let voice = |e: &mut Core, i: usize, f: u64, t: f64| {
            let id = e.trunks[i].calls.calls.iter().find(|c| c.freq_hz == f).unwrap().id;
            let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: mbe::Kind::Voice, tone: None, lost: None, air: None };
            e.trunks[i].now_s = t;
            e.radio.pending.push((i as u16, id, TrackerOut::Audio(vec![0.1; mbe::FRAME_SAMPLES * 5], frame)));
            e.apply_pending();
            e.emit_call_events();
        };
        let (east, west, west2) = (851_500_000, 851_600_000, 851_700_000);
        grant(&mut e, 0, 0.0, east, 7);
        grant(&mut e, 1, 0.2, west, 7);
        e.emit_call_events();
        for t in [0.5, 0.7, 0.9, 1.1] {
            voice(&mut e, 0, east, t);
            voice(&mut e, 1, west, t + 0.1);
        }
        // The next talker: east's channel carries on, west grants another.
        grant(&mut e, 0, 3.0, east, 9);
        grant(&mut e, 1, 3.1, west2, 9);
        e.emit_call_events();
        for t in [3.5, 3.7, 3.9, 4.1, 4.3, 4.5, 4.7] {
            voice(&mut e, 0, east, t);
            voice(&mut e, 1, west2, t + 0.1);
        }
        for i in [0, 1] {
            tick(&mut e, i, 20.0);
            e.emit_call_events();
        }
        let ev = e.drain_events();
        let order: Vec<Vec<u32>> = ev.iter().filter_map(|x| if let Event::Concluded(k) = x { Some(k.call.sources.iter().map(|s| s.src).collect()) } else { None }).collect();
        assert_eq!(order, [vec![7], vec![9]], "as they were said");
    }

    /// East and west, two sites of one system, conversation mode as given
    /// (talkgroup 101 told of with [`say`], its voice channels' output with [`heard`]).
    fn east_west(conversation: bool) -> Core {
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let mut sys = SystemConfig { save: SaveRules { normalize: Normalize::Off, ..Default::default() }, ..SystemConfig::trunked("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6)]) };
        sys.calls.conversation = conversation;
        let cfg = EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() };
        Core::new(cfg).unwrap()
    }

    fn say(e: &mut Core, i: usize, kind: MessageType, t: f64, f: u64, src: i64) {
        handle(e, i, &[Message { kind, time_s: t, talkgroup: 101, freq_hz: f, source: src, ..Default::default() }]);
        e.emit_call_events();
    }

    /// What site `i`'s voice channel on `f` gave at `t`: 100 ms of voice (with `errs` errors), or its terminator.
    fn heard(e: &mut Core, i: usize, f: u64, t: f64, o: Option<u32>) {
        heard_after(e, i, f, t, o, 0);
    }

    /// [`heard`], the voice after `lost` frames that never arrived.
    fn heard_after(e: &mut Core, i: usize, f: u64, t: f64, o: Option<u32>, lost: u32) {
        use super::super::frames::{Codec, VoiceFrame};
        let id = e.trunks[i].calls.calls.iter().find(|c| c.freq_hz == f).unwrap().id;
        let out = match o {
            Some(errs) => TrackerOut::Audio(vec![0.1; mbe::FRAME_SAMPLES * 5], VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs, erased: false, kind: mbe::Kind::Voice, tone: None, lost: Some(lost), air: None }),
            None => TrackerOut::Ended,
        };
        e.trunks[i].now_s = t;
        e.radio.pending.push((i as u16, id, out));
        e.apply_pending();
        e.emit_call_events();
    }

    /// A weak site's fade in a transmission another heard whole: its copy is one, and a duplicate. Voice after a
    /// gap with none lost in it is the next transmission.
    #[test]
    fn a_weak_sites_fade_makes_no_call_of_its_own() {
        for (lost, copies) in [(45, 1), (0, 2)] {
            let mut e = east_west(false);
            let (east, west) = (851_500_000, 851_600_000);
            say(&mut e, 0, MessageType::Grant, 0.0, east, 7);
            say(&mut e, 1, MessageType::Grant, 0.05, west, 7);
            for k in 0..20 {
                let t = 0.5 + 0.1 * k as f64;
                heard(&mut e, 0, east, t, Some(0));
                if !(5..14).contains(&k) {
                    heard_after(&mut e, 1, west, t, Some(0), if k == 14 { lost } else { 0 });
                }
            }
            for i in [0, 1] {
                heard(&mut e, i, [east, west][i], 2.5, None);
                tick(&mut e, i, 20.0);
                e.emit_call_events();
            }
            let ev = e.drain_events();
            assert_eq!(concluded(&ev).iter().map(|k| k.call.site).collect::<Vec<_>>(), [Some(0)], "east's whole copy");
            assert_eq!(ev.iter().filter(|x| matches!(x, Event::CopyEnd(c) if c.site == Some(1) && c.recording)).count(), copies, "{lost} lost");
        }
    }

    /// #231: one transmission heard on two sites, saved once, whichever is
    /// kept: east's control channel goes on giving its channel to the
    /// talkgroup after the audio, naming the next talker, west's doesn't.
    /// The copies are judged by their audio, not by how long each site
    /// mentioned the channel (east's copy, so stretched, was saved too).
    #[test]
    fn a_copy_the_control_channel_went_on_mentioning_is_still_a_duplicate() {
        for (west_better, next) in [(false, 7), (true, 7), (true, 9)] {
            let mut e = east_west(false);
            let (east, west) = (851_500_000, 851_600_000);
            say(&mut e, 0, MessageType::Grant, 0.0, east, 7);
            say(&mut e, 1, MessageType::Grant, 0.05, west, 7);
            for t in [0.5, 0.7, 0.9, 1.1] {
                heard(&mut e, 0, east, t, Some(if west_better { 3 } else { 0 }));
                heard(&mut e, 1, west, t + 0.02, Some(0));
            }
            for t in [2.0, 3.0, 4.0, 5.0, 6.0] {
                say(&mut e, 0, MessageType::Update, t, east, next);
                tick(&mut e, 0, t);
                tick(&mut e, 1, t);
                e.emit_call_events();
            }
            for i in [0, 1] {
                tick(&mut e, i, 20.0);
                e.emit_call_events();
            }
            let ev = e.drain_events();
            let saved = concluded(&ev);
            assert_eq!(saved.len(), 1, "west better {west_better}, next talker {next}: {:?}", saved.iter().map(|k| (&k.record.transmission_id, k.call.site)).collect::<Vec<_>>());
            assert_eq!(saved[0].call.site, Some(if west_better { 1 } else { 0 }), "the better copy");
            assert_eq!(ev.iter().filter(|x| matches!(x, Event::Duplicate { .. })).count(), 1);
        }
    }

    /// #231 (VoltTech21's 195327 / 195328): one site's control channel names
    /// the next talker as the audio ends, before its call is over: no talker
    /// of this transmission, and the copy is still a duplicate.
    #[test]
    fn the_next_talker_named_as_the_audio_ends_is_no_talker_of_it() {
        let mut e = east_west(false);
        let (east, west) = (851_500_000, 851_600_000);
        say(&mut e, 0, MessageType::Grant, 0.0, east, 7);
        say(&mut e, 1, MessageType::Grant, 0.0, west, 7);
        for t in [0.5, 0.7, 0.9, 1.1] {
            heard(&mut e, 0, east, t, Some(3));
            heard(&mut e, 1, west, t, Some(0));
        }
        say(&mut e, 0, MessageType::Update, 1.15, east, 9);
        for i in [0, 1] {
            tick(&mut e, i, 20.0);
            e.emit_call_events();
        }
        let ev = e.drain_events();
        let saved = concluded(&ev);
        assert_eq!(saved.iter().map(|k| k.call.site).collect::<Vec<_>>(), [Some(1)], "west's, east's a duplicate though it named 9");
    }

    /// #231 (195776 / 195777): west missed the first transmission, so its copy
    /// of the second, begun while east's copy of the first was still going,
    /// was taken for a copy of the first; east's copy of the second began a
    /// call of its own. Each transmission is still saved once: a copy is
    /// weighed against those saved lately of every call, not its own alone.
    /// And copies of one call share a transmission_id though one heard a key-up
    /// by another radio first (196680 / 196681).
    #[test]
    fn a_copy_grouped_with_the_wrong_call_is_still_a_duplicate() {
        let mut e = east_west(false);
        let (east, west) = (851_500_000, 851_600_000);
        say(&mut e, 0, MessageType::Grant, 0.0, east, 7);
        for t in [0.5, 0.7, 0.9, 1.1] {
            heard(&mut e, 0, east, t, Some(0));
        }
        // The second transmission: west's grant, east's channel carrying on.
        say(&mut e, 1, MessageType::Grant, 2.6, west, 9);
        say(&mut e, 0, MessageType::Update, 2.6, east, 9);
        for t in [2.8, 3.0, 3.2, 3.4] {
            heard(&mut e, 0, east, t, Some(0));
            heard(&mut e, 1, west, t + 0.02, Some(0));
        }
        for i in [0, 1] {
            tick(&mut e, i, 20.0);
            e.emit_call_events();
        }
        let ev = e.drain_events();
        let saved = concluded(&ev);
        let talkers = |k: &Concluded| k.call.sources.iter().map(|s| s.src).collect::<Vec<_>>();
        assert_eq!(saved.iter().map(|k| talkers(k)).collect::<Vec<_>>(), [vec![7], vec![9]], "{:?}", saved.iter().map(|k| (&k.record.transmission_id, k.call.site)).collect::<Vec<_>>());
        assert_eq!(ev.iter().filter(|x| matches!(x, Event::Duplicate { .. })).count(), 1);
    }

    /// #231 (196680 / 196681): one site heard a radio key up for a fifth of a
    /// second before another took over, the other only the second radio: one
    /// transmission, saved once, its id naming the radio that talked.
    #[test]
    fn a_key_up_before_another_talker_is_no_talker_of_its_own() {
        let mut e = east_west(false);
        let (east, west) = (851_500_000, 851_600_000);
        say(&mut e, 0, MessageType::Grant, 0.4, east, 4);
        say(&mut e, 1, MessageType::Grant, 0.4, west, 6);
        for t in [0.5, 0.7, 0.9, 1.1, 1.3] {
            if t == 0.7 {
                say(&mut e, 0, MessageType::Update, 0.65, east, 6);
            }
            heard(&mut e, 0, east, t, Some(0));
            heard(&mut e, 1, west, t, Some(2));
        }
        for i in [0, 1] {
            tick(&mut e, i, 20.0);
            e.emit_call_events();
        }
        let ev = e.drain_events();
        let saved = concluded(&ev);
        assert_eq!(saved.len(), 1, "{:?}", saved.iter().map(|k| (&k.record.transmission_id, k.call.site)).collect::<Vec<_>>());
        assert!(saved[0].record.transmission_id.contains("-101-6-"), "{}", saved[0].record.transmission_id);
    }

    /// #240: conversation mode off, a transmission ends on its voice
    /// channel's terminator, not once the control channel has gone quiet for
    /// the call timeout. Its channel is kept: the next transmission on it is a
    /// call of its own from its first audio; a channel nothing more comes on
    /// goes without a word. Each record says why it ended.
    #[test]
    fn with_conversation_mode_off_a_terminator_ends_the_transmission() {
        let mut e = east_west(false);
        let ch = 851_500_000;
        say(&mut e, 0, MessageType::Grant, 0.0, ch, 7);
        e.drain_events();
        for t in [0.5, 0.7, 0.9] {
            heard(&mut e, 0, ch, t, Some(0));
        }
        heard(&mut e, 0, ch, 1.0, None);
        let ev = e.drain_events();
        let saved = concluded(&ev);
        assert_eq!(saved.len(), 1, "saved at its terminator, the control channel still mentioning it");
        assert_eq!((saved[0].record.end_reason, saved[0].call.sources.iter().map(|s| s.src).collect::<Vec<_>>()), (Some(CallEnd::Terminator), vec![7]));
        assert!(ev.iter().any(|x| matches!(x, Event::CallEnd(c) if c.talkgroup == 101)), "the call is over");
        assert!(!ev.iter().any(|x| matches!(x, Event::CallStart(_) | Event::CopyStart(_))), "the channel kept is no call yet");
        assert_eq!(e.trunks[0].calls.calls.len(), 1, "its channel kept");

        // The next talker on the same channel: a call of its own, from its first audio.
        say(&mut e, 0, MessageType::Update, 1.5, ch, 9);
        for t in [1.8, 2.0, 2.2] {
            heard(&mut e, 0, ch, t, Some(0));
        }
        let ev = e.drain_events();
        assert!(ev.iter().any(|x| matches!(x, Event::CallStart(c) if c.start_s == 1.8)), "told at its first audio");
        // No terminator heard this time: it ends on the timeout.
        tick(&mut e, 0, 10.0);
        e.emit_call_events();
        let ev = e.drain_events();
        let saved = concluded(&ev);
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].record.end_reason, saved[0].call.sources.iter().map(|s| s.src).collect::<Vec<_>>(), saved[0].audio.len()), (Some(CallEnd::Timeout), vec![9], mbe::FRAME_SAMPLES * 15), "all its audio");

        // A terminator, then nothing: the channel kept goes without a word.
        say(&mut e, 0, MessageType::Grant, 20.0, ch, 11);
        heard(&mut e, 0, ch, 20.5, Some(0));
        heard(&mut e, 0, ch, 20.7, None);
        tick(&mut e, 0, 30.0);
        e.emit_call_events();
        let ev = e.drain_events();
        assert_eq!(concluded(&ev).len(), 1);
        assert!(!ev.iter().any(|x| matches!(x, Event::NotSaved(_))), "nothing said of the channel kept");
        assert_eq!(ev.iter().filter(|x| matches!(x, Event::CallStart(_))).count(), 1, "the one transmission's");
        assert!(e.trunks[0].calls.calls.is_empty() && e.radio.recordings.is_empty(), "its recorder freed");
    }

    /// Conversation mode on, a terminator ends nothing: the call is the
    /// conversation until it's quiet for the call timeout.
    #[test]
    fn with_conversation_mode_on_a_terminator_ends_no_call() {
        let mut e = east_west(true);
        let ch = 851_500_000;
        say(&mut e, 0, MessageType::Grant, 0.0, ch, 7);
        heard(&mut e, 0, ch, 0.5, Some(0));
        heard(&mut e, 0, ch, 0.7, None);
        assert!(concluded(&e.drain_events()).is_empty());
        tick(&mut e, 0, 10.0);
        e.emit_call_events();
        assert_eq!(concluded(&e.drain_events()).iter().map(|k| k.record.end_reason).collect::<Vec<_>>(), [Some(CallEnd::Timeout)]);
    }

    fn three_sites(conversation: bool) -> Core {
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let mut sys = SystemConfig { save: SaveRules { normalize: Normalize::Off, ..Default::default() }, ..SystemConfig::trunked("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6), site("south", 851.4125e6)]) };
        sys.calls.conversation = conversation;
        let cfg = EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() };
        Core::new(cfg).unwrap()
    }

    fn granted(t: f64, f: u64) -> Message {
        Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, ..Default::default() }
    }

    #[test]
    fn grants_reaching_two_sites_in_one_block_are_one_call() {
        let mut e = three_sites(true);
        handle(&mut e, 0, &[granted(0.0, 851_500_000)]);
        handle(&mut e, 1, &[granted(0.0, 851_600_000)]);
        e.emit_call_events();
        let ev = e.drain_events();
        assert_eq!(ev.iter().filter(|x| matches!(x, Event::CallStart(_))).count(), 1);
        assert_eq!(ev.iter().filter(|x| matches!(x, Event::CopyStart(_))).count(), 2);
    }

    #[test]
    fn a_call_ends_when_its_last_copy_does() {
        let mut e = three_sites(true);
        handle(&mut e, 0, &[granted(0.0, 851_500_000)]);
        handle(&mut e, 1, &[granted(0.4, 851_600_000)]);
        e.emit_call_events();
        e.drain_events();
        handle(&mut e, 1, &[granted(2.5, 851_600_000)]);
        tick(&mut e, 0, 3.5);
        e.emit_call_events();
        assert_eq!(e.calls_in_progress().len(), 1, "west's copy goes on");
        assert!(!e.drain_events().iter().any(|x| matches!(x, Event::CallEnd(_))));
        tick(&mut e, 1, 20.0);
        e.emit_call_events();
        assert!(e.drain_events().iter().any(|x| matches!(x, Event::CallEnd(_))));
        assert!(e.calls_in_progress().is_empty());
    }

    #[test]
    fn a_call_is_told_as_recorded_when_only_a_later_copy_is() {
        let mut e = three_sites(true);
        handle(&mut e, 0, &[granted(0.0, 870_000_000)]);
        e.emit_call_events();
        let ev = e.drain_events();
        assert!(ev.iter().any(|x| matches!(x, Event::CallStart(c) if !c.recording)), "no radio reaches east's channel");
        handle(&mut e, 1, &[granted(0.4, 851_600_000)]);
        e.emit_call_events();
        let ev = e.drain_events();
        assert!(ev.iter().any(|x| matches!(x, Event::CallUpdate(c) if c.recording && c.reason.is_none())), "west records it");
    }

    /// Whatever order copies fall out in: every call told begins once and
    /// ends once, nothing is told of a call outside that, and nothing's left.
    #[test]
    fn every_call_told_begins_and_ends_once_however_its_copies_fall_out() {
        use super::super::frames::{Codec, VoiceFrame};
        use std::collections::HashMap;
        for seed in 1..=300u64 {
            let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut rnd = move |n: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % n
            };
            let mut e = three_sites(seed % 2 == 0);
            let (mut told, mut copies): (HashMap<CallId, u8>, HashMap<CallId, u8>) = Default::default();
            let mut check = |ev: Vec<Event>| {
                for x in ev {
                    match x {
                        Event::CallStart(c) => assert!(told.insert(c.id, 1).is_none(), "seed {seed}: begun twice"),
                        Event::CallUpdate(c) => assert_eq!(told.get(&c.id), Some(&1), "seed {seed}: news of a call not going"),
                        Event::CallEnd(c) => assert_eq!(told.insert(c.id, 2), Some(1), "seed {seed}: ended, not going"),
                        Event::CopyStart(c) => assert!(copies.insert(c.id, 1).is_none(), "seed {seed}"),
                        Event::CopyEnd(c) => assert_eq!(copies.insert(c.id, 2), Some(1), "seed {seed}"),
                        _ => {}
                    }
                }
            };
            let mut t = 0.0;
            for _ in 0..250 {
                t += rnd(50) as f64 / 100.0;
                let i = rnd(3) as usize;
                match rnd(10) {
                    0..=3 => {
                        let f = 851_500_000 + rnd(4) * 100_000 * (i as u64 + 1);
                        let m = Message { talkgroup: 101 + rnd(2) as u32, source: 1 + rnd(3) as i64, emergency: rnd(5) == 0, ..granted(t, f) };
                        handle(&mut e, i, &[m]);
                    }
                    4..=5 => tick(&mut e, i, t),
                    6..=7 => {
                        if let Some(id) = e.trunks[i].calls.calls.first().map(|c| c.id) {
                            let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: mbe::Kind::Voice, tone: None, lost: None, air: None };
                            e.trunks[i].now_s = t;
                            e.radio.pending.push((i as u16, id, TrackerOut::Audio(vec![0.1; mbe::FRAME_SAMPLES], frame)));
                            e.apply_pending();
                        }
                    }
                    _ => {
                        e.emit_call_events();
                        check(e.drain_events());
                    }
                }
            }
            for i in 0..3 {
                tick(&mut e, i, t + 100.0);
            }
            e.emit_call_events();
            check(e.drain_events());
            assert!(e.multisite.is_empty(), "seed {seed}: left behind");
            assert!(told.values().all(|&s| s == 2) && copies.values().all(|&s| s == 2), "seed {seed}: never ended");
        }
    }

    /// Voice on site `i`'s call on `f`, at `t`, and the call events it makes.
    fn voice_at(e: &mut Core, i: usize, f: u64, t: f64) {
        use super::super::frames::{Codec, VoiceFrame};
        let id = e.trunks[i].calls.calls.iter().find(|c| c.freq_hz == f).unwrap().id;
        let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: mbe::Kind::Voice, tone: None, lost: None, air: None };
        e.trunks[i].now_s = t;
        e.radio.pending.push((i as u16, id, TrackerOut::Audio(vec![0.1; mbe::FRAME_SAMPLES * 5], frame)));
        e.apply_pending();
        e.emit_call_events();
    }

    fn concluded(ev: &[Event]) -> Vec<&Concluded> {
        let mut v: Vec<&Concluded> = ev.iter().filter_map(|x| if let Event::Concluded(k) = x { Some(k) } else { None }).collect();
        v.sort_by(|a, b| a.call.start_s.total_cmp(&b.call.start_s));
        v
    }

    /// The host's wall clock corrected while a call is up ([`WallEpoch`]):
    /// the call keeps the epoch it began under from start to stop — its
    /// length, and its talkers' places in it, as on the air — and the next
    /// call is by the new one.
    #[test]
    fn a_call_keeps_the_wall_epoch_it_began_under() {
        const EPOCH: f64 = 1_700_000_000_000.0;
        // Two calls, the second at 50 s; `step`: the wall clock is corrected 30 s ahead mid-way through the first.
        let run = |step: Option<f64>| {
            let mut cfg = one_site("d", |s| s.save.normalize = Normalize::Off);
            cfg.epoch_ms_at_zero = EPOCH;
            let mut e = Core::new(cfg).unwrap();
            let grant = |e: &mut Core, t: f64, src: i64| handle(e, 0, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: 851_500_000, source: src, ..Default::default() }]);
            grant(&mut e, 10.0, 7);
            e.emit_call_events();
            voice_at(&mut e, 0, 851_500_000, 10.5);
            if let Some(ms) = step {
                assert!(e.wall.set(11.0, EPOCH + ms));
            }
            voice_at(&mut e, 0, 851_500_000, 11.5);
            grant(&mut e, 12.0, 9);
            voice_at(&mut e, 0, 851_500_000, 12.5);
            tick(&mut e, 0, 40.0);
            e.emit_call_events();
            grant(&mut e, 50.0, 11);
            e.emit_call_events();
            voice_at(&mut e, 0, 851_500_000, 50.5);
            tick(&mut e, 0, 80.0);
            e.emit_call_events();
            let ev = e.drain_events();
            let saved = concluded(&ev);
            assert_eq!(saved.len(), 2);
            (saved[0].record.clone(), saved[1].record.clone(), saved[0].base_name.clone(), saved[1].call.start_s)
        };
        let (plain, plain_next, plain_name, next_start_s) = run(None);
        for ms in [30_000.0, -2_000.0, 0.05e-3 * 86_400e3] {
            let (first, next, name, _) = run(Some(ms));
            // Start, stop, length, talkers' times, file name: as if the clock hadn't moved.
            assert_eq!(first.to_json(), plain.to_json(), "the call up when it moved ({ms} ms)");
            assert_eq!(name, plain_name);
            assert_eq!(next.start_time_ms, (EPOCH + ms + next_start_s * 1000.0).round() as i64, "the next by the corrected clock ({ms} ms)");
            assert_eq!(next.stop_time_ms - next.start_time_ms, plain_next.stop_time_ms - plain_next.start_time_ms, "its length unchanged");
        }
        assert_eq!(plain.start_time_ms, (EPOCH + 10_000.0) as i64);
    }

    /// Copies of one transmission heard on two sites, the wall clock corrected
    /// between their grants: they share one epoch (the first copy's), so the
    /// copy kept is named as the other would have been — which is how the
    /// copies of a call are matched up, here and between recorders.
    #[test]
    fn copies_on_two_sites_share_the_first_copys_epoch() {
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let mut sys = SystemConfig { save: SaveRules { normalize: Normalize::Off, ..Default::default() }, ..SystemConfig::trunked("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6)]) };
        sys.calls.conversation = false;
        let cfg = EngineConfig { systems: vec![sys], sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }], ..Default::default() };
        let mut e = Core::new(cfg).unwrap();
        let grant = |e: &mut Core, i: usize, t: f64, f: u64, src: i64| handle(e, i, &[Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, source: src, ..Default::default() }]);
        let (east, west) = (851_500_000, 851_600_000);
        grant(&mut e, 0, 1.0, east, 7);
        // Between the copies' grants: 250 ms ahead.
        assert!(e.wall.set(1.1, 250.0));
        grant(&mut e, 1, 1.2, west, 7);
        e.emit_call_events();
        for t in [1.5, 1.7, 1.9] {
            voice_at(&mut e, 0, east, t);
            // (West's copy is the better heard, so it's the one kept.)
            voice_at(&mut e, 1, west, t + 0.1);
            voice_at(&mut e, 1, west, t + 0.15);
        }
        for i in [0, 1] {
            tick(&mut e, i, 20.0);
            e.emit_call_events();
        }
        let ev = e.drain_events();
        let saved = concluded(&ev);
        assert_eq!(saved.len(), 1, "saved once");
        let k = saved[0];
        assert_eq!(k.record.transmission_id, "dc-101-7-1000", "the first copy's start, by its epoch: not 1250");
        assert_eq!(k.record.start_time_ms, (k.call.start_s * 1000.0).round() as i64, "the copy kept by the first's epoch too");
        // One id for the call wherever it's seen: as told, its live audio, and its record's call_num.
        let told: Vec<CallId> = ev.iter().filter_map(|x| if let Event::CallStart(c) = x { Some(c.id) } else { None }).collect();
        assert_eq!(told.len(), 1, "one call told");
        assert_ne!(k.call.id, told[0], "west's copy is kept, east's began it");
        assert_eq!(k.record.call_num, told[0] as u64);
        let audio: Vec<CallId> = ev.iter().filter_map(|x| if let Event::Audio(a) = x { Some(a.call_id) } else { None }).collect();
        assert!(!audio.is_empty() && audio.iter().all(|&id| id == told[0]), "{audio:?}");
    }

    #[test]
    fn the_engine_takes_a_corrected_wall_epoch_from_its_own_time_on() {
        let e = Engine::new(EngineConfig { epoch_ms_at_zero: 1000.0, ..one_site("d", |_| ()) }).unwrap();
        assert_eq!(e.wall_epoch_at(0.0), 1000.0);
        assert!(!e.set_wall_epoch(1000.4), "less than a ms");
        assert!(e.set_wall_epoch(1500.0));
        assert_eq!((e.wall_epoch_at(-1.0), e.wall_epoch_at(0.0), e.wall_epoch_at(99.0)), (1000.0, 1500.0, 1500.0));
    }

    /// The copy on a second site carries on as a new call, with no copy going elsewhere by then: it's
    /// a call of its own, so whoever was told it started is told it ended.
    #[test]
    fn a_call_carried_on_from_a_copy_is_told_as_it_ended_too() {
        let site = |n: &str, cc: f64| SiteConfig { name: n.into(), control_channels: vec![cc], ..Default::default() };
        let calls = CallConfig { max_call_s: 5.0, ..Default::default() };
        let cfg = EngineConfig {
            systems: vec![SystemConfig { calls, ..SystemConfig::trunked("dc", vec![site("east", 851.0125e6), site("west", 851.2125e6)]) }],
            sources: vec![SourceConfig { center_hz: 851e6, rate_hz: 2.4e6, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() }],
            ..Default::default()
        };
        let mut e = Core::new(cfg).unwrap();
        let grant = |t: f64, f: u64| Message { kind: MessageType::Grant, time_s: t, talkgroup: 101, freq_hz: f, ..Default::default() };
        handle(&mut e, 0, &[grant(0.0, 851_500_000)]);
        handle(&mut e, 1, &[grant(0.4, 851_600_000)]);
        e.emit_call_events();
        let first = e.trunks[1].calls.calls[0].id;
        assert_eq!(e.twins(first).len(), 1, "a copy of east's");
        // East's copy ends; west's goes on until it's too long, and carries on as a new call.
        handle(&mut e, 1, &[grant(2.5, 851_600_000)]);
        tick(&mut e, 0, 3.5);
        e.emit_call_events();
        assert!(e.trunks[0].calls.calls.is_empty());
        handle(&mut e, 1, &[grant(5.0, 851_600_000)]);
        tick(&mut e, 1, 5.5);
        e.emit_call_events();
        let next = e.trunks[1].calls.calls[0].id;
        assert_ne!(next, first);
        let ev = e.drain_events();
        assert!(ev.iter().any(|x| matches!(x, Event::CallStart(c) if c.id == next)), "told it started");
        tick(&mut e, 1, 20.0);
        e.emit_call_events();
        let ev = e.drain_events();
        assert!(ev.iter().any(|x| matches!(x, Event::CallEnd(c) if c.id == next)), "so told it ended");
    }

    #[test]
    fn a_call_heard_on_two_sites_is_saved_once() {
        let (ev, [east, west, far]) = two_sites(80, "", true);
        assert_eq!(saved(&ev), [far, west], "west decoded more; far is another system");
        assert!(ev.iter().any(|x| matches!(x, Event::Duplicate { call, kept } if call.id == east && kept.id == west)));
        // It says every copy, the kept one first, and what became of each; far's, its own.
        let copies = |ev: &[Event], id: CallId| ev.iter().find_map(|x| match x { Event::Concluded(k) if k.call.id == id => Some((k.record.site.clone(), k.record.copies.clone())), _ => None }).unwrap();
        let fates = |c: &[trunk_recorder_plugin::CallCopy]| c.iter().map(|c| (c.site.clone(), c.fate.unwrap())).collect::<Vec<_>>();
        let (site, all) = copies(&ev, west);
        assert_eq!(fates(&all), [(site, CopyFate::MostAudio), ("east".into(), CopyFate::Duplicate)], "{all:?}");
        assert!(all[0].clean_ms > all[1].clean_ms && all[0].audio_ms > 0 && all[0].frames > 0, "{all:?}");
        let (site, all) = copies(&ev, far);
        assert_eq!(fates(&all), [(site, CopyFate::Only)]);
        // The talkgroup prefers east, and east has 90 % of west's clean audio.
        let (ev, [east, _, far]) = two_sites(95, "EAST", true);
        assert_eq!(saved(&ev), [far, east]);
        let all = copies(&ev, east).1;
        assert_eq!(fates(&all), [("east".into(), CopyFate::Preferred), ("west".into(), CopyFate::Duplicate)]);
        assert_eq!(all.iter().map(|c| c.preferred).collect::<Vec<_>>(), [true, false]);
        // The system prefers east, and the talkgroup names no site: the same.
        let (ev, [east, _, far]) = two_sites_with(95, "", true, 100, 0.0, "east");
        assert_eq!(saved(&ev), [far, east]);
        // With under 90 % of west's clean audio, west's copy is kept all the same.
        let (ev, [_, west, far]) = two_sites_with(80, "", true, 100, 0.0, "east");
        assert_eq!(saved(&ev), [far, west]);
        // A talkgroup that names a site decides: it names west, so the system's east doesn't count.
        let (ev, [_, west, far]) = two_sites_with(95, "WEST", true, 100, 0.0, "east");
        assert_eq!(saved(&ev), [far, west]);
        // Switched off: every copy.
        let (ev, [east, west, far]) = two_sites(80, "", false);
        assert_eq!(saved(&ev), [east, far, west]);
        assert!(!ev.iter().any(|x| matches!(x, Event::Duplicate { .. })));
        // East decodes best, but kept too little audio to be saved: west's copy is.
        let (ev, [east, west, far]) = two_sites_with(100, "", true, 10, 1.0, "");
        assert_eq!(saved(&ev), [far, west]);
        assert!(!ev.iter().any(|x| matches!(x, Event::NotSaved(_))), "east's copy wasn't kept, but the call was: not lost");
        assert!(!ev.iter().any(|x| matches!(x, Event::Duplicate { .. })));
        let all = copies(&ev, west).1;
        assert_eq!(fates(&all), [("east".into(), CopyFate::Earliest), ("west".into(), CopyFate::OwnAudio)]);
        assert_eq!((all[0].not_saved, all[1].not_saved), (Some(NotSaved::Short), None), "the best, too short to keep");
        let _ = east;
    }

    /// A copy held by another call's copy (sites whose calls begin out of step), saved in the same
    /// step, is told on that call's record: every site that heard it (#394).
    #[test]
    fn a_copy_held_by_another_call_is_told_on_it() {
        let (ev, all) = held_by_another_call(true);
        assert_eq!(saved(&ev), [50]);
        assert!(ev.iter().any(|x| matches!(x, Event::Duplicate { call, kept } if call.id == 51 && kept.id == 50)));
        let sites: Vec<(String, CopyFate)> = all.iter().map(|c| (c.site.clone(), c.fate.unwrap())).collect();
        assert_eq!(sites, [("east".into(), CopyFate::Only), ("west".into(), CopyFate::Duplicate)], "{all:?}");
        assert!(all.iter().all(|c| c.source_id == 4), "each copy names its radio by the source's id: {all:?}");
        assert!(!ev.iter().any(|x| matches!(x, Event::NotSaved(_))), "not lost");
    }

    /// With duplicates kept (`dropDuplicateCalls` off), a later copy an earlier saved one holds
    /// all of is saved too, a call of its own.
    #[test]
    fn duplicates_kept_save_a_copy_another_call_holds() {
        let (ev, _) = held_by_another_call(false);
        assert_eq!(saved(&ev), [50, 51]);
        assert!(!ev.iter().any(|x| matches!(x, Event::Duplicate { .. })));
    }

    /// East's copy saved for call 50, then west's (a call of its own, 51), which east's holds all of:
    /// the events, and the copies the first saved record tells.
    fn held_by_another_call(dedupe: bool) -> (Vec<Event>, Vec<CallCopy>) {
        use super::super::frames::{Codec, VoiceFrame};
        use super::super::inband::InBandSpec;
        let (mut e, _) = two_sites_core(80, "", dedupe, 100, 0.0, "");
        e.drain_events();
        let copy = |id: CallId, site: u16, start_s: f64, until_s: f64, good: usize| {
            let mut rec = Recorded::new(InBandSpec::default());
            for _ in 0..good {
                rec.frames.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: mbe::Kind::Voice, tone: None, lost: None, air: None });
                rec.audio.extend_from_slice(&[0.1; mbe::FRAME_SAMPLES]);
            }
            let call = Call { id, site: Some(site), talkgroup: 61033, start_s, last_audio_s: until_s, last_update_s: until_s, ..Default::default() };
            Held::new(call, rec, Default::default())
        };
        e.save_copies(Saving { call: 50, copies: vec![copy(50, 0, 23.15, 28.85, 280)], why: CopyFate::Only, began_s: 0.0 });
        e.save_copies(Saving { call: 51, copies: vec![copy(51, 1, 27.46, 28.75, 60)], why: CopyFate::Only, began_s: 0.0 });
        let ev = e.drain_events();
        let all = ev.iter().find_map(|x| match x { Event::Concluded(k) => Some(k.record.copies.clone()), _ => None }).unwrap();
        (ev, all)
    }

    /// A call heard on two sites, every copy too short to keep: lost once, as its best copy was, and
    /// counted at that site (with duplicates kept, each copy is a call of its own: each is lost).
    #[test]
    fn a_call_lost_on_two_sites_is_lost_once() {
        for dedupe in [true, false] {
            let (mut e, [east, west, far]) = two_sites_core(80, "", dedupe, 100, 100.0, "");
            let ev = e.drain_events();
            let lost: Vec<CallId> = ev.iter().filter_map(|x| if let Event::NotSaved(u) = x { Some(u.call.id) } else { None }).collect();
            let (want, at_east) = if dedupe { (vec![far, west], None) } else { (vec![east, far, west], Some(1)) };
            assert_eq!(lost, want, "dedupe {dedupe}: west decoded more; far is another system's call");
            let unsaved = |site: usize| {
                let mut c = std::collections::BTreeMap::new();
                struct Counters<'a>(&'a mut std::collections::BTreeMap<String, u64>);
                impl Sink for Counters<'_> {
                    fn counter(&mut self, name: &str, total: u64) {
                        self.0.insert(name.to_string(), total);
                    }
                    fn gauge(&mut self, _: &str, _: f64) {}
                }
                e.trunks[site].calls.tally.report(&mut Counters(&mut c));
                c.get("notSaved/why/short").copied()
            };
            assert_eq!((unsaved(0), unsaved(1), unsaved(2)), (at_east, Some(1), Some(1)), "dedupe {dedupe}");
        }
    }

}

#[cfg(test)]
mod threads {
    use super::*;
    use crate::nxdn::layer3::{CallHead, CALL_CONFERENCE};
    use crate::nxdn::synth::{add_noise, dibits, modulate, Tx};
    use crate::nxdn::Rate;
    use crate::trunk::conventional::{ConvChannel, ConvMode};

    const FS: f64 = 240_000.0;

    /// A source with a keyed NXDN48 transmission (group `tg`) at centre + 50 kHz.
    fn air(tg: u16, seed: u64) -> Vec<Complex32> {
        let head = CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source: 77, destination: tg };
        let pad = 2400;
        let mut d = vec![0u8; pad];
        let mut on = vec![false; pad];
        let frames = dibits(&Tx::new(Rate::N48, 1, head, 2, 12).frames());
        on.extend(std::iter::repeat_n(true, frames.len()));
        d.extend(frames);
        d.extend(vec![0u8; 2 * pad]);
        on.extend(std::iter::repeat_n(false, 2 * pad));
        let mut ph = 0.0;
        let mut iq = modulate(&d, Some(&on), Rate::N48, FS, 50_000.0, 0.3, &mut ph);
        add_noise(&mut iq, 0.01, &mut { seed });
        iq
    }

    /// A source with a clear P25 transmission (2.9 s of voice) at centre + 50 kHz, after 0.5 s of quiet.
    fn p25_air() -> Vec<Complex32> {
        use crate::p25::synth::{dibits, imbe, modulate, Tx};
        let tx = Tx { nac: 0x293, talkgroup: 716, source: 42, cipher: None, voice: (0..144).map(imbe).collect() };
        let mut x = 3u32;
        let mut pad = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 30) as u8
                })
                .collect()
        };
        let mut d = pad(2400);
        d.extend(dibits(&tx.frames()));
        d.extend(pad(2400));
        let mut ph = 0.0;
        let mut iq = vec![Complex32::default(); (FS * 0.5) as usize];
        iq.extend(modulate(&d, FS, 50_000.0, 0.3, &mut ph));
        add_noise(&mut iq, 0.003, &mut 9);
        iq
    }

    /// 0.8 s of samples lost in the middle of a digital transmission ([`Engine::push_gap`]): its
    /// receiver is told they went by ([`VoiceDecoder::skipped`]) instead of being fed them, and
    /// what it decodes after is timed where it was on the air. The call comes out as it does with
    /// that stretch of air silent: the same start, its last voice at the same time, as much audio
    /// (give or take the frame or two its receiver takes to find the voice again). P25, NXDN, and
    /// Auto (each of the receivers it runs until one settles).
    #[test]
    fn a_gap_in_a_digital_transmission_keeps_its_time() {
        let gap = (0.8 * FS) as usize;
        let nxdn = {
            let head = CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source: 77, destination: 5 };
            let mut d = vec![0u8; 2400];
            let mut on = vec![false; 2400];
            let frames = dibits(&Tx::new(Rate::N48, 1, head, 2, 12).frames());
            on.extend(std::iter::repeat_n(true, frames.len()));
            d.extend(frames);
            d.extend(vec![0u8; 2400]);
            on.extend(std::iter::repeat_n(false, 2400));
            let mut ph = 0.0;
            let mut iq = modulate(&d, Some(&on), Rate::N48, FS, 50_000.0, 0.3, &mut ph);
            add_noise(&mut iq, 0.01, &mut 5);
            iq
        };
        for (name, mode, iq) in [("p25", ConvMode::P25, p25_air()), ("nxdn", ConvMode::Nxdn(Rate::N48), nxdn), ("auto", ConvMode::Auto, p25_air())] {
            let cut = iq.len() * 2 / 5;
            // (start, last audio, seconds of audio) of each call.
            let run = |as_gap: bool| {
                let sources = vec![SourceConfig { center_hz: 450e6, rate_hz: FS, auto_tune: false, guard_hz: 10_000.0, ..Default::default() }];
                let e = Engine::new(EngineConfig { sources, conventional: vec![ConvChannel::new(450.05e6, mode)], ..Default::default() }).unwrap();
                e.push_iq(0, &iq[..cut]);
                if as_gap {
                    e.push_gap(0, gap as u64);
                } else {
                    e.push_iq(0, &vec![Complex32::default(); gap]);
                }
                e.push_iq(0, &iq[cut + gap..]);
                e.push_iq(0, &vec![Complex32::default(); (5.0 * FS) as usize]);
                e.finish();
                e.drain_events().into_iter().filter_map(|ev| if let Event::Concluded(k) = ev { Some((k.call.start_s, k.call.last_audio_s, k.audio.len() as f64 / 8000.0)) } else { None }).collect::<Vec<_>>()
            };
            let (gapped, silent) = (run(true), run(false));
            assert!(gapped.len() == 1 && silent.len() == 1, "{name}: calls {gapped:?}, with the air silent {silent:?}");
            let ((s0, l0, a0), (s1, l1, a1)) = (gapped[0], silent[0]);
            assert!((s0 - s1).abs() < 0.05, "{name}: began at {s0}, not {s1}");
            assert!((l0 - l1).abs() < 0.25, "{name}: its last audio at {l0}, not {l1}");
            assert!((a0 - a1).abs() < 0.45 && a0 > 1.0, "{name}: {a0} s of audio, not {a1}");
        }
    }

    fn engine() -> Engine {
        let sources = [450e6, 460e6].map(|c| SourceConfig { center_hz: c, rate_hz: FS, auto_tune: false, guard_hz: 10_000.0, ..Default::default() }).to_vec();
        let conventional = [450.05e6, 460.05e6].map(|f| ConvChannel::new(f, ConvMode::Nxdn(Rate::N48))).to_vec();
        Engine::new(EngineConfig { sources, conventional, ..Default::default() }).unwrap()
    }

    /// (talkgroup, audio) of each call saved, in talkgroup order.
    fn saved(e: &Engine) -> Vec<(u32, Vec<f32>)> {
        let mut out: Vec<(u32, Vec<f32>)> = e.drain_events().into_iter().filter_map(|ev| if let Event::Concluded(k) = ev { Some((k.call.talkgroup, k.audio)) } else { None }).collect();
        out.sort_by_key(|c| c.0);
        out
    }

    /// Two sources fed from threads of their own, while a third reads the
    /// engine all along: no deadlock, and (nothing crossing between them)
    /// the same calls, to the sample, as fed from one thread.
    #[test]
    fn sources_fed_from_threads_decode_as_from_one() {
        let feeds = [air(3001, 1), air(3002, 2)];
        let one = engine();
        for (a, b) in feeds[0].chunks(4096).zip(feeds[1].chunks(4096)) {
            one.push_iq(0, a);
            one.push_iq(1, b);
        }
        one.finish();
        let want = saved(&one);
        assert_eq!(want.len(), 2, "both calls, fed from one thread");
        let e = engine();
        let done = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for (i, f) in feeds.iter().enumerate() {
                let (e, done) = (&e, &done);
                s.spawn(move || {
                    for c in f.chunks(4096) {
                        e.push_iq(i, c);
                    }
                    done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                });
            }
            while done.load(std::sync::atomic::Ordering::SeqCst) < 2 {
                let _ = (e.status(), e.channels(), e.active_calls(), e.spectrum(0, 64), e.noise_profile(1));
                std::thread::yield_now();
            }
        });
        e.finish();
        assert_eq!(saved(&e), want);
    }
}

//! Trunked call lifecycle — Trunk Recorder's monitor_systems.cc
//! (handle_call_grant / handle_call_update / manage_calls), one system.
//! Several systems share one [`CallIds`] so call ids are unique across them.
//!
//! A call is (talkgroup, frequency, TDMA slot). GRANTs (and UPDATEs, with
//! `new_call_from_update`) create calls; UPDATEs refresh them. A RECORDING
//! call ends when the control channel has not mentioned it for
//! `call_timeout_s` AND its recorder has written no audio for as long; a
//! MONITORING call on the first condition alone. Time is the sample clock.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use super::message::{Message, MessageType};
use super::patches::Patches;
use super::talkgroups::{Talkgroup, Talkgroups};
use super::voice::{CipherId, VoiceKind};
use crate::nxdn::Rate;
use trunk_recorder_plugin::VoiceMode;
use crate::dsp::inband::subaudible::{Tone, ToneHeard};
use crate::position::Position;

pub type CallId = u32;

/// What a call's voice is on: the kind of voice channel, and where on it.
/// Each control channel's parser says so in its grants
/// ([`Message::voice`]); a conventional channel says so by its mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Voice {
    /// P25 Phase 1 (FDMA): IMBE.
    #[default]
    P25,
    /// P25 Phase 2 (TDMA) on slot `slot` (0 / 1): AMBE+2.
    P25Tdma { slot: u8 },
    /// DMR on slot `slot` (0 / 1), with its colour code once known.
    Dmr { slot: u8, color_code: Option<u8> },
    /// NXDN at its rate.
    Nxdn(crate::nxdn::Rate),
    /// Analog FM (SmartNet's analog grants, conventional FM channels).
    Fm,
    /// Analog AM (conventional channels).
    Am,
    /// EDACS ProVoice (9600 baud 2FSK, IMBE 7100).
    ProVoice,
    /// TETRA on slot `slot` (0–3): ACELP.
    Tetra { slot: u8 },
}

impl Voice {
    /// The kind of voice channel it needs.
    pub fn kind(self) -> VoiceKind {
        match self {
            Voice::P25 => VoiceKind::Fdma,
            Voice::P25Tdma { .. } => VoiceKind::Tdma,
            Voice::Dmr { .. } => VoiceKind::Dmr,
            Voice::Nxdn(r) => VoiceKind::Nxdn(r),
            Voice::Fm => VoiceKind::Analog,
            Voice::Am => VoiceKind::Am,
            Voice::ProVoice => VoiceKind::ProVoice,
            Voice::Tetra { .. } => VoiceKind::Tetra,
        }
    }

    /// Its slot on a channel of several: P25 Phase 2 or DMR (0 / 1), TETRA (0–3).
    pub fn slot(self) -> Option<u8> {
        match self {
            Voice::P25Tdma { slot } | Voice::Dmr { slot, .. } | Voice::Tetra { slot } => Some(slot),
            _ => None,
        }
    }

    /// Its slot as its system numbers it, to show: TETRA's from 1, the others as [`Voice::slot`].
    pub fn slot_shown(self) -> Option<u8> {
        match self {
            Voice::Tetra { slot } => Some(slot + 1),
            v => v.slot(),
        }
    }

    pub fn analog(self) -> bool {
        matches!(self, Voice::Fm | Voice::Am)
    }

    /// P25 Phase 2 (Trunk Recorder's `phase2_tdma`).
    pub fn tdma(self) -> bool {
        matches!(self, Voice::P25Tdma { .. })
    }

    /// Its voice is of a kind that can be decrypted (P25 Phase 1 or 2).
    pub fn decryptable(self) -> bool {
        matches!(self, Voice::P25 | Voice::P25Tdma { .. })
    }

    /// DMR: its colour code.
    pub fn color_code(self) -> Option<u8> {
        match self {
            Voice::Dmr { color_code, .. } => color_code,
            _ => None,
        }
    }

    /// What its voice is, as the call JSON's `voice_mode` names it (a conventional row's `mode`
    /// is the same word).
    pub fn mode(self) -> VoiceMode {
        match self {
            Voice::P25 => VoiceMode::P25,
            Voice::P25Tdma { .. } => VoiceMode::P25Phase2,
            Voice::Dmr { .. } => VoiceMode::Dmr,
            Voice::Nxdn(Rate::N48) => VoiceMode::Nxdn48,
            Voice::Nxdn(Rate::N96) => VoiceMode::Nxdn96,
            Voice::Fm => VoiceMode::Fm,
            Voice::Am => VoiceMode::Am,
            Voice::ProVoice => VoiceMode::Provoice,
            Voice::Tetra { .. } => VoiceMode::Tetra,
        }
    }

    /// Its vocoder (none: analog).
    pub fn codec(self) -> Option<crate::trunk::frames::Codec> {
        use crate::trunk::frames::Codec;
        match self {
            Voice::P25 | Voice::ProVoice => Some(Codec::Imbe),
            Voice::P25Tdma { .. } | Voice::Dmr { .. } | Voice::Nxdn(_) => Some(Codec::Ambe),
            Voice::Tetra { .. } => Some(Codec::Acelp),
            Voice::Fm | Voice::Am => None,
        }
    }

    /// NXDN: its rate.
    pub fn nxdn(self) -> Option<crate::nxdn::Rate> {
        match self {
            Voice::Nxdn(r) => Some(r),
            _ => None,
        }
    }

    /// Two grants for one channel's same place: P25 Phase 2 or not, the same slot.
    fn same_place(self, other: Voice) -> bool {
        self.tdma() == other.tdma() && self.slot().unwrap_or(0) == other.slot().unwrap_or(0)
    }

    /// Two calls on one frequency use the same air: unless both are on a
    /// slot of their own (P25 Phase 2, DMR), different slots. (A Phase 1
    /// call and a Phase 2 one share it: P25 Dynamic Dual Mode moves a
    /// frequency between them.)
    fn shares_channel(self, other: Voice) -> bool {
        match (self.slot(), other.slot()) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }
}

/// Hands out call ids; clones share the sequence (one per engine).
#[derive(Clone, Debug)]
pub struct CallIds(Arc<AtomicU32>);

impl Default for CallIds {
    fn default() -> Self {
        CallIds(Arc::new(AtomicU32::new(1)))
    }
}

impl CallIds {
    pub fn next(&self) -> CallId {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}

pub use trunk_recorder_plugin::{fates, CallEnd, CallLoss, NotRecorded, NotSaved};
pub use trunk_recorder_plugin::TalkgroupFilter;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CallSource {
    pub src: u32,
    /// Sample-clock seconds this source was first heard on the call.
    pub time_s: f64,
    /// Where in the saved audio it starts talking (sample index), once the
    /// call's audio is put together ([`super::multisite::Held::trim`]).
    pub audio_pos: Option<usize>,
    /// What its transmission said of itself (the grant's, then the voice
    /// channel's words while it talked).
    pub flags: Flags,
    /// Where the radio said it was (GPS) while it talked: latitude, longitude.
    pub position: Option<(f64, f64)>,
    /// The analog signalling its ID came in (none: the system's own).
    pub signal: Option<crate::dsp::inband::units::Kind>,
    /// Named first by that signalling, whose ID can come as its radio unkeys; not by the system (a grant, its
    /// voice channel), which may have said who it is before the signalling did too.
    pub by_signal: bool,
}

/// What a radio's transmission said of itself: P25's service options
/// (AABC-D §2.3.24: in grants, link control and Phase 2's voice channel user
/// messages), or the emergency and encryption flags other protocols have.
/// Kept per source: one talker's emergency isn't the next one's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub emergency: bool,
    /// Encrypted (P25: protected).
    pub encrypted: bool,
    /// Full duplex (half otherwise).
    pub duplex: bool,
    /// Packet mode (circuit otherwise).
    pub packet: bool,
    /// P25's priority level: 1 lowest, 4 the default, 7 highest; 0 not given.
    pub priority: u8,
}

impl Flags {
    /// A control channel message's, for the radio it names.
    pub fn of(m: &Message) -> Self {
        Flags { emergency: m.emergency, encrypted: m.encrypted, duplex: m.duplex, packet: m.mode, priority: m.priority }
    }
    pub fn emergency(emergency: bool) -> Self {
        Flags { emergency, ..Default::default() }
    }
    /// Another word about the same transmission: a flag either set is set;
    /// the priority is the latest one given.
    pub fn merge(self, o: Flags) -> Flags {
        Flags {
            emergency: self.emergency || o.emergency,
            encrypted: self.encrypted || o.encrypted,
            duplex: self.duplex || o.duplex,
            packet: self.packet || o.packet,
            priority: if o.priority != 0 { o.priority } else { self.priority },
        }
    }
}

impl From<crate::p25::osp::ServiceOptions> for Flags {
    fn from(o: crate::p25::osp::ServiceOptions) -> Self {
        Flags { emergency: o.emergency(), encrypted: o.protected(), duplex: o.duplex(), packet: o.packet(), priority: o.priority() }
    }
}

/// Why a call goes on as a new one ([`Call::continued`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarriesOn {
    /// It ran as long as a call may: the same conversation, as the air had it.
    TooLong,
    /// Conversation mode off: the next transmission, and what the air said
    /// of the last one isn't said of it.
    NewTransmission,
    /// Conversation mode off: its transmission ended on its terminator. The
    /// channel is kept for the next one on it, a call told only once it has
    /// audio ([`Call::untold`]).
    Terminated,
}

impl CarriesOn {
    /// Why a call on `voice` that carries on this way ended.
    pub fn end(self, voice: Voice) -> CallEnd {
        match self {
            CarriesOn::TooLong => CallEnd::TooLong,
            CarriesOn::NewTransmission => CallEnd::NextTransmission,
            CarriesOn::Terminated if voice.analog() => CallEnd::Squelch,
            CarriesOn::Terminated => CallEnd::Terminator,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub id: CallId,
    /// The site that made it (its number among the engine's sites,
    /// [`super::engine::sites`]); none for a conventional call.
    pub site: Option<u16>,
    /// Its system's number (its place in the engine's systems).
    pub system: u16,
    pub talkgroup: u32,
    /// Conventional digital: the talkgroup the air named, which its row may
    /// file under another `talkgroup` (None: analog, nothing named yet, or
    /// trunked — the grant's is the air's).
    pub talkgroup_ota: Option<u32>,
    pub freq_hz: u64,
    /// What its voice is on.
    pub voice: Voice,
    /// TETRA: the usage marker the site gave it, which its slot says with its voice: voice under another
    /// is another call's, whether or not that one's grant was heard (None: its grant named none).
    pub marker: Option<u8>,
    /// `talkgroup` is a radio, not a group: a private call to it, or its telephone call. (Not a
    /// conventional one whose row files it under a talkgroup.)
    pub unit_to_unit: bool,
    pub recording: bool,
    /// Followed without a recorder (its voice channel's link control only:
    /// encrypted, not recorded).
    pub followed: bool,
    pub reason: Option<NotRecorded>,
    pub encrypted: bool,
    /// The cipher its voice's encryption sync named (the latest, if more than one).
    pub cipher: Option<CipherId>,
    /// Some of its encrypted voice was decrypted (its system had the key).
    pub decrypted: bool,
    pub emergency: bool,
    pub priority: u8,
    pub duplex: bool,
    pub mode: bool,
    pub start_s: f64,
    pub last_update_s: f64,
    /// When the recorder took in that update, by its own clock: the call
    /// timeout counts from here, as Trunk Recorder's does. A control
    /// channel's messages come out some 0.4 s after they were on the air
    /// (P25's diversity bank holds them 0.35 s), so counting from
    /// `last_update_s` would end every call that much early.
    pub heard_s: f64,
    pub last_audio_s: f64,
    /// When it came onto its channel: its grant, or the site moving it there
    /// (a call follows a move only as it's set up: [`MOVE_SETUP_S`]).
    pub channel_s: f64,
    pub sources: Vec<CallSource>,
    pub talkgroup_info: Option<Talkgroup>,
    /// Every talkgroup patched with this one while the call lasted, its own
    /// included, ascending (TR's patched_talkgroups); empty when never patched.
    pub patched_talkgroups: Vec<u32>,
    /// NXDN: the RAN its frames carried.
    pub ran: Option<u8>,
    /// P25: the NAC its frames carried (conventional), or its site's (trunked).
    pub nac: Option<u16>,
    /// Conventional FM: the CTCSS tone or DCS code it carried.
    pub tone: Option<ToneHeard>,
    /// Conventional FM: the tone its channel row records (None: any).
    pub tone_set: Option<Tone>,
    /// Conventional: how much of its steady noise is taken out of its .m4a, dB, if it's analog: its
    /// channel row's, over its system's (0: none; None: as its system, [`super::record::SaveRules::analog_denoise_db`]).
    pub denoise_db: Option<f32>,
    /// Why it ended, once it has.
    pub end: Option<CallEnd>,
    /// Not told yet: a channel kept after a transmission's terminator
    /// ([`CarriesOn::Terminated`]), a call once audio comes ([`CallManager::tell`]),
    /// and gone without a word if none does.
    pub untold: bool,
}

impl Call {
    /// A call beginning at `start_s` on the air (`now_s` by the recorder's clock): talkgroup
    /// `talkgroup` (named `talkgroup_info`) of system `system` (site `site`; none: conventional),
    /// on `freq_hz` as `voice`; nothing else known yet, not recorded until it's admitted. The one
    /// way a call begins, trunked or conventional: a new field is set here, for both.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(id: CallId, system: u16, site: Option<u16>, talkgroup: u32, talkgroup_info: Option<Talkgroup>, freq_hz: u64, voice: Voice, start_s: f64, now_s: f64) -> Call {
        Call {
            id,
            site,
            system,
            talkgroup,
            talkgroup_ota: None,
            freq_hz,
            voice,
            marker: None,
            unit_to_unit: false,
            recording: false,
            followed: false,
            reason: None,
            // (Its talkgroup file's mode may say so.)
            encrypted: talkgroup_info.as_ref().is_some_and(|t| t.encrypted_mode()),
            cipher: None,
            decrypted: false,
            emergency: false,
            priority: 0,
            duplex: false,
            mode: false,
            start_s,
            last_update_s: start_s,
            heard_s: now_s,
            last_audio_s: start_s,
            channel_s: start_s,
            sources: Vec::new(),
            talkgroup_info,
            patched_talkgroups: Vec::new(),
            ran: None,
            nac: None,
            tone: None,
            tone_set: None,
            denoise_db: None,
            end: None,
            untold: false,
        }
    }

    /// The call that carries on from this one on its channel at `now_s`
    /// (`how`), `sources` talking: a new id, not recorded until it's taken,
    /// timed from `now_s`. Every field is named: a new one has to say whether it carries on.
    pub fn continued(&self, id: CallId, now_s: f64, sources: Vec<CallSource>, how: CarriesOn) -> Call {
        let Call {
            id: _,
            site,
            system,
            talkgroup,
            talkgroup_ota,
            freq_hz,
            voice,
            marker,
            unit_to_unit,
            recording: _,
            followed: _,
            reason: _,
            encrypted,
            cipher,
            decrypted,
            emergency,
            priority,
            duplex,
            mode,
            start_s: _,
            last_update_s,
            heard_s: _,
            last_audio_s: _,
            channel_s: _,
            sources: _,
            talkgroup_info,
            patched_talkgroups,
            ran,
            nac,
            tone,
            tone_set,
            denoise_db,
            end: _,
            untold: _,
        } = self.clone();
        let mut next = Call {
            id,
            site,
            system,
            talkgroup,
            talkgroup_ota,
            freq_hz,
            voice,
            marker,
            unit_to_unit,
            recording: false,
            followed: false,
            reason: None,
            encrypted,
            cipher,
            decrypted,
            emergency,
            priority,
            duplex,
            mode,
            start_s: now_s,
            last_update_s: last_update_s.max(now_s),
            heard_s: now_s,
            last_audio_s: now_s,
            channel_s: now_s,
            sources,
            talkgroup_info,
            patched_talkgroups,
            ran,
            nac,
            tone,
            tone_set,
            denoise_db,
            end: None,
            untold: false,
        };
        // (Its talkers unknown yet, encryption stays as it was: not known to be clear isn't clear.)
        if how == CarriesOn::NewTransmission && !next.sources.is_empty() {
            next.encrypted = next.talkgroup_info.as_ref().is_some_and(|t| t.encrypted_mode());
            next.cipher = None;
            next.decrypted = false;
            next.emergency = false;
            next.tone = None;
            for f in next.sources.iter().map(|s| s.flags).collect::<Vec<_>>() {
                next.latch(f);
            }
        }
        next
    }

    /// What the air said of the whole call (a grant or update, link
    /// control): encrypted, an emergency, as long as it lasts. Whether that
    /// changed it.
    pub fn latch(&mut self, f: Flags) -> bool {
        let changed = (f.encrypted && !self.encrypted) || (f.emergency && !self.emergency);
        self.encrypted |= f.encrypted;
        self.emergency |= f.emergency;
        changed
    }

    /// Its voice was encrypted, and what's heard of it decrypted (live
    /// audio, tone patterns, as saved): digital voice the air said is
    /// encrypted or the recorder decrypted (`recorded_decrypted`: its
    /// recording found so after the call itself had gone).
    pub fn decrypted_voice(&self, recorded_decrypted: bool) -> bool {
        !self.voice.analog() && (self.encrypted || self.decrypted || recorded_decrypted)
    }

    /// Who is talking now: the last source named.
    pub fn talker(&self) -> Option<&CallSource> {
        self.sources.last()
    }

    /// Its voice's encryption sync named `cipher`. Whether that changed it.
    pub fn note_cipher(&mut self, cipher: CipherId) -> bool {
        self.cipher.replace(cipher) != Some(cipher)
    }

    /// Audio of it was heard at `time_s`.
    pub fn note_audio(&mut self, time_s: f64) {
        self.last_audio_s = self.last_audio_s.max(time_s);
    }

    /// Fold in the talkgroups patched with it now (`members`); true when that added any.
    fn note_patch(&mut self, members: Vec<u32>) -> bool {
        let n = self.patched_talkgroups.len();
        for tg in members {
            if let Err(i) = self.patched_talkgroups.binary_search(&tg) {
                self.patched_talkgroups.insert(i, tg);
            }
        }
        self.patched_talkgroups.len() != n
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CallConfig {
    pub call_timeout_s: f64,
    pub record_unknown: bool,
    /// Record calls flagged encrypted (you get silence; TR's monitorEncrypted).
    pub record_encrypted: bool,
    pub record_unit_to_unit: bool,
    pub new_call_from_update: bool,
    /// A recorded call this long is saved and a new one carries on from
    /// where it ended (Trunk Recorder's maxDuration); 0 = no limit.
    pub max_call_s: f64,
    /// A call is the talkgroup's conversation, its transmissions until it's
    /// quiet for `call_timeout_s` (Trunk Recorder's). Off: a call is one
    /// transmission ([`CallManager::next_transmission`]), so a system's sites'
    /// copies of each are told apart, and the best of each kept.
    pub conversation: bool,
}

impl Default for CallConfig {
    fn default() -> Self {
        CallConfig { call_timeout_s: 3.0, record_unknown: true, record_encrypted: false, record_unit_to_unit: true, new_call_from_update: true, max_call_s: 0.0, conversation: true }
    }
}

/// The longest a call goes on with no `max_call_s` set: one longer (a stuck
/// carrier, a channel left keyed) is saved in parts this long, s.
pub const STUCK_CALL_S: f64 = 600.0;

/// When a call is over, split or a transmission of its own: one rule for
/// trunked calls ([`CallManager`]) and conventional ones.
impl CallConfig {
    /// The longest a recorded call runs before it is saved and carries on
    /// in a new one, s.
    pub fn max_len_s(&self) -> f64 {
        if self.max_call_s > 0.0 { self.max_call_s } else { STUCK_CALL_S }
    }

    /// Call `c` is over at `now_s`: nothing heard of it for the call timeout
    /// by the recorder's clock (`heard_s`: the air's times run behind it,
    /// [`Call::heard_s`]), and, while it records, no audio either.
    pub fn quiet(&self, c: &Call, now_s: f64) -> bool {
        self.quiet_held(c, now_s, self.call_timeout_s)
    }

    /// [`CallConfig::quiet`], the control channel's side held `held_s`
    /// (at least the call timeout): a site that grants a channel again
    /// every few seconds while it's kept ([`CallManager::hold_repeats`]).
    pub fn quiet_held(&self, c: &Call, now_s: f64, held_s: f64) -> bool {
        let t = self.call_timeout_s;
        now_s - c.heard_s > held_s.max(t) && (!c.recording || now_s - c.last_audio_s > t)
    }

    /// Recorded call `c` has run as long as a call may: it is saved and
    /// carries on in a new one ([`Call::continued`]).
    pub fn too_long(&self, c: &Call, now_s: f64) -> bool {
        c.recording && now_s - c.start_s >= self.max_len_s()
    }

    /// Conversation mode off: recorded call `c`'s audio, again from `from_s`,
    /// is a new transmission — after a gap ([`super::record::TRANSMISSION_GAP_S`]),
    /// with the talkers announced since (a grant comes before its voice); or
    /// a new talker heard while the audio ran on (analog hang time, a quick
    /// handover), once the last had talked that long. Where in its `sources`
    /// the new one's talkers start; None: the same transmission.
    ///
    /// `faded`: the decoder says the voice in the gap was this transmission's
    /// own, lost on the way ([`super::frames::after_fade`]). With no talker
    /// announced in it, the transmission goes on: split there, its rest would
    /// be a transmission no other site has.
    pub fn new_transmission(&self, c: &Call, from_s: f64, faded: bool) -> Option<usize> {
        const GAP: f64 = super::record::TRANSMISSION_GAP_S;
        if self.conversation || !c.recording {
            return None;
        }
        if from_s - c.last_audio_s > GAP {
            let announced = c.sources.iter().position(|s| s.time_s > c.last_audio_s);
            return announced.or((!faded).then_some(c.sources.len()));
        }
        match c.sources.as_slice() {
            [.., last, new] if new.time_s - last.time_s > GAP => Some(c.sources.len() - 1),
            _ => None,
        }
    }

    /// Why call `c` isn't recorded (Trunk Recorder's start_recorder() gates,
    /// in its order), or None: record it. A talkgroup not in the file is
    /// recorded while it's patched with one that is; so is one not picked
    /// ([`Policy::picked`]) while it's patched with one that is. Unit-to-unit
    /// calls name no talkgroup to pick by.
    pub fn gate(&self, c: &Call, p: Policy) -> Option<NotRecorded> {
        let known = c.talkgroup_info.is_some() || c.patched_talkgroups.iter().any(|g| p.talkgroups.contains_key(g));
        let picked = c.unit_to_unit || p.picked.passes(c.talkgroup) || c.patched_talkgroups.iter().any(|&g| p.picked.passes(g));
        if c.talkgroup_info.as_ref().is_some_and(|t| t.ignore) {
            Some(NotRecorded::Ignored)
        } else if !picked {
            Some(NotRecorded::NotPicked)
        } else if !known && !self.record_unknown && !p.talkgroups.is_empty() {
            Some(NotRecorded::UnknownTg)
        } else if c.encrypted && !self.record_encrypted && !(p.can_decrypt && c.voice.decryptable()) {
            Some(NotRecorded::Encrypted)
        } else {
            None
        }
    }
}

/// What the manager asks of whoever owns the radio: a call's voice channel
/// opened to record it ([`record`](Self::record)) or only to follow it
/// ([`follow`](Self::follow)), and closed again ([`release`](Self::release)).
pub trait RecorderHost {
    /// Record `call`: a recorder of the pool, its voice channel opened; `Err`
    /// when out of band / no recorder free / unsupported.
    fn record(&mut self, call: &Call) -> Result<(), NotRecorded>;
    /// Follow a call that isn't recorded — its voice channel's link control
    /// only (who talks, talker aliases); true when a channel was opened.
    fn follow(&mut self, _call: &Call) -> bool {
        false
    }
    /// `call` is over, recorded or followed: its place on the voice channel
    /// is given up (the channel closes with its last call); nothing when it
    /// has no channel.
    fn release(&mut self, call: &Call);
    /// A long call goes on as `new`: record it on `old`'s channel. `old`'s
    /// recorder is freed as it ends, so this takes none more from the pool.
    fn record_continued(&mut self, _old: &Call, new: &Call) -> Result<(), NotRecorded> {
        self.record(new)
    }
    /// The site moved a recording call to a new channel (`moved`'s `freq_hz`
    /// and `voice`; it was on `was`'s): move its recorder there, keeping its
    /// id, recorder and audio so far, so the call follows the move instead of
    /// a new one starting and the old being left behind. `Err` (no source
    /// covers the new channel): it can't follow, and the caller ends it. The
    /// default can't move a recorder, so a host that records implements it.
    fn relocate(&mut self, _was: &Call, _moved: &Call) -> Result<(), NotRecorded> {
        Err(NotRecorded::NoSource)
    }
}

/// What happened, for the owner to act on and report.
#[derive(Clone, Debug)]
pub enum CallEvent {
    Start(Call),
    Update(Call),
    End(Call),
    /// A call never told ([`Call::untold`]) is over: its recorder is freed, nothing said.
    Discard(Call),
}

/// A call moved back to a channel it left this soon after leaving it has
/// bounced ([`Bounce`]).
pub const BOUNCE_S: f64 = 2.0;

/// A site moves a call to another channel as it sets it up, after a voice
/// frame or two on the first (P25 Phase 2 simulcast): a grant on a new channel
/// for a call with more audio than this on its own is the talkgroup's next
/// transmission, a call of its own (a reply, a SmartNet channel per PTT).
pub const MOVE_SETUP_S: f64 = 0.5;

/// A call the site moved back to a channel it had left within [`BOUNCE_S`]:
/// the control channel named both (a stale update for the old channel, say).
/// Each move reopens the voice channel, so the call's audio may break up.
#[derive(Clone, Debug, PartialEq)]
pub struct Bounce {
    pub talkgroup: u32,
    /// The channel it moved off, and the one it went back to.
    pub from_hz: u64,
    pub to_hz: u64,
    pub to: Voice,
    /// How long after leaving it the call went back.
    pub after_s: f64,
    /// What named the channel again: a grant or an update.
    pub kind: MessageType,
}

impl std::fmt::Display for Bounce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slot = self.to.slot().map_or(String::new(), |s| format!(" slot {s}"));
        let by = if matches!(self.kind, MessageType::Update | MessageType::UuVUpdate | MessageType::PhoneUpdate) { "an update" } else { "a grant" };
        write!(
            f,
            "Talkgroup {} moved back to {:.5} MHz{slot} {:.1} s after leaving it for {:.5} MHz, by {by}: the control channel named both. Each move reopens the channel, so the call's audio may break up.",
            self.talkgroup,
            self.to_hz as f64 / 1e6,
            self.after_s,
            self.from_hz as f64 / 1e6
        )
    }
}

/// What a system decides about its calls that can change while recording,
/// as its sites' call managers see it when the control channel speaks.
#[derive(Clone, Copy, Debug)]
pub struct Policy<'a> {
    pub talkgroups: &'a Talkgroups,
    /// The talkgroups the system records (numbers, ranges, patterns): the
    /// rest aren't ([`NotRecorded::NotPicked`]). Empty: every one.
    pub picked: &'a TalkgroupFilter,
    /// The system has encryption keys: encrypted calls it may be able to
    /// decrypt are recorded, to find out (the key ID comes with the voice).
    pub can_decrypt: bool,
}

/// Grants a site's calls are not counted as missed for while it starts:
/// the channel tables (P25 IDEN_UP and the like) take a few seconds to come
/// round, and until then a grant can't be turned into a frequency, s.
pub const NO_FREQUENCY_GRACE_S: f64 = 10.0;

/// A call whose grants name a channel that can't be turned into a frequency
/// (no channel table for its band yet, or one the site never sends).
#[derive(Clone, Debug)]
struct Unresolved {
    talkgroup: u32,
    unit_to_unit: bool,
    first_s: f64,
    heard_s: f64,
}

#[derive(Default)]
pub struct CallManager {
    pub calls: Vec<Call>,
    pub cfg: CallConfig,
    /// Stamped on every call made here: its site, and its site's system.
    pub site: u16,
    pub system: u16,
    ids: CallIds,
    /// The site's standing patches.
    pub patches: Patches,
    /// What became of the site's copies of calls, since the start: each
    /// counted when it ends ([`Engine`](super::engine::Engine) adds its
    /// frames), and calls granted on a channel never turned into a frequency
    /// once, when they end unresolved, but not in the first [`NO_FREQUENCY_GRACE_S`].
    pub tally: super::tally::CopyTally,
    unresolved: Vec<Unresolved>,
    first_grant_s: Option<f64>,
    /// Its control channel sends a call's grant again as an update every
    /// few seconds while the call goes on, its hang time too (DMR's Late
    /// Entry), which may be longer than the call timeout: a call is held as
    /// long as that, so each repeat goes on with it rather than starting a
    /// call with no voice.
    hold_repeats: bool,
    /// How often a call's update has come (seconds, smoothed), heard with `hold_repeats`.
    repeat_s: Option<f64>,
    /// With `hold_repeats`: calls that went quiet lately (talkgroup,
    /// frequency, slot) and when they were last heard of: an update for one
    /// says how often the site repeats too, longer than it was held.
    gone: Vec<(u32, u64, Voice, f64)>,
    /// Channels calls moved off lately (call, frequency, slot, when), to
    /// tell a call moved back ([`BOUNCE_S`]).
    left: Vec<(CallId, u64, Voice, f64)>,
    /// Calls that bounced, for the owner to warn of: each talkgroup's first only.
    pub bounced: Vec<Bounce>,
    /// Calls a message just said the voice of is encrypted, with news of them, for the owner to mark the
    /// transmission in their recordings. (Not [`Call::encrypted`]: that says some of the call was.)
    pub said_encrypted: Vec<CallId>,
    bounce_told: std::collections::BTreeSet<(u32, bool)>,
}

/// Repeats this close are one grant heard twice (a burst), and this far apart
/// not a repeat at all: only what's between is how often a site repeats.
const REPEAT_S: std::ops::Range<f64> = 1.0..10.0;

impl CallManager {
    pub fn new(cfg: CallConfig) -> Self {
        CallManager { calls: Vec::new(), cfg, site: 0, system: 0, ids: CallIds::default(), patches: Patches::default(), tally: Default::default(), unresolved: Vec::new(), first_grant_s: None, hold_repeats: false, repeat_s: None, gone: Vec::new(), left: Vec::new(), bounced: Vec::new(), said_encrypted: Vec::new(), bounce_told: Default::default() }
    }

    /// Its control channel repeats a call's grant while the call goes on ([`CallManager::hold_repeats`]),
    /// about every `every_s` as far as known before it's heard doing so.
    pub fn holds_repeats(&mut self, repeats: bool, every_s: Option<f64>) {
        self.hold_repeats = repeats;
        self.repeat_s = every_s.filter(|_| repeats);
    }

    /// The air showed calls going on at these channels and slots, though no message named them
    /// ([`super::control::Step::heard`]): each call there is heard of, as an update would have it.
    pub fn heard_of(&mut self, on: &[(u64, Voice, f64)], now_s: f64) {
        for &(freq_hz, voice, time_s) in on {
            for c in self.calls.iter_mut().filter(|c| c.freq_hz == freq_hz && c.voice.same_place(voice)) {
                (c.heard_s, c.last_update_s) = (now_s, c.last_update_s.max(time_s));
            }
        }
    }

    /// How long a call is held for the control channel ([`CallConfig::quiet_held`]):
    /// the call timeout, or with `hold_repeats` a repeat and a quarter's time
    /// (and a half second) once the site's been heard repeating.
    pub fn held_s(&self) -> f64 {
        let t = self.cfg.call_timeout_s;
        self.repeat_s.filter(|_| self.hold_repeats).map_or(t, |r| t.max(r * 1.25 + 0.5))
    }

    /// An update `m` at `now_s`, for a call going on or one just over: how
    /// often the site repeats one ([`CallManager::hold_repeats`]).
    fn heard_again(&mut self, m: &Message, now_s: f64) {
        if !self.hold_repeats || !matches!(m.kind, MessageType::Update | MessageType::UuVUpdate) {
            return;
        }
        self.gone.retain(|g| now_s - g.3 < REPEAT_S.end);
        let live = self.calls.iter().find(|c| Self::matches(c, m)).map(|c| c.heard_s);
        let gone = || self.gone.iter().find(|g| g.0 == m.talkgroup && g.1 == m.freq_hz && g.2.same_place(m.voice)).map(|g| g.3);
        let Some(heard_s) = live.or_else(gone) else { return };
        let dt = now_s - heard_s;
        if REPEAT_S.contains(&dt) {
            self.repeat_s = Some(self.repeat_s.map_or(dt, |r| r * 0.7 + dt * 0.3));
        }
    }

    /// For site `site` of system `system`, drawing ids from `ids` (shared with the other sites).
    pub fn with_ids(cfg: CallConfig, site: u16, system: u16, ids: CallIds) -> Self {
        CallManager { site, system, ids, ..Self::new(cfg) }
    }

    pub fn handle(&mut self, msgs: &[Message], now_s: f64, policy: Policy, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        for m in msgs {
            match m.kind {
                MessageType::Grant => self.grant(m, now_s, false, policy, host, ev),
                MessageType::Update if self.cfg.new_call_from_update => self.grant(m, now_s, false, policy, host, ev),
                MessageType::Update => self.update(m, now_s, ev),
                // Individual calls: unit-to-unit, and a radio's telephone call.
                MessageType::UuVGrant | MessageType::PhoneGrant if self.cfg.record_unit_to_unit => self.grant(m, now_s, true, policy, host, ev),
                MessageType::UuVUpdate | MessageType::PhoneUpdate if self.cfg.record_unit_to_unit => self.update(m, now_s, ev),
                // Not recorded: its channel is no longer that of a call still holding it, all the same.
                MessageType::UuVGrant | MessageType::PhoneGrant if m.freq_hz != 0 => self.reassigned(m.freq_hz, m.voice, m.talkgroup, host, ev),
                MessageType::PatchAdd => {
                    if let Some(p) = m.patch {
                        if self.patches.add(&p, m.time_s) {
                            // Calls already up on a talkgroup now patched. The
                            // grant can come first (WMATA's does): one skipped
                            // as unknown gets another look.
                            for c in self.calls.iter_mut() {
                                if c.note_patch(self.patches.members_of(c.talkgroup)) {
                                    if c.reason == Some(NotRecorded::UnknownTg) {
                                        Self::admit(c, &self.cfg, policy, host);
                                    }
                                    ev.push(CallEvent::Update(c.clone()));
                                }
                            }
                        }
                    }
                }
                MessageType::PatchDelete => {
                    if let Some(p) = m.patch {
                        self.patches.delete(&p);
                    }
                }
                MessageType::Release => self.released(m, host, ev),
                _ => {}
            }
        }
    }

    pub fn call_mut(&mut self, id: CallId) -> Option<&mut Call> {
        self.calls.iter_mut().find(|c| c.id == id)
    }

    /// The recorder delivered audio for this call.
    #[cfg(test)]
    pub fn note_audio(&mut self, id: CallId, time_s: f64) {
        if let Some(c) = self.call_mut(id) {
            c.note_audio(time_s);
        }
    }

    /// The radio talking now (`src`; none: whoever was last) and what its
    /// transmission said of itself. Returns whether that changed the call:
    /// a new source, or a flag the source hadn't.
    pub fn note_source(c: &mut Call, src: Option<u32>, time_s: f64, flags: Flags) -> bool {
        let src = src.filter(|&s| s != 0);
        if let Some(s) = c.sources.last_mut().filter(|s| src.is_none_or(|src| s.src == src)) {
            let merged = s.flags.merge(flags);
            return std::mem::replace(&mut s.flags, merged) != merged;
        }
        let Some(src) = src else { return false };
        c.sources.push(CallSource { src, time_s, audio_pos: None, flags, position: None, signal: None, by_signal: false });
        true
    }

    /// What a voice channel's link control said of the call at `now_s`
    /// (who talks, encrypted, emergency), trunked or conventional; `tx`: its
    /// recording's transmissions, which drop an encrypted one's audio.
    /// With nobody named, it's of a transmission whose talker isn't known
    /// yet: the call's, not the last talker's. Returns whether the call changed.
    pub fn note_info(c: &mut Call, tx: Option<&mut super::record::Transmissions>, source: Option<u32>, flags: Flags, now_s: f64) -> bool {
        if flags.encrypted {
            if let Some(tx) = tx {
                tx.mark_encrypted(now_s);
            }
        }
        c.latch(flags) | (source.is_some() && Self::note_source(c, source, now_s, flags))
    }

    /// Unit IDs its voice carried (analog: MDC1200, FleetSync), at `now_s`:
    /// who is talking, as a voice channel's link control says it, and the
    /// signalling it said it in. Returns whether the call changed.
    pub fn note_units(c: &mut Call, tx: &mut super::record::Transmissions, units: &[crate::dsp::inband::units::UnitId], now_s: f64) -> bool {
        units.iter().fold(false, |changed, u| {
            let known = c.sources.len();
            let noted = Self::note_info(c, Some(&mut *tx), Some(u.unit), Flags::emergency(u.emergency), now_s);
            let new = c.sources.len() > known;
            let kind = c.sources.last_mut().filter(|s| s.src == u.unit).is_some_and(|s| {
                s.by_signal |= new;
                s.signal.replace(u.kind) != Some(u.kind)
            });
            changed | noted | kind
        })
    }

    /// Its voice was decrypted (at `now_s`): its transmission's audio is kept. Returns whether the call changed.
    pub fn note_decrypted(c: &mut Call, tx: Option<&mut super::record::Transmissions>, now_s: f64) -> bool {
        if let Some(tx) = tx {
            tx.mark_decrypted(now_s);
        }
        !std::mem::replace(&mut c.decrypted, true)
    }

    /// Call `c`'s voice heard at `now_s` (`samples`, and the `frames` they were vocoded from), trunked or
    /// conventional: into its recording `rec`, with who it says is talking ([`Self::note_units`]).
    pub fn heard(c: &mut Call, rec: &mut super::recorded::Recorded, samples: &[f32], frames: &[super::frames::VoiceFrame], now_s: f64) -> Voiced {
        let news = rec.push(samples, frames, now_s);
        let changed = Self::note_units(c, &mut rec.tx, &news.units, now_s);
        Voiced { changed, patterns: rec.talkers(&c.sources, news.patterns), live: !rec.tx.current_dropped() }
    }
}

/// What a call's voice heard brought ([`CallManager::heard`]).
pub struct Voiced {
    /// The call changed (a talker named).
    pub changed: bool,
    /// Tone patterns it made, each with who sent it.
    pub patterns: Vec<(crate::dsp::inband::pattern::Pattern, u32)>,
    /// It is played live: not an encrypted transmission left undecrypted, which isn't saved either.
    pub live: bool,
}

impl CallManager {

    /// Radio `p.unit` was at `p`, whatever carried it (GPS sent with its voice, a location report
    /// sent as data): kept on each of `calls` it's on ([`Self::note_position`]), each one that
    /// changed pushed to `updated`. The event saying so, with the talkgroup of the call it's on (0
    /// on none); none when every call it's on had it already.
    pub fn position<'a>(system: u16, calls: impl IntoIterator<Item = &'a mut Call>, p: &Position, updated: &mut Vec<CallEvent>) -> Option<super::Event> {
        let mut on = None;
        let mut new = false;
        for c in calls.into_iter().filter(|c| c.sources.iter().any(|s| s.src == p.unit)) {
            on = Some(c.talkgroup);
            if Self::note_position(c, p) {
                new = true;
                updated.push(CallEvent::Update(c.clone()));
            }
        }
        (new || on.is_none()).then(|| super::Event::UnitPosition { system, unit: p.unit, lat: p.lat, lon: p.lon, talkgroup: on.unwrap_or(0) })
    }

    /// A call's radio was at `p`: kept on its latest entry (returns true if it moved).
    pub fn note_position(c: &mut Call, p: &Position) -> bool {
        let Some(s) = c.sources.iter_mut().rev().find(|s| s.src == p.unit) else { return false };
        let at = Some((p.lat, p.lon));
        let new = s.position != at;
        s.position = at;
        new
    }

    /// Advance the clock: end calls that have gone quiet, and split those
    /// past the length limit.
    pub fn tick(&mut self, now_s: f64, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        let mut i = self.calls.len();
        while i > 0 {
            i -= 1;
            let c = &self.calls[i];
            if self.cfg.quiet_held(c, now_s, self.held_s()) {
                if self.hold_repeats {
                    self.gone.push((c.talkgroup, c.freq_hz, c.voice, c.heard_s));
                }
                Self::close(self.calls.remove(i), CallEnd::Timeout, host, ev);
            } else if self.cfg.too_long(c, now_s) {
                // The one talking now carries on.
                let talking = c.talker().map(|s| CallSource { time_s: now_s, ..s.clone() }).into_iter().collect();
                self.split(i, now_s, talking, CarriesOn::TooLong, host, ev);
            }
        }
        self.patches.expire(now_s);
        self.end_unresolved(now_s);
    }

    /// A grant (or update) whose channel can't be turned into a frequency:
    /// its call, new or going on. `create`: a grant (an update only refreshes).
    fn unresolved(&mut self, m: &Message, now_s: f64, unit_to_unit: bool, create: bool) {
        if let Some(u) = self.unresolved.iter_mut().find(|u| u.talkgroup == m.talkgroup && u.unit_to_unit == unit_to_unit) {
            u.heard_s = now_s;
        } else if create {
            self.unresolved.push(Unresolved { talkgroup: m.talkgroup, unit_to_unit, first_s: now_s, heard_s: now_s });
        }
    }

    /// Unresolved calls quiet for the call timeout are over: each is a call
    /// missed for want of a frequency, unless it began in the start-up grace.
    fn end_unresolved(&mut self, now_s: f64) {
        let (timeout, start) = (self.cfg.call_timeout_s, self.first_grant_s.unwrap_or(now_s));
        let tally = &mut self.tally;
        self.unresolved.retain(|u| {
            let over = now_s - u.heard_s > timeout;
            if over && u.first_s - start >= NO_FREQUENCY_GRACE_S {
                tally.missed(NotRecorded::NoFrequency);
            }
            !over
        });
    }

    /// Conversation mode off ([`CallConfig::conversation`]): recorded call
    /// `id`, about to take more audio at `now_s`, has a new transmission —
    /// audio again after a gap ([`super::record::TRANSMISSION_GAP_S`]) that
    /// was no fade (`faded`: [`CallConfig::new_transmission`]), with
    /// the talkers announced since (a grant comes before its voice); or a new
    /// talker heard while the audio ran on (analog hang time, a quick
    /// handover), once the last had talked that long. It ends with what it
    /// had, and a new call on its channel takes the new transmission. The new
    /// call's id; None: the same transmission, or no such call.
    pub fn next_transmission(&mut self, id: CallId, now_s: f64, faded: bool, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) -> Option<CallId> {
        let i = self.calls.iter().position(|c| c.id == id)?;
        let next = self.cfg.new_transmission(&self.calls[i], now_s, faded)?;
        let talking = self.calls[i].sources.split_off(next);
        Some(self.split(i, now_s, talking, CarriesOn::NewTransmission, host, ev))
    }

    /// End call `i` and carry on in a new one on the same channel, with
    /// `sources`: the new call takes the voice channel over first, so it
    /// stays open and nothing is lost or replayed between the two. The new
    /// call's id.
    fn split(&mut self, i: usize, now_s: f64, sources: Vec<CallSource>, how: CarriesOn, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) -> CallId {
        let old = &self.calls[i];
        let mut c = old.continued(self.ids.next(), now_s, sources, how);
        // (Only a recorded call is split: it carries on recorded.)
        match host.record_continued(old, &c) {
            Ok(()) => c.recording = true,
            Err(r) => c.reason = Some(r),
        }
        let why = how.end(self.calls[i].voice);
        Self::close(self.calls.remove(i), why, host, ev);
        // (A channel kept after a terminator is a call once it has audio.)
        c.untold = how == CarriesOn::Terminated;
        if !c.untold {
            ev.push(CallEvent::Start(c.clone()));
        }
        let id = c.id;
        self.calls.push(c);
        id
    }

    /// Conversation mode off ([`CallConfig::conversation`]): recorded call
    /// `id`'s voice channel sent its terminator at `now_s`, after its audio.
    /// The transmission is over: it ends now, not once the control channel
    /// has stopped mentioning the channel for the call timeout, and the
    /// channel is kept for whatever comes next on it ([`CarriesOn::Terminated`]).
    /// The id that keeps it; None: not so ended.
    pub fn terminated(&mut self, id: CallId, now_s: f64, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) -> Option<CallId> {
        let i = self.calls.iter().position(|c| c.id == id && c.recording && !c.untold)?;
        if self.cfg.conversation {
            return None;
        }
        Some(self.split(i, now_s, Vec::new(), CarriesOn::Terminated, host, ev))
    }

    /// Audio came at `now_s` on a channel kept after a terminator
    /// ([`Call::untold`]): it's a call now, begun then. The call to tell; None:
    /// it was told already, or isn't one.
    pub fn tell(&mut self, id: CallId, now_s: f64) -> Option<Call> {
        let c = self.calls.iter_mut().find(|c| c.id == id && c.untold)?;
        c.untold = false;
        c.start_s = now_s;
        c.last_audio_s = now_s;
        Some(c.clone())
    }

    /// The control channel said the call `m` names (its talkgroup or radio, channel and slot) is
    /// over: it ends now, not once the call timeout has passed unheard.
    fn released(&mut self, m: &Message, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        while let Some(i) = self.calls.iter().position(|c| Self::matches(c, m)) {
            Self::close(self.calls.remove(i), CallEnd::Released, host, ev);
        }
    }

    /// End everything (`why`: recording stopped, or the site's decoding panicked).
    pub fn end_all(&mut self, why: CallEnd, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        for c in std::mem::take(&mut self.calls) {
            Self::close(c, why, host, ev);
        }
    }

    /// A call taken out of the list is over (`why`): its recorder released, its end told
    /// (one never told goes without a word).
    fn close(mut c: Call, why: CallEnd, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        host.release(&c);
        c.end = Some(why);
        ev.push(if c.untold { CallEvent::Discard(c) } else { CallEvent::End(c) });
    }

    /// Whether talkgroup `tg` is call `c`'s conversation: its own, or one
    /// patched with it (a supergroup and the talkgroups patched into it).
    fn one_conversation(&self, c: &Call, tg: u32) -> bool {
        c.talkgroup == tg || c.patched_talkgroups.contains(&tg) || self.patches.members_of(tg).contains(&c.talkgroup)
    }

    /// The site gave `freq_hz` (`voice`'s place on it) to talkgroup `tg`:
    /// calls still holding that air for another conversation (quiet, waiting
    /// out their timeout) are over, or `tg`'s voice, cipher and talkers would
    /// be taken for theirs when its own call isn't recorded or followed
    /// (Trunk Recorder ends them too).
    fn reassigned(&mut self, freq_hz: u64, voice: Voice, tg: u32, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        let mut i = self.calls.len();
        while i > 0 {
            i -= 1;
            let c = &self.calls[i];
            if c.freq_hz == freq_hz && c.voice.shares_channel(voice) && !self.one_conversation(c, tg) {
                Self::close(self.calls.remove(i), CallEnd::Reassigned, host, ev);
            }
        }
    }

    fn matches(c: &Call, m: &Message) -> bool {
        (c.talkgroup == m.talkgroup || Self::answered(c, m)) && c.freq_hz == m.freq_hz && c.voice.same_place(m.voice)
    }

    /// `m` is unit-to-unit call `c` the other way: the unit called (its
    /// "talkgroup") now talks to a unit that talked on it. One call, whichever
    /// unit is source and target (TIA-102.AABD-B §3.5.1, Table 3-1); so is its
    /// release (TETRA's names the call's latest direction).
    fn answered(c: &Call, m: &Message) -> bool {
        c.unit_to_unit
            && matches!(m.kind, MessageType::UuVGrant | MessageType::UuVUpdate | MessageType::Release)
            && m.source == c.talkgroup as i64
            && c.sources.iter().any(|s| s.src == m.talkgroup)
    }

    /// `m` is a late entry grant ([`Message::late_entry`]) for a call whose talkers are known better: one
    /// was named, or its last transmission is over ([`Call::untold`]) and the next will name its own.
    fn stale_talker(c: &Call, m: &Message) -> bool {
        m.late_entry && (c.untold || c.sources.last().is_some_and(|s| s.src as i64 != m.source))
    }

    fn refresh(c: &mut Call, m: &Message, now_s: f64, patches: &Patches) -> bool {
        c.last_update_s = m.time_s;
        c.heard_s = now_s;
        c.marker = m.marker.or(c.marker);
        let mut changed = c.note_patch(patches.members_of(c.talkgroup));
        changed |= c.latch(Flags::of(m));
        if m.source > 0 && !Self::stale_talker(c, m) {
            changed |= Self::note_source(c, Some(m.source as u32), m.time_s, Flags::of(m));
        }
        changed
    }

    fn update(&mut self, m: &Message, now_s: f64, ev: &mut Vec<CallEvent>) {
        if m.freq_hz == 0 {
            let uu = matches!(m.kind, MessageType::UuVUpdate | MessageType::PhoneUpdate);
            self.unresolved(m, now_s, uu, false);
            return;
        }
        self.heard_again(m, now_s);
        for c in self.calls.iter_mut().filter(|c| Self::matches(c, m)) {
            if Self::refresh(c, m, now_s, &self.patches) {
                self.said_encrypted.extend(m.encrypted.then_some(c.id));
                ev.push(CallEvent::Update(c.clone()));
            }
        }
    }

    fn grant(&mut self, m: &Message, now_s: f64, unit_to_unit: bool, p: Policy, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        self.first_grant_s.get_or_insert(now_s);
        if m.freq_hz == 0 {
            // Channel not resolvable (no IDEN for its band yet): counted as
            // missed if it never is ([`Self::end_unresolved`]).
            self.unresolved(m, now_s, unit_to_unit, true);
            return;
        }
        // Resolved now: not missed after all (it becomes a call below).
        self.unresolved.retain(|u| !(u.talkgroup == m.talkgroup && u.unit_to_unit == unit_to_unit));
        self.heard_again(m, now_s);
        if let Some(c) = self.calls.iter_mut().find(|c| Self::matches(c, m)) {
            if Self::refresh(c, m, now_s, &self.patches) {
                self.said_encrypted.extend(m.encrypted.then_some(c.id));
                ev.push(CallEvent::Update(c.clone()));
            }
            return;
        }
        self.reassigned(m.freq_hz, m.voice, m.talkgroup, host, ev);
        let tg = p.talkgroups.get(&m.talkgroup).cloned();
        // The control channel says (SmartNet), or the talkgroup file does (TR's mode
        // "A": a Phase 1 grant is of analog voice; a two-slot grant keeps its slot).
        let voice = match m.voice {
            Voice::P25 if tg.as_ref().is_some_and(|t| t.mode.starts_with('A')) => Voice::Fm,
            v => v,
        };
        // A talkgroup is in one place at a time. If the site put it on a new
        // channel while a call of its own was recording there, still mid
        // transmission, that call follows the move — it keeps its id, recorder
        // and audio — rather than a new one starting with the old left behind
        // as a fragment. (A P25 Phase 2 simulcast grants a call then moves it,
        // often to another frequency or the carrier's other slot, at setup;
        // without this the stray one or two voice frames upload and, sharing
        // the real call's dedup key, push the real call out.) A call that has
        // gone quiet for a gap and reappears on a new channel is its next
        // transmission, a call of its own as before — not a move. So is one
        // granted again after a transmission's worth of audio on its channel
        // ([`MOVE_SETUP_S`]: the next transmission, begun right after the last
        // on a new channel), for another talker than the call's, or after its
        // terminator (a channel kept for what comes next, [`Call::untold`]). Only a
        // recording call moves: a followed or skipped one uploads nothing, and
        // a host that can't move a recorder ([`RecorderHost::relocate`]) ends
        // it and starts anew too.
        if let Some(i) = self.calls.iter().position(|c| {
            let setting_up = c.last_audio_s - c.channel_s <= MOVE_SETUP_S;
            let talker = m.source == 0 || Self::stale_talker(c, m) || c.sources.last().is_none_or(|s| s.src == m.source as u32);
            c.talkgroup == m.talkgroup && c.unit_to_unit == unit_to_unit && c.recording && !c.untold && now_s - c.last_audio_s <= super::record::TRANSMISSION_GAP_S && setting_up && talker
        }) {
            let was = self.calls[i].clone();
            let mut moved = Call { freq_hz: m.freq_hz, voice, channel_s: now_s, ..was.clone() };
            Self::refresh(&mut moved, m, now_s, &self.patches);
            Self::granted(&mut moved, m);
            match host.relocate(&was, &moved) {
                Ok(()) => {
                    self.moved(&was, &moved, m.kind, now_s);
                    self.said_encrypted.extend(m.encrypted.then_some(moved.id));
                    self.calls[i] = moved.clone();
                    ev.push(CallEvent::Update(moved));
                    return;
                }
                // The new channel isn't covered (or its decoding is left off): the call
                // can't follow it. It ends where it was, and the grant makes a call of
                // its own below.
                Err(_) => Self::close(self.calls.remove(i), CallEnd::Moved, host, ev),
            }
        }
        let mut c = Call {
            unit_to_unit,
            emergency: m.emergency,
            priority: m.priority,
            duplex: m.duplex,
            mode: m.mode,
            sources: if m.source > 0 { vec![CallSource { src: m.source as u32, time_s: m.time_s, audio_pos: None, flags: Flags::of(m), position: None, signal: None, by_signal: false }] } else { vec![] },
            patched_talkgroups: self.patches.members_of(m.talkgroup),
            ran: m.ran,
            marker: m.marker,
            ..Call::begin(self.ids.next(), self.system, Some(self.site), m.talkgroup, tg, m.freq_hz, voice, m.time_s, now_s)
        };
        Self::granted(&mut c, m);
        Self::admit(&mut c, &self.cfg, p, host);
        ev.push(CallEvent::Start(c.clone()));
        self.calls.push(c);
    }

    /// Call `was` followed the site to a new channel (`moved`'s), named by a
    /// message of `kind`: if that's one it left within [`BOUNCE_S`], it
    /// bounced, told once a talkgroup ([`CallManager::bounced`]).
    fn moved(&mut self, was: &Call, moved: &Call, kind: MessageType, now_s: f64) {
        self.left.retain(|l| now_s - l.3 <= BOUNCE_S);
        let back = self.left.iter().find(|l| l.0 == was.id && l.1 == moved.freq_hz && l.2.same_place(moved.voice));
        if let Some(&(_, _, _, at_s)) = back {
            if self.bounce_told.insert((was.talkgroup, was.unit_to_unit)) {
                self.bounced.push(Bounce { talkgroup: was.talkgroup, from_hz: was.freq_hz, to_hz: moved.freq_hz, to: moved.voice, after_s: now_s - at_s, kind });
            }
        }
        self.left.push((was.id, was.freq_hz, was.voice, now_s));
    }

    /// What grant `m` says of call `c` on its channel: encrypted, and (P25
    /// voice) the site's NAC, which its voice channels carry.
    fn granted(c: &mut Call, m: &Message) {
        c.encrypted |= m.encrypted;
        if c.voice.decryptable() && m.nac != 0 {
            c.nac = Some(m.nac);
        }
    }

    /// Call `id`'s voice channel named another talkgroup (Phase 2 MAC_PTT):
    /// the site gave its slot to that one, by a grant not heard — as a grant
    /// would ([`Self::reassigned`]), that ends the call there. (A private
    /// call's voice names no group.)
    pub fn voice_named(&mut self, id: CallId, group: u32, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        let Some(c) = self.calls.iter().find(|c| c.id == id && !c.unit_to_unit) else { return };
        let (freq_hz, voice) = (c.freq_hz, c.voice);
        self.reassigned(freq_hz, voice, group, host, ev);
    }

    /// Call `id`'s slot carries voice under another usage marker than its own (TETRA) now: the site
    /// gave the slot to another call, by a grant not heard or not recorded. It ends there.
    pub fn slot_given_away(&mut self, id: CallId, host: &mut dyn RecorderHost, ev: &mut Vec<CallEvent>) {
        if let Some(i) = self.calls.iter().position(|c| c.id == id) {
            Self::close(self.calls.remove(i), CallEnd::Reassigned, host, ev);
        }
    }

    /// Record, follow or skip a call: Trunk Recorder's start_recorder()
    /// gates, in its order. A talkgroup not in the file is recorded while
    /// it's patched with one that is. Admitted again (what it is turned out
    /// otherwise), one recorded that no longer passes stops being. The one
    /// way a call is gated, trunked or conventional.
    pub(super) fn admit(c: &mut Call, cfg: &CallConfig, p: Policy, host: &mut dyn RecorderHost) {
        c.reason = cfg.gate(c, p);
        if c.reason.is_some() && c.recording {
            host.release(c);
            c.recording = false;
        }
        match c.reason {
            // No audio to record, but its terminators' link control is in
            // the clear: who spoke, and their talker aliases.
            Some(NotRecorded::Encrypted) => c.followed = host.follow(c),
            Some(_) => {}
            None if c.recording => {}
            None => match host.record(c) {
                Ok(()) => c.recording = true,
                Err(r) => c.reason = Some(r),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trunk::message::Patch;
    use crate::trunk::record::{call_record, ConcludeInfo};

    struct Host;
    impl RecorderHost for Host {
        fn record(&mut self, _: &Call) -> Result<(), NotRecorded> {
            Ok(())
        }
        fn release(&mut self, _: &Call) {}
        fn relocate(&mut self, _: &Call, _: &Call) -> Result<(), NotRecorded> {
            Ok(())
        }
    }

    /// A host that can't move a recorder (`relocate` declines): a moved call
    /// ends where it was and a new one starts, as before the move was handled.
    struct NoRelocate;
    impl RecorderHost for NoRelocate {
        fn record(&mut self, _: &Call) -> Result<(), NotRecorded> {
            Ok(())
        }
        fn release(&mut self, _: &Call) {}
    }

    /// A one-site system: its call manager, with the policy it is handed.
    struct Sys {
        m: CallManager,
        tgs: Talkgroups,
        picked: TalkgroupFilter,
        can_decrypt: bool,
    }
    impl Sys {
        fn new(cfg: CallConfig, tgs: Talkgroups) -> Self {
            Sys { m: CallManager::new(cfg), tgs, picked: TalkgroupFilter::default(), can_decrypt: false }
        }
        /// `msgs`, taken in as they were on the air (no control channel delay).
        fn handle(&mut self, msgs: &[Message], host: &mut Host, ev: &mut Vec<CallEvent>) {
            let now_s = msgs.iter().map(|m| m.time_s).fold(0.0, f64::max);
            self.handle_at(msgs, now_s, host, ev);
        }
        fn handle_at(&mut self, msgs: &[Message], now_s: f64, host: &mut Host, ev: &mut Vec<CallEvent>) {
            self.m.handle(msgs, now_s, Policy { talkgroups: &self.tgs, picked: &self.picked, can_decrypt: self.can_decrypt }, host, ev);
        }
    }
    impl std::ops::Deref for Sys {
        type Target = CallManager;
        fn deref(&self) -> &CallManager {
            &self.m
        }
    }
    impl std::ops::DerefMut for Sys {
        fn deref_mut(&mut self) -> &mut CallManager {
            &mut self.m
        }
    }

    fn msg(kind: MessageType, t: f64, tg: u32) -> Message {
        Message { kind, time_s: t, talkgroup: tg, freq_hz: 851_000_000, source: 7, ..Default::default() }
    }
    fn patch(t: f64, sg: u32, ga: [u32; 3]) -> Message {
        Message { kind: MessageType::PatchAdd, time_s: t, patch: Some(Patch { sg, ga }), ..Default::default() }
    }
    /// Talkgroup 101 is in the file; supergroups aren't.
    fn manager() -> Sys {
        let tgs = [(101, Talkgroup { number: 101, alpha_tag: "Fire Disp".into(), ..Default::default() })].into_iter().collect();
        Sys::new(CallConfig { record_unknown: false, ..Default::default() }, tgs)
    }

    #[test]
    fn a_call_on_a_channel_never_resolved_is_counted_once_as_missed() {
        let mut m = manager();
        let mut ev = Vec::new();
        let unresolved = |t: f64, tg: u32| Message { freq_hz: 0, ..msg(MessageType::Grant, t, tg) };
        let timeout = m.cfg.call_timeout_s;
        // Start-up: grants before the channel tables come round aren't counted.
        m.handle(&[unresolved(0.0, 101)], &mut Host, &mut ev);
        m.tick(1.0 + timeout, &mut Host, &mut ev);
        let missed = |m: &CallManager| m.tally.not_recorded(NotRecorded::NoFrequency);
        assert_eq!(missed(&m), 0, "in the start-up grace");
        // After the grace: a call granted again and again, never resolved, counts once.
        for t in [20.0, 20.5, 21.0, 21.5] {
            m.handle(&[unresolved(t, 101)], &mut Host, &mut ev);
            m.tick(t, &mut Host, &mut ev);
        }
        // An update for it keeps it going.
        m.handle(&[Message { freq_hz: 0, ..msg(MessageType::Update, 22.0, 101) }], &mut Host, &mut ev);
        m.tick(22.0 + timeout - 0.1, &mut Host, &mut ev);
        assert_eq!(missed(&m), 0, "still going");
        m.tick(22.1 + timeout, &mut Host, &mut ev);
        assert_eq!((missed(&m), m.tally.started), (1, 1));
        // A call whose grants become resolvable while it goes is a call, not missed.
        m.handle(&[unresolved(40.0, 102)], &mut Host, &mut ev);
        m.handle(&[msg(MessageType::Grant, 40.5, 102)], &mut Host, &mut ev);
        m.tick(50.0 + timeout, &mut Host, &mut ev);
        assert_eq!(missed(&m), 1, "resolved: not missed");
        assert!(ev.iter().any(|e| matches!(e, CallEvent::Start(c) if c.talkgroup == 102)));
        assert!(!ev.iter().any(|e| matches!(e, CallEvent::Start(c) if c.talkgroup == 101)), "never a call");
    }

    #[test]
    fn an_unknown_supergroup_is_recorded_while_a_known_talkgroup_is_patched_in() {
        let mut m = manager();
        let mut ev = Vec::new();
        m.handle(&[patch(0.0, 65001, [101, 202, 0]), msg(MessageType::Grant, 0.5, 65001)], &mut Host, &mut ev);
        assert!(m.calls[0].recording);
        assert_eq!(m.calls[0].patched_talkgroups, vec![101, 202, 65001]);

        // Patch gone (no repeats): a new call on the supergroup isn't recorded.
        m.tick(20.0, &mut Host, &mut ev);
        m.handle(&[msg(MessageType::Grant, 20.0, 65001)], &mut Host, &mut ev);
        assert_eq!(m.calls[0].reason, Some(NotRecorded::UnknownTg));
        assert!(m.calls[0].patched_talkgroups.is_empty());
    }

    #[test]
    fn a_supergroup_granted_before_its_patch_is_heard_starts_recording_when_it_is() {
        let mut m = manager();
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 32816)], &mut Host, &mut ev);
        assert_eq!(m.calls[0].reason, Some(NotRecorded::UnknownTg));
        ev.clear();
        m.handle(&[patch(0.1, 32816, [101, 0, 0])], &mut Host, &mut ev);
        assert!(m.calls[0].recording && m.calls[0].reason.is_none());
        assert!(matches!(&ev[..], [CallEvent::Update(c)] if c.recording));
    }

    #[test]
    fn a_patch_heard_after_the_grant_joins_the_call_and_outlasts_it() {
        let mut m = manager();
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
        ev.clear();
        m.handle(&[patch(1.0, 65001, [101, 0, 0])], &mut Host, &mut ev);
        assert!(matches!(&ev[..], [CallEvent::Update(c)] if c.patched_talkgroups == [101, 65001]));
        // A repeat changes nothing.
        ev.clear();
        m.handle(&[patch(2.0, 65001, [101, 0, 0])], &mut Host, &mut ev);
        assert!(ev.is_empty());
        // The patch ends before the call does: the call still says it was patched.
        m.handle(&[Message { kind: MessageType::PatchDelete, time_s: 2.5, patch: Some(Patch { sg: 65001, ga: [0; 3] }), ..Default::default() }], &mut Host, &mut ev);
        m.handle(&[msg(MessageType::Update, 2.5, 101)], &mut Host, &mut ev);
        assert_eq!(m.calls[0].patched_talkgroups, vec![101, 65001]);
    }

    #[test]
    fn the_timeout_counts_from_when_an_update_comes_in_not_its_air_time() {
        // The engine's blocks, 50 ms apart: the messages that came in, then the clock.
        // Each message comes off the control channel 450 ms after it was on the air.
        let mut m = Sys::new(CallConfig { call_timeout_s: 1.0, ..Default::default() }, Talkgroups::default());
        let mut ev = Vec::new();
        let sent_ms = [(MessageType::Grant, 0), (MessageType::Update, 800), (MessageType::Update, 1600)];
        let (mut up, mut ended_ms) = (false, None);
        for now_ms in (50..=5000).step_by(50) {
            let came_in = |t: i64| (now_ms - 50..now_ms).contains(&(t + 450));
            let due: Vec<Message> = sent_ms.iter().filter(|(_, t)| came_in(*t)).map(|(kind, t)| msg(*kind, *t as f64 / 1000.0, 101)).collect();
            m.handle_at(&due, now_ms as f64 / 1000.0, &mut Host, &mut ev);
            m.tick(now_ms as f64 / 1000.0, &mut Host, &mut ev);
            up |= !m.calls.is_empty();
            if up && m.calls.is_empty() && ended_ms.is_none() {
                ended_ms = Some(now_ms);
            }
        }
        // The last update (1.6 s on the air) comes in with the block to 2.1 s: the call ends 1 s
        // after that. Counted from air time, it ended at 1.05 s, before its first update came in.
        assert_eq!(ended_ms, Some(3150));
    }

    #[test]
    fn a_call_past_the_length_limit_carries_on_in_a_new_one() {
        let mut m = Sys::new(CallConfig { max_call_s: 10.0, ..Default::default() }, Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
        for k in 1..=12 {
            m.handle(&[msg(MessageType::Update, k as f64, 101)], &mut Host, &mut ev);
            let id = m.calls[0].id;
            m.note_audio(id, k as f64);
            m.tick(k as f64, &mut Host, &mut ev);
        }
        let ends: Vec<(CallId, f64)> = ev.iter().filter_map(|e| if let CallEvent::End(c) = e { Some((c.id, c.start_s)) } else { None }).collect();
        assert_eq!(ends, [(1, 0.0)]);
        assert_eq!((m.calls.len(), m.calls[0].id, m.calls[0].start_s), (1, 2, 10.0));
        assert!(m.calls[0].recording && m.calls[0].sources[0].src == 7);
    }

    /// Conversation mode off: audio after a gap is a new call on the same
    /// channel, with the talker announced for it; in conversation mode, or
    /// with no gap, the call goes on.
    #[test]
    fn with_conversation_mode_off_each_transmission_is_a_call() {
        for conversation in [true, false] {
            let mut m = Sys::new(CallConfig { conversation, ..Default::default() }, Talkgroups::default());
            let mut ev = Vec::new();
            m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
            let first = m.calls[0].id;
            m.note_audio(first, 1.0);
            assert_eq!(m.m.next_transmission(first, 1.2, false, &mut Host, &mut ev), None, "no gap: the same transmission");
            m.note_audio(first, 3.0);
            // The next talker's grant, before its voice.
            m.handle(&[Message { source: 9, ..msg(MessageType::Grant, 4.0, 101) }], &mut Host, &mut ev);
            let next = m.m.next_transmission(first, 4.5, false, &mut Host, &mut ev);
            if conversation {
                assert_eq!(next, None);
                assert_eq!(m.calls[0].sources.iter().map(|s| s.src).collect::<Vec<_>>(), [7, 9]);
                continue;
            }
            let next = next.unwrap();
            let ended: Vec<&Call> = ev.iter().filter_map(|e| if let CallEvent::End(c) = e { Some(c) } else { None }).collect();
            assert_eq!((ended.len(), ended[0].id), (1, first));
            assert_eq!(ended[0].sources.iter().map(|s| s.src).collect::<Vec<_>>(), [7], "its own talker");
            let c = &m.calls[0];
            assert_eq!((c.id, c.start_s, c.recording), (next, 4.5, true));
            assert_eq!(c.sources.iter().map(|s| s.src).collect::<Vec<_>>(), [9], "the talker announced for it");
            // Another talker while the audio runs on (analog hang time): a new transmission too.
            m.note_audio(next, 5.0);
            assert!(CallManager::note_source(&mut m.m.calls[0], Some(11), 5.2, Flags::default()));
            m.note_audio(next, 5.3);
            let third = m.m.next_transmission(next, 5.4, false, &mut Host, &mut ev).expect("a new talker");
            assert_eq!((m.calls[0].id, m.calls[0].sources.iter().map(|s| s.src).collect::<Vec<_>>()), (third, vec![11]));
            // But not one heard right after the last began (the voice channel's word on who the grant's radio was).
            assert!(CallManager::note_source(&mut m.m.calls[0], Some(12), 5.5, Flags::default()));
            assert_eq!(m.m.next_transmission(third, 5.6, false, &mut Host, &mut ev), None);
        }
    }

    #[test]
    fn encrypted_calls_are_recorded_when_the_system_may_decrypt_them() {
        let enc = |t: f64, tg: u32, phase2: bool| Message { encrypted: true, voice: if phase2 { Voice::P25Tdma { slot: 0 } } else { Voice::P25 }, freq_hz: 851_000_000 + tg as u64 * 12_500, ..msg(MessageType::Grant, t, tg) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[enc(0.0, 101, false)], &mut Host, &mut ev);
        assert_eq!(m.calls[0].reason, Some(NotRecorded::Encrypted));
        m.can_decrypt = true;
        // P25: recorded, to see whether a key fits; DMR not yet.
        let dmr = Message { voice: Voice::Dmr { slot: 0, color_code: Some(1) }, ..enc(0.0, 104, false) };
        m.handle(&[enc(0.0, 102, false), enc(0.0, 103, true), dmr], &mut Host, &mut ev);
        assert!(m.calls[1].recording && m.calls[1].reason.is_none());
        assert!(m.calls[2].recording && m.calls[2].reason.is_none());
        assert_eq!(m.calls[3].reason, Some(NotRecorded::Encrypted));
    }

    #[test]
    fn an_ignored_talkgroup_is_not_recorded() {
        let tgs = [(101, Talkgroup { number: 101, ignore: true, ..Default::default() })].into_iter().collect();
        let mut m = Sys::new(CallConfig::default(), tgs);
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 101), Message { freq_hz: 851_012_500, ..msg(MessageType::Grant, 0.0, 102) }], &mut Host, &mut ev);
        assert_eq!((m.calls[0].recording, m.calls[0].reason), (false, Some(NotRecorded::Ignored)));
        assert!(m.calls[1].recording, "talkgroups not in the file are as before");
    }

    /// #350: a system that records all but its dynamic talkgroups (20000 up, `2????`).
    #[test]
    fn talkgroups_not_picked_are_not_recorded() {
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        m.picked = TalkgroupFilter::parse(&[], &["2????".into()]).unwrap();
        let mut ev = Vec::new();
        let at = |tg: u32, n: u64| Message { freq_hz: 851_000_000 + n * 12_500, ..msg(MessageType::Grant, 0.0, tg) };
        m.handle(&[at(20002, 0), at(101, 1)], &mut Host, &mut ev);
        assert_eq!((m.calls[0].recording, m.calls[0].reason), (false, Some(NotRecorded::NotPicked)));
        assert!(m.calls[1].recording, "the rest are as before");
        // Patched with one that's picked: recorded, as an unlisted talkgroup patched with a listed one is.
        m.handle(&[patch(1.0, 20004, [101, 0, 0]), Message { time_s: 1.5, ..at(20004, 2) }], &mut Host, &mut ev);
        assert!(m.calls.iter().any(|c| c.talkgroup == 20004 && c.recording));
    }

    #[test]
    fn the_call_json_lists_the_patch() {
        let mut m = manager();
        let mut ev = Vec::new();
        m.handle(&[patch(0.0, 65001, [101, 0, 0]), msg(MessageType::Grant, 0.5, 65001), Message { freq_hz: 851_012_500, ..msg(MessageType::Grant, 0.5, 303) }], &mut Host, &mut ev);
        let errors = Default::default();
        let info = ConcludeInfo::plain(&errors);
        assert!(call_record(&m.calls[0], &info).0.to_json().contains("\"short_name\":\"s\",\"patched_talkgroups\":[101,65001],\"freqList\""));
        assert!(!call_record(&m.calls[1], &info).0.to_json().contains("patched"));
    }

    /// A private call's `talkgroup` is a radio: its record says so, as a TETRA radio's ID can't be
    /// told from a talkgroup's by its size.
    #[test]
    fn the_call_json_says_a_call_is_private() {
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        let at = |kind, slot, tg| Message { voice: Voice::Tetra { slot }, ..msg(kind, 0.0, tg) };
        m.handle(&[at(MessageType::UuVGrant, 1, 5004), at(MessageType::Grant, 2, 2001)], &mut Host, &mut ev);
        let errors = Default::default();
        let info = ConcludeInfo::plain(&errors);
        let told: Vec<_> = m.calls.iter().map(|c| call_record(c, &info).0).map(|r| (r.talkgroup, r.unit_to_unit)).collect();
        assert_eq!(told, [(5004, true), (2001, false)]);
        assert!(!call_record(&m.calls[1], &info).0.to_json().contains("unit_to_unit"));
    }

    /// Each radio keeps what its own transmission said: the grant's options
    /// for the one it names, the voice channel's for the rest, and a word
    /// naming no one is about whoever is talking.
    #[test]
    fn each_source_keeps_its_own_flags() {
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        let grant = Message { emergency: true, duplex: true, priority: 7, ..msg(MessageType::Grant, 0.0, 101) };
        m.handle(&[grant], &mut Host, &mut ev);
        let c = &mut m.calls[0];
        assert_eq!(c.sources[0].flags, Flags { emergency: true, duplex: true, priority: 7, ..Default::default() });
        assert!(CallManager::note_source(c, Some(8), 1.0, Flags { encrypted: true, priority: 4, ..Default::default() }));
        assert!(CallManager::note_source(c, None, 1.5, Flags::emergency(true)), "a new flag for the one talking");
        assert!(!CallManager::note_source(c, Some(8), 2.0, Flags::emergency(true)), "nothing new");
        let flags: Vec<(u32, Flags)> = c.sources.iter().map(|s| (s.src, s.flags)).collect();
        assert_eq!(flags, [(7, Flags { emergency: true, duplex: true, priority: 7, ..Default::default() }), (8, Flags { emergency: true, encrypted: true, priority: 4, ..Default::default() })]);
    }

    /// Encrypted, said before the transmission's radio is named (#547): the call is, not the last talker.
    #[test]
    fn what_is_said_before_a_talker_is_named_is_the_calls() {
        let mut c = Call::default();
        let encrypted = Flags { encrypted: true, ..Default::default() };
        CallManager::note_info(&mut c, None, Some(1), Flags::default(), 0.0);
        assert!(CallManager::note_info(&mut c, None, None, encrypted, 3.0) && c.encrypted);
        CallManager::note_info(&mut c, None, Some(277), encrypted, 3.2);
        assert_eq!(c.sources.iter().map(|s| (s.src, s.flags.encrypted)).collect::<Vec<_>>(), [(1, false), (277, true)]);
    }

    /// A call some of which was encrypted: only the message that says so marks the transmission, not news
    /// of whoever talks next.
    #[test]
    fn only_a_message_that_says_encrypted_marks_the_transmission() {
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        let mut said = |t: f64, source: i64, encrypted: bool| {
            m.handle(&[Message { source, encrypted, ..msg(MessageType::Grant, t, 101) }], &mut Host, &mut ev);
            std::mem::take(&mut m.m.said_encrypted).len()
        };
        assert_eq!([said(0.0, 7, false), said(1.0, 8, true), said(2.0, 7, false)], [0, 1, 0]);
        assert!(m.m.calls[0].encrypted && ev.len() == 3, "news each time, of a call that was encrypted");
    }

    #[test]
    fn a_grant_for_another_talkgroup_on_a_calls_channel_ends_it() {
        let slot = |s| Voice::P25Tdma { slot: s };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[Message { voice: slot(1), ..msg(MessageType::Grant, 0.0, 401) }, Message { voice: slot(0), ..msg(MessageType::Grant, 0.0, 301) }], &mut Host, &mut ev);
        ev.clear();
        // 401 quiet, its slot given to 11501: 401 is over; 301, on the other slot, isn't.
        m.handle(&[Message { voice: slot(1), ..msg(MessageType::Grant, 2.0, 11501) }], &mut Host, &mut ev);
        assert!(matches!(&ev[..], [CallEvent::End(a), CallEvent::Start(b)] if a.talkgroup == 401 && b.talkgroup == 11501));
        assert_eq!(m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [301, 11501]);
        // A supergroup granted the channel of a talkgroup patched into it: the same conversation.
        m.handle(&[patch(3.0, 65001, [301, 0, 0]), Message { voice: slot(0), ..msg(MessageType::Grant, 3.0, 65001) }], &mut Host, &mut ev);
        assert_eq!(m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [301, 11501, 65001]);
    }

    /// A talkgroup is in one place at a time: when the site moves a recording
    /// call to a new channel (a P25 Phase 2 simulcast does, at setup, often to
    /// another frequency), the call follows — one call, its id and audio kept
    /// — not a new one with the first left as a 1-2 frame fragment. (Forum
    /// 505632 / node 6987: those fragments upload and, sharing the real call's
    /// dedup key, push the real call out.)
    #[test]
    fn a_talkgroup_the_site_moves_to_a_new_channel_is_one_call() {
        let slot = |s| Voice::P25Tdma { slot: s };
        let grant = |t, freq, s| Message { voice: slot(s), freq_hz: freq, ..msg(MessageType::Grant, t, 3017) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[grant(0.0, 771_506_250, 0)], &mut Host, &mut ev);
        assert_eq!(m.calls.len(), 1);
        let id = m.calls[0].id;
        assert!(m.calls[0].recording);
        ev.clear();
        // Moved to another frequency a moment later.
        m.handle(&[grant(0.1, 771_831_250, 0)], &mut Host, &mut ev);
        assert_eq!(m.calls.len(), 1, "one call, not a fragment and a real call");
        assert_eq!((m.calls[0].id, m.calls[0].freq_hz), (id, 771_831_250), "the same call, now on the new channel");
        assert!(matches!(&ev[..], [CallEvent::Update(c)] if c.id == id), "it moved, with no new Start: {ev:?}");
        // The carrier's other slot is a new channel too: the move follows there.
        m.handle(&[grant(0.2, 771_831_250, 1)], &mut Host, &mut ev);
        assert_eq!((m.calls.len(), m.calls[0].id, m.calls[0].voice), (1, id, slot(1)));
    }

    /// The move is seen on an Update as well as a Grant (`new_call_from_update`).
    #[test]
    fn an_update_on_a_new_channel_moves_the_call() {
        let on = |kind, freq| Message { voice: Voice::P25Tdma { slot: 0 }, freq_hz: freq, ..msg(kind, 0.1, 3017) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[on(MessageType::Grant, 771_506_250)], &mut Host, &mut ev);
        let id = m.calls[0].id;
        m.handle(&[on(MessageType::Update, 771_831_250)], &mut Host, &mut ev);
        assert_eq!((m.calls.len(), m.calls[0].id, m.calls[0].freq_hz), (1, id, 771_831_250));
    }

    /// Only a call being set up moves. The talkgroup's next transmission,
    /// granted on a new channel right after the last ended there (a reply; a
    /// SmartNet site gives each PTT a channel of its own), is a call of its
    /// own: after a transmission's worth of audio ([`MOVE_SETUP_S`]), or for
    /// another talker. (Corpus smartnet, s-5f5542aeecae82ae: replies 0.1–0.3 s
    /// apart were folded into one call.) A frame or two, the same talker: a move.
    #[test]
    fn the_next_transmission_on_a_new_channel_is_a_call_of_its_own() {
        let grant = |t, freq, source| Message { freq_hz: freq, source, ..msg(MessageType::Grant, t, 1680) };
        // (Audio until `until_s` on the first channel, then the grant on another.)
        let next = |until_s: f64, t: f64, source: i64| {
            let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
            let mut ev = Vec::new();
            m.handle(&[grant(0.0, 496_487_500, 7)], &mut Host, &mut ev);
            m.calls[0].note_audio(until_s);
            let id = m.calls[0].id;
            m.handle(&[grant(t, 490_962_500, source)], &mut Host, &mut ev);
            (m.calls.iter().map(|c| (c.id == id, c.freq_hz)).collect::<Vec<_>>(), id)
        };
        let (calls, _) = next(2.81, 3.1, 7);
        assert_eq!(calls, [(true, 496_487_500), (false, 490_962_500)], "2.8 s of audio, then the next PTT: two calls");
        let (calls, _) = next(0.1, 0.2, 8);
        assert_eq!(calls, [(true, 496_487_500), (false, 490_962_500)], "another talker: two calls");
        let (calls, _) = next(0.1, 0.2, 7);
        assert_eq!(calls, [(true, 490_962_500)], "a frame or two, the same talker: moved");
        let (calls, _) = next(0.1, 0.2, 0);
        assert_eq!(calls, [(true, 490_962_500)], "no talker named: moved");
    }

    /// A channel kept after a transmission's terminator (conversation mode
    /// off, [`Call::untold`]) doesn't move: its transmission is over, and the
    /// next, granted on another channel, is a call of its own begun at its
    /// grant. (Corpus s-fe3823612d1c2389: the kept channel followed the next
    /// grant and its call began only at its audio, 0.8 s late.)
    #[test]
    fn a_channel_kept_after_its_terminator_doesnt_move() {
        let grant = |t, freq| Message { freq_hz: freq, ..msg(MessageType::Grant, t, 10253) };
        let mut m = Sys::new(CallConfig { conversation: false, ..Default::default() }, Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[grant(0.0, 852_387_500)], &mut Host, &mut ev);
        let id = m.calls[0].id;
        m.calls[0].note_audio(0.1);
        let kept = m.m.terminated(id, 0.2, &mut Host, &mut ev).unwrap();
        m.handle(&[grant(0.4, 852_662_500)], &mut Host, &mut ev);
        let on: Vec<(CallId, u64, f64)> = m.calls.iter().map(|c| (c.id, c.freq_hz, c.start_s)).collect();
        assert_eq!(on.len(), 2, "{on:?}");
        assert_eq!((on[0].0, on[0].1), (kept, 852_387_500), "the kept channel stays");
        assert_eq!((on[1].1, on[1].2), (852_662_500, 0.4), "the next transmission, begun at its grant");
    }

    /// A call moved twice as it's set up (the carrier, then its other slot) follows both: its
    /// time on a channel counts from the move there.
    #[test]
    fn a_call_moved_as_its_set_up_follows_each_move() {
        let g = |t, freq, s| Message { voice: Voice::P25Tdma { slot: s }, freq_hz: freq, ..msg(MessageType::Grant, t, 3017) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[g(0.0, 771_506_250, 0)], &mut Host, &mut ev);
        let id = m.calls[0].id;
        m.calls[0].note_audio(0.4);
        m.handle(&[g(0.6, 771_831_250, 0)], &mut Host, &mut ev);
        assert_eq!(m.calls[0].channel_s, 0.6);
        m.calls[0].note_audio(0.9);
        m.handle(&[g(1.0, 771_831_250, 1)], &mut Host, &mut ev);
        assert_eq!((m.calls.len(), m.calls[0].id, m.calls[0].voice), (1, id, Voice::P25Tdma { slot: 1 }));
    }

    /// A call moved back to the channel it just left (a stale update naming
    /// it) bounced: told once for its talkgroup, however often it does.
    #[test]
    fn a_call_moved_back_to_the_channel_it_left_is_a_bounce() {
        let on = |kind, t, freq| Message { voice: Voice::P25Tdma { slot: 0 }, freq_hz: freq, ..msg(kind, t, 3017) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[on(MessageType::Grant, 0.0, 771_506_250)], &mut Host, &mut ev);
        m.handle(&[on(MessageType::Grant, 0.1, 771_831_250)], &mut Host, &mut ev);
        assert!(m.bounced.is_empty(), "a move isn't a bounce");
        m.handle(&[on(MessageType::Update, 0.3, 771_506_250)], &mut Host, &mut ev);
        let b = std::mem::take(&mut m.bounced);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].talkgroup, b[0].from_hz, b[0].to_hz, b[0].kind), (3017, 771_831_250, 771_506_250, MessageType::Update));
        assert!(b[0].to_string().starts_with("Talkgroup 3017 moved back to 771.50625 MHz slot 0 0.2 s after leaving it for 771.83125 MHz, by an update"), "{}", b[0]);
        m.handle(&[on(MessageType::Update, 0.4, 771_831_250)], &mut Host, &mut ev);
        assert!(m.bounced.is_empty(), "told once a talkgroup");
        assert_eq!(m.calls.len(), 1, "still one call");
    }

    /// Two talkgroups sharing a Phase 2 carrier (its two slots) are two calls:
    /// the move folds a call into itself, never one talkgroup into another.
    #[test]
    fn two_talkgroups_on_one_carrier_stay_two_calls() {
        let g = |tg, s| Message { voice: Voice::P25Tdma { slot: s }, freq_hz: 771_831_250, ..msg(MessageType::Grant, 0.0, tg) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[g(3017, 0), g(3750, 1)], &mut Host, &mut ev);
        assert_eq!(m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [3017, 3750]);
    }

    /// A host that can't move a recorder ([`RecorderHost::relocate`] declines):
    /// the moved call ends where it was and a new one starts — no fragment is
    /// left to time out, but it is two calls, not one.
    #[test]
    fn without_relocation_a_moved_call_ends_and_a_new_one_starts() {
        let g = |t, freq| Message { voice: Voice::P25Tdma { slot: 0 }, freq_hz: freq, ..msg(MessageType::Grant, t, 3017) };
        let tgs = Talkgroups::default();
        let none = TalkgroupFilter::default();
        let pol = || Policy { talkgroups: &tgs, picked: &none, can_decrypt: false };
        let mut m = CallManager::new(CallConfig::default());
        let mut ev = Vec::new();
        m.handle(&[g(0.0, 771_506_250)], 0.0, pol(), &mut NoRelocate, &mut ev);
        let id = m.calls[0].id;
        ev.clear();
        m.handle(&[g(0.1, 771_831_250)], 0.1, pol(), &mut NoRelocate, &mut ev);
        assert_eq!(m.calls.len(), 1, "the stale call ended, not left to time out");
        assert_ne!(m.calls[0].id, id, "a new call");
        assert!(matches!(&ev[..], [CallEvent::End(a), CallEvent::Start(b)] if a.id == id && a.end == Some(CallEnd::Moved) && b.talkgroup == 3017), "{ev:?}");
    }

    #[test]
    fn a_unit_to_unit_call_answered_on_its_channel_is_one_call() {
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        let uu = |kind, t, source: i64, target| Message { source, ..msg(kind, t, target) };
        m.handle(&[uu(MessageType::UuVGrant, 0.0, 1001, 2002)], &mut Host, &mut ev);
        ev.clear();
        // 2002 answers 1001 on the same channel: the same call, 2002 a talker on it.
        m.handle(&[uu(MessageType::UuVGrant, 2.0, 2002, 1001), uu(MessageType::UuVUpdate, 2.5, 2002, 1001)], &mut Host, &mut ev);
        assert!(ev.iter().all(|e| matches!(e, CallEvent::Update(_))), "{ev:?}");
        assert_eq!(m.calls.len(), 1);
        assert_eq!((m.calls[0].talkgroup, m.calls[0].sources.iter().map(|s| s.src).collect::<Vec<_>>()), (2002, vec![1001, 2002]));
        // A third unit given the channel: that's another call, and this one is over.
        m.handle(&[uu(MessageType::UuVGrant, 3.0, 3003, 1001)], &mut Host, &mut ev);
        assert!(matches!(&ev[ev.len() - 2..], [CallEvent::End(a), CallEvent::Start(b)] if a.talkgroup == 2002 && b.talkgroup == 1001));
        // A group grant naming the same two numbers isn't the call answered.
        let mut ev = Vec::new();
        m.handle(&[Message { source: 1001, ..msg(MessageType::Grant, 4.0, 3003) }], &mut Host, &mut ev);
        assert!(matches!(&ev[..], [CallEvent::End(a), CallEvent::Start(b)] if a.talkgroup == 1001 && a.end == Some(CallEnd::Reassigned) && b.talkgroup == 3003 && !b.unit_to_unit));
        // Released by the reply's direction: this call is over.
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[uu(MessageType::UuVGrant, 0.0, 1001, 2002), uu(MessageType::UuVGrant, 1.0, 2002, 1001)], &mut Host, &mut ev);
        m.handle(&[uu(MessageType::Release, 2.0, 2002, 1001)], &mut Host, &mut ev);
        assert!(m.calls.is_empty());
        assert!(matches!(ev.last(), Some(CallEvent::End(c)) if c.talkgroup == 2002 && c.end == Some(CallEnd::Released)));
    }

    /// Unit-to-unit calls not recorded: one given a channel still held by a group's call is no call, but
    /// ends the group's there (#540). On another channel, or as an update that may come late, it ends none.
    #[test]
    fn a_unit_to_unit_call_not_recorded_takes_its_channel_all_the_same() {
        let mut m = Sys::new(CallConfig { record_unit_to_unit: false, ..Default::default() }, Talkgroups::default());
        let mut ev = Vec::new();
        let uu = |kind, t| Message { source: 1001, ..msg(kind, t, 2002) };
        m.handle(&[msg(MessageType::Grant, 0.0, 3003)], &mut Host, &mut ev);
        ev.clear();
        m.handle(&[Message { freq_hz: 771_006_250, ..uu(MessageType::UuVGrant, 1.0) }, Message { freq_hz: 0, ..uu(MessageType::UuVGrant, 1.0) }, uu(MessageType::UuVUpdate, 1.0)], &mut Host, &mut ev);
        assert!(ev.is_empty() && m.calls.len() == 1, "{ev:?}");
        m.handle(&[uu(MessageType::UuVGrant, 2.0)], &mut Host, &mut ev);
        assert!(matches!(&ev[..], [CallEvent::End(a)] if a.talkgroup == 3003 && a.end == Some(CallEnd::Reassigned)), "{ev:?}");
        assert!(m.calls.is_empty());
    }

    /// A site that sends a call's grant again as an update every 5.3 s (DMR's
    /// Late Entry, through its hang time; the call timeout 3 s): held, each repeat goes on with the
    /// call: the first call, before the site's been heard repeating, ends
    /// between two and teaches it; the next is one call to a hold past the
    /// last repeat. Not held, each repeat starts a call of its own.
    #[test]
    fn a_site_repeating_its_grant_slower_than_the_timeout_holds_the_call() {
        let starts = |hold: bool| {
            let mut m = manager();
            m.m.holds_repeats(hold, None);
            let mut ev = Vec::new();
            let mut now = 0.0;
            for (t, kind) in [(0.0, MessageType::Grant), (0.12, MessageType::Grant), (0.78, MessageType::Update), (6.1, MessageType::Update), (11.4, MessageType::Update), (16.7, MessageType::Update), (22.0, MessageType::Update)] {
                // The clock runs on to it, a quarter second at a time.
                while now + 0.25 < t {
                    now += 0.25;
                    m.tick(now, &mut Host, &mut ev);
                }
                m.handle(&[msg(kind, t, 101)], &mut Host, &mut ev);
                now = t;
            }
            let held = m.held_s();
            m.tick(22.0 + held - 0.1, &mut Host, &mut ev);
            let open = m.calls.len();
            m.tick(22.0 + held + 0.1, &mut Host, &mut ev);
            (ev.iter().filter(|e| matches!(e, CallEvent::Start(_))).count(), open, m.calls.len(), held)
        };
        let (n, open, after, held) = starts(true);
        assert!((n, open, after) == (2, 1, 0) && (6.9..7.3).contains(&held), "{n} {open} {after} {held}");
        let (n, _, _, held) = starts(false);
        assert_eq!((n, held), (5, 3.0), "the burst is one, then each repeat a call of its own");
        // A new grant after a call is over is a call of its own (a reply), not a repeat: nothing learned.
        let mut m = manager();
        m.m.holds_repeats(true, None);
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
        m.tick(3.5, &mut Host, &mut ev);
        m.handle(&[Message { source: 8, ..msg(MessageType::Grant, 6.0, 101) }], &mut Host, &mut ev);
        assert_eq!(m.held_s(), 3.0);
    }

    /// A site whose repeats are known before they're heard (TETRA's late entry, about 5 s) holds its first
    /// call between them too; what the air shows of a call that no message names holds it as an update
    /// would, and nothing is told of it; with neither, the call ends (its release missed).
    #[test]
    fn a_known_repeat_and_a_call_heard_of_hold_the_call() {
        let mut m = manager();
        m.m.holds_repeats(true, Some(5.0));
        assert_eq!(m.held_s(), 6.75);
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
        let mut now = 0.0;
        while now < 25.0 {
            now += 0.25;
            if now % 5.0 == 0.0 && now <= 10.0 {
                m.handle(&[msg(MessageType::Update, now, 101)], &mut Host, &mut ev);
            }
            // Its slot heard of up to 14 s.
            if now <= 14.0 && now > 10.0 {
                let c = &m.calls[0];
                let at = [(c.freq_hz, c.voice, now)];
                m.m.heard_of(&at, now);
            }
            m.tick(now, &mut Host, &mut ev);
            if now < 14.0 + 6.75 - 0.25 {
                assert_eq!(m.calls.len(), 1, "held at {now}");
            }
        }
        assert!(m.calls.is_empty(), "over once nothing more is heard of it");
        assert_eq!(ev.iter().filter(|e| matches!(e, CallEvent::Start(_))).count(), 1, "one call");
        assert!(ev.iter().all(|e| !matches!(e, CallEvent::Update(_))), "nothing new told of it");
    }

    /// Conversation mode off: audio after a gap its decoder says was a fade is the same transmission, unless a
    /// talker was announced in it; after any other gap, a new one.
    #[test]
    fn a_fade_is_the_same_transmission() {
        let cfg = CallConfig { conversation: false, ..Default::default() };
        let talker = |src, time_s| CallSource { src, time_s, ..Default::default() };
        let c = Call { recording: true, last_audio_s: 1.3, sources: vec![talker(7, 0.0)], ..Default::default() };
        assert_eq!(cfg.new_transmission(&c, 2.0, true), None);
        assert_eq!(cfg.new_transmission(&c, 2.0, false), Some(1), "the same radio again");
        assert_eq!(cfg.new_transmission(&c, 1.6, false), None, "no gap");
        let announced = Call { sources: vec![talker(7, 0.0), talker(9, 1.8)], ..c };
        assert_eq!(cfg.new_transmission(&announced, 2.0, true), Some(1), "the next talker's grant came in it");
    }

    /// The rules trunked and conventional calls share, on one call.
    #[test]
    fn one_rule_for_when_a_call_is_over_split_or_a_transmission() {
        let cfg = CallConfig { call_timeout_s: 1.0, max_call_s: 5.0, conversation: false, ..Default::default() };
        let mut m = Sys::new(cfg.clone(), Talkgroups::default());
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut Vec::new());
        let mut c = m.calls[0].clone();
        (c.recording, c.heard_s, c.last_audio_s) = (true, 10.0, 9.6);
        // Over by the recorder's clock: the air's (0.4 s behind) would end it early.
        assert!(!cfg.quiet(&c, 10.9) && cfg.quiet(&c, 11.1));
        assert!(!cfg.too_long(&c, 4.9) && cfg.too_long(&c, 5.0));
        assert_eq!(CallConfig { max_call_s: 0.0, ..cfg.clone() }.max_len_s(), STUCK_CALL_S);
        // Audio again after the gap: a new transmission, with the talkers heard since.
        c.sources = vec![CallSource { src: 7, time_s: 9.3, ..Default::default() }, CallSource { src: 8, time_s: 9.7, ..Default::default() }];
        assert_eq!(cfg.new_transmission(&c, 9.8, false), None);
        assert_eq!(cfg.new_transmission(&c, 10.2, false), Some(1));
        assert_eq!(CallConfig { conversation: true, ..cfg.clone() }.new_transmission(&c, 10.2, false), None, "a conversation");
        // The air's flags last as long as the call; decrypted voice is digital.
        assert!(c.latch(Flags { encrypted: true, ..Default::default() }) && !c.latch(Flags { encrypted: true, ..Default::default() }));
        assert!(c.decrypted_voice(false));
        assert!(!Call { voice: Voice::Fm, ..c.clone() }.decrypted_voice(true), "analog voice isn't decrypted");
        let id = CallIds::default().next();
        let next = c.continued(id, 12.0, vec![], CarriesOn::TooLong);
        assert_eq!((next.id, next.start_s, next.recording, next.talkgroup), (id, 12.0, false, 101));
        assert!(next.encrypted, "the same conversation");
    }

    /// What one talker's transmission said isn't said of the next one's;
    /// but with no talker named yet, it isn't known to be clear.
    #[test]
    fn a_new_transmission_says_only_what_its_talkers_said() {
        let c = Call { id: 1, encrypted: true, decrypted: true, emergency: true, cipher: Some(CipherId { algid: 0x84, keyid: 1 }), ..Default::default() };
        let talker = |flags| vec![CallSource { src: 9, flags, ..Default::default() }];
        let clear = c.continued(2, 5.0, talker(Flags::default()), CarriesOn::NewTransmission);
        assert!(!clear.encrypted && !clear.decrypted && !clear.emergency && clear.cipher.is_none());
        let again = c.continued(3, 5.0, talker(Flags { encrypted: true, emergency: true, ..Default::default() }), CarriesOn::NewTransmission);
        assert!(again.encrypted && again.emergency, "its own");
        assert!(c.continued(4, 5.0, vec![], CarriesOn::NewTransmission).encrypted, "no talker named");
        let long = Call { denoise_db: Some(12.0), ..c.clone() }.continued(5, 5.0, talker(Flags::default()), CarriesOn::TooLong);
        assert_eq!(long.denoise_db, Some(12.0), "a long call's next part is its channel's too");
        assert!(long.encrypted && long.decrypted && long.emergency, "the same conversation");
    }

    /// P25 Dynamic Dual Mode moves a frequency between Phase 1 and Phase 2:
    /// a grant of it either way for another talkgroup ends the call there.
    /// DMR's two slots are two channels, as Phase 2's are.
    #[test]
    fn a_grant_of_the_frequency_in_the_other_phase_ends_the_call_there() {
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[msg(MessageType::Grant, 0.0, 401)], &mut Host, &mut ev);
        m.handle(&[Message { voice: Voice::P25Tdma { slot: 0 }, ..msg(MessageType::Grant, 2.0, 11501) }], &mut Host, &mut ev);
        assert_eq!(m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [11501], "Phase 1 401 ended by a Phase 2 grant");
        m.handle(&[Message { voice: Voice::P25, ..msg(MessageType::Grant, 4.0, 401) }], &mut Host, &mut ev);
        assert_eq!(m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [401], "and back");
        let dmr = |slot| Voice::Dmr { slot, color_code: Some(1) };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        m.handle(&[Message { voice: dmr(1), ..msg(MessageType::Grant, 0.0, 1) }, Message { voice: dmr(2), ..msg(MessageType::Grant, 0.0, 2) }], &mut Host, &mut ev);
        assert_eq!(m.calls.len(), 2, "one on each slot");
    }

    /// A call's voice channel naming another talkgroup (its grant not
    /// heard) ends the call; a patched one, or its own, doesn't.
    #[test]
    fn a_calls_voice_naming_another_talkgroup_ends_it() {
        let slot = |s| Voice::P25Tdma { slot: s };
        let mut m = Sys::new(CallConfig::default(), Talkgroups::default());
        let mut ev = Vec::new();
        m.handle(&[patch(0.0, 65001, [301, 0, 0]), Message { voice: slot(1), ..msg(MessageType::Grant, 0.0, 401) }, Message { voice: slot(0), ..msg(MessageType::Grant, 0.0, 301) }], &mut Host, &mut ev);
        let id = |m: &Sys, tg: u32| m.m.calls.iter().find(|c| c.talkgroup == tg).unwrap().id;
        ev.clear();
        let (a, b) = (id(&m, 401), id(&m, 301));
        m.m.voice_named(a, 401, &mut Host, &mut ev);
        m.m.voice_named(b, 65001, &mut Host, &mut ev);
        assert!(ev.is_empty(), "its own talkgroup, and its supergroup");
        m.m.voice_named(a, 11501, &mut Host, &mut ev);
        assert!(matches!(&ev[..], [CallEvent::End(c)] if c.talkgroup == 401));
        assert_eq!(m.m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [301]);
    }

    /// The talkgroup file's mode "A" (Trunk Recorder's) says a Phase 1 grant is of analog voice; a two-slot grant keeps its slot.
    #[test]
    fn an_analog_talkgroup_keeps_a_two_slot_grants_slot() {
        let tgs = |mode: &str| [(101, Talkgroup { number: 101, mode: mode.into(), ..Default::default() })].into_iter().collect();
        let mut ev = Vec::new();
        let mut m = Sys::new(CallConfig::default(), tgs("A"));
        m.handle(&[Message { voice: Voice::P25Tdma { slot: 1 }, ..msg(MessageType::Grant, 0.0, 101) }], &mut Host, &mut ev);
        assert_eq!(m.m.calls[0].voice, Voice::P25Tdma { slot: 1 });
        m.handle(&[Message { voice: Voice::P25Tdma { slot: 1 }, ..msg(MessageType::Update, 1.0, 101) }], &mut Host, &mut ev);
        assert_eq!((m.m.calls.len(), m.m.calls[0].last_update_s), (1, 1.0), "its update is its own");
        let mut m = Sys::new(CallConfig::default(), tgs("A"));
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
        assert_eq!(m.m.calls[0].voice, Voice::Fm);
        let mut m = Sys::new(CallConfig::default(), tgs("D"));
        m.handle(&[msg(MessageType::Grant, 0.0, 101)], &mut Host, &mut ev);
        assert_eq!(m.m.calls[0].voice, Voice::P25);
    }

    /// The control channel's release ends the call it names at once, conversation mode or not, and
    /// no other: another slot's on the channel, another talkgroup's, or one released already.
    #[test]
    fn a_release_ends_its_call() {
        let slot = |slot| Voice::Tetra { slot };
        for conversation in [false, true] {
            let mut m = Sys::new(CallConfig { conversation, ..Default::default() }, Talkgroups::default());
            let mut ev = Vec::new();
            m.handle(&[Message { voice: slot(1), ..msg(MessageType::Grant, 0.0, 2001) }, Message { voice: slot(2), ..msg(MessageType::Grant, 0.0, 2002) }], &mut Host, &mut ev);
            ev.clear();
            for (t, tg, s) in [(1.0, 2001, 2), (1.0, 2003, 1), (1.5, 2001, 1), (2.0, 2001, 1)] {
                m.handle(&[Message { voice: slot(s), ..msg(MessageType::Release, t, tg) }], &mut Host, &mut ev);
            }
            let ended: Vec<_> = ev.iter().filter_map(|e| if let CallEvent::End(c) = e { Some((c.talkgroup, c.voice, c.end)) } else { None }).collect();
            assert_eq!(ended, [(2001, slot(1), Some(CallEnd::Released))], "conversation {conversation}");
            assert_eq!(m.m.calls.iter().map(|c| c.talkgroup).collect::<Vec<_>>(), [2002]);
        }
    }
}

//! Voice channels: one decoder per kind of voice, behind [`VoiceDecoder`],
//! so trunked calls and conventional channels run the same code and a new
//! kind of voice is one implementation here plus a line in [`build`].
//!
//! Which decoder a channel gets depends on the call, not on the system's
//! control channel: a P25 system grants Phase 1 and Phase 2 calls, a
//! SmartNet system analog and P25 ones ([`Voice::kind`](super::calls::Voice::kind)).
//!
//! ```text
//! channel IQ ─► VoiceDecoder::push ─► VoiceOut { slot, TrackerOut }
//!   P25 Phase 1: receiver bank → framer → VoiceTracker (IMBE)
//!   P25 Phase 2: H-DQPSK → slot framer → TdmaTracker (AMBE+2, both slots)
//!   DMR:         4FSK → burst framer → DmrVoice (AMBE+2, both slots)
//!   NXDN:        4FSK (2400 / 4800 baud) → frame framer → NxdnVoice (AMBE+2)
//!   ProVoice:    2FSK (9600 baud) → frame framer → IMBE 7100 (EDACS)
//!   analog FM:   discriminator, squelch, MDC1200 / FleetSync unit IDs
//! ```

use std::collections::VecDeque;
use std::sync::Arc;

use num_complex::Complex32;

use super::calls::Flags;
use super::frames::{Codec, VoiceFrame, MAX_GAP_S};
use super::inband::InBandSpec;
use super::record::TRANSMISSION_GAP_S;
use super::taps::{Tap, TapData, TapPiece, TapSet, DISCRIMINATOR_RATE};
use super::tdma::TdmaTracker;
use super::tracker::VoiceTracker;
use crate::alias::Alias;
use crate::position::Position;
use crate::dmr::voice::{DmrVoice, VOICE_BURST_S};
use crate::dsp::c4fm::C4fm;
use crate::dsp::am::Am;
use crate::dsp::audio_in::AudioGate;
use crate::dsp::fm::Nbfm;
use crate::dsp::{AnalogTuning, ChannelWidth, Receiver, Symbol};
use crate::mbe;
use crate::nxdn::voice::{NxdnVoice, VCH_S};
use crate::nxdn::Rate;
use trunk_recorder_plugin::VoiceMode;
use crate::p25::alias::AliasLc;
use crate::p25::crypt::{next_mi, CipherTell, KeyCheck, Keyring, Keystream, Phase, SyncCheck, Verdict};
use crate::p25::voice::EncryptionSync;
use crate::p25::diversity::{best_frame, Bank, BankConfig, Group};
use crate::p25::phase2::{self, Packet};

/// The kinds of voice channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceKind {
    /// P25 Phase 1 (C4FM or CQPSK, IMBE).
    Fdma,
    /// P25 Phase 2 TDMA (H-DQPSK, AMBE+2, two slots).
    Tdma,
    /// Analog FM.
    Analog,
    /// Analog AM (conventional only).
    Am,
    /// DMR (4FSK, AMBE+2, two slots).
    Dmr,
    /// NXDN (4FSK at either rate, AMBE+2).
    Nxdn(Rate),
    /// EDACS ProVoice (9600 baud 2FSK, IMBE 7100).
    ProVoice,
    /// TETRA (π/4-DQPSK, ACELP, four slots).
    Tetra,
    /// Any of the conventional ones but AM: analog FM and each digital receiver listen together
    /// until one hears its protocol ([`Auto`]).
    Auto,
}

impl VoiceKind {
    /// Every kind.
    pub const ALL: [VoiceKind; 10] = [VoiceKind::Fdma, VoiceKind::Tdma, VoiceKind::Analog, VoiceKind::Am, VoiceKind::Dmr, VoiceKind::Nxdn(Rate::N48), VoiceKind::Nxdn(Rate::N96), VoiceKind::ProVoice, VoiceKind::Tetra, VoiceKind::Auto];

    /// Whether its calls are on slots of one channel.
    pub fn slotted(self) -> bool {
        matches!(self, VoiceKind::Tdma | VoiceKind::Dmr | VoiceKind::Tetra)
    }

    /// Analog (FM or AM): no protocol on the air to name a talkgroup or a talker.
    pub fn analog(self) -> bool {
        matches!(self, VoiceKind::Analog | VoiceKind::Am)
    }

    /// Whether its voice channel says who talks (link control, talker aliases), so that a call not
    /// recorded is followed for it ([`super::calls::RecorderHost::follow`]): not analog's, nor
    /// TETRA's (its traffic, as decoded, is speech only: who talks is the control channel's to say).
    pub fn says_who_talks(self) -> bool {
        !self.analog() && self != VoiceKind::Tetra
    }

    /// The receivers a decoder of this kind runs: itself, or for [`VoiceKind::Auto`] analog FM and
    /// each conventional digital one (analog first: a channel with nothing digital on it settles on it).
    pub fn receivers(self) -> &'static [VoiceKind] {
        use VoiceKind::*;
        match self {
            Auto => &[Analog, Fdma, Dmr, Nxdn(Rate::N48), Nxdn(Rate::N96)],
            Fdma => &[Fdma],
            Tdma => &[Tdma],
            Analog => &[Analog],
            Am => &[Am],
            Dmr => &[Dmr],
            Nxdn(Rate::N48) => &[Nxdn(Rate::N48)],
            Nxdn(Rate::N96) => &[Nxdn(Rate::N96)],
            ProVoice => &[ProVoice],
            Tetra => &[Tetra],
        }
    }

    /// The channel a trunked voice channel of this kind opens with: its filter's one-sided
    /// cutoff, and the rate its receiver needs (conventional channels set their own).
    pub fn width(self) -> ChannelWidth {
        match self {
            VoiceKind::Nxdn(r) => ChannelWidth::narrow(r.cutoff_hz()),
            VoiceKind::Dmr => ChannelWidth::narrow(crate::dmr::CHANNEL_CUTOFF_HZ),
            VoiceKind::ProVoice => ChannelWidth::narrow(crate::edacs::CHANNEL_CUTOFF_HZ),
            VoiceKind::Tetra => crate::tetra::WIDTH,
            // (P25 Phase 1 and 2, and SmartNet's analog FM; AM and auto aren't trunked voice.)
            VoiceKind::Fdma | VoiceKind::Tdma | VoiceKind::Analog | VoiceKind::Am | VoiceKind::Auto => ChannelWidth::narrow(7000.0),
        }
    }

    /// What its voice is, as a call's JSON and a tap's chunks name it (none: [`VoiceKind::Auto`],
    /// which is any of them until one is heard).
    pub fn mode(self) -> Option<VoiceMode> {
        Some(match self {
            VoiceKind::Fdma => VoiceMode::P25,
            VoiceKind::Tdma => VoiceMode::P25Phase2,
            VoiceKind::Analog => VoiceMode::Fm,
            VoiceKind::Am => VoiceMode::Am,
            VoiceKind::Dmr => VoiceMode::Dmr,
            VoiceKind::Nxdn(Rate::N48) => VoiceMode::Nxdn48,
            VoiceKind::Nxdn(Rate::N96) => VoiceMode::Nxdn96,
            VoiceKind::ProVoice => VoiceMode::Provoice,
            VoiceKind::Tetra => VoiceMode::Tetra,
            VoiceKind::Auto => return None,
        })
    }

    /// As a voice tape names it.
    pub fn name(self) -> &'static str {
        self.mode().map_or("auto", VoiceMode::name)
    }

    /// The kind [`VoiceKind::name`] names.
    pub fn from_name(name: &str) -> Option<VoiceKind> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

serde_by_name!(VoiceKind, name, from_name, "voice kind");

/// The cipher a transmission is encrypted with, as its encryption sync named
/// it (P25: the ALGID and key ID).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CipherId {
    pub algid: u8,
    pub keyid: u16,
}

/// What a voice tracker heard, for the call on its slot.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackerOut {
    /// TETRA: the slot's audio from here on is under this usage marker, the number the site gave the call
    /// it's of in its grant ([`super::calls::Call::marker`]): under another than its call's, it is another call's.
    Marker(u8),
    /// A frame of 8 kHz audio in [−1, 1] ([`Codec::samples`](super::frames::Codec::samples)), and the vocoder frame it came from.
    Audio(Vec<f32>, VoiceFrame),
    /// Who is talking (none: nobody named for this transmission yet), and what
    /// the voice channel says of it: an emergency, encrypted, …
    Info { source: Option<u32>, flags: Flags },
    /// The transmission's encryption sync named its cipher (once a
    /// transmission, and again if it changes).
    Cipher(CipherId),
    /// The transmission's encryption sync says its voice is clear (P25), or its
    /// header does (DMR, NXDN): once a transmission, or each time it's said.
    Clear,
    /// The transmission's voice is being decrypted: once a transmission,
    /// when its key has decrypted enough of it to voice to be sure
    /// ([`crate::p25::crypt::KeyCheck`]; Phase 2: at its first frame, as
    /// half-rate voice has no tell to judge a key by).
    Decrypted,
    /// The key for this cipher decrypts the transmission to noise: not the
    /// right key. Its voice is left out.
    WrongKey(CipherId),
    /// Analog FM voice (a SmartNet analog call, a conventional FM channel): 8 kHz audio, squelched.
    AnalogAudio(Vec<f32>),
    /// Analog FM: the same audio before the 300 Hz high-pass (CTCSS / DCS
    /// still in it), when asked for ([`VoiceSpec::subaudible`]).
    Subaudible(Vec<f32>),
    /// A radio's talker alias, heard during the call.
    Alias(Alias),
    /// What a terminator / MAC message showed of talker aliases (counted).
    AliasLc(AliasLc),
    /// The talker's GPS position.
    Position(Position),
    /// The FCC call sign the voice channel identifies itself by (Motorola's
    /// LC_MOT_BSI / MAC_MOT_BSI).
    BaseStationId(String),
    /// The voice channel named another talkgroup than the one it was granted
    /// for (Phase 1 link control, Phase 2 MAC_PTT and Group Voice Channel
    /// User): the site gave it to that talkgroup, by a grant not heard
    /// ([`reassigned`]).
    Talkgroup(u32),
    /// The last so many vocoder frames put out were no voice: what filled the end of the last voice block after
    /// the radio unkeyed, told by the terminator right after it, just before [`TrackerOut::Ended`]
    /// ([`super::frames::CallFrames::filler`]).
    Filler(usize),
    /// The transmission's terminator, after its voice (P25 Phase 1 TDU /
    /// TDULC; Phase 2 MAC_END_PTT, or hangtime or idle in its place; DMR its
    /// terminator's link control; NXDN TX_REL, DISC or Type-D's "go to
    /// repeater 31"; TETRA its slot's AACH no longer carrying the usage marker
    /// it talked under; analog the squelch shut for the transmission gap): the
    /// transmission is over. With conversation mode off that ends its call
    /// ([`super::calls::CallManager::terminated`]).
    Ended,
    /// A signal tap's piece ([`VoiceSpec::taps`]): for whoever taps the channel, not its call
    /// ([`super::taps::Streams::sift`] takes it out).
    Tap(TapPiece),
}

/// What an output says of the protocol a receiver heard ([`TrackerOut::evidence`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// Nothing: analog audio, which any carrier gives.
    None,
    /// A frame of voice: its sync was found, but one frame could be noise.
    Frame,
    /// A message only a frame whose own check passed carries (a talker, a cipher, a position):
    /// speech and noise don't pass it.
    Checked,
}

impl TrackerOut {
    /// What it says of the protocol that put it out.
    pub fn evidence(&self) -> Evidence {
        match self {
            // (A marker comes with a frame of its voice.)
            TrackerOut::Marker(_) | TrackerOut::AnalogAudio(_) | TrackerOut::Subaudible(_) | TrackerOut::Tap(_) => Evidence::None,
            TrackerOut::Audio(..) => Evidence::Frame,
            TrackerOut::Info { .. }
            | TrackerOut::Cipher(_)
            | TrackerOut::Clear
            | TrackerOut::Decrypted
            | TrackerOut::WrongKey(_)
            | TrackerOut::Alias(_)
            | TrackerOut::AliasLc(_)
            | TrackerOut::Position(_)
            | TrackerOut::BaseStationId(_)
            | TrackerOut::Talkgroup(_)
            | TrackerOut::Filler(_)
            | TrackerOut::Ended => Evidence::Checked,
        }
    }
}

impl TrackerOut {
    /// What was said of a transmission with nobody named is about its `talker`, when that's known.
    pub(super) fn talker(&mut self, talker: Option<u32>) {
        if let TrackerOut::Info { source: source @ None, .. } = self {
            *source = talker;
        }
    }
}

/// The voice channel, granted for `granted` (None: not a trunked call),
/// named `group` for a transmission: [`TrackerOut::Talkgroup`] when it's
/// another talkgroup, which ends the call there (a patch's supergroup and
/// its members are one conversation: the calls decide).
pub fn reassigned(granted: Option<u32>, group: u32) -> Option<TrackerOut> {
    (group != 0 && granted.is_some_and(|g| g != group)).then_some(TrackerOut::Talkgroup(group))
}

/// The voice channel (a Phase 2 slot) is granted for `to` now: whether that's news. Between
/// transmissions (`active` false) the last talker, kept so that what comes after the terminator is
/// its (a Harris talker alias names no radio), is forgotten: it isn't the next call's.
pub(super) fn regranted(granted: &mut Option<u32>, to: Option<u32>, active: bool, talker: &mut Option<u32>) -> bool {
    if *granted == to {
        return false;
    }
    *granted = to;
    if !active {
        *talker = None;
    }
    true
}

/// What a P25 transmission's voice is, as far as is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Encryption {
    /// Joined late: no header (HDU, MAC_PTT), and no sync yet.
    Unknown,
    /// Link control or a voice channel user message says encrypted (its
    /// protected bit), and no sync has said yet.
    Hinted,
    /// A sync (HDU / LDU2, MAC_PTT / ESS) said: clear, or under this ALGID.
    /// A sync overrules a hint.
    Clear,
    Encrypted(u8),
}

impl Encryption {
    pub(super) fn encrypted(self) -> bool {
        matches!(self, Encryption::Hinted | Encryption::Encrypted(_))
    }
    /// Whether the voice is encrypted, where anything has said (a hint counts: [`Self::encrypted`]).
    pub(super) fn known(self) -> Option<bool> {
        (self != Encryption::Unknown).then(|| self.encrypted())
    }
    pub(super) fn from_sync(es: &crate::p25::voice::EncryptionSync) -> Self {
        if es.algid == crate::p25::voice::ALGID_CLEAR { Encryption::Clear } else { Encryption::Encrypted(es.algid) }
    }
    /// A hint, which only an unknown (or hinted) state takes.
    pub(super) fn hinted(self) -> Self {
        if matches!(self, Encryption::Unknown | Encryption::Hinted) { Encryption::Hinted } else { self }
    }
}

/// A P25 transmission's encryption as its voice is heard, Phase 1 and Phase 2
/// alike: what the voice is, the sync it's under and the next one, the
/// keystream, the cipher told, and whether any of it was decrypted. The
/// phases differ in where the syncs come (HDU and LDU2; MAC_PTT and ESS) and
/// in the key check: full-rate voice has a tell ([`KeyCheck`]), half-rate
/// none, so a Phase 2 transmission is taken as decrypted at its first frame.
pub(super) struct Crypt {
    phase: Phase,
    pub(super) voice: Encryption,
    /// The sync the current superframe's voice is under, and the one the
    /// last sync heard (LDU2, ESS) brought for the next.
    pub(super) es: Option<EncryptionSync>,
    pub(super) es_next: Option<EncryptionSync>,
    /// Each sync heard checked against the MI LFSR's prediction.
    pub(super) chain: SyncCheck,
    /// The last sync, when it wasn't plausible but named a cipher.
    odd: Option<EncryptionSync>,
    /// Whether the voice itself says it's encrypted, while nothing else has.
    tell: CipherTell,
    /// The cipher last told for this transmission.
    cipher: Option<CipherId>,
    /// The keystream of the superframe `es` is for, when the system has the key.
    ks: Option<Keystream>,
    /// Some voice of this transmission was decrypted: voice that can't be
    /// now (its sync lost) is muted, not dropped.
    pub(super) decrypting: bool,
    /// Whether the key decrypts this transmission to voice, and whether that
    /// was told; a wrong key's voice isn't decrypted.
    check: KeyCheck,
    reported: bool,
    wrong_key: bool,
}

impl Crypt {
    pub(super) fn new(phase: Phase) -> Crypt {
        Crypt { phase, voice: Encryption::Unknown, es: None, es_next: None, chain: SyncCheck::default(), odd: None, tell: CipherTell::default(), cipher: None, ks: None, decrypting: false, check: KeyCheck::default(), reported: false, wrong_key: false }
    }

    /// A new transmission: nothing known of its encryption.
    pub(super) fn reset(&mut self) {
        *self = Crypt::new(self.phase);
    }

    /// The voice from now on is under `es`: its keystream, when `keys` have
    /// the key (by talkgroup `tg`: the one named, or the grant's).
    pub(super) fn set_es(&mut self, es: Option<EncryptionSync>, keys: &Option<Arc<Keyring>>, tg: Option<u32>) {
        self.es = es;
        self.ks = match (keys, &es) {
            (Some(keys), Some(es)) => keys.keystream(es, tg, self.phase),
            _ => None,
        };
    }

    /// The cipher told for this transmission.
    pub(super) fn cipher(&self) -> Option<CipherId> {
        self.cipher
    }

    /// The keystream to decrypt with: none without the key, or once it proved wrong.
    pub(super) fn keystream(&self) -> Option<&Keystream> {
        self.ks.as_ref().filter(|_| !self.wrong_key)
    }

    /// What a sync says the voice is; told when it becomes encrypted, or is found clear (`active`: a transmission is going).
    pub(super) fn set_voice(&mut self, v: Encryption, active: bool) -> Option<TrackerOut> {
        let was = std::mem::replace(&mut self.voice, v);
        if active && v == Encryption::Clear && was != v {
            return Some(TrackerOut::Clear);
        }
        (active && v.encrypted() && !was.encrypted()).then(|| TrackerOut::Info { source: None, flags: Flags { encrypted: true, ..Default::default() } })
    }

    /// A message says the voice is encrypted (its protected bit): until a sync says.
    pub(super) fn hint(&mut self, active: bool) -> Option<TrackerOut> {
        let v = self.voice.hinted();
        self.set_voice(v, active)
    }

    /// A sync as it decoded: itself when plausible. Some radios' never are
    /// as the standard has them (#547), or name a cipher we don't know: one
    /// alone may be a miscorrection. If the next runs on from it (the MI
    /// LFSR), only the ninth octet or the cipher is the radio's own, and it's
    /// a sync like any other. If not, where nothing better has said, two in a
    /// row naming one cipher there is say the voice is under it.
    pub(super) fn heard(&mut self, es: Option<EncryptionSync>, active: bool, mut told: impl FnMut(TrackerOut)) -> Option<EncryptionSync> {
        let es = es?;
        if es.plausible() {
            self.odd = None;
            return Some(es);
        }
        let before = std::mem::replace(&mut self.odd, Some(es).filter(|es| *es != EncryptionSync::default() && es.algid != crate::p25::voice::ALGID_CLEAR));
        self.odd?;
        let before = before.filter(|b| (b.algid, b.keyid) == (es.algid, es.keyid))?;
        let mut mi = es.mi;
        mi[8] = 0;
        if mi != [0; 9] && next_mi(&before.mi) == mi {
            return Some(EncryptionSync { mi, ..es });
        }
        if es.names_cipher() && matches!(self.voice, Encryption::Unknown | Encryption::Hinted) {
            self.set_voice(Encryption::Encrypted(es.algid), active).into_iter().for_each(&mut told);
            self.report_cipher(&es, active).into_iter().for_each(&mut told);
        }
        None
    }

    /// An error-free full-rate frame as the air had it, and whether it could be voice:
    /// where nothing has said what the voice is, enough that couldn't say it's encrypted.
    pub(super) fn tell(&mut self, voice: bool, active: bool) -> Option<TrackerOut> {
        (self.voice == Encryption::Unknown && self.tell.frame(voice)).then(|| self.hint(active)).flatten()
    }

    /// `es`'s cipher: told once a transmission.
    pub(super) fn report_cipher(&mut self, es: &EncryptionSync, active: bool) -> Option<TrackerOut> {
        let id = CipherId { algid: es.algid, keyid: es.keyid };
        (active && self.cipher != Some(id)).then(|| {
            self.cipher = Some(id);
            TrackerOut::Cipher(id)
        })
    }

    /// A frame was decrypted; `voice`: whether it could be voice (none: the
    /// codec has no tell). Whether to play it (not when the key proved
    /// wrong), and what to tell: decrypted once the key is right (with no
    /// tell, at once), or the wrong key.
    pub(super) fn decrypted(&mut self, voice: Option<bool>) -> (bool, Option<TrackerOut>) {
        self.decrypting = true;
        let Some(voice) = voice else {
            return (true, (!std::mem::replace(&mut self.reported, true)).then_some(TrackerOut::Decrypted));
        };
        match self.check.frame(voice) {
            Verdict::Right if !self.reported => {
                self.reported = true;
                (true, Some(TrackerOut::Decrypted))
            }
            Verdict::Wrong => {
                (self.wrong_key, self.decrypting) = (true, false);
                (false, self.cipher.map(TrackerOut::WrongKey))
            }
            _ => (true, None),
        }
    }

    /// The transmission is over: its key's verdict, if none was told yet.
    pub(super) fn end(&mut self) -> Option<TrackerOut> {
        (self.decrypting && !self.reported && self.check.at_end() == Verdict::Right).then(|| {
            self.reported = true;
            TrackerOut::Decrypted
        })
    }
}

/// What one decoder produced: an output for the call on `slot`. Its time is
/// the block's: calls are followed on their site's control channel clock
/// (`Trunk::now_s`), which every output of a block is applied at, whichever
/// source its voice channel is on.
#[derive(Debug)]
pub struct VoiceOut {
    pub slot: u8,
    pub out: TrackerOut,
}

/// What the air said about a slot (conventional channels match their rows
/// by it): the talkgroup (or the radio called), the P25 NAC, DMR colour code or NXDN RAN, and the
/// span of air the last [`VoiceDecoder::push`] heard voice in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AirInfo {
    pub talkgroup: Option<u32>,
    /// `talkgroup` is a radio, called unit to unit (DMR, NXDN; P25's link control names no `talkgroup` then).
    pub unit_to_unit: bool,
    pub nac: Option<u16>,
    pub color_code: Option<u8>,
    pub ran: Option<u8>,
    pub air: Option<(f64, f64)>,
}

/// What a system's control channel tells its voice channels.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VoiceParams {
    /// P25 Phase 2 scrambling: (NAC, System ID, WACN).
    pub tdma_key: Option<(u32, u32, u32)>,
    /// P25: the site's NAC. Phase 1 frames with another are another site's
    /// (a co-channel one), not the call's.
    pub nac: Option<u16>,
    /// P25 Phase 1: the modulation its control channel detected, which its
    /// voice channels' receivers then need not detect ([`Bank::settle`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p25_kind: Option<crate::p25::diversity::Kind>,
    /// DMR: the kind of system the site is (Hytera XPT's link control has 16-bit IDs).
    pub dmr: Option<crate::dmr::Variant>,
    /// TETRA: the cell, and its slots' time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tetra: Option<crate::tetra::CellTime>,
}

impl VoiceParams {
    /// What a control channel says now, `p`, over what it said: each thing it doesn't say now is kept.
    /// Not yet TETRA's cell time: with it a voice carrier decodes before its own BSCH is heard, and
    /// `the_engine_records_calls_on_every_slot` finds a call's tapped frames short of its audio.
    pub fn update(&mut self, p: &VoiceParams) {
        let VoiceParams { tdma_key, nac, dmr, tetra: _, p25_kind } = *p;
        self.tdma_key = tdma_key.or(self.tdma_key);
        self.nac = nac.or(self.nac);
        self.dmr = dmr.or(self.dmr);
        self.p25_kind = p25_kind.or(self.p25_kind);
    }
}

/// The most slots a voice channel has (TETRA's; P25 Phase 2 and DMR have two, the rest one).
pub const SLOTS: usize = 4;

/// How to make a decoder.
/// (As a voice tape keeps it, without the keys: [`crate::trunk::tape::VoiceTape`].)
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct VoiceSpec {
    pub kind: VoiceKind,
    /// The channel's sample rate, Hz.
    pub rate: f64,
    /// Air time of the channel's first sample, s.
    #[serde(rename = "t0_s")]
    pub t0: f64,
    /// Seeds the vocoders' noise (the frequency, as Trunk Recorder does).
    pub seed: u32,
    /// How its decoded voice sounds.
    #[serde(flatten)]
    pub sound: mbe::Sound,
    /// The P25 receivers to run.
    pub bank: BankConfig,
    /// Analog: the squelch (carrier power that opens it); see
    /// [`VoiceDecoder::set_squelch`].
    pub squelch: f32,
    /// Analog FM: also hand out the audio below 300 Hz (CTCSS / DCS) as
    /// [`TrackerOut::Subaudible`].
    pub subaudible: bool,
    /// Analog: bandwidth, de-emphasis, AM level, squelch timing.
    pub analog: AnalogTuning,
    /// Analog: its channel gives audio, demodulated already (an internet stream's: [`crate::dsp::audio_in`]),
    /// which [`VoiceDecoder::push_audio`] takes; `rate` is the audio's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub audio: bool,
    /// A conventional channel's (no grants: [`VoiceDecoder::listen`] is never told one). What the
    /// standard reads differently there is read so (P25: [`VoiceTracker::conventional`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conventional: bool,
    /// AM: bands (Hz from the centre) with a steady line in them (a spur),
    /// which its squelch doesn't listen to.
    pub ignore_hz: Vec<(f64, f64)>,
    /// The system's keys: P25 voice it has the key for is decrypted.
    #[serde(skip)]
    pub keys: Option<Arc<Keyring>>,
    /// TETRA: the codec's tables (none: its voice gives nothing).
    #[serde(skip)]
    pub acelp: Option<Arc<crate::tetra::acelp::Tables>>,
    /// The signal taps turned on for the channel ([`super::taps`]): its decoder puts their
    /// pieces among its outputs ([`TrackerOut::Tap`]). (Not kept with a tape: a replay taps nothing.)
    #[serde(skip)]
    pub taps: TapSet,
}

/// What a system's voice channels are decoded with, whichever channel it is: trunked or conventional.
#[derive(Clone, Debug, Default)]
pub struct Decoding {
    /// How its voice sounds: its system's ([`super::engine::SystemConfig::sound`]).
    pub sound: mbe::Sound,
    /// The P25 receivers to run.
    pub bank: BankConfig,
    /// Analog: bandwidth, de-emphasis, AM level, squelch timing.
    pub analog: AnalogTuning,
    /// The system's keys.
    pub keys: Option<Arc<Keyring>>,
    /// Its signal taps.
    pub taps: TapSet,
    /// Its calls keep their vocoder frames ([`super::frames::CallFrames::keeping`]).
    pub keep_frames: bool,
    /// How much its tones may vary, dB, and still be one, for the recorder's tone detector: its
    /// system's ([`super::engine::SystemConfig::tone_steady_db`]).
    pub tone_steady_db: f32,
    /// The codec tables that don't come with the app, as found now ([`EngineConfig::codecs`](super::engine::EngineConfig::codecs)).
    pub codecs: CodecTables,
}

impl Decoding {
    /// Whether voice in `codec` (none: analog) can be made audio: ACELP (TETRA) only with its tables.
    pub fn decodes(&self, codec: Option<Codec>) -> bool {
        codec != Some(Codec::Acelp) || self.codecs.acelp().is_some()
    }

    /// What a call's voice on the channel is searched for besides its tones: `analog`, the unit IDs
    /// it sends (from audio de-emphasised as the channel's is); `subaudible`, its CTCSS tone or DCS
    /// code (a conventional FM channel's: a trunked one's connect tone would read as one).
    pub fn inband(&self, analog: bool, subaudible: bool) -> InBandSpec {
        InBandSpec { units: analog.then_some(self.analog.deemph_tau_s), subaudible, steady_db: self.tone_steady_db }
    }
}

/// The speech codecs' tables that don't come with the app (TETRA's ACELP: ETSI's), shared by whoever
/// looks for them and the engine: set here, the channels opened from then on decode with them.
#[derive(Clone, Default)]
pub struct CodecTables(Arc<std::sync::RwLock<Option<Arc<crate::tetra::acelp::Tables>>>>);

impl CodecTables {
    pub fn acelp(&self) -> Option<Arc<crate::tetra::acelp::Tables>> {
        self.0.read().unwrap().clone()
    }
    pub fn set_acelp(&self, tables: Option<Arc<crate::tetra::acelp::Tables>>) {
        *self.0.write().unwrap() = tables;
    }
}

impl std::fmt::Debug for CodecTables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodecTables").field("acelp", &self.acelp().is_some()).finish()
    }
}

impl VoiceSpec {
    /// A channel of `kind` on `freq_hz` at `rate`, its first sample at air time `t0`, decoded with `d`; analog, its
    /// squelch opening at `squelch`. Nothing more of the air than its voice: a conventional channel asks for its
    /// sub-audible tones too (a trunked FM channel's connect tone would read as one), the audio of a stream, the
    /// bands its squelch doesn't listen to.
    pub fn for_channel(kind: VoiceKind, rate: f64, t0: f64, freq_hz: f64, squelch: f32, d: &Decoding) -> VoiceSpec {
        VoiceSpec {
            kind,
            rate,
            t0,
            // (As Trunk Recorder does.)
            seed: freq_hz as u32,
            sound: d.sound,
            bank: d.bank,
            squelch,
            subaudible: false,
            analog: d.analog,
            audio: false,
            conventional: false,
            ignore_hz: Vec::new(),
            keys: d.keys.clone(),
            acelp: d.codecs.acelp().filter(|_| kind == VoiceKind::Tetra),
            taps: d.taps,
        }
    }
}

/// One voice channel's decoding: channel IQ in, outputs for the calls on
/// its slots out.
pub trait VoiceDecoder: Send {
    fn kind(&self) -> VoiceKind;
    /// Decode `iq`; outputs go to `out` in the order they were heard.
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>);
    /// Analog, built for a channel of audio ([`VoiceSpec::audio`]): decode `audio`, demodulated
    /// already, as `push` does a channel's IQ.
    fn push_audio(&mut self, _audio: &[f32], _out: &mut Vec<VoiceOut>) {}
    /// End of input: decode what the receivers still hold.
    fn flush(&mut self, _out: &mut Vec<VoiceOut>) {}
    /// `n` samples of the channel never came (a whole block of its source's was a gap:
    /// [`crate::dsp::channelizer::Channelizer::skipped`]), and nothing of them is decoded: what it
    /// decodes after is timed as if they had been fed, and the air in them was quiet (a
    /// transmission without a terminator ends in them as in silence). Its receivers take up
    /// the samples after where they left off. (No default: each decoder that times what it
    /// hears says how.)
    fn skipped(&mut self, n: usize, out: &mut Vec<VoiceOut>);
    /// The talkgroup (or radio) each slot's call was granted for; None: no
    /// call there. (Every slot is vocoded all the same: the engine keeps a
    /// slot's voice for a call put on it later.)
    fn listen(&mut self, _slots: [Option<u32>; SLOTS]) {}
    /// The system's keys changed: P25 voice is decrypted with these from now on, calls in progress
    /// too (a call is decrypted from its next encryption sync; with none, it stops at once).
    fn set_keys(&mut self, _keys: Option<Arc<Keyring>>) {}
    /// What the control channel says voice needs (Phase 2: the scrambler key).
    fn set_params(&mut self, _p: &VoiceParams) {}
    /// Analog: the carrier power that opens the squelch.
    fn set_squelch(&mut self, _open_power: f32) {}
    /// AM: bands (Hz from the centre) with a steady line in them, which the squelch doesn't listen to.
    fn set_ignore(&mut self, _ignore: &[(f64, f64)]) {}
    /// What the air said about `slot`, as of the last push.
    fn air(&self, _slot: u8) -> AirInfo {
        AirInfo::default()
    }
    /// How far above the channel's centre the carrier is, Hz, when known:
    /// the call's `freq_error`, and AutoTune. (No default: each decoder says,
    /// so one that forgets doesn't report 0 for every call.)
    fn offset_hz(&self) -> Option<f32>;
    /// Analog: how far behind the air its audio comes out, s (its squelch gate's line), which a
    /// call's start is taken back by. (Digital: its frames say when they were heard: 0.)
    fn delay_s(&self) -> f64 {
        0.0
    }
    /// Analog: whether the carrier was up during the last push (digital
    /// decoders don't tell: None).
    fn carrier(&self) -> Option<bool> {
        None
    }
    /// How well its receiver hears the channel (the dashboard's).
    fn quality(&self) -> ChannelQuality;
    /// The kind of voice it is decoding: its own, except for [`build_auto`]'s, which is None
    /// until it has settled on one.
    fn resolved(&self) -> Option<VoiceKind> {
        Some(self.kind())
    }
}

/// How well a receiver hears its channel, as the dashboard shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelQuality {
    /// The eye opening (C4FM / DMR / NXDN 4FSK; see [`crate::dsp::Receiver::quality`]).
    pub sep: Option<f32>,
    /// CQPSK's phase error, RMS degrees (see [`crate::dsp::cqpsk::Cqpsk::phase_error_deg`]).
    pub phase_err_deg: Option<f32>,
}

/// Make the decoder for `spec.kind`.
pub fn build(spec: &VoiceSpec) -> Box<dyn VoiceDecoder> {
    match spec.kind {
        VoiceKind::Fdma => Box::new(P25Fdma {
            bank: Bank::new(spec.rate, spec.bank),
            tracker: VoiceTracker::new(mbe::lcg(spec.seed), spec.sound, spec.keys.clone()).tapped(spec.taps).conventional(spec.conventional),
            groups: Vec::new(),
            t0: spec.t0,
            rate: spec.rate,
            nac: None,
            air: None,
            site_nac: None,
        }),
        VoiceKind::Tdma => {
            let mut tracker = TdmaTracker::new(spec.seed, spec.keys.clone()).sounding(spec.sound);
            tracker.soft = spec.bank.soft;
            tracker.taps = spec.taps;
            Box::new(P25Tdma { bank: Bank::phase2(spec.rate, spec.bank), tracker, groups: Vec::new(), tout: Vec::new(), t0: spec.t0, rate: spec.rate })
        }
        VoiceKind::Dmr => Box::new(Dmr { rx: C4fm::dmr(spec.rate), voice: Box::new(DmrVoice::new(spec.seed).sounding(spec.sound).tapped(spec.taps)), syms: Vec::new(), t0: spec.t0, rate: spec.rate, air: [None; 2] }),
        VoiceKind::Nxdn(r) => Box::new(Nxdn { rx: r.receiver(spec.rate), voice: Box::new(NxdnVoice::new(spec.seed).sounding(spec.sound).tapped(spec.taps)), syms: Vec::new(), t0: spec.t0, rate: spec.rate, nxdn: r, air: None }),
        VoiceKind::Analog | VoiceKind::Am if spec.audio => Box::new(Analog {
            kind: spec.kind,
            demod: Demod::Audio(AudioGate::new(spec.analog.squelch)),
            squelch: spec.squelch,
            subaudible: spec.subaudible,
            carrier: false,
            ending: Ending::new(spec.rate, TRANSMISSION_GAP_S),
        }),
        VoiceKind::Analog => Box::new(Analog {
            kind: VoiceKind::Analog,
            demod: Demod::Fm(Nbfm::with(spec.rate, &spec.analog).tapped(spec.taps.has(Tap::FmDiscriminator).then_some(DISCRIMINATOR_RATE))),
            squelch: spec.squelch,
            subaudible: spec.subaudible,
            carrier: false,
            ending: Ending::new(spec.rate, TRANSMISSION_GAP_S),
        }),
        VoiceKind::ProVoice => Box::new(ProVoice { pv: crate::edacs::ProVoice::new(spec.rate, spec.seed, spec.sound).tapped(spec.taps), t0: spec.t0, air: None, ending: Ending::new(spec.rate, MAX_GAP_S) }),
        VoiceKind::Am => Box::new(Analog { kind: VoiceKind::Am, demod: Demod::Am(Am::new(spec.rate, &spec.analog, &spec.ignore_hz).tapped(spec.taps.has(Tap::AmEnvelope).then_some(DISCRIMINATOR_RATE))), squelch: spec.squelch, subaudible: false, carrier: false, ending: Ending::new(spec.rate, TRANSMISSION_GAP_S) }),
        VoiceKind::Tetra => Box::new(Tetra { voice: crate::tetra::voice::Voice::new(spec.rate, spec.t0, spec.acelp.clone()) }),
        VoiceKind::Auto => Auto::new(spec),
    }
}

/// Analog FM and each digital receiver, all fed the same channel ([`VoiceKind::Auto`]). What each
/// puts out is held back until one is settled on, then that one's goes on and the others are dropped:
///
/// - a digital receiver is settled on when its output adds up to [`Auto::LOCK_POINTS`]: a frame of voice
///   is one point, a checked message ([`Evidence::Checked`]) [`Auto::CHECKED_POINTS`]. One such message
///   alone isn't enough, so a stray decode in an analog call doesn't take it;
/// - else analog is, [`Auto::DECIDE_S`] after the channel opened. The wait is the price of telling
///   speech from a digital signal, which sounds like noise in FM; it is the recording that waits
///   (a call keeps the audio from its start), not the radio's carrier.
///
/// Where the channel closes first, whatever is held is settled the same way ([`VoiceDecoder::flush`]),
/// with [`Auto::END_POINTS`] enough then: a short call has few frames.
///
/// The channel opens as wide as its analog receiver ([`AnalogTuning::head_cutoff_hz`]), wider than a
/// digital one's own channel would: their matched filters take that in their stride (in noise, NXDN48
/// decodes on a 20 kHz auto channel as on its own), though a neighbour that close gets in.
///
/// Every [`VoiceDecoder`] method goes to the receiver settled on, or to all of them while none is.
struct Auto {
    candidates: Vec<Candidate>,
    locked: Option<usize>,
    /// Channel time heard since it opened, s.
    heard_s: f64,
    rate: f64,
    /// The settled receiver's [`Candidate::first_air`], for the push it settled in: what it held
    /// reaches the call then, but was heard from this.
    air_from: [Option<f64>; 2],
}

/// One of [`Auto`]'s receivers.
struct Candidate {
    rx: Box<dyn VoiceDecoder>,
    /// What it has put out while none is settled on.
    held: Vec<VoiceOut>,
    /// When it first put voice on the air, per slot, while none is settled on: a receiver says only
    /// what its last push heard ([`VoiceDecoder::air`]).
    first_air: [Option<f64>; 2],
}

impl Candidate {
    /// Push the channel to its receiver while none is settled on: its output held, and when its voice began noted.
    fn push(&mut self, iq: &[Complex32]) {
        self.rx.push(iq, &mut self.held);
        for (slot, first) in self.first_air.iter_mut().enumerate() {
            if let Some((from, _)) = self.rx.air(slot as u8).air {
                *first = Some(first.map_or(from, |f| f.min(from)));
            }
        }
    }

    /// How far its held output goes toward being the protocol.
    fn points(&self) -> usize {
        self.held.iter().map(|v| match v.out.evidence() {
            Evidence::None => 0,
            Evidence::Frame => 1,
            Evidence::Checked => Auto::CHECKED_POINTS,
        }).sum()
    }
}

impl Auto {
    /// Points that rule analog out: two P25 LDUs' frames (9 each), six DMR bursts (3), a few NXDN frames;
    /// or two checked messages, or one and some voice.
    const LOCK_POINTS: usize = 18;
    /// What the channel closing with a short call still needs: one P25 LDU's frames, or three DMR bursts'.
    const END_POINTS: usize = 10;
    /// A checked message's worth: half of [`Self::LOCK_POINTS`], so it takes two.
    const CHECKED_POINTS: usize = 9;
    /// How long analog waits for a digital receiver, s: a DMR or P25 call's first voice comes up to
    /// a second after the carrier does.
    const DECIDE_S: f64 = 2.0;

    fn new(spec: &VoiceSpec) -> Box<dyn VoiceDecoder> {
        let rx = |kind: VoiceKind| build(&VoiceSpec { kind, subaudible: spec.subaudible && kind == VoiceKind::Analog, ..spec.clone() });
        Box::new(Self::of(VoiceKind::Auto.receivers().iter().map(|&kind| Candidate { rx: rx(kind), held: Vec::new(), first_air: [None; 2] }).collect(), spec.rate))
    }

    fn of(candidates: Vec<Candidate>, rate: f64) -> Auto {
        Auto { candidates, locked: None, heard_s: 0.0, rate, air_from: [None; 2] }
    }

    /// Settle on a receiver if the evidence says (`end`: nothing more is coming).
    fn settle(&mut self, end: bool, out: &mut Vec<VoiceOut>) {
        let need = if end { Self::END_POINTS } else { Self::LOCK_POINTS };
        let best = (1..self.candidates.len()).map(|i| (i, self.candidates[i].points())).filter(|&(_, p)| p >= need).max_by_key(|&(_, p)| p).map(|(i, _)| i);
        let Some(i) = best.or_else(|| (end || self.heard_s >= Self::DECIDE_S).then_some(0)) else { return };
        self.locked = Some(i);
        self.air_from = self.candidates[i].first_air;
        out.append(&mut self.candidates[i].held);
        self.candidates.iter_mut().for_each(|c| c.held.clear());
    }

    /// `f` on the receiver settled on, or on every one while none is.
    fn each(&mut self, mut f: impl FnMut(&mut dyn VoiceDecoder)) {
        match self.locked {
            Some(i) => f(self.candidates[i].rx.as_mut()),
            None => self.candidates.iter_mut().for_each(|c| f(c.rx.as_mut())),
        }
    }

    /// The receiver settled on, if one is.
    fn settled(&self) -> Option<&dyn VoiceDecoder> {
        self.locked.map(|i| self.candidates[i].rx.as_ref())
    }
}

impl VoiceDecoder for Auto {
    fn kind(&self) -> VoiceKind {
        VoiceKind::Auto
    }
    fn resolved(&self) -> Option<VoiceKind> {
        self.settled().map(|c| c.kind())
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        self.air_from = [None; 2];
        if let Some(i) = self.locked {
            return self.candidates[i].rx.push(iq, out);
        }
        self.heard_s += iq.len() as f64 / self.rate;
        for c in &mut self.candidates {
            c.push(iq);
        }
        self.settle(false, out);
    }
    fn skipped(&mut self, n: usize, out: &mut Vec<VoiceOut>) {
        self.air_from = [None; 2];
        if let Some(i) = self.locked {
            return self.candidates[i].rx.skipped(n, out);
        }
        // (Not heard: its wait to settle doesn't count the gap.)
        for c in &mut self.candidates {
            c.rx.skipped(n, &mut c.held);
        }
    }
    fn flush(&mut self, out: &mut Vec<VoiceOut>) {
        self.air_from = [None; 2];
        if let Some(i) = self.locked {
            return self.candidates[i].rx.flush(out);
        }
        for c in &mut self.candidates {
            c.rx.flush(&mut c.held);
        }
        self.settle(true, out);
    }
    fn listen(&mut self, slots: [Option<u32>; SLOTS]) {
        self.each(|c| c.listen(slots));
    }
    fn set_keys(&mut self, keys: Option<Arc<Keyring>>) {
        self.each(|c| c.set_keys(keys.clone()));
    }
    fn set_params(&mut self, p: &VoiceParams) {
        self.each(|c| c.set_params(p));
    }
    fn set_squelch(&mut self, open_power: f32) {
        self.each(|c| c.set_squelch(open_power));
    }
    fn set_ignore(&mut self, ignore: &[(f64, f64)]) {
        self.each(|c| c.set_ignore(ignore));
    }
    /// The settled receiver's.
    fn delay_s(&self) -> f64 {
        self.settled().map_or(0.0, |c| c.delay_s())
    }
    /// Once settled, the receiver's; before, analog's (the one that can say).
    fn carrier(&self) -> Option<bool> {
        self.settled().unwrap_or(self.candidates[0].rx.as_ref()).carrier()
    }
    /// The settled receiver's; in the push it settled in, from when its voice began, not when this push's did.
    fn air(&self, slot: u8) -> AirInfo {
        let mut air = self.settled().map(|c| c.air(slot)).unwrap_or_default();
        if let (Some(from), Some((start, _))) = (self.air_from[slot as usize & 1], air.air.as_mut()) {
            *start = start.min(from);
        }
        air
    }
    fn offset_hz(&self) -> Option<f32> {
        self.settled().and_then(|c| c.offset_hz())
    }
    fn quality(&self) -> ChannelQuality {
        self.settled().map(|c| c.quality()).unwrap_or_default()
    }
}

/// P25 Phase 1: a receiver bank (best of several receivers each frame), IMBE.
struct P25Fdma {
    bank: Bank,
    tracker: VoiceTracker,
    groups: Vec<Group>,
    t0: f64,
    rate: f64,
    /// The last push's NAC, and the air it heard voice in.
    nac: Option<u16>,
    air: Option<(f64, f64)>,
    /// The site's NAC, once its control channel said.
    site_nac: Option<u16>,
}

impl P25Fdma {
    /// Run the tracker over `self.groups`.
    fn track(&mut self, out: &mut Vec<VoiceOut>) {
        let mut tout = Vec::new();
        for g in &self.groups {
            let best = best_frame(g);
            if self.site_nac.is_some_and(|n| n != best.nid.nac) {
                continue;
            }
            self.nac = Some(best.nid.nac);
            let t = self.t0 + best.sample / self.rate;
            tout.clear();
            self.tracker.group(g, t, &mut tout);
            if !tout.is_empty() {
                // An LDU is 180 ms of voice.
                self.air = Some((self.air.map_or(t, |a| a.0), t + 0.18));
            }
            out.extend(tout.drain(..).map(|o| VoiceOut { slot: 0, out: o }));
        }
    }
}

impl VoiceDecoder for P25Fdma {
    fn kind(&self) -> VoiceKind {
        VoiceKind::Fdma
    }
    fn listen(&mut self, slots: [Option<u32>; SLOTS]) {
        self.tracker.set_granted(slots[0]);
    }
    fn set_params(&mut self, p: &VoiceParams) {
        if self.site_nac != p.nac {
            self.site_nac = p.nac;
            self.bank.expect_nac(p.nac);
        }
        if let Some(k) = p.p25_kind {
            self.bank.settle(k);
        }
    }
    fn set_keys(&mut self, keys: Option<Arc<Keyring>>) {
        self.tracker.set_keys(keys);
    }
    fn quality(&self) -> ChannelQuality {
        self.bank.quality()
    }
    fn skipped(&mut self, n: usize, _out: &mut Vec<VoiceOut>) {
        (self.nac, self.air) = (None, None);
        self.t0 += n as f64 / self.rate;
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        (self.nac, self.air) = (None, None);
        self.groups.clear();
        self.bank.push(iq, &mut self.groups);
        self.track(out);
    }
    fn flush(&mut self, out: &mut Vec<VoiceOut>) {
        self.groups.clear();
        self.bank.flush(&mut self.groups);
        self.track(out);
    }
    fn air(&self, slot: u8) -> AirInfo {
        if slot != 0 {
            return AirInfo::default();
        }
        AirInfo { talkgroup: self.tracker.talkgroup(), nac: self.nac, air: self.air, ..Default::default() }
    }
    fn offset_hz(&self) -> Option<f32> {
        self.bank.offset_hz()
    }
}

/// P25 Phase 2: H-DQPSK receivers (a [`Bank`]), the slot framer, both slots' AMBE+2.
struct P25Tdma {
    bank: Bank<phase2::Framer>,
    tracker: TdmaTracker,
    groups: Vec<Group<Packet>>,
    tout: Vec<(usize, TrackerOut)>,
    t0: f64,
    rate: f64,
}

impl P25Tdma {
    /// Run the tracker over `self.groups`.
    fn track(&mut self, out: &mut Vec<VoiceOut>) {
        for g in self.groups.drain(..) {
            // (Its earliest copy's start: the receivers' timing differs by a few symbols.)
            let t = self.t0 + g.iter().map(|p| p.sample).fold(f64::INFINITY, f64::min) / self.rate;
            self.tracker.group(&g, t, &mut self.tout);
            out.extend(self.tout.drain(..).map(|(slot, o)| VoiceOut { slot: slot as u8, out: o }));
        }
    }
}

impl VoiceDecoder for P25Tdma {
    fn kind(&self) -> VoiceKind {
        VoiceKind::Tdma
    }
    fn skipped(&mut self, n: usize, _out: &mut Vec<VoiceOut>) {
        self.t0 += n as f64 / self.rate;
    }
    fn listen(&mut self, slots: [Option<u32>; SLOTS]) {
        self.tracker.listen([slots[0], slots[1]]);
    }
    fn set_keys(&mut self, keys: Option<Arc<Keyring>>) {
        self.tracker.set_keys(keys);
    }
    fn quality(&self) -> ChannelQuality {
        self.bank.quality()
    }
    fn air(&self, slot: u8) -> AirInfo {
        AirInfo { talkgroup: self.tracker.talkgroup(slot as usize), ..Default::default() }
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        self.bank.push(iq, &mut self.groups);
        self.track(out);
    }
    fn flush(&mut self, out: &mut Vec<VoiceOut>) {
        self.bank.flush(&mut self.groups);
        self.track(out);
        self.tracker.flush(&mut self.tout);
        out.extend(self.tout.drain(..).map(|(slot, o)| VoiceOut { slot: slot as u8, out: o }));
    }
    fn offset_hz(&self) -> Option<f32> {
        self.bank.offset_hz()
    }
    fn set_params(&mut self, p: &VoiceParams) {
        if let Some((nac, sys, wacn)) = p.tdma_key {
            self.tracker.set_key(nac, sys, wacn);
        }
    }
}

/// DMR: 4FSK, the burst framer, both slots.
struct Dmr {
    rx: C4fm,
    voice: Box<DmrVoice>,
    syms: Vec<Symbol>,
    t0: f64,
    rate: f64,
    /// Each slot's air with voice in the last push.
    air: [Option<(f64, f64)>; 2],
}

impl VoiceDecoder for Dmr {
    fn set_params(&mut self, p: &VoiceParams) {
        if p.dmr.is_some() {
            self.voice.chan.variant = p.dmr;
        }
    }
    fn kind(&self) -> VoiceKind {
        VoiceKind::Dmr
    }
    fn skipped(&mut self, n: usize, _out: &mut Vec<VoiceOut>) {
        self.air = [None; 2];
        self.t0 += n as f64 / self.rate;
    }
    fn quality(&self) -> ChannelQuality {
        ChannelQuality { sep: self.rx.quality(), phase_err_deg: None }
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        self.air = [None; 2];
        self.syms.clear();
        self.rx.push(iq, &mut self.syms);
        let mut vout = Vec::new();
        self.voice.push(&self.syms, self.t0, self.rate, &mut vout);
        for v in vout {
            if matches!(v.out, TrackerOut::Audio(..)) {
                let a = &mut self.air[v.slot as usize & 1];
                *a = Some((a.map_or(v.t, |a| a.0), v.t + VOICE_BURST_S));
            }
            out.push(VoiceOut { slot: v.slot, out: v.out });
        }
    }
    fn air(&self, slot: u8) -> AirInfo {
        AirInfo { talkgroup: self.voice.talkgroup(slot), unit_to_unit: self.voice.private(slot), nac: None, color_code: self.voice.color_code(slot), ran: None, air: self.air[slot as usize & 1] }
    }
    fn offset_hz(&self) -> Option<f32> {
        self.rx.offset_hz()
    }
}

/// NXDN: 4FSK at the channel's rate, the frame framer, one call at a time.
struct Nxdn {
    rx: C4fm,
    voice: Box<NxdnVoice>,
    syms: Vec<Symbol>,
    t0: f64,
    rate: f64,
    nxdn: Rate,
    /// The air with voice in the last push.
    air: Option<(f64, f64)>,
}

impl VoiceDecoder for Nxdn {
    fn kind(&self) -> VoiceKind {
        VoiceKind::Nxdn(self.nxdn)
    }
    fn skipped(&mut self, n: usize, _out: &mut Vec<VoiceOut>) {
        self.air = None;
        self.t0 += n as f64 / self.rate;
    }
    fn quality(&self) -> ChannelQuality {
        ChannelQuality { sep: self.rx.quality(), phase_err_deg: None }
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        self.air = None;
        self.syms.clear();
        self.rx.push(iq, &mut self.syms);
        let mut vout = Vec::new();
        self.voice.push(&self.syms, self.t0, self.rate, &mut vout);
        for v in vout {
            if matches!(v.out, TrackerOut::Audio(..)) {
                self.air = Some((self.air.map_or(v.t, |a| a.0), v.t + VCH_S));
            }
            out.push(VoiceOut { slot: 0, out: v.out });
        }
    }
    fn air(&self, slot: u8) -> AirInfo {
        if slot != 0 {
            return AirInfo::default();
        }
        AirInfo { talkgroup: self.voice.talkgroup(), unit_to_unit: self.voice.private(), nac: None, color_code: None, ran: self.voice.ran(), air: self.air }
    }
    fn offset_hz(&self) -> Option<f32> {
        self.rx.offset_hz()
    }
}

/// EDACS ProVoice: 9600 baud 2FSK, the frame framer, IMBE 7100.
struct ProVoice {
    pv: crate::edacs::ProVoice,
    /// Air time of the channel's first sample (the receiver counts samples from it).
    t0: f64,
    /// The air with voice in the last push.
    air: Option<(f64, f64)>,
    /// It sends no terminator: a transmission is over when its frames stop, as analog voice's is.
    ending: Ending,
}

impl VoiceDecoder for ProVoice {
    fn kind(&self) -> VoiceKind {
        VoiceKind::ProVoice
    }
    fn skipped(&mut self, n: usize, out: &mut Vec<VoiceOut>) {
        self.air = None;
        self.t0 += n as f64 / self.pv.rate();
        if self.ending.after(n, false) {
            out.push(VoiceOut { slot: 0, out: TrackerOut::Ended });
        }
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        self.air = None;
        let mut pv = Vec::new();
        self.pv.push(iq, self.t0, &mut pv);
        for o in pv {
            if matches!(o.out, TrackerOut::Audio(..)) {
                self.air = Some((self.air.map_or(o.t, |a| a.0), o.t + 0.02));
            }
            out.push(VoiceOut { slot: 0, out: o.out });
        }
        if self.ending.after(iq.len(), self.air.is_some()) {
            out.push(VoiceOut { slot: 0, out: TrackerOut::Ended });
        }
    }
    fn air(&self, slot: u8) -> AirInfo {
        if slot != 0 {
            return AirInfo::default();
        }
        AirInfo { air: self.air, ..Default::default() }
    }
    fn offset_hz(&self) -> Option<f32> {
        Some(self.pv.offset_hz())
    }
    /// (Its 2FSK receiver doesn't measure an eye opening.)
    fn quality(&self) -> ChannelQuality {
        ChannelQuality::default()
    }
}

/// TETRA: one carrier, its four slots ([`crate::tetra::voice`]).
struct Tetra {
    voice: crate::tetra::voice::Voice,
}

impl VoiceDecoder for Tetra {
    fn kind(&self) -> VoiceKind {
        VoiceKind::Tetra
    }
    fn skipped(&mut self, n: usize, _out: &mut Vec<VoiceOut>) {
        self.voice.skipped(n);
    }
    fn set_params(&mut self, p: &VoiceParams) {
        if p.tetra.is_some() {
            self.voice.cell = p.tetra;
        }
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        use crate::tetra::voice::Heard;
        let mut heard = Vec::new();
        self.voice.push(iq, &mut heard);
        out.extend(heard.into_iter().map(|h| match h {
            Heard::Marker(slot, marker) => VoiceOut { slot, out: TrackerOut::Marker(marker) },
            Heard::Audio(slot, audio, frame) => VoiceOut { slot, out: TrackerOut::Audio(audio, frame) },
            Heard::Ended(slot) => VoiceOut { slot, out: TrackerOut::Ended },
        }));
    }
    fn offset_hz(&self) -> Option<f32> {
        self.voice.downlink.offset_hz()
    }
    fn quality(&self) -> ChannelQuality {
        ChannelQuality { sep: None, phase_err_deg: self.voice.downlink.phase_error_deg() }
    }
}

enum Demod {
    Fm(Nbfm),
    Am(Am),
    /// Neither: its channel's audio was demodulated before it came ([`VoiceSpec::audio`]).
    Audio(AudioGate),
}

/// Analog FM or AM, squelched. (The unit IDs and tones in its audio are
/// found with the call's: [`super::inband`].)
struct Analog {
    kind: VoiceKind,
    demod: Demod,
    squelch: f32,
    subaudible: bool,
    carrier: bool,
    ending: Ending,
}

/// Analog voice and ProVoice have no terminator: a transmission is over once
/// no audio has come for a while after its audio ([`TrackerOut::Ended`]): analog,
/// [`super::record::TRANSMISSION_GAP_S`] after the squelch shut, the gap that tells
/// one from the next; ProVoice, [`super::frames::MAX_GAP_S`] after its frames
/// stopped, as until then they may come back on their beat, from a fade.
struct Ending {
    /// Samples at the channel's rate since the squelch shut, and the gap's.
    shut: usize,
    gap: usize,
    /// Audio since the last end.
    voiced: bool,
}

impl Ending {
    fn new(rate: f64, gap_s: f64) -> Ending {
        Ending { shut: 0, gap: (gap_s * rate) as usize, voiced: false }
    }

    /// `n` samples, with audio out of them or not: whether the transmission just ended.
    fn after(&mut self, n: usize, audio: bool) -> bool {
        if audio {
            (self.shut, self.voiced) = (0, true);
            return false;
        }
        self.shut += n;
        let ended = self.voiced && self.shut >= self.gap;
        self.voiced &= !ended;
        ended
    }
}

impl Analog {
    /// What a push came to: `n` samples in, `audio` (and `low`) out of them.
    fn heard(&mut self, n: usize, audio: Vec<f32>, low: Vec<f32>, out: &mut Vec<VoiceOut>) {
        let ended = self.ending.after(n, !audio.is_empty());
        let (tap, samples) = match &mut self.demod {
            Demod::Fm(fm) => (Tap::FmDiscriminator, fm.take_tapped()),
            Demod::Am(am) => (Tap::AmEnvelope, am.take_tapped()),
            Demod::Audio(_) => (Tap::FmDiscriminator, Vec::new()),
        };
        if !samples.is_empty() {
            out.push(VoiceOut { slot: 0, out: TrackerOut::Tap(TapPiece { tap, data: TapData::Pcm { rate: DISCRIMINATOR_RATE, samples }, notes: Vec::new() }) });
        }
        if !audio.is_empty() {
            out.push(VoiceOut { slot: 0, out: TrackerOut::AnalogAudio(audio) });
        }
        if !low.is_empty() {
            out.push(VoiceOut { slot: 0, out: TrackerOut::Subaudible(low) });
        }
        if ended {
            out.push(VoiceOut { slot: 0, out: TrackerOut::Ended });
        }
    }
}

impl VoiceDecoder for Analog {
    fn kind(&self) -> VoiceKind {
        self.kind
    }
    fn skipped(&mut self, n: usize, out: &mut Vec<VoiceOut>) {
        self.carrier = false;
        if self.ending.after(n, false) {
            out.push(VoiceOut { slot: 0, out: TrackerOut::Ended });
        }
    }
    fn push(&mut self, iq: &[Complex32], out: &mut Vec<VoiceOut>) {
        let mut audio = Vec::new();
        let mut low = Vec::new();
        self.carrier = match &mut self.demod {
            Demod::Fm(fm) => fm.push_low(iq, self.squelch, &mut audio, self.subaudible.then_some(&mut low)),
            Demod::Am(am) => am.push(iq, self.squelch, &mut audio),
            // (Given audio: push_audio.)
            Demod::Audio(_) => return,
        };
        self.heard(iq.len(), audio, low, out);
    }
    fn push_audio(&mut self, samples: &[f32], out: &mut Vec<VoiceOut>) {
        let Demod::Audio(gate) = &mut self.demod else { return };
        let mut audio = Vec::new();
        let mut low = Vec::new();
        self.carrier = gate.push(samples, self.squelch, &mut audio, self.subaudible.then_some(&mut low));
        self.heard(samples.len(), audio, low, out);
    }
    fn set_squelch(&mut self, open_power: f32) {
        self.squelch = open_power;
    }
    fn set_ignore(&mut self, ignore: &[(f64, f64)]) {
        if let Demod::Am(am) = &mut self.demod {
            am.set_ignore(ignore);
        }
    }
    fn carrier(&self) -> Option<bool> {
        Some(self.carrier)
    }
    fn delay_s(&self) -> f64 {
        match &self.demod {
            Demod::Fm(fm) => fm.delay_s(),
            Demod::Am(am) => am.delay_s(),
            Demod::Audio(gate) => gate.delay_s(),
        }
    }
    /// (Its demodulators don't measure the carrier's offset, or an eye opening.)
    fn offset_hz(&self) -> Option<f32> {
        None
    }
    fn quality(&self) -> ChannelQuality {
        ChannelQuality::default()
    }
}

/// A voice channel's outputs for slots no call is on, a pre-roll's worth,
/// each with the talkgroup the voice channel named for it then. A call put
/// on a slot later (the other TDMA slot of a channel already open) takes
/// the latest not named for another talkgroup, as a new channel's pre-roll
/// gives it its start: the control channel tells of a grant some time after
/// the voice began.
#[derive(Default)]
struct Unclaimed {
    outs: [VecDeque<(u64, Option<u32>, TrackerOut)>; SLOTS],
    /// TETRA: the usage marker each slot's audio was under before the first of them ([`TrackerOut::Marker`]).
    under: [Option<u8>; SLOTS],
    /// Channel samples decoded, and how many of them it keeps.
    pos: u64,
    keep: u64,
}

impl Unclaimed {
    fn new(keep: u64) -> Self {
        Unclaimed { keep, ..Default::default() }
    }

    /// `n` more channel samples decoded.
    fn advance(&mut self, n: usize) {
        self.pos += n as u64;
        for (outs, under) in self.outs.iter_mut().zip(&mut self.under) {
            while outs.front().is_some_and(|(at, _, _)| at + self.keep < self.pos) {
                if let Some((_, _, TrackerOut::Marker(m))) = outs.pop_front() {
                    *under = Some(m);
                }
            }
        }
    }

    /// `slot`'s call was given `o` (nothing is kept while it has one).
    fn given(&mut self, slot: usize, o: &TrackerOut) {
        if let TrackerOut::Marker(m) = o {
            self.under[slot % SLOTS] = Some(*m);
        }
    }

    /// `voice`'s output `o` on `slot`, which no call is on: named for the talkgroup its air gives.
    fn push(&mut self, voice: &dyn VoiceDecoder, slot: usize, o: TrackerOut) {
        if self.keep > 0 {
            let tg = voice.air(slot as u8).talkgroup;
            self.outs[slot % SLOTS].push_back((self.pos, tg, o));
        } else {
            self.given(slot, &o);
        }
    }

    /// What a call put on `slot` for `talkgroup` takes: the latest outputs
    /// named for it, or for none yet (a transmission joined late). None: the
    /// talkgroup the latest named (a tape's call, whose talkgroup it doesn't keep).
    /// First, the usage marker they begin under.
    fn claim(&mut self, slot: usize, talkgroup: Option<u32>) -> impl Iterator<Item = TrackerOut> {
        let outs = std::mem::take(&mut self.outs[slot % SLOTS]);
        let tg = talkgroup.or_else(|| outs.iter().rev().find_map(|(_, tg, _)| *tg));
        let n = outs.iter().rev().take_while(|(_, g, _)| g.is_none() || *g == tg).count();
        let skip = outs.len() - n;
        let under = self.under[slot % SLOTS];
        outs.iter().for_each(|(_, _, o)| self.given(slot, o));
        under.map(TrackerOut::Marker).into_iter().chain(outs.into_iter().skip(skip).map(|(_, _, o)| o))
    }
}

/// A voice channel's slots: the call on each (`T`, what it's known by), and what those with
/// none decoded ([`Unclaimed`]). The one way a decoder's outputs reach calls: live, and as a
/// channel tape replays.
pub struct Slots<T> {
    pub calls: [Option<T>; SLOTS],
    unclaimed: Unclaimed,
}

impl<T: Copy> Slots<T> {
    /// No call on any slot; what each decodes kept `keep` channel samples, for one put on it
    /// (0: none kept, a conventional channel).
    pub fn new(keep: u64) -> Self {
        Slots { calls: [None; SLOTS], unclaimed: Unclaimed::new(keep) }
    }

    /// `call` put on `slot`, granted for `talkgroup` (none: a tape's call, whose talkgroup it
    /// doesn't keep): what the slot already heard, for it ([`Unclaimed::claim`]).
    pub fn put(&mut self, slot: usize, call: T, talkgroup: Option<u32>) -> impl Iterator<Item = TrackerOut> {
        self.calls[slot % SLOTS] = Some(call);
        self.unclaimed.claim(slot, talkgroup)
    }

    /// `n` more channel samples decoded.
    pub fn advance(&mut self, n: usize) {
        self.unclaimed.advance(n);
    }

    /// `voice`'s output `o` on `slot`: the call on it, with it; none on it, kept for one put
    /// on it later.
    pub fn sort(&mut self, voice: &dyn VoiceDecoder, slot: usize, o: TrackerOut) -> Option<(T, TrackerOut)> {
        let slot = slot % SLOTS;
        match self.calls[slot] {
            Some(c) => {
                self.unclaimed.given(slot, &o);
                Some((c, o))
            }
            None => {
                self.unclaimed.push(voice, slot, o);
                None
            }
        }
    }
}

#[cfg(test)]
mod decoding_tests {
    use super::*;
    use crate::trunk::engine::SystemConfig;

    /// A call's in-band detectors are its channel's decoding's: the system's tone steadiness, and
    /// analog, unit IDs de-emphasised as the channel's audio is.
    #[test]
    fn a_calls_inband_spec_is_its_channels_decoding() {
        let sys = SystemConfig { tone_steady_db: 7.0, ..SystemConfig::conventional("feed") };
        let analog = AnalogTuning { deemph_tau_s: 530e-6, ..Default::default() };
        let d = sys.decoding(BankConfig::default(), analog, CodecTables::default());
        assert_eq!(d.inband(true, true), InBandSpec { units: Some(530e-6), subaudible: true, steady_db: 7.0 });
        assert_eq!(d.inband(false, false), InBandSpec { units: None, subaudible: false, steady_db: 7.0 });
    }
}

#[cfg(test)]
mod unclaimed_tests {
    use super::*;

    /// A decoder whose air names `tg` on every slot.
    struct Names(Option<u32>);

    impl VoiceDecoder for Names {
        fn kind(&self) -> VoiceKind {
            VoiceKind::Tdma
        }
        fn push(&mut self, _iq: &[Complex32], _out: &mut Vec<VoiceOut>) {}
        fn skipped(&mut self, _n: usize, _out: &mut Vec<VoiceOut>) {}
        fn offset_hz(&self) -> Option<f32> {
            None
        }
        fn quality(&self) -> ChannelQuality {
            ChannelQuality::default()
        }
        fn air(&self, _slot: u8) -> AirInfo {
            AirInfo { talkgroup: self.0, ..Default::default() }
        }
    }

    /// A call put on a slot later takes what the slot heard of it: the
    /// latest outputs not named for another talkgroup, a pre-roll's worth.
    #[test]
    fn a_slot_keeps_what_it_heard_for_a_call_put_on_it() {
        let info = |source: u32| TrackerOut::Info { source: Some(source), flags: crate::trunk::calls::Flags::default() };
        let mut u = Unclaimed::new(100);
        u.push(&Names(Some(7)), 1, info(1));
        u.advance(50);
        u.push(&Names(Some(9)), 1, info(2));
        u.push(&Names(None), 1, info(3));
        u.push(&Names(Some(9)), 1, info(4));
        u.push(&Names(Some(9)), 0, info(9));
        assert_eq!(u.claim(1, Some(9)).collect::<Vec<_>>(), [info(2), info(3), info(4)], "not the other talkgroup's, nor the other slot's");
        assert_eq!(u.claim(1, Some(9)).count(), 0, "taken once");
        u.push(&Names(None), 1, info(5));
        u.advance(101);
        u.push(&Names(None), 1, info(6));
        assert_eq!(u.claim(1, Some(9)).collect::<Vec<_>>(), [info(6)], "a pre-roll's worth");
        let mut off = Unclaimed::new(0);
        off.push(&Names(None), 0, info(1));
        assert_eq!(off.claim(0, Some(9)).count(), 0, "no pre-roll: nothing kept");
        // A tape's call, its talkgroup not kept: the latest named, or all when none is.
        let mut t = Unclaimed::new(100);
        t.push(&Names(Some(7)), 0, info(1));
        t.push(&Names(None), 0, info(2));
        t.push(&Names(Some(9)), 0, info(3));
        t.push(&Names(None), 0, info(4));
        assert_eq!(t.claim(0, None).collect::<Vec<_>>(), [info(2), info(3), info(4)], "the latest talkgroup's run");
        t.push(&Names(None), 0, info(5));
        t.push(&Names(None), 0, info(6));
        assert_eq!(t.claim(0, None).collect::<Vec<_>>(), [info(5), info(6)], "none named: all");
    }

    /// A slot's outputs go to the call on it; a slot with none keeps them, and the call put on
    /// it takes them first.
    #[test]
    fn a_slots_outputs_go_to_its_call_or_wait_for_one() {
        let info = |source: u32| TrackerOut::Info { source: Some(source), flags: crate::trunk::calls::Flags::default() };
        let mut s: Slots<u8> = Slots::new(100);
        assert!(s.put(0, 1, Some(9)).next().is_none());
        assert_eq!(s.sort(&Names(Some(9)), 0, info(1)), Some((1, info(1))));
        assert_eq!(s.sort(&Names(Some(9)), SLOTS + 1, info(2)), None, "slot 1 (counted on past the last): none on it");
        assert_eq!(s.put(1, 2, Some(9)).collect::<Vec<_>>(), [info(2)]);
        assert_eq!(s.sort(&Names(Some(9)), 1, info(3)), Some((2, info(3))));
    }

    /// TETRA: a call put on a slot is told first the usage marker what it takes begins under, whether that was said to
    /// the slot's last call, or longer ago than is kept.
    #[test]
    fn a_call_put_on_a_slot_knows_its_usage_marker() {
        let info = |source: u32| TrackerOut::Info { source: Some(source), flags: crate::trunk::calls::Flags::default() };
        let mut s: Slots<u8> = Slots::new(100);
        assert_eq!(s.sort(&Names(None), 1, TrackerOut::Marker(7)), None);
        s.advance(101);
        s.sort(&Names(None), 1, info(1));
        s.sort(&Names(None), 1, TrackerOut::Marker(8));
        assert_eq!(s.put(1, 1, Some(9)).collect::<Vec<_>>(), [TrackerOut::Marker(7), info(1), TrackerOut::Marker(8)]);
        assert_eq!(s.put(1, 2, Some(9)).collect::<Vec<_>>(), [TrackerOut::Marker(8)], "as the last was told");
        s.sort(&Names(None), 1, TrackerOut::Marker(9));
        assert_eq!(s.put(1, 3, Some(9)).collect::<Vec<_>>(), [TrackerOut::Marker(9)]);
        assert_eq!(s.put(0, 4, Some(9)).count(), 0, "another slot's");
    }
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    /// Each kind of voice has one name, the SDK's `VoiceMode`'s (what a call's JSON and a tap's chunks say), but `auto`, which is
    /// none until one is heard; a call's voice says the same.
    #[test]
    fn a_voice_is_named_by_its_mode() {
        for k in VoiceKind::ALL {
            assert_eq!(k.mode().map_or("auto", VoiceMode::name), k.name());
            assert_eq!(VoiceKind::from_name(k.name()), Some(k));
        }
        assert_eq!(VoiceKind::ALL.iter().filter_map(|k| k.mode()).count(), VoiceMode::ALL.len(), "every mode is some kind's");
        let call_voices = [super::super::calls::Voice::P25, super::super::calls::Voice::Fm, super::super::calls::Voice::Am, super::super::calls::Voice::ProVoice, super::super::calls::Voice::Nxdn(Rate::N96)];
        assert_eq!(call_voices.map(|v| v.mode().name()), ["p25", "fm", "am", "provoice", "nxdn96"]);
    }
}

#[cfg(test)]
mod ending_tests {
    use super::*;

    /// Analog: over once the squelch has been shut for the transmission gap
    /// after audio, once; a shorter drop (a flutter) isn't an end.
    #[test]
    fn analog_ends_when_the_squelch_stays_shut() {
        let mut e = Ending::new(1000.0, TRANSMISSION_GAP_S);
        assert!(!e.after(1000, false), "no audio yet");
        assert!(!e.after(100, true));
        assert!(!e.after(300, false), "0.3 s: a flutter");
        assert!(!e.after(100, true), "its audio again");
        assert!(!e.after(400, false));
        assert!(e.after(100, false), "0.5 s shut");
        assert!(!e.after(1000, false), "once");
    }
}

#[cfg(test)]
mod auto_tests {
    use super::*;
    use crate::trunk::frames::{Codec, VoiceFrame};
    use trunk_recorder_plugin::FrameKind;

    /// A receiver that, on its first push, puts out `frames` frames of voice and `checked` checked messages.
    struct Stub {
        kind: VoiceKind,
        frames: usize,
        checked: usize,
        air: Option<(f64, f64)>,
        pushes: usize,
    }

    impl VoiceDecoder for Stub {
        fn kind(&self) -> VoiceKind {
            self.kind
        }
        fn skipped(&mut self, _n: usize, _out: &mut Vec<VoiceOut>) {}
        fn push(&mut self, _: &[Complex32], out: &mut Vec<VoiceOut>) {
            self.pushes += 1;
            if self.pushes == 1 {
                let frame = VoiceFrame { codec: Codec::Imbe, bits: Vec::new(), e0: 0, errs: 0, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
                out.extend((0..self.frames).map(|_| VoiceOut { slot: 0, out: TrackerOut::Audio(Vec::new(), frame.clone()) }));
                out.extend((0..self.checked).map(|_| VoiceOut { slot: 0, out: TrackerOut::Cipher(CipherId { algid: 0x80, keyid: 1 }) }));
                self.air = Some((10.0, 10.18));
            } else if self.pushes == 2 {
                self.air = Some((10.18, 10.36));
            }
        }
        fn air(&self, _: u8) -> AirInfo {
            AirInfo { air: self.air, ..Default::default() }
        }
        fn offset_hz(&self) -> Option<f32> {
            None
        }
        fn quality(&self) -> ChannelQuality {
            ChannelQuality::default()
        }
    }

    /// An auto decoder whose P25 receiver puts out `frames` and `checked` at its first push, the others nothing.
    fn auto(frames: usize, checked: usize) -> Auto {
        let stub = |kind: VoiceKind| -> Box<dyn VoiceDecoder> { Box::new(Stub { kind, frames: if kind == VoiceKind::Fdma { frames } else { 0 }, checked: if kind == VoiceKind::Fdma { checked } else { 0 }, air: None, pushes: 0 }) };
        Auto::of(VoiceKind::Auto.receivers().iter().map(|&k| Candidate { rx: stub(k), held: Vec::new(), first_air: [None; 2] }).collect(), 8000.0)
    }

    /// Push `secs` of channel (in 0.1 s blocks), then close it: what it settled on.
    fn settles(mut a: Auto, secs: f64, close: bool) -> Option<VoiceKind> {
        let block = vec![Complex32::default(); 800];
        let mut out = Vec::new();
        for _ in 0..(secs * 10.0) as usize {
            a.push(&block, &mut out);
        }
        if close {
            a.flush(&mut out);
        }
        a.resolved()
    }

    #[test]
    fn a_digital_receiver_needs_more_than_one_checked_message() {
        // Two LDUs' frames, or two messages, or one message and some voice: digital, at once.
        for (frames, checked) in [(18, 0), (0, 2), (9, 1)] {
            assert_eq!(settles(auto(frames, checked), 0.1, false), Some(VoiceKind::Fdma), "{frames} frames and {checked} messages");
        }
        // One stray message isn't: analog, once its wait is over, not before.
        assert_eq!(settles(auto(0, 1), 1.0, false), None);
        assert_eq!(settles(auto(0, 1), Auto::DECIDE_S + 0.1, false), Some(VoiceKind::Analog));
        // A call the channel closes on has fewer frames, still enough at one LDU's, not at a message's.
        assert_eq!(settles(auto(10, 0), 0.1, true), Some(VoiceKind::Fdma));
        assert_eq!(settles(auto(0, 1), 0.1, true), Some(VoiceKind::Analog));
        assert_eq!(settles(auto(5, 0), 0.1, true), Some(VoiceKind::Analog));
    }

    #[test]
    fn the_settled_receivers_voice_is_the_calls_from_when_it_began() {
        // Settled a push after it first spoke: its air starts then, not at the push that settled it.
        let mut a = auto(9, 0);
        let (block, mut out) = (vec![Complex32::default(); 800], Vec::new());
        a.push(&block, &mut out);
        assert_eq!(a.resolved(), None);
        a.candidates[1].rx.push(&block, &mut Vec::new());
        a.candidates[1].held.push(VoiceOut { slot: 0, out: TrackerOut::Cipher(CipherId { algid: 0x80, keyid: 1 }) });
        a.push(&block, &mut out);
        assert_eq!(a.resolved(), Some(VoiceKind::Fdma));
        assert_eq!(a.air(0).air.map(|(from, _)| from), Some(10.0));
        // For that push only: the next is the receiver's own.
        a.push(&block, &mut out);
        assert_eq!(a.air(0).air.map(|(from, _)| from), Some(10.18));
    }

    #[test]
    fn it_reports_what_it_is_now() {
        let mut a = auto(18, 0);
        assert_eq!((a.kind(), a.resolved()), (VoiceKind::Auto, None));
        a.push(&vec![Complex32::default(); 800], &mut Vec::new());
        assert_eq!((a.kind(), a.resolved()), (VoiceKind::Auto, Some(VoiceKind::Fdma)));
    }
}

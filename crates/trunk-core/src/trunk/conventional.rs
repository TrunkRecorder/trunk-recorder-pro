//! Conventional channels (analog FM and AM, P25, DMR, NXDN): energy-detected,
//! so an idle channel costs almost nothing.
//!
//! ```text
//! every block, per channel, from the channelizer's own spectrum (no head):
//!   band power (±5 kHz) vs the local noise floor → SNR (dB)
//!   (AM: also its carrier's line, the strongest bin pair, against where
//!    noise alone puts it — ~9 dB more sensitive, as the carrier is one
//!    line — leaving out the steady lines of spurs; whichever reads higher)
//! SNR ≥ squelch → open a head with pre-roll (the air from before detection)
//!   → channel filter / carrier meter (±5.5 kHz: confirms the carrier, so FFT
//!     leakage from a strong neighbour doesn't make a call)
//!   → FM demod → 8 kHz audio            (fm; unit IDs from MDC1200 /
//!                                        FleetSync bursts in it, the CTCSS
//!                                        tone / DCS code from below it)
//!   → AM demod → 8 kHz audio            (am: airband)
//!   → receiver bank → voice tracker     (p25; talkgroup from link control)
//!   → 4FSK → DMR framer → both slots   (dmr; a call on each slot, talkgroup
//!                                        from link control)
//!   → 4FSK → NXDN framer               (nxdn48 / nxdn96; group and unit
//!                                        from VCALL, the RAN from the SACCH)
//! a call starts with the first audio (or P25 link control), ends when there
//! has been none for the call timeout; the head closes once the carrier has
//! been gone for CLOSE_HANG_S with no call.
//! ```
//!
//! A row with no frequency is a stream's (an internet feed: someone else's
//! receiver, demodulated already), heard on a source of audio
//! ([`crate::dsp::audio_in`]) as a frequency is on a radio: its audio's level
//! against its quiet floor stands in for band power against the noise, its
//! recent audio is the pre-roll, and its receiver is FM's or AM's with the
//! demodulator left out (the squelch gate, the voice high-pass, the tones).
//! Everything after that is the same.
//!
//! Several rows on one frequency are one channel, each row with its own
//! access code ([`Access`]: a CTCSS tone or DCS code, a P25 NAC / talkgroup,
//! a DMR colour code / slot / talkgroup, an NXDN RAN / talkgroup), at most
//! one with none. Each transmission goes to the row whose code it carries
//! (the most specific), else to the row with none, else isn't recorded:
//! - FM: held until its tone is known. A frequency whose only row has no
//!   tone isn't held.
//! - P25: every frame carries the NAC, link control the talkgroup, so
//!   nothing is held.
//! - DMR: per slot. NXDN: by RAN and / or group.
//!
//! A call is filed under the row's talkgroup if it gives one, else the
//! talkgroup the air named, else the row's default (the frequency in kHz).
//! The air's talkgroup is kept beside it ([`Call::talkgroup_ota`]):
//! conventional radios mostly send one that says little, often 1, so a row
//! can file it under a number of its own.
//!
//! A detection the carrier meter doesn't confirm raises that channel's open
//! threshold to just above what triggered it, until the band quietens again,
//! so a neighbour's leakage doesn't reopen the head every block.
//!
//! The noise floor is its source's ([`NoiseFloor`]).

use std::sync::Arc;


use super::calls::{Call, CallConfig, CallEnd, CallEvent, CallIds, CallManager, CallSource, CarriesOn, Flags, Policy, Voice};
use super::engine::{Event, LiveAudio, Pins, SourceConfig, SystemConfig, Tuning};
use super::record::RecordedOn;
use super::recorded::Recorded;
use super::tally::{CopyTally, FrameCount};
use super::tape::{Tapes, VoiceTape};
use super::taps::{OnAir, Streams};
use super::voice::CipherId;
use super::talkgroups::{Talkgroup, Talkgroups};
use super::voice::TrackerOut;
use super::voice::{self, Decoding, VoiceDecoder, VoiceKind, VoiceOut, VoiceParams, VoiceSpec};
use super::frames::{after_fade, VoiceFrame};
use super::auto_squelch::AutoSquelch;
use crate::dsp::am;
use crate::dsp::content;
use crate::dsp::fm::{self, ChannelFilter};
use crate::dsp::inband::pattern::PatternKind;
use crate::dsp::inband::signal::matching;
use crate::dsp::inband::subaudible::{Tone, ToneDetector};
use crate::dsp::audio_in::Stereo;
use crate::dsp::{AnalogTuning, Front, HeadId, NoiseFloor, Samples};
use crate::nxdn::Rate;
use crate::alias::Alias;
use crate::p25::crypt::Keyring;
use crate::position::Position;
use crate::p25::diversity::BankConfig;

/// Half-width of the band the detector sums, Hz (a 12.5 kHz channel's signal).
const DETECT_HALF_BW: f64 = 5000.0;
/// Band power smoothing, s.
const DETECT_TAU_S: f64 = 0.02;
/// Carrier-meter threshold below the open threshold (hysteresis), dB.
const CLOSE_BELOW_DB: f64 = 3.0;
/// After a detection the carrier meter didn't confirm, reopen only this far
/// above the level that caused it, dB.
const FALSE_OPEN_RAISE_DB: f64 = 3.0;
/// A head with no call closes once the carrier has been gone this long, s.
const CLOSE_HANG_S: f64 = 0.5;
/// A held transmission with no tone yet goes to the row without one after this, s.
const TONE_WAIT_S: f64 = 1.0;

/// A conventional channel's mode: the decoder it opens ([`ConvMode::kind`]), from which every question
/// of what a row of it can say is answered (the predicates below; Setup asks them through trunk-web).
/// The config and channel files name it as [`ConvMode::as_str`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConvMode {
    /// Analog FM (12.5 kHz, or 25 kHz wide).
    #[default]
    Fm,
    /// Analog AM (airband).
    Am,
    /// P25 Phase 1 (C4FM or CQPSK).
    P25,
    /// DMR (Tier II): each of the two slots records its own calls.
    Dmr,
    /// NXDN at either rate.
    Nxdn(Rate),
    /// Any of the above but AM: every receiver listens until one hears its protocol
    /// ([`VoiceKind::Auto`]); the call is the one it settled on. For a channel that may carry
    /// analog and digital both, FRS and GMRS's, say.
    Auto,
}

impl ConvMode {
    /// Every mode, in the order Setup lists them.
    pub const ALL: [ConvMode; 7] = [ConvMode::Fm, ConvMode::Am, ConvMode::P25, ConvMode::Dmr, ConvMode::Nxdn(Rate::N48), ConvMode::Nxdn(Rate::N96), ConvMode::Auto];

    /// What a call on a channel of this mode is on: slot `slot` (DMR), its colour code once heard.
    /// None for auto, which is nothing in particular until a channel settles ([`Chan::mode`]).
    fn voice(self, slot: u8, color_code: Option<u8>) -> Option<Voice> {
        Some(match self {
            ConvMode::Fm => Voice::Fm,
            ConvMode::Am => Voice::Am,
            ConvMode::P25 => Voice::P25,
            ConvMode::Dmr => Voice::Dmr { slot, color_code },
            ConvMode::Nxdn(r) => Voice::Nxdn(r),
            ConvMode::Auto => return None,
        })
    }

    /// As the config and a channel file name it.
    pub fn as_str(self) -> &'static str {
        match self {
            ConvMode::Fm => "fm",
            ConvMode::Am => "am",
            ConvMode::P25 => "p25",
            ConvMode::Dmr => "dmr",
            ConvMode::Nxdn(r) => r.name(),
            ConvMode::Auto => "auto",
        }
    }

    /// The mode [`ConvMode::as_str`] names, in any case; empty is the default (FM).
    pub fn parse(text: &str) -> Option<ConvMode> {
        if text.trim().is_empty() {
            return Some(ConvMode::default());
        }
        Self::ALL.into_iter().find(|m| m.as_str().eq_ignore_ascii_case(text.trim()))
    }

    /// Every mode's name, for a message ("fm, am, … or auto").
    pub fn names() -> String {
        let names = Self::ALL.map(Self::as_str);
        format!("{} or {}", names[..names.len() - 1].join(", "), names[names.len() - 1])
    }

    /// As a message names it ("AM channels carry no tone or code").
    pub fn name(self) -> &'static str {
        match self {
            ConvMode::Fm => "FM",
            ConvMode::Am => "AM",
            ConvMode::P25 => "P25",
            ConvMode::Dmr => "DMR",
            ConvMode::Nxdn(_) => "NXDN",
            ConvMode::Auto => "auto",
        }
    }

    /// The decoder a channel of this mode opens with.
    pub fn kind(self) -> VoiceKind {
        match self {
            ConvMode::Fm => VoiceKind::Analog,
            ConvMode::Am => VoiceKind::Am,
            ConvMode::P25 => VoiceKind::Fdma,
            ConvMode::Dmr => VoiceKind::Dmr,
            ConvMode::Nxdn(r) => VoiceKind::Nxdn(r),
            ConvMode::Auto => VoiceKind::Auto,
        }
    }

    /// The mode whose decoder is of `kind` (none: not a conventional kind).
    fn of(kind: VoiceKind) -> Option<ConvMode> {
        Self::ALL.into_iter().find(|m| m.kind() == kind)
    }

    /// The receivers its decoder runs ([`VoiceKind::receivers`]).
    fn receivers(self) -> &'static [VoiceKind] {
        self.kind().receivers()
    }

    /// Analog (FM or AM) and nothing else: demodulated as [`ConvChannel::analog`] says, metered by its receiver.
    pub fn analog(self) -> bool {
        self.receivers().iter().all(|k| k.analog())
    }

    /// Has an analog receiver: analog, or auto, which has one among others. [`ConvChannel::analog`]
    /// (bandwidth, de-emphasis, squelch timing) is its.
    pub fn has_analog_receiver(self) -> bool {
        self.receivers().iter().any(|k| k.analog())
    }

    /// Has an FM receiver, which hears a call's tone and unit IDs.
    pub fn has_fm(self) -> bool {
        self.receivers().contains(&VoiceKind::Analog)
    }

    /// What tells its rows on a frequency apart (none: AM has no code, and auto's receivers none in common).
    pub fn code_name(self) -> Option<&'static str> {
        match self {
            ConvMode::Fm => Some("tone"),
            ConvMode::P25 => Some("NAC or talkgroup"),
            ConvMode::Dmr => Some("colour code, slot or talkgroup"),
            ConvMode::Nxdn(_) => Some("RAN or talkgroup"),
            ConvMode::Am | ConvMode::Auto => None,
        }
    }

    /// Its rows can be told apart by a tone or code ([`ConvMode::code_name`]).
    pub fn takes_code(self) -> bool {
        self.code_name().is_some()
    }

    /// Every transmission names its talkgroup, which a row can match: the digital modes.
    pub fn matches_talkgroup(self) -> bool {
        !self.has_analog_receiver()
    }

    /// A call's talkgroup may be the air's: the digital modes, and auto when it settles on one.
    pub fn air_names_talkgroup(self) -> bool {
        !self.analog()
    }

    /// Its calls are on one of two slots, which a row can pick: DMR's.
    pub fn slotted(self) -> bool {
        self.kind().slotted()
    }

    /// Trunk Recorder's talkgroup Mode for its calls: A (analog), D (digital), M (either).
    pub fn talkgroup_mode(self) -> &'static str {
        match (self.analog(), self.has_analog_receiver()) {
            (true, _) => "A",
            (false, false) => "D",
            (false, true) => "M",
        }
    }
}

serde_by_name!(ConvMode, as_str, parse, format!("mode: use {}", ConvMode::names()));

#[derive(Clone, Debug)]
pub struct ConvChannel {
    pub freq_hz: f64,
    pub mode: ConvMode,
    /// The talkgroup number calls are filed under, if the row gives one
    /// (None: the air's, else `default_talkgroup`).
    pub talkgroup: Option<u32>,
    /// What a call is filed under when neither the row nor the air names a
    /// talkgroup: [`ConvChannel::default_talkgroup_at`].
    pub default_talkgroup: u32,
    /// Name, description, tag, group for the call record.
    pub info: Option<Talkgroup>,
    /// Open threshold, dB above the noise floor (None: [`ConvConfig::squelch_db`]).
    pub squelch_db: Option<f64>,
    /// Learn the squelch from what the channel's openings carry ([`AutoSquelch`]: analog, speech or a
    /// steady sound; digital, decoded or not), `squelch_db` the lowest it goes. A frequency's rows learn
    /// only when all of them would.
    pub auto_squelch: bool,
    /// Record only transmissions carrying this code (None: any — or, beside
    /// rows with codes on the frequency, the rest).
    pub access: Option<Access>,
    /// The system it belongs to (its place in the engine's systems, a
    /// conventional one): its rules, its calls' [`Call::system`].
    pub system: usize,
    /// Analog: how it's demodulated (rows sharing a frequency share it).
    pub analog: AnalogTuning,
    /// Its calls' carrier offsets score its source's AutoTune (digital
    /// rows: a repeater output to trust, not radios on simplex).
    pub tune_ref: bool,
    /// The sources it may be received on. Rows sharing a frequency share them.
    pub pins: Pins,
    /// A stream's row (no frequency, [`ConvChannel::on_stream`]): which of its audio channels.
    pub stereo: Stereo,
    /// Its analog calls' steady noise is reduced by up to this, dB ([`Call::denoise_db`]; 0: not at all; None: as its system).
    pub denoise_db: Option<f32>,
}

/// How a row picks its transmissions out of a frequency's (the channel's
/// Code, Slot and Match TG columns).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// FM: a CTCSS tone or DCS code.
    Tone(Tone),
    /// P25: whichever of network access code and talkgroup are given.
    P25 { nac: Option<u16>, tg: Option<u32> },
    /// DMR: whichever of colour code, slot (1, 2) and talkgroup are given.
    Dmr { cc: Option<u8>, slot: Option<u8>, tg: Option<u32> },
    /// NXDN: whichever of RAN and group (or unit) are given.
    Nxdn { ran: Option<u8>, tg: Option<u32> },
}

impl Access {
    /// As a node health report gives a conventional channel's `access`:
    /// `CTCSS 151.4`, `DCS 023N`, `NAC 293`, `CC 1 TS 2`, `RAN 1`, with a
    /// talkgroup when the row records by one.
    pub fn report_label(&self) -> String {
        match *self {
            Access::Tone(Tone::Ctcss(_)) => format!("CTCSS {self}"),
            Access::Tone(Tone::Dcs(c, inv)) => format!("DCS {c:03}{}", if inv { 'I' } else { 'N' }),
            _ => self.to_string(),
        }
    }
}

impl std::fmt::Display for Access {
    /// `151.4`, `D023N` (Trunk Recorder's); `NAC 293 TG 1`; `CC 1 TS 2 TG 201`.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match *self {
            Access::Tone(t) => write!(f, "{t}"),
            Access::P25 { nac, tg } => {
                let parts: Vec<String> = [nac.map(|n| format!("NAC {n:03X}")), tg.map(|t| format!("TG {t}"))].into_iter().flatten().collect();
                write!(f, "{}", parts.join(" "))
            }
            Access::Dmr { cc, slot, tg } => {
                let parts: Vec<String> =
                    [cc.map(|c| format!("CC {c}")), slot.map(|s| format!("TS {s}")), tg.map(|t| format!("TG {t}"))].into_iter().flatten().collect();
                write!(f, "{}", parts.join(" "))
            }
            Access::Nxdn { ran, tg } => {
                let parts: Vec<String> = [ran.map(|r| format!("RAN {r}")), tg.map(|t| format!("TG {t}"))].into_iter().flatten().collect();
                write!(f, "{}", parts.join(" "))
            }
        }
    }
}

impl Access {
    /// A row's Code column (or the old Tone) as people write it, read for its mode:
    /// - FM: [`Tone::parse`] (`151.4 PL`, `023 DPL`, `D023N` …);
    /// - P25: `293`, `293 NAC`, `NAC 293`, `$293`, `0x293`; `F7E` / `F7F`
    ///   (a radio's "receive any") mean any; `NAC 293 TG 1`, `TG 1`;
    /// - DMR: `CC1`, `1`, RadioReference's `CC1 TS2 TG201` or
    ///   `CC 1 TG 201 SL 2` (its scan list is ignored), `Slot 2`;
    /// - NXDN: `RAN 5`, `5`, `RAN5 TG 201`.
    ///
    /// Empty, `0` and `S` (Trunk Recorder's search): any.
    pub fn parse(mode: ConvMode, text: &str) -> Result<Option<Access>, String> {
        let up = text.trim().to_uppercase();
        if mode == ConvMode::Fm {
            return Ok(Tone::parse(text)?.map(Access::Tone));
        }
        if ["", "0", "S", "ANY", "NONE", "SEARCH"].contains(&up.as_str()) {
            return Ok(None);
        }
        if !mode.takes_code() {
            return Err(format!("\"{}\": {} channels carry no tone or code — leave it empty", text.trim(), mode.name()));
        }
        if mode == ConvMode::P25 {
            let bad = || format!("\"{}\" isn't a NAC (up to 3 hex digits, like 293) or talkgroup (TG 1)", text.trim());
            // The NAC (hex) before TG, the talkgroup (decimal) after it.
            let up = up.replace([',', ':', '='], " ");
            let (front, tg) = match up.find("TG") {
                Some(i) => {
                    let t = up[i + 2..].trim();
                    (&up[..i], Some(t.parse::<u32>().ok().filter(|&t| t > 0 && t < 1 << 16).ok_or_else(|| format!("TG {t}: not a P25 talkgroup (1–65535)"))?))
                }
                None => (&up[..], None),
            };
            let body: String = front.split_whitespace().filter(|w| *w != "NAC").collect();
            let body = body.trim_start_matches('$');
            let body = body.strip_prefix("0X").unwrap_or(body);
            let nac = match body {
                "" if tg.is_some() => None,
                _ if body.is_empty() || body.len() > 3 => return Err(bad()),
                _ => crate::p25::nac_named(u16::from_str_radix(body, 16).map_err(|_| bad())?),
            };
            return Ok((nac.is_some() || tg.is_some()).then_some(Access::P25 { nac, tg }));
        }
        let nxdn = matches!(mode, ConvMode::Nxdn(_));
        let bad = || {
            if nxdn {
                format!("\"{}\" isn't an NXDN RAN (RAN 5) or talkgroup (TG 201)", text.trim())
            } else {
                format!("\"{}\" isn't a DMR colour code (CC1), slot (TS2) or talkgroup (TG201)", text.trim())
            }
        };
        // Letters and digits apart: CC1 → CC 1.
        let mut spaced = String::new();
        for c in up.chars() {
            if spaced.chars().last().is_some_and(|l| l.is_ascii_digit() != c.is_ascii_digit() && l != ' ') && c != ' ' {
                spaced.push(' ');
            }
            spaced.push(if c == ',' || c == ':' || c == '=' { ' ' } else { c });
        }
        let words: Vec<&str> = spaced.split_whitespace().collect();
        let (mut cc, mut slot, mut tg, mut ran) = (None, None, None, None);
        let mut i = 0;
        while i < words.len() {
            let (key, val) = match words[i].parse::<u32>() {
                Ok(v) if i == 0 => (if nxdn { "RAN" } else { "CC" }, Some(v)),
                _ => (words[i], words.get(i + 1).and_then(|w| w.parse::<u32>().ok())),
            };
            let v = val.ok_or_else(bad)?;
            i += if words[i].parse::<u32>().is_ok() { 1 } else { 2 };
            match key {
                "RAN" if nxdn => ran = Some(u8::try_from(v).ok().filter(|&r| r <= 63).ok_or_else(|| format!("RAN {v}: a RAN is 0–63"))?),
                "TG" if nxdn => tg = Some(v).filter(|&t| t > 0 && t < 1 << 16).map(Some).ok_or_else(|| format!("TG {v}: not an NXDN group (1–65535)"))?,
                _ if nxdn => return Err(bad()),
                "CC" | "COLOR" | "COLOUR" => cc = Some(u8::try_from(v).ok().filter(|&c| c <= 15).ok_or_else(|| format!("CC {v}: a colour code is 0–15"))?),
                "TS" | "SLOT" => slot = Some(u8::try_from(v).ok().filter(|s| (1..=2).contains(s)).ok_or_else(|| format!("TS {v}: the slot is 1 or 2"))?),
                "TG" => tg = Some(v).filter(|&t| t > 0 && t < 1 << 24).map(Some).ok_or_else(|| format!("TG {v}: not a DMR talkgroup"))?,
                "SL" => {}
                _ => return Err(bad()),
            }
        }
        if nxdn {
            // RAN 0 means "any" to a receiver (TS 1-A table 6.3-3).
            let ran = ran.filter(|&r| r != 0);
            return Ok((ran.is_some() || tg.is_some()).then_some(Access::Nxdn { ran, tg }));
        }
        Ok((cc.is_some() || slot.is_some() || tg.is_some()).then_some(Access::Dmr { cc, slot, tg }))
    }

    /// A row's Code, Slot and Match TG together. `code` may name the slot
    /// or talkgroup too (RadioReference's `CC1 TS2 TG201`), if it agrees.
    pub fn join(mode: ConvMode, code: &str, slot: Option<u8>, tg: Option<u32>) -> Result<Option<Access>, String> {
        let a = Self::parse(mode, code)?;
        if slot.is_none() && tg.is_none() {
            return Ok(a);
        }
        let (_, s, t) = a.map_or((String::new(), None, None), Access::parts);
        if slot.zip(s).is_some_and(|(a, b)| a != b) || tg.zip(t).is_some_and(|(a, b)| a != b) {
            return Err(format!("\"{}\" names another slot or talkgroup than its own columns", code.trim()));
        }
        let (slot, tg) = (slot.or(s), tg.or(t));
        if slot.is_some() && !mode.slotted() {
            return Err(format!("Slot {}: only DMR has slots — leave it empty", slot.unwrap()));
        }
        if slot.is_some_and(|s| !(1..=2).contains(&s)) {
            return Err(format!("Slot {}: the slot is 1 or 2", slot.unwrap()));
        }
        if tg.is_some() && !mode.matches_talkgroup() {
            return Err(format!("Match TG {}: {} names no talkgroup — leave it empty", tg.unwrap(), mode.name()));
        }
        let max = if mode == ConvMode::Dmr { 1 << 24 } else { 1 << 16 };
        if tg.is_some_and(|t| t == 0 || t >= max) {
            return Err(format!("Match TG {}: not a talkgroup (1–{})", tg.unwrap(), max - 1));
        }
        Ok(Some(match (mode, a) {
            (ConvMode::P25, a) => Access::P25 { nac: match a { Some(Access::P25 { nac, .. }) => nac, _ => None }, tg },
            (ConvMode::Dmr, a) => Access::Dmr { cc: match a { Some(Access::Dmr { cc, .. }) => cc, _ => None }, slot, tg },
            (_, a) => Access::Nxdn { ran: match a { Some(Access::Nxdn { ran, .. }) => ran, _ => None }, tg },
        }))
    }

    /// The other way: (Code, Slot, Match TG), the code bare (`151.4`,
    /// `293` for a NAC, `1` for a colour code, `5` for a RAN).
    pub fn parts(self) -> (String, Option<u8>, Option<u32>) {
        let bare = |v: Option<u32>| v.map_or(String::new(), |v| v.to_string());
        match self {
            Access::Tone(t) => (t.to_string(), None, None),
            Access::P25 { nac, tg } => (nac.map_or(String::new(), |n| format!("{n:03X}")), None, tg),
            Access::Dmr { cc, slot, tg } => (bare(cc.map(u32::from)), slot, tg),
            Access::Nxdn { ran, tg } => (bare(ran.map(u32::from)), None, tg),
        }
    }

    /// Two rows can't tell these apart.
    pub fn same(self, other: Access) -> bool {
        match (self, other) {
            (Access::Tone(a), Access::Tone(b)) => a.matches(b),
            _ => self == other,
        }
    }

    /// How much of a transmission this names (the most specific row wins).
    fn fields(self) -> usize {
        match self {
            Access::Dmr { cc, slot, tg } => cc.is_some() as usize + slot.is_some() as usize + tg.is_some() as usize,
            Access::Nxdn { ran, tg } => ran.is_some() as usize + tg.is_some() as usize,
            Access::P25 { nac, tg } => nac.is_some() as usize + tg.is_some() as usize,
            Access::Tone(_) => 1,
        }
    }

    /// Whether a digital transmission (on `slot` 0 / 1) satisfies it; what
    /// isn't known yet doesn't.
    fn admits(self, nac: Option<u16>, slot: usize, cc: Option<u8>, tg: Option<u32>, ran: Option<u8>) -> bool {
        match self {
            Access::Tone(_) => false,
            Access::P25 { nac: n, tg: t } => n.is_none_or(|n| nac == Some(n)) && t.is_none_or(|t| tg == Some(t)),
            Access::Dmr { cc: c, slot: s, tg: t } => {
                c.is_none_or(|c| cc == Some(c)) && s.is_none_or(|s| s as usize == slot + 1) && t.is_none_or(|t| tg == Some(t))
            }
            Access::Nxdn { ran: r, tg: t } => r.is_none_or(|r| ran == Some(r)) && t.is_none_or(|t| tg == Some(t)),
        }
    }
}

impl ConvChannel {
    /// A channel with no talkgroup of its own: filed under the air's, else
    /// the frequency in kHz (154.430 MHz → 154430), stable however the list
    /// is ordered.
    pub fn new(freq_hz: f64, mode: ConvMode) -> Self {
        let analog = if mode == ConvMode::Am { AnalogTuning::am(freq_hz) } else { AnalogTuning::default() };
        let default_talkgroup = Self::default_talkgroup(freq_hz);
        ConvChannel { freq_hz, mode, talkgroup: None, default_talkgroup, info: None, squelch_db: None, auto_squelch: true, access: None, system: 0, analog, tune_ref: false, pins: Pins::any(), stereo: Stereo::Mix, denoise_db: None }
    }

    /// A row with no frequency: a stream's, heard on a source of audio ([`SourceConfig::audio`]).
    pub fn on_stream(&self) -> bool {
        self.freq_hz <= 0.0
    }

    /// Whether `source` can hear it: a radio whose band (tuned to `center_hz`) reaches its
    /// frequency, or a source of audio, for a row with none.
    pub fn heard_on(&self, source: &SourceConfig) -> bool {
        match self.on_stream() {
            true => source.audio,
            false => source.reaches(self.freq_hz),
        }
    }

    /// Whether it and `other` are one channel: on one frequency, or the same audio of a stream.
    fn shares(&self, other: &ConvChannel) -> bool {
        self.same_place(other) && (!self.on_stream() || self.pins == other.pins)
    }

    /// Whether it and `other` are in one place, the sources aside: one frequency, or a stream's
    /// same side (rows on one stream share one when they're on the same sources too: [`ConvChannel::shares`]).
    pub fn same_place(&self, other: &ConvChannel) -> bool {
        match (self.on_stream(), other.on_stream()) {
            (false, false) => (self.freq_hz - other.freq_hz).abs() < 1.0,
            (true, true) => self.stereo == other.stereo,
            _ => false,
        }
    }

    /// Where it is, as a message says: "154.43000 MHz", "a stream", "a stream's left channel".
    pub fn place(&self) -> String {
        match (self.on_stream(), self.stereo) {
            (false, _) => crate::mhz(self.freq_hz),
            (true, Stereo::Mix) => "on a stream".into(),
            (true, side) => format!("on a stream's {} channel", side.as_str()),
        }
    }

    /// Its names, when the number they go with is known before a call is
    /// heard: its TG Number, or an analog row's default (the air names
    /// none). None when the number comes from the air, or it has no names.
    pub fn names_ahead(&self) -> Option<&Talkgroup> {
        let known = self.talkgroup.is_some() || !self.mode.air_names_talkgroup();
        self.info.as_ref().filter(|_| known)
    }

    pub fn default_talkgroup(freq_hz: f64) -> u32 {
        (freq_hz / 1000.0).round() as u32
    }

    /// The default for the `k`th row on a frequency (from 0): the frequency
    /// in kHz, then that with a digit added (154325, 1543251, 1543252 …).
    pub fn default_talkgroup_at(freq_hz: f64, k: usize) -> u32 {
        let khz = Self::default_talkgroup(freq_hz);
        if k == 0 { khz } else { khz.saturating_mul(10).saturating_add(k as u32) }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ConvConfig {
    /// Default open threshold, dB above the noise floor.
    pub squelch_db: f64,
    /// Air replayed from before detection, s (capped by the engine's history).
    pub preroll_s: f64,
}

impl Default for ConvConfig {
    fn default() -> Self {
        ConvConfig { squelch_db: 8.0, preroll_s: 0.3 }
    }
}


/// What the conventional channels did: the engine's events as they are,
/// and what the engine itself acts on.
pub enum ConvOut {
    /// A call started or changed.
    Call(CallEvent),
    /// Its audio, a radio's position, a transmission no row took ([`Event::ConvSkipped`]).
    Event(Event),
    /// A call is over: the engine saves it. `recorder_num`: the index of the
    /// channel (frequency) it came on.
    /// `tune_source`: its frequency scores this source's AutoTune ([`ConvChannel::tune_ref`]).
    End { call: Call, rec: Recorded, on: RecordedOn, tune_ref: bool },
    /// A radio's talker alias, heard on a P25 channel of system `.0` ([`Call::system`]).
    Alias(u16, Alias),
    /// A key of system `.0` that decrypts its voice to noise.
    WrongKey(u16, CipherId),
    /// Tone patterns a call's tones made, each with who sent it
    /// ([`super::inband::News::patterns`]): the engine names them by the system's signals.
    Patterns { call: Call, heard: Vec<(crate::dsp::inband::pattern::Pattern, u32)>, decrypted: bool, now_s: f64 },
}

/// A conventional channel as [`CallManager::admit`] sees it: always open, so
/// a call it admits is recorded (there's no recorder to take, or give back).
struct Channel;

impl super::calls::RecorderHost for Channel {
    fn record(&mut self, _call: &Call) -> Result<(), super::calls::NotRecorded> {
        Ok(())
    }
    fn release(&mut self, _call: &Call) {}
}

/// What a conventional call carried, as a row's code would say it: the
/// CTCSS / DCS heard ("" for none), the NAC and talkgroup, the DMR colour
/// code, slot and talkgroup, the NXDN RAN and talkgroup (the air's, not
/// the one it was filed under) — for finding a frequency's codes. None for
/// a trunked call.
pub fn heard_code(call: &Call) -> Option<String> {
    if call.site.is_some() {
        return None;
    }
    match call.voice {
        Voice::Fm | Voice::Am => Some(call.tone.map_or(String::new(), |h| h.tone.to_string())),
        // (RAN 0 is "any": a row can't ask for it.)
        Voice::Nxdn(_) => Some(Access::Nxdn { ran: call.ran.filter(|&r| r != 0), tg: call.talkgroup_ota }.to_string()),
        Voice::Dmr { slot, color_code: cc @ Some(_) } => Some(Access::Dmr { cc, slot: Some(slot + 1), tg: call.talkgroup_ota }.to_string()),
        _ => call.nac.map(|n| Access::P25 { nac: Some(n), tg: call.talkgroup_ota }.to_string()),
    }
}

/// What one slot of an open channel heard in one run (FM and P25: slot 0 only).
#[derive(Default)]
struct Heard {
    audio: Vec<f32>,
    /// FM: `audio` before the voice high-pass (for the tone detector).
    low: Vec<f32>,
    frames: Vec<VoiceFrame>,
    /// (source, emergency, encrypted) from link control.
    infos: Vec<(Option<u32>, Flags)>,
    /// The cipher the encryption sync named, if it did.
    cipher: Option<CipherId>,
    /// The tracker decrypted voice.
    decrypted: bool,
    /// Radios' GPS positions (sent with their voice, or as data).
    positions: Vec<Position>,
    /// Air time of the first voice frame, and the end of the last (digital).
    air: Option<(f64, f64)>,
    /// The talkgroup the air named, or (`unit_to_unit`) the radio called.
    tg: Option<u32>,
    unit_to_unit: bool,
    color_code: Option<u8>,
    /// NXDN: the RAN its SACCH carried.
    ran: Option<u8>,
    /// P25: the NAC its frames carried.
    nac: Option<u16>,
    /// The row it is for, on a frequency with codes.
    row: Option<usize>,
    /// The transmission's terminator came ([`TrackerOut::Ended`]).
    ended: bool,
    /// The voice was said to be clear ([`TrackerOut::Clear`]): after how many of `infos`.
    clear: Option<usize>,
    /// Voice frames that were filler ([`TrackerOut::Filler`]): how many, and how many `frames` had come when told.
    filler: Vec<(usize, usize)>,
}

impl Heard {
    /// Nothing heard: no voice, no link control, no position.
    fn is_empty(&self) -> bool {
        self.voiceless() && self.positions.is_empty()
    }

    /// No voice and no link control: no call of its own (a location report sent as data).
    fn voiceless(&self) -> bool {
        self.audio.is_empty() && self.infos.is_empty()
    }

    /// FM: take `other`'s audio and unit IDs after this one's.
    fn append(&mut self, other: &mut Heard) {
        self.audio.append(&mut other.audio);
        self.low.append(&mut other.low);
        self.infos.append(&mut other.infos);
        self.cipher = other.cipher.or(self.cipher);
        self.decrypted |= other.decrypted;
        self.positions.append(&mut other.positions);
    }
}

/// FM on a frequency with tones: the transmission being held.
#[derive(Default)]
struct Tx {
    tones: ToneDetector,
    /// What it brought before its row was known.
    held: Heard,
    secs: f64,
    /// Its row, once known (`Some(None)`: no row takes it).
    row: Option<Option<usize>>,
}

struct Live {
    call: Call,
    rec: Recorded,
    /// The row it is filed by.
    row: usize,
}

struct Open {
    /// What it received ([`super::engine::EngineConfig::tapes`]).
    tape: Option<VoiceTape>,
    /// Its head in the channelizer (a stream's channel has none: its audio is its source's).
    head: Option<HeadId>,
    /// Its decoder ([`super::voice`]: the same as trunked calls').
    voice: Box<dyn VoiceDecoder>,
    /// Digital: the carrier meter (FM: the decoder's squelch tells).
    meter: Option<ChannelFilter>,
    opened_s: f64,
    carrier_seen: bool,
    last_carrier_s: f64,
    /// The strongest it came in, dB over the noise floor (as the squelch measures it).
    peak_db: f64,
    /// Its calls judged ([`Self::end`]): how many were speech, how many one steady sound.
    judged: [u32; 2],
    /// The call on each slot (FM and P25: slot 0).
    live: [Option<Live>; 2],
    /// Kept open until then with no call on it: a transmission ended on its
    /// terminator, and the channel waits the call timeout for the next, as
    /// its call would have (a repeater's carrier drops between them).
    held_until_s: f64,
    tx: Option<Box<Tx>>,
    /// Per slot: a cipher heard ahead of any voice (a P25 HDU in a run of
    /// its own), for the voice that follows it.
    cipher_ahead: [Option<CipherId>; 2],
    /// Per slot: traffic no row takes ([`Conventional::collect`]), from then until a row takes
    /// some or the carrier drops. Off on its tape.
    refused: [bool; 2],
    /// Its signal taps' streams.
    streams: Streams,
    /// What it is decoded with: its calls' in-band detectors are of it ([`Decoding::inband`]).
    decoding: Decoding,
}

impl Open {
    /// A call of its judged as it ended ([`Conventional::end`]).
    fn judged(judged: &mut [u32; 2], speech: Option<bool>) {
        if let Some(speech) = speech {
            judged[usize::from(!speech)] += 1;
        }
    }

    /// Whether it carried speech: any of its calls did, else (one judged) none (None: none judged).
    fn speech(&self) -> Option<bool> {
        match self.judged {
            [0, 0] => None,
            [n, _] => Some(n > 0),
        }
    }

    /// What its taps' streams came to over `n` more samples (None: the channel is closing, and they end).
    fn tapped(&mut self, n: Option<usize>, now_s: f64, out: &mut Vec<ConvOut>) {
        let Open { streams, live, voice, .. } = self;
        let who = |slot: u8| {
            let call = live[slot as usize & 1].as_ref().map(|l| &l.call);
            OnAir {
                call_id: call.map(|c| c.id),
                talkgroup: call.map(|c| c.talkgroup).or_else(|| voice.air(slot & 1).talkgroup),
                unit: call.and_then(|c| c.talker()).map(|s| s.src).filter(|&u| u != 0),
                voice_mode: voice.resolved().and_then(VoiceKind::mode),
            }
        };
        let mut chunks = Vec::new();
        match n {
            Some(n) => streams.flush(n, who, &mut chunks),
            None => streams.close(who, &mut chunks),
        }
        out.extend(chunks.into_iter().map(|chunk| ConvOut::Event(Event::Tap { time_s: now_s, chunk })));
    }
}

/// A channel that closed: its tape to the host.
fn keep_tape(sink: &Tapes, o: &mut Open) {
    sink.keep(o.tape.take());
}

/// A conventional frequency as the dashboard shows it ([`Conventional::channels`]).
pub struct ConvNow<'a> {
    pub freq_hz: f64,
    /// A stream's channel (no frequency): which of its audio.
    pub pick: Option<Stereo>,
    pub system: usize,
    pub mode: ConvMode,
    /// The source it is received on (its position in the engine's sources).
    pub source: usize,
    /// Its rows' names (alpha tags), each once, in order.
    pub names: Vec<&'a str>,
    /// The code its rows record by, when every row has the same one
    /// ([`Access::report_label`]); None when they differ or have none.
    pub access: Option<String>,
    /// A signal is on it now.
    pub open: bool,
    /// What became of its transmissions.
    pub tally: &'a CopyTally,
    /// Calls in progress on it.
    pub calls: usize,
    /// While open: how far above the channel its carrier is, Hz, and how
    /// well its decoder hears it (digital modes).
    pub offset_hz: Option<f32>,
    pub quality: voice::ChannelQuality,
    /// Its open threshold now, dB over the noise floor, and whether it's learned ([`AutoSquelch`]).
    pub squelch_db: f64,
    pub squelch_auto: bool,
}

/// One frequency, and the rows on it (what they share is checked: [`Conventional::check`]).
struct Chan {
    freq_hz: f64,
    /// The mode it was given: [`Chan::mode`] says what it is now.
    chosen: ConvMode,
    /// The system its rows belong to ([`ConvChannel::system`]).
    system: usize,
    analog: AnalogTuning,
    shape: ChannelShape,
    /// The lowest open threshold any row sets (None: the default).
    squelch_db: Option<f64>,
    /// Every row on the frequency (the first: what a transmission no row names is filed under).
    rows: Vec<ConvChannel>,
    /// Transmissions wait for their tone.
    routed: bool,
    /// Per slot: the code last dropped, and when — reported once per call's
    /// worth (a pause shorter than the call timeout continues it), as a
    /// recorded call would be counted.
    skipped: [Option<(String, f64)>; 2],
    /// What became of its transmissions, since the start.
    tally: CopyTally,
    source: usize,
    /// Where it is placed in its source (`offset_hz`): AutoTune's
    /// correction is taken up between calls ([`Conventional::on_block`]).
    tuning: Tuning,
    /// Its calls score the source's AutoTune: a digital row asks it.
    tune_ref: bool,
    offset_hz: f64,
    /// A stream's channel: which of its audio (None: a frequency's).
    pick: Option<Stereo>,
    power: f64,
    /// AM: its carrier detector, and the spurs it has learned (as the open decoder last heard of them).
    watch: Option<am::LineWatch>,
    ignored: Vec<(f64, f64)>,
    /// The open threshold now, dB: the configured one ([`Chan::base_db`]), or as learned
    /// ([`Chan::auto`]), raised a while after a false open.
    bar_db: f64,
    raised: bool,
    /// Its squelch, learned ([`ConvChannel::auto_squelch`]).
    auto: Option<AutoSquelch>,
    open: Option<Open>,
    /// How many times it panicked and was closed (left off: it stays closed).
    resets: crate::panics::Resets,
}

impl Chan {
    /// Its mode: the one it was given, or for an auto channel the one its receiver has settled on
    /// (auto until then, when no call has begun).
    fn mode(&self) -> ConvMode {
        match (self.chosen, self.open.as_ref().and_then(|o| o.voice.resolved())) {
            (ConvMode::Auto, Some(kind)) => ConvMode::of(kind).unwrap_or(ConvMode::Auto),
            (chosen, _) => chosen,
        }
    }

    /// Where a call on it (channel `idx`) is recorded.
    fn on(&self, idx: usize) -> RecordedOn {
        RecordedOn { recorder: idx as u32, source: self.source }
    }

    /// Its configured open threshold, dB: the lowest a learned one goes.
    fn base_db(&self, dflt: f64) -> f64 {
        self.squelch_db.unwrap_or(dflt)
    }

    /// Its open threshold, as learned (else the configured one), dB.
    fn learned_db(&self, dflt: f64) -> f64 {
        let base = self.base_db(dflt);
        self.auto.as_ref().map_or(base, |a| a.bar_db(base))
    }
}

pub struct Conventional {
    /// Where closed channels' tapes go ([`super::engine::EngineConfig::tapes`]).
    pub(super) tape_sink: Tapes,
    cfg: ConvConfig,
    bank_cfg: BankConfig,
    chans: Vec<Chan>,
}

/// A channel's widths, from its mode (and an analog one's bandwidth), worked out once.
#[derive(Clone, Copy, Debug)]
struct ChannelShape {
    /// Half-width of the band the detector sums, Hz.
    detect_half_bw: f64,
    /// The head's filter cutoff, Hz.
    head_cutoff_hz: f64,
    /// The carrier meter's noise bandwidth, Hz.
    meter_bw: f64,
}

impl ChannelShape {
    fn of(mode: ConvMode, analog: &AnalogTuning) -> Self {
        // An analog receiver's widths follow its bandwidth, from the 12.5 kHz FM channel's.
        let wider = |base: f64| analog.half_bw_hz + (base - fm::CHANNEL_HALF_BW);
        let digital = |k: VoiceKind| ChannelShape { detect_half_bw: if k == VoiceKind::Nxdn(Rate::N48) { 3125.0 } else { DETECT_HALF_BW }, head_cutoff_hz: k.width().cutoff_hz, meter_bw: ChannelFilter::noise_bandwidth() };
        match mode.kind() {
            _ if mode.analog() => ChannelShape { detect_half_bw: wider(DETECT_HALF_BW), head_cutoff_hz: analog.head_cutoff_hz(), meter_bw: 2.0 * analog.half_bw_hz },
            // Digital: the head as a trunked channel of its kind opens.
            k if !mode.has_analog_receiver() => digital(k),
            // Auto: as its analog receiver, which its digital ones each narrow ([`VoiceKind::Auto`]); the meter
            // is for a digital receiver, which can't say.
            _ => ChannelShape { detect_half_bw: wider(DETECT_HALF_BW), head_cutoff_hz: analog.head_cutoff_hz(), meter_bw: ChannelFilter::noise_bandwidth() },
        }
    }
}

/// Whether `channels` can run together (see [`Conventional`]'s rows rules).
pub fn check_channels(channels: &[ConvChannel]) -> Result<(), String> {
    Conventional::check(channels)
}

/// What a channel's calls need from their system's configuration.
struct CallRules<'a> {
    /// When a call is over, split, a transmission of its own, and recorded
    /// at all: the system's, as its trunked calls' ([`CallConfig::quiet`], [`CallConfig::gate`]).
    calls: &'a CallConfig,
    /// What its calls are recorded by ([`CallConfig::gate`]): the system's, as its trunked calls'
    /// ([`SystemConfig::policy`]).
    policy: Policy<'a>,
    /// The system: what its channels are decoded with ([`SystemConfig::decoding`]) and tapped by.
    sys: &'a SystemConfig,
}

impl<'a> CallRules<'a> {
    fn of(sys: &'a SystemConfig) -> Self {
        CallRules { calls: &sys.calls, policy: sys.policy(), sys }
    }
}

impl Conventional {
    /// Channel `i`'s receiver while it's open (a test puts a broken one in its place).
    #[cfg(test)]
    pub(super) fn open_voice(&mut self, i: usize) -> Option<&mut Box<dyn VoiceDecoder>> {
        self.chans.get_mut(i)?.open.as_mut().map(|o| &mut o.voice)
    }

    /// Whether any of its channels is on source `source`: its noise floor is kept up for them.
    pub fn on_source(&self, source: usize) -> bool {
        self.chans.iter().any(|c| c.source == source)
    }

    /// `sources`: the engine's. A channel no source can hear ([`ConvChannel::heard_on`]) is an error.
    pub fn new(channels: &[ConvChannel], sources: &[SourceConfig], cfg: ConvConfig, bank_cfg: BankConfig) -> Result<Self, String> {
        let mut chans = Vec::new();
        let mut outside = Vec::new();
        let mut unheard = false;
        let mut groups: Vec<Vec<ConvChannel>> = Vec::new();
        for c in channels {
            match groups.iter_mut().find(|g| g[0].shares(c)) {
                Some(g) => g.push(c.clone()),
                None => groups.push(vec![c.clone()]),
            }
        }
        for rows in groups {
            Self::check_rows(&rows)?;
            let c = &rows[0];
            let squelch_db = rows.iter().filter_map(|r| r.squelch_db).reduce(f64::min);
            let routed = rows.len() > 1 || c.access.is_some();
            let Some(src) = c.pins.first(sources.len(), |i| c.heard_on(&sources[i])) else {
                match c.on_stream() {
                    true => unheard = true,
                    false => outside.push(format!("{:.5}", c.freq_hz / 1e6)),
                }
                continue;
            };
            let s = &sources[src];
            let tuning = Tuning { center_hz: s.center_hz, ppm: 0.0 };
            let pick = c.on_stream().then_some(c.stereo);
            let offset_hz = if pick.is_some() { 0.0 } else { tuning.offset(c.freq_hz) };
            let bar = squelch_db.unwrap_or(cfg.squelch_db);
            let (freq_hz, mode, system, analog, shape) = (c.freq_hz, c.mode, c.system, c.analog, ChannelShape::of(c.mode, &c.analog));
            let tune_ref = !mode.analog() && rows.iter().any(|r| r.tune_ref);
            let watch = (mode == ConvMode::Am && pick.is_none()).then(am::LineWatch::default);
            let auto = rows.iter().all(|r| r.auto_squelch).then(AutoSquelch::default);
            chans.push(Chan { freq_hz, chosen: mode, system, analog, shape, squelch_db, rows, routed, skipped: [None, None], tally: CopyTally::default(), source: src, tuning, tune_ref, offset_hz, pick, power: 0.0, watch, ignored: Vec::new(), bar_db: bar, raised: false, auto, open: None, resets: Default::default() });
        }
        if !outside.is_empty() {
            return Err(format!("Conventional channel(s) outside every source's bandwidth: {} MHz — move a center frequency or disable them.", outside.join(", ")));
        }
        if unheard {
            return Err("A conventional channel with no frequency is a stream's, and there's no stream source for it to be received on — add one, or give the channel a frequency.".into());
        }
        Ok(Conventional { cfg, bank_cfg, chans, tape_sink: Tapes::default() })
    }

    /// Whether `channels` can run together: rows on one frequency have one
    /// mode, and no two are for the same code (or none).
    pub fn check(channels: &[ConvChannel]) -> Result<(), String> {
        for (i, c) in channels.iter().enumerate() {
            if !channels[..i].iter().any(|r| r.shares(c)) {
                let rows: Vec<ConvChannel> = channels.iter().filter(|r| r.shares(c)).cloned().collect();
                Self::check_rows(&rows)?;
            }
        }
        Ok(())
    }

    fn check_rows(rows: &[ConvChannel]) -> Result<(), String> {
        let at = rows[0].place();
        if rows.iter().any(|r| r.system != rows[0].system) {
            return Err(format!("Conventional channel {at} is in two conventional systems — a frequency belongs to one."));
        }
        if rows.iter().any(|r| r.mode != rows[0].mode) {
            return Err(format!("Conventional channel {at} is listed with different modes — rows sharing a frequency need the same one."));
        }
        if rows.iter().any(|r| r.pins != rows[0].pins) {
            return Err(format!("Conventional channel {at} is listed with different sources — rows sharing a frequency need the same ones."));
        }
        if rows.iter().any(|r| r.analog.half_bw_hz != rows[0].analog.half_bw_hz) {
            return Err(format!("Conventional channel {at} is listed with different bandwidths — rows sharing a frequency need the same one."));
        }
        if rows[0].on_stream() && !rows[0].mode.analog() {
            return Err(format!("Conventional channel {at} is {} — a stream's audio is demodulated already: FM or AM.", rows[0].mode.name()));
        }
        let Some(what) = rows[0].mode.code_name() else {
            if rows.len() > 1 || rows[0].access.is_some() {
                return Err(format!("Conventional channel {at} is {} — it has no tone or code to split a frequency by, so it is one row without one.", rows[0].mode.name()));
            }
            return Ok(());
        };
        for (i, a) in rows.iter().enumerate() {
            for b in &rows[..i] {
                match (a.access, b.access) {
                    (None, None) => {
                        return Err(format!("Conventional channel {at} is listed twice without a {what} — give each row its own (one may have none)."));
                    }
                    (Some(x), Some(y)) if x.same(y) => {
                        let same = if x == y { format!("{x}") } else { format!("{y} and {x} (the same signal)") };
                        return Err(format!("Conventional channel {at} has two rows for {same}."));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.chans.is_empty()
    }

    /// The keys of system `system` changed: its open channels decrypt with them from now on.
    pub fn set_system_keys(&mut self, system: usize, keys: Option<&Arc<Keyring>>) {
        for o in self.chans.iter_mut().filter(|c| c.system == system).filter_map(|c| c.open.as_mut()) {
            o.voice.set_keys(keys.cloned());
        }
    }

    /// The channels left off after their decoding's panics ([`crate::panics::Resets`], till
    /// recording starts again): each one's system and frequency, Hz.
    pub fn left_off(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.chans.iter().filter(|c| c.resets.left_off()).map(|c| (c.system, c.freq_hz))
    }

    /// Heads open now.
    pub fn open_count(&self) -> usize {
        self.chans.iter().filter(|c| c.open.is_some()).count()
    }

    /// Each channel as it is now: its frequency, system, mode and names, and
    /// while a signal is on it its calls, carrier offset and decoding.
    pub fn channels(&self) -> impl Iterator<Item = ConvNow<'_>> + '_ {
        self.chans.iter().map(|c| {
            let mut names: Vec<&str> = Vec::new();
            for n in c.rows.iter().filter_map(|r| r.info.as_ref()).map(|t| t.alpha_tag.trim()) {
                if !n.is_empty() && !names.contains(&n) {
                    names.push(n);
                }
            }
            let open = c.open.as_ref();
            let first = c.rows.first().and_then(|r| r.access);
            let access = first.filter(|a| c.rows.iter().all(|r| r.access.as_ref() == Some(a))).map(|a| a.report_label());
            ConvNow {
                freq_hz: c.freq_hz,
                pick: c.pick,
                system: c.system,
                mode: c.mode(),
                source: c.source,
                names,
                access,
                open: open.is_some(),
                tally: &c.tally,
                calls: open.map_or(0, |o| o.live.iter().flatten().count()),
                offset_hz: open.and_then(|o| o.voice.offset_hz()),
                quality: open.map(|o| o.voice.quality()).unwrap_or_default(),
                squelch_db: c.learned_db(self.cfg.squelch_db),
                squelch_auto: c.auto.is_some(),
            }
        })
    }

    /// Copy `c` of a call on one of its channels ended, having decoded `frames`, recorded on `radio` ([`CopyTally::copy_end`]).
    pub fn copy_end(&mut self, c: &Call, frames: FrameCount, radio: Option<usize>) {
        if let Some(ch) = self.chan_of(c) {
            ch.tally.copy_end(c, frames, radio);
        }
    }

    /// Call `c`, recorded on one of its channels, wasn't kept ([`CopyTally::not_saved`]).
    pub fn not_saved(&mut self, c: &Call, why: super::calls::NotSaved) {
        if let Some(ch) = self.chan_of(c) {
            ch.tally.not_saved(why);
        }
    }

    /// The channel call `c` is on (a stream's channels, which have no frequency, by their rows' talkgroups).
    fn chan_of(&mut self, c: &Call) -> Option<&mut Chan> {
        let on = |h: &Chan| h.freq_hz.round() as u64 == c.freq_hz && (h.pick.is_none() || h.rows.iter().any(|r| r.talkgroup == Some(c.talkgroup)));
        self.chans.iter_mut().find(|h| h.system == c.system as usize && on(h))
    }

    /// Calls in progress.
    pub fn calls(&self) -> impl Iterator<Item = &Call> {
        self.chans.iter().filter_map(|c| c.open.as_ref()).flat_map(|o| o.live.iter().flatten().map(|l| &l.call))
    }

    /// After a block ran on `source` (whose clock reads `now_s`).
    /// `ids`: the engine's call ids. `system`: the engine's systems (a channel's `system` indexes
    /// them), None for one switched off while the run goes on (its channels don't open).
    /// `gap`: the block is silence standing in for samples that never came
    /// ([`super::Engine::push_gap`]): calls open run on, nothing new opens,
    /// and the noise floor and channels' power are left as they were (a whole
    /// block of it has no samples: [`Samples::Gap`]). `tuning`: where the source
    /// puts channels now, which a channel takes up between calls.
    #[allow(clippy::too_many_arguments)]
    pub fn on_block<'s>(&mut self, source: usize, front: &mut Front, noise: &NoiseFloor, now_s: f64, gap: bool, tuning: Tuning, ids: &CallIds, system: &dyn Fn(usize) -> Option<&'s SystemConfig>, out: &mut Vec<ConvOut>) {
        for ch in self.chans.iter_mut().filter(|c| c.source == source && c.pick.is_none() && c.open.is_none() && c.tuning != tuning) {
            ch.tuning = tuning;
            ch.offset_hz = tuning.offset(ch.freq_hz);
        }
        let a = 1.0 - (-front.block_seconds() / DETECT_TAU_S).exp();
        let dflt = self.cfg.squelch_db;
        let mut bins = Vec::new();
        for (idx, ch) in self.chans.iter_mut().enumerate() {
            if ch.source != source || ch.resets.left_off() {
                continue;
            }
            let Some(sys) = system(ch.system) else { continue };
            let rules = &CallRules::of(sys);
            let ran = crate::panics::caught(|| {
                let floor = noise.under(ch.offset_hz, None, ch.pick).max(1e-30);
                // A gap's blocks aren't the channel's: nothing opens in one, and its power stays what the
                // air last gave it. (A stream's channel: its audio's power.)
                if gap && ch.open.is_none() {
                    return;
                }
                if !gap {
                    let Some(bp) = front.power(ch.offset_hz, ch.shape.detect_half_bw, ch.pick) else { return };
                    ch.power = if ch.power == 0.0 { bp } else { ch.power + a * (bp - ch.power) };
                }
                let snr_db = match (&mut ch.watch, front.air()) {
                    _ if gap => f64::NEG_INFINITY,
                    // AM: its carrier's line, above where noise alone puts the strongest bins
                    // (steady lines left out), or its band power, whichever is the stronger.
                    (Some(w), Some(chz)) => {
                        let first = chz.band_bins(ch.offset_hz, ch.shape.detect_half_bw, &mut bins);
                        w.update(&bins, first, chz.bin_hz(), floor, chz.block_seconds(), a).max(10.0 * (ch.power / floor).log10())
                    }
                    _ => 10.0 * (ch.power / floor).log10(),
                };
                // (The receiver's own squelch, and reception, go by the configured threshold: a learned one
                // only decides what opens the channel.)
                let base = ch.base_db(dflt);
                let learned = ch.learned_db(dflt);
                let meter_thr = front.threshold(floor, ch.shape.meter_bw, (base - CLOSE_BELOW_DB).max(3.0));
                if ch.open.is_none() {
                    if ch.raised && snr_db < learned {
                        ch.raised = false;
                    }
                    if !ch.raised {
                        ch.bar_db = learned;
                    }
                    // Under a learned squelch, now and then one is let in anyway: what it carries keeps the learning honest.
                    let probe = snr_db >= base && snr_db < ch.bar_db && !ch.raised && ch.auto.as_mut().is_some_and(|a| a.probe_due(now_s));
                    if snr_db >= ch.bar_db || probe {
                        Self::open(ch, front, now_s, self.cfg.preroll_s, self.tape_sink.on(), self.bank_cfg, meter_thr, idx as u32, ids, rules, out);
                    }
                    return;
                }
                let o = ch.open.as_mut().unwrap();
                o.peak_db = o.peak_db.max(snr_db);
                let o = ch.open.as_ref().unwrap();
                let Some(samples) = front.output(o.head, ch.pick) else { return };
                if let Some(w) = &ch.watch {
                    // A spur learned while it's open isn't listened to either.
                    let ignore = w.ignored();
                    if ignore != ch.ignored {
                        ch.open.as_mut().unwrap().voice.set_ignore(&ignore);
                        ch.ignored = ignore;
                    }
                }
                Self::run(ch, &samples, now_s, meter_thr, idx as u32, ids, rules, out);
                // Reception: the channel's power while its carrier is up, against the floor (both as a channel's head would see them).
                if snr_db >= base {
                    let bw = ch.shape.meter_bw;
                    let (sig, noise) = (front.noise_in_band(ch.power, bw), front.noise_in_band(floor, bw));
                    for l in ch.open.as_mut().unwrap().live.iter_mut().flatten() {
                        if now_s - l.call.last_audio_s < 0.5 {
                            l.rec.reception.signal(sig);
                            l.rec.reception.noise(noise);
                        }
                    }
                }
                // Wind down.
                let (on, tune) = (ch.on(idx), ch.tune_ref);
                let Open { live, judged, .. } = ch.open.as_mut().unwrap();
                for live in live.iter_mut() {
                    if live.as_ref().is_some_and(|l| rules.calls.quiet(&l.call, now_s)) {
                        Open::judged(judged, Self::end(live.take().unwrap(), CallEnd::Timeout, on, tune, rules, out));
                    }
                }
                let o = ch.open.as_ref().unwrap();
                if o.live.iter().all(Option::is_none) && now_s - o.last_carrier_s.max(o.opened_s) > CLOSE_HANG_S && now_s >= o.held_until_s {
                    if !o.carrier_seen {
                        // The meter never confirmed it: leakage or a spur. Wait
                        // for the band to rise further (or fall back) first.
                        ch.bar_db = snr_db + FALSE_OPEN_RAISE_DB;
                        ch.raised = true;
                    }
                    if ch.open.as_ref().unwrap().voice.resolved().is_none() {
                        // An auto channel that closes undecided (a call shorter than its wait) settles now, its call ending with it
                        // (as of when the carrier went, not the hang after).
                        let ended_s = ch.open.as_ref().unwrap().last_carrier_s;
                        Self::flush_open(ch, ended_s, idx as u32, ids, rules, out);
                        let Open { live, judged, .. } = ch.open.as_mut().unwrap();
                        for l in live.iter_mut().filter_map(Option::take) {
                            Open::judged(judged, Self::end(l, CallEnd::Timeout, on, tune, rules, out));
                        }
                    }
                    let mut o = ch.open.take().unwrap();
                    if let (Some(head), Some(chz)) = (o.head, front.air_mut()) {
                        chz.remove_head(head);
                    }
                    // What it carried, for the squelch to learn from. A digital channel that opened and
                    // decoded nothing (no sync: a carrier, the band) heard noise.
                    let digital = !ch.chosen.analog();
                    if let (Some(a), Some(speech)) = (ch.auto.as_mut(), o.speech().or(digital.then_some(false))) {
                        a.seen(now_s, o.peak_db, speech, base);
                    }
                    o.tapped(None, now_s, out);
                    keep_tape(&self.tape_sink, &mut o);
                }
            });
            // A panic (a receiver's or a detector's bug on some air): the channel closes, its calls
            // ended, and opens afresh on the next carrier.
            if let Err(why) = ran {
                if let Some(o) = ch.open.take() {
                    if let (Some(head), Some(chz)) = (o.head, front.air_mut()) {
                        chz.remove_head(head);
                    }
                    let (on, tune) = (ch.on(idx), ch.tune_ref);
                    for l in o.live.into_iter().flatten() {
                        let _ = crate::panics::caught(|| Self::end(l, CallEnd::DecoderFailed, on, tune, rules, out));
                    }
                }
                ch.resets.panicked(Some(ch.system as u16), None, &crate::panics::channel(ch.freq_hz), &why);
            }
        }
    }

    /// Flush the open channel's receiver, what it still holds taken as any other voice
    /// ([`Self::collect`], [`Self::slot_call`]).
    fn flush_open(ch: &mut Chan, now_s: f64, num: u32, ids: &CallIds, rules: &CallRules, out: &mut Vec<ConvOut>) {
        let mut vout = Vec::new();
        ch.open.as_mut().unwrap().voice.flush(&mut vout);
        let heard = Self::collect(ch, vout, false, now_s, rules, out);
        for (slot, h) in heard.into_iter().enumerate() {
            Self::slot_call(ch, slot, h, now_s, num, ids, rules, out);
        }
        ch.open.as_mut().unwrap().tapped(Some(0), now_s, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn open(ch: &mut Chan, front: &mut Front, now_s: f64, preroll_s: f64, tapes: bool, bank_cfg: BankConfig, meter_thr: f32, num: u32, ids: &CallIds, rules: &CallRules, out: &mut Vec<ConvOut>) {
        if let Some(w) = &ch.watch {
            ch.ignored = w.ignored();
        }
        // A frequency: a head in the channelizer, replaying its air from before; a stream's channel: its audio from before.
        let Some((head, pre, start_sample)) = front.open(ch.offset_hz, ch.shape.head_cutoff_hz, ch.pick, preroll_s) else { return };
        let (rate, fs) = (front.output_rate(), front.fs());
        let kind = ch.mode().kind();
        // (On the engine's clock: `now_s` is this source's, offset included.)
        let t0 = start_sample as f64 / fs + (now_s - front.sample_position() as f64 / fs);
        // (No conventional mode's codec needs tables of its own.)
        let decoding = rules.sys.decoding(bank_cfg, ch.analog, Default::default());
        // (FM: its squelch set on every run, from the noise floor.)
        let spec = VoiceSpec {
            // For the tone detector.
            subaudible: ch.mode().has_fm(),
            audio: ch.pick.is_some(),
            conventional: true,
            ignore_hz: ch.ignored.clone(),
            ..VoiceSpec::for_channel(kind, rate, t0, ch.freq_hz, meter_thr, &decoding)
        };
        let voice = voice::build(&spec);
        // (A tape is of the air: a stream's audio is kept as its calls are.)
        let tape = (tapes && head.is_some()).then(|| VoiceTape::new(spec, ch.freq_hz, None));
        let meter = (!ch.mode().analog()).then(|| ChannelFilter::new(rate));
        ch.open = Some(Open { tape, head, voice, meter, opened_s: now_s, carrier_seen: false, last_carrier_s: now_s, peak_db: f64::NEG_INFINITY, judged: [0, 0], live: [None, None], held_until_s: 0.0, tx: None, cipher_ahead: [None; 2], refused: [false; 2], streams: Streams::new(rules.sys.taps, ch.system as u16, ch.freq_hz, rate), decoding });
        Self::run(ch, &pre, now_s, meter_thr, num, ids, rules, out);
    }

    /// Run the open channel's receiver over `samples` (air up to `now_s`).
    #[allow(clippy::too_many_arguments)]
    fn run(ch: &mut Chan, samples: &Samples, now_s: f64, meter_thr: f32, num: u32, ids: &CallIds, rules: &CallRules, out: &mut Vec<ConvOut>) {
        let o = ch.open.as_mut().unwrap();
        o.voice.set_squelch(meter_thr);
        let mut vout = Vec::new();
        let metered = match samples {
            Samples::Iq(iq) => {
                // Digital: the carrier by the meter; analog: by the decoder's squelch, at the same threshold.
                let metered = o.meter.as_mut().map(|m| m.meter(iq) > meter_thr);
                o.voice.push(iq, &mut vout);
                metered
            }
            Samples::Audio(audio) => {
                o.voice.push_audio(audio, &mut vout);
                None
            }
            // (A whole block of gap: its time went by, nothing heard.)
            Samples::Gap(n) => {
                o.voice.skipped(*n, &mut vout);
                Some(false)
            }
        };
        // (A decoder that can tell says; auto's analog receiver does, its digital ones leave it to the meter.)
        let carrier = o.voice.carrier().or(metered).unwrap_or(false);
        // Its calls' frequency error, while the carrier is up and the receiver can tell.
        if let Some(off) = o.voice.offset_hz().filter(|_| carrier) {
            for l in o.live.iter_mut().flatten() {
                l.rec.freq_error(ch.tuning.error_hz(ch.freq_hz, off as f64));
            }
        }
        if carrier {
            o.carrier_seen = true;
            o.last_carrier_s = now_s;
        }
        let heard = Self::collect(ch, vout, carrier, now_s, rules, out);
        for (slot, h) in heard.into_iter().enumerate() {
            Self::slot_call(ch, slot, h, now_s, num, ids, rules, out);
        }
        let o = ch.open.as_mut().unwrap();
        // (Taped once routed: which slots' traffic a row refused is known only then.)
        let slots = [!o.refused[0], !o.refused[1], false, false];
        match (&mut o.tape, samples) {
            (Some(t), Samples::Iq(iq)) => t.run(iq, VoiceParams::default(), slots, meter_thr),
            // (A tape keeps the air's time: a skipped block is silence on it.)
            (Some(t), Samples::Gap(n)) => t.run(&vec![num_complex::Complex32::default(); *n], VoiceParams::default(), slots, meter_thr),
            _ => {}
        }
        if !carrier {
            o.refused = [false; 2];
        }
        o.tapped(Some(samples.len()), now_s, out);
    }

    /// What the channel's receiver put out, gathered for each slot's call
    /// ([`Self::slot_call`]): its voice and what came with it, the air's
    /// codes, and (a frequency with codes) the row it is for. Live and at the
    /// end of input alike.
    fn collect(ch: &mut Chan, vout: Vec<VoiceOut>, carrier: bool, now_s: f64, rules: &CallRules, out: &mut Vec<ConvOut>) -> [Heard; 2] {
        let mode = ch.mode();
        let o = ch.open.as_mut().unwrap();
        let mut heard: [Heard; 2] = Default::default();
        for v in vout {
            let h = &mut heard[v.slot as usize & 1];
            // (A tap's piece goes to its stream.)
            let Some(vo) = o.streams.sift(v.slot as usize, v.out) else { continue };
            match vo {
                TrackerOut::Audio(a, f) => {
                    h.audio.extend_from_slice(&a);
                    h.frames.push(f);
                }
                TrackerOut::AnalogAudio(a) => h.audio.extend_from_slice(&a),
                TrackerOut::Subaudible(l) => h.low.extend_from_slice(&l),
                TrackerOut::Info { source, flags } => h.infos.push((source, flags)),
                TrackerOut::Cipher(id) => h.cipher = Some(id),
                TrackerOut::Decrypted => h.decrypted = true,
                TrackerOut::Alias(a) => out.push(ConvOut::Alias(ch.system as u16, a)),
                TrackerOut::Position(p) => h.positions.push(p),
                TrackerOut::WrongKey(c) => out.push(ConvOut::WrongKey(ch.system as u16, c)),
                TrackerOut::Ended => h.ended = true,
                TrackerOut::Clear => h.clear = Some(h.infos.len()),
                TrackerOut::Filler(n) => h.filler.push((n, h.frames.len())),
                // (A conventional channel has no grants: the air's talkgroup is its own.)
                TrackerOut::Marker(_) | TrackerOut::AliasLc(_) | TrackerOut::Talkgroup(_) | TrackerOut::Tap(_) => {}
                TrackerOut::BaseStationId(call_sign) => out.push(ConvOut::Event(Event::CallSign { system: ch.system as u16, freq_hz: ch.freq_hz.round() as u64, call_sign })),
            }
        }
        for (slot, h) in heard.iter_mut().enumerate() {
            let a = o.voice.air(slot as u8);
            (h.air, h.tg, h.unit_to_unit, h.nac, h.color_code, h.ran) = (a.air, a.talkgroup, a.unit_to_unit, a.nac, a.color_code, a.ran);
            // A run with nothing but the cipher is dropped (no voice, no
            // link control): keep the cipher for the voice after it.
            let ahead = &mut o.cipher_ahead[slot];
            if h.voiceless() {
                *ahead = h.cipher.or(*ahead);
            } else {
                h.cipher = h.cipher.or(ahead.take());
            }
            if !carrier && h.audio.is_empty() {
                *ahead = None;
            }
        }
        let mut refused = [false; 2];
        if ch.routed && mode == ConvMode::Fm {
            if let Some(code) = Self::route(&ch.rows, &mut o.tx, &mut heard[0], carrier) {
                refused[0] = true;
                Self::skip(&mut ch.skipped[0], &mut ch.tally, ch.freq_hz, code, now_s, rules, out);
            }
        }
        if ch.routed && mode != ConvMode::Fm {
            for (slot, h) in heard.iter_mut().enumerate() {
                if let Some(code) = Self::route_digital(&ch.rows, slot, h) {
                    refused[slot] = true;
                    Self::skip(&mut ch.skipped[slot], &mut ch.tally, ch.freq_hz, code, now_s, rules, out);
                }
            }
        }
        // (A refused transmission stays refused through its gaps, until a row takes some.)
        for (slot, h) in heard.iter().enumerate() {
            o.refused[slot] = refused[slot] || (o.refused[slot] && h.row.is_none());
        }
        heard
    }

    /// FM with tones: hold the transmission until its tone names its row (or
    /// none), then pass it on as that row's (`h`: this run's; emptied while
    /// held, or when no row takes it). A transmission ends with the carrier.
    /// Returns the code of a transmission no row takes, on each run of it.
    fn route(rows: &[ConvChannel], tx: &mut Option<Box<Tx>>, h: &mut Heard, carrier: bool) -> Option<String> {
        if h.is_empty() {
            if !carrier {
                // Over before it could be told: by what was heard, else no tone.
                if let Some(mut t) = tx.take().filter(|t| t.row.is_none()) {
                    match Self::pick(rows, &t.tones, true) {
                        Some(Some(r)) => {
                            *h = std::mem::take(&mut t.held);
                            h.row = Some(r);
                        }
                        _ => return Some(Self::tone_code(&t.tones)),
                    }
                }
            }
            return None;
        }
        let t = tx.get_or_insert_with(Box::default);
        t.tones.push(&h.low);
        t.secs += h.audio.len() as f64 / fm::AUDIO_RATE;
        if t.row.is_none() {
            t.held.append(h);
            t.row = Self::pick(rows, &t.tones, t.secs >= TONE_WAIT_S);
            if t.row.is_some() {
                *h = std::mem::take(&mut t.held);
            }
        }
        match t.row {
            Some(Some(r)) => {
                h.row = Some(r);
                None
            }
            Some(None) => {
                *h = Heard::default();
                Some(Self::tone_code(&t.tones))
            }
            None => None,
        }
    }

    /// Report traffic no row took: once for a new code, or for the same
    /// after a pause longer than the call timeout.
    fn skip(last: &mut Option<(String, f64)>, tally: &mut CopyTally, freq_hz: f64, code: String, now_s: f64, rules: &CallRules, out: &mut Vec<ConvOut>) {
        if last.as_ref().is_none_or(|(c, t)| *c != code || now_s - t > rules.calls.call_timeout_s) {
            tally.skipped += 1;
            out.push(ConvOut::Event(Event::ConvSkipped { freq_hz: freq_hz.round() as u64, code: code.clone() }));
        }
        *last = Some((code, now_s));
    }

    fn tone_code(tones: &ToneDetector) -> String {
        tones.heard().map_or(String::new(), |h| h.tone.to_string())
    }

    /// P25 / DMR / NXDN: the row this run's traffic on `slot` is for (none:
    /// it is dropped, and its code returned).
    fn route_digital(rows: &[ConvChannel], slot: usize, h: &mut Heard) -> Option<String> {
        if h.is_empty() {
            return None;
        }
        let best = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.access.is_none_or(|a| a.admits(h.nac, slot, h.color_code, h.tg, h.ran)))
            .max_by_key(|(i, r)| (r.access.map_or(0, Access::fields), std::cmp::Reverse(*i)));
        match best {
            // Only voice counts as a transmission lost (as only calls with audio are kept).
            None if h.audio.is_empty() => {
                *h = Heard::default();
                None
            }
            None => {
                let code = match rows[0].mode {
                    ConvMode::P25 => Access::P25 { nac: h.nac, tg: h.tg }.to_string(),
                    ConvMode::Nxdn(_) => Access::Nxdn { ran: h.ran.filter(|&r| r != 0), tg: h.tg }.to_string(),
                    _ => Access::Dmr { cc: h.color_code, slot: Some(slot as u8 + 1), tg: h.tg }.to_string(),
                };
                *h = Heard::default();
                Some(code)
            }
            Some((i, _)) => {
                h.row = Some(i);
                None
            }
        }
    }

    /// The row a transmission is for: the one whose tone it carries, else
    /// (once a tone is heard, or `last`) the one with none, if any.
    fn pick(rows: &[ConvChannel], tones: &ToneDetector, last: bool) -> Option<Option<usize>> {
        let heard = tones.heard();
        let carries = |r: &ConvChannel, h: Tone| matches!(r.access, Some(Access::Tone(t)) if t.matches(h));
        if let Some(i) = heard.and_then(|h| rows.iter().position(|r| carries(r, h.tone))) {
            return Some(Some(i));
        }
        (heard.is_some() || last).then(|| rows.iter().position(|r| r.access.is_none()))
    }

    /// Start, relabel, split or feed the call on one slot with what it heard.
    #[allow(clippy::too_many_arguments)]
    fn slot_call(ch: &mut Chan, slot: usize, h: Heard, now_s: f64, num: u32, ids: &CallIds, rules: &CallRules, out: &mut Vec<ConvOut>) {
        let ended = h.ended;
        // (As the frames after it are counted back from.)
        let filler: Vec<(usize, usize)> = h.filler.iter().map(|&(n, at)| (n, h.frames.len() - at)).collect();
        // (A header alone is no voice, and brings no call: what it says is for the voice after it.)
        if h.voiceless() && h.clear.is_some() {
            if let Some(l) = ch.open.as_mut().and_then(|o| o.live[slot].as_mut()) {
                l.rec.tx.mark_clear(now_s);
            }
        }
        Self::slot_heard(ch, slot, h, now_s, num, ids, rules, out);
        if let Some(l) = ch.open.as_mut().and_then(|o| o.live[slot].as_mut()) {
            for (n, after) in filler {
                l.rec.frames.filler(n, after);
            }
        }
        // Conversation mode off: the transmission's terminator ends its call
        // now, not on the call timeout (the next one's audio begins its own).
        let Some(o) = ch.open.as_mut().filter(|_| ended && !rules.calls.conversation) else { return };
        if o.live[slot].as_ref().is_some_and(|l| !l.rec.audio.is_empty()) {
            let l = o.live[slot].take().unwrap();
            o.held_until_s = now_s + rules.calls.call_timeout_s;
            let why = CarriesOn::Terminated.end(l.call.voice);
            let speech = Self::end(l, why, ch.on(num as usize), ch.tune_ref, rules, out);
            Open::judged(&mut ch.open.as_mut().unwrap().judged, speech);
        }
    }

    /// [`Self::slot_call`] but for the terminator.
    #[allow(clippy::too_many_arguments)]
    fn slot_heard(ch: &mut Chan, slot: usize, h: Heard, now_s: f64, num: u32, ids: &CallIds, rules: &CallRules, out: &mut Vec<ConvOut>) {
        if h.is_empty() {
            return;
        }
        if h.voiceless() {
            // Only where radios are (a location report sent as data): no call of its own.
            let mut updated = Vec::new();
            let mut call = ch.open.as_mut().and_then(|o| o.live[slot].as_mut()).map(|l| &mut l.call);
            for p in &h.positions {
                out.extend(CallManager::position(ch.system as u16, call.as_deref_mut(), p, &mut updated).map(ConvOut::Event));
            }
            out.extend(updated.into_iter().map(ConvOut::Call));
            return;
        }
        let (on, tune) = (ch.on(num as usize), ch.tune_ref);
        // FM: who is talking by its unit IDs, and its CTCSS tone or DCS code.
        let mode = ch.mode();
        // (An auto decoder puts nothing out before it settles, so what was heard is a settled mode's.)
        let Some(voice) = mode.voice(slot as u8, h.color_code) else { return };
        let fm = mode == ConvMode::Fm;
        let o = ch.open.as_mut().unwrap();
        let spec = o.decoding.inband(fm, fm);
        let keep_frames = o.decoding.keep_frames;
        // The talkgroup: the row's, else the air's, else the row's default.
        let r = h.row.unwrap_or(0);
        let row = &ch.rows[r];
        let air_tg = h.tg;
        let tg = row.talkgroup.or(air_tg).unwrap_or(row.default_talkgroup);
        // Its number is a radio's: a private call no row files under a talkgroup.
        let unit_to_unit = h.unit_to_unit && air_tg.is_some() && row.talkgroup.is_none();
        let dur = h.audio.len() as f64 / fm::AUDIO_RATE;
        // When what's heard began: on the air, or (analog) its audio's length ago.
        // (Analog audio comes out its squelch gate's line late: [`VoiceDecoder::delay_s`].)
        let from_s = h.air.map_or_else(|| (now_s - dur - o.voice.delay_s()).max(o.opened_s - 0.05), |a| a.0);
        if let Some(l) = o.live[slot].as_mut() {
            // A different talkgroup on the air (or a radio of its number), or another row's
            // transmission, is a new call (digital traffic that hasn't named
            // its talkgroup yet stays with the call it follows); the first
            // talkgroup named just labels the call it arrived in. One that ran
            // as long as a call may, or (conversation off) a new
            // transmission, carries on in a new call: the same talkgroup, its
            // talker with it, as a trunked call does.
            let ota = l.call.talkgroup_ota;
            let new_tg = ota.is_some() && air_tg.is_some_and(|t| Some(t) != ota || unit_to_unit != l.call.unit_to_unit);
            let new_row = l.row != r && (mode.analog() || air_tg.is_some());
            let carry_on: Option<(Vec<CallSource>, CarriesOn)> = if rules.calls.too_long(&l.call, now_s) {
                let talking = l.call.talker().map(|s| CallSource { time_s: now_s, ..s.clone() });
                Some((talking.into_iter().collect(), CarriesOn::TooLong))
            } else {
                rules.calls.new_transmission(&l.call, from_s, after_fade(&h.frames)).map(|i| (l.call.sources.split_off(i), CarriesOn::NewTransmission))
            };
            if new_tg || new_row || carry_on.is_some() {
                let l = o.live[slot].take().unwrap();
                let why = match &carry_on {
                    Some((_, how)) if !(new_tg || new_row) => how.end(l.call.voice),
                    _ => CallEnd::Reassigned,
                };
                let next = carry_on.filter(|_| !(new_tg || new_row)).map(|(talking, how)| {
                    let call = Call { recording: l.call.recording, reason: l.call.reason, ..l.call.continued(ids.next(), from_s, talking, how) };
                    Live { rec: Recorded::new(spec).keeping_frames(keep_frames), call, row: l.row }
                });
                Open::judged(&mut o.judged, Self::end(l, why, on, tune, rules, out));
                if let Some(n) = next {
                    out.push(ConvOut::Call(CallEvent::Start(n.call.clone())));
                    o.live[slot] = Some(n);
                }
            } else if air_tg.is_some() && ota.is_none() {
                let info = Self::names(row, tg, rules.policy.talkgroups);
                l.call.talkgroup_ota = air_tg;
                l.call.unit_to_unit = unit_to_unit;
                if l.call.talkgroup != tg {
                    l.call.talkgroup = tg;
                    l.call.encrypted |= info.as_ref().is_some_and(|t| t.encrypted_mode());
                    l.call.talkgroup_info = info;
                    // Gated again as the talkgroup it turned out to be (as a trunked call
                    // is when a patch names it): an ignored one stops being recorded, and
                    // one skipped as unknown is recorded from here.
                    CallManager::admit(&mut l.call, rules.calls, rules.policy, &mut Channel);
                }
                out.push(ConvOut::Call(CallEvent::Update(l.call.clone())));
            }
        }
        if o.live[slot].is_none() {
            let talkgroup_info = Self::names(row, tg, rules.policy.talkgroups);
            let mut call = Call {
                talkgroup_ota: air_tg,
                unit_to_unit,
                last_update_s: now_s,
                last_audio_s: now_s,
                ran: h.ran,
                nac: h.nac,
                tone_set: match row.access {
                    Some(Access::Tone(t)) => Some(t),
                    _ => None,
                },
                denoise_db: row.denoise_db,
                ..Call::begin(ids.next(), ch.system as u16, None, tg, talkgroup_info, ch.freq_hz.round() as u64, voice, from_s, now_s)
            };
            // Recorded as a trunked call is: not an ignored talkgroup, nor (asked so) an unknown or encrypted one.
            CallManager::admit(&mut call, rules.calls, rules.policy, &mut Channel);
            out.push(ConvOut::Call(CallEvent::Start(call.clone())));
            o.live[slot] = Some(Live { call, rec: Recorded::new(spec).keeping_frames(keep_frames), row: r });
        }
        let l = o.live[slot].as_mut().unwrap();
        l.call.last_update_s = now_s;
        l.call.heard_s = now_s;
        l.call.last_audio_s = h.air.map_or(now_s, |a| a.1);
        let mut changed = false;
        if l.call.nac.is_none() && h.nac.is_some() {
            l.call.nac = h.nac;
        }
        if l.call.ran.is_none() && h.ran.is_some() {
            l.call.ran = h.ran;
            changed = true;
        }
        if let (Voice::Dmr { color_code: cc @ None, .. }, Some(heard)) = (&mut l.call.voice, h.color_code) {
            *cc = Some(heard);
            changed = true;
        }
        if let Some(cipher) = h.cipher {
            changed |= l.call.note_cipher(cipher);
        }
        let infos = h.infos.len();
        for (i, (src, flags)) in h.infos.into_iter().enumerate() {
            if h.clear == Some(i) {
                l.rec.tx.mark_clear(now_s);
            }
            changed |= CallManager::note_info(&mut l.call, Some(&mut l.rec.tx), src, flags, now_s);
        }
        if h.clear == Some(infos) {
            l.rec.tx.mark_clear(now_s);
        }
        if h.decrypted {
            changed |= CallManager::note_decrypted(&mut l.call, Some(&mut l.rec.tx), now_s);
        }
        let mut updated = Vec::new();
        for p in &h.positions {
            out.extend(CallManager::position(l.call.system, Some(&mut l.call), p, &mut updated).map(ConvOut::Event));
        }
        changed |= !updated.is_empty();
        // Its voice, and what that carried besides speech: who is talking, its tone or code, tone patterns
        // (none taken in for a call not recorded).
        let (mut patterns, mut played) = (Vec::new(), false);
        if !h.audio.is_empty() && l.call.recording {
            let v = CallManager::heard(&mut l.call, &mut l.rec, &h.audio, &h.frames, now_s);
            changed |= v.changed;
            // A new tone or code is news; a firmer reading of the same one isn't.
            changed |= l.rec.subaudible(&h.low).code.is_some();
            l.call.tone = l.rec.inband.code();
            (patterns, played) = (v.patterns, v.live);
        }
        if changed {
            out.push(ConvOut::Call(CallEvent::Update(l.call.clone())));
        }
        Self::patterns_out(l, patterns, now_s, out);
        if played {
            let c = &l.call;
            out.push(ConvOut::Event(Event::Audio(LiveAudio::of(c.id, c.system, Some(c), h.audio, h.frames, false))));
        }
    }

    /// The call's names: the row's, if it has any (filed under `tg`, over
    /// the talkgroup file's row for it: [`Talkgroup::named_by_row`]); else
    /// the system's talkgroup file's for `tg`.
    fn names(row: &ConvChannel, tg: u32, talkgroups: &Talkgroups) -> Option<Talkgroup> {
        let file = talkgroups.get(&tg);
        match &row.info {
            Some(r) => Some(Talkgroup::named_by_row(r, tg, file)),
            None => file.cloned(),
        }
    }

    /// Tone patterns call `l` heard by `now_s`, with who sent them.
    fn patterns_out(l: &Live, heard: Vec<(crate::dsp::inband::pattern::Pattern, u32)>, now_s: f64, out: &mut Vec<ConvOut>) {
        if !heard.is_empty() {
            out.push(ConvOut::Patterns { call: l.call.clone(), heard, decrypted: l.call.decrypted_voice(false), now_s });
        }
    }

    /// Call `l` is over (`why`): what it ended on, and the call, for the engine to save.
    /// End call `l`; an analog one is judged ([`Recorded::steady`]). Whether it carried anything is
    /// given back for its channel's squelch ([`AutoSquelch`]): analog, speech (None: too short to
    /// tell); digital, any frame decoded.
    fn end(mut l: Live, why: CallEnd, on: RecordedOn, tune_ref: bool, rules: &CallRules, out: &mut Vec<ConvOut>) -> Option<bool> {
        l.call.end = Some(why);
        // What it ended on.
        let patterns = l.rec.finish().patterns;
        let patterns = l.rec.talkers(&l.call.sources, patterns);
        let at = l.call.last_audio_s;
        Self::patterns_out(&l, patterns, at, out);
        // Steady and unsignalled: hiss or a whistle. A page's tones and MDC are steady too, and named;
        // one tone held is a long-tone alert on FM, and on AM (airband) a whistle: two carriers beating.
        // One of the system's signals is somebody's, whatever it is: a beep too.
        let fm = l.call.voice == Voice::Fm;
        let signalled = l.call.talker().is_some()
            || l.rec.inband.patterns().iter().any(|p| match p.kind {
                PatternKind::Long if fm => true,
                PatternKind::Long | PatternKind::Beep => matching(&rules.sys.signals, p, l.call.talkgroup).next().is_some(),
                _ => true,
            });
        l.rec.steady = l.call.voice.analog().then(|| content::Content::of(&l.rec.audio)).flatten().map(|c| c.steady() && !signalled);
        let speech = match l.rec.steady {
            Some(steady) => Some(!steady),
            None if l.call.voice.analog() => None,
            None => Some(l.rec.frames.count() > 0),
        };
        out.push(ConvOut::End { call: l.call, rec: l.rec, on, tune_ref });
        speech
    }

    /// System `system` switched off while the rest go on: its open channels close as at the end of
    /// input ([`Conventional::close`]); none opens while the engine has it off (its switch is the
    /// engine's, read by [`Conventional::on_block`]). The heads to take off their sources, as (source, head).
    pub fn switch_off<'s>(&mut self, system: usize, now_s: f64, ids: &CallIds, systems: &dyn Fn(usize) -> &'s SystemConfig, out: &mut Vec<ConvOut>) -> Vec<(usize, HeadId)> {
        self.close(|c| c.system == system, now_s, ids, systems, out)
    }

    /// The open channels `which` picks, closed: their calls flushed, tapped, kept on tape and
    /// ended (as stopped). The heads they had, as (source, head).
    fn close<'s>(&mut self, which: impl Fn(&Chan) -> bool, now_s: f64, ids: &CallIds, systems: &dyn Fn(usize) -> &'s SystemConfig, out: &mut Vec<ConvOut>) -> Vec<(usize, HeadId)> {
        let mut heads = Vec::new();
        for (idx, ch) in self.chans.iter_mut().enumerate().filter(|(_, c)| which(c)) {
            if ch.open.is_none() {
                continue;
            }
            let rules = &CallRules::of(systems(ch.system));
            Self::flush_open(ch, now_s, idx as u32, ids, rules, out);
            let mut o = ch.open.take().unwrap();
            heads.extend(o.head.map(|h| (ch.source, h)));
            o.tapped(None, now_s, out);
            keep_tape(&self.tape_sink, &mut o);
            for l in o.live.into_iter().flatten() {
                Self::end(l, CallEnd::Stopped, ch.on(idx), ch.tune_ref, rules, out);
            }
        }
        heads
    }

    /// End of input (at `now_s`): flush the receivers, their last voice
    /// taken as any other ([`Self::collect`], [`Self::slot_call`]), and end
    /// every call.
    pub fn finish<'s>(&mut self, now_s: f64, ids: &CallIds, system: &dyn Fn(usize) -> &'s SystemConfig, out: &mut Vec<ConvOut>) {
        self.close(|_| true, now_s, ids, system, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex32;

    #[test]
    fn access_is_labelled_as_node_health_reports_give_it() {
        assert_eq!(Access::Tone(Tone::Ctcss(1514)).report_label(), "CTCSS 151.4");
        assert_eq!(Access::Tone(Tone::Dcs(23, false)).report_label(), "DCS 023N");
        assert_eq!(Access::Tone(Tone::Dcs(754, true)).report_label(), "DCS 754I");
        assert_eq!(Access::P25 { nac: Some(0x293), tg: None }.report_label(), "NAC 293");
        assert_eq!(Access::Dmr { cc: Some(1), slot: None, tg: None }.report_label(), "CC 1");
    }
    use crate::trunk::engine::{Engine, EngineConfig, Event, SourceConfig};
    use crate::trunk::{CallConfig, SystemConfig};
    use std::f64::consts::PI;

    struct Tx {
        offset_hz: f64,
        /// Power relative to the noise in a 10 kHz band, dB.
        snr_db: f64,
        on: Vec<(f64, f64)>,
        ph: f64,
        /// AM (50 % at 1 kHz, or `audio` at 50 %) instead of FM.
        am: bool,
        /// 8 kHz modulation from each key-up (FM ±1: 5 kHz), then the tone.
        audio: Vec<f32>,
    }

    /// `secs` of air at `fs`: FM transmissions (1 kHz tone, 2.5 kHz deviation, or `audio`) in Gaussian noise.
    /// (concluded calls, call starts, (frequency, code) of transmissions no row took).
    /// (concluded calls with their audio length and JSON, call starts, (frequency, code) of transmissions no row took).
    type Run = (Vec<(Call, usize, String)>, usize, Vec<(u64, String)>);

    fn run(fs: f64, secs: f64, txs: &mut [Tx], channels: Vec<ConvChannel>) -> Run {
        run_systems(fs, secs, txs, channels, vec![conv_system("conv")])
    }

    fn conv_system(name: &str) -> SystemConfig {
        SystemConfig { calls: CallConfig { call_timeout_s: 1.0, ..Default::default() }, ..SystemConfig::conventional(name) }
    }

    fn run_systems(fs: f64, secs: f64, txs: &mut [Tx], channels: Vec<ConvChannel>, systems: Vec<SystemConfig>) -> Run {
        run_gapped(fs, secs, txs, channels, systems, None)
    }

    /// [`run_systems`], with `gap` = (air time, seconds): that long of
    /// samples that never came ([`Engine::push_gap`]) at that point of the air.
    fn run_gapped(fs: f64, secs: f64, txs: &mut [Tx], channels: Vec<ConvChannel>, systems: Vec<SystemConfig>, gap: Option<(f64, f64)>) -> Run {
        run_on(1, fs, secs, txs, channels, systems, gap)
    }

    /// [`run_gapped`] with `n` sources, all tuned alike and fed the same air.
    fn run_on(sources: usize, fs: f64, secs: f64, txs: &mut [Tx], channels: Vec<ConvChannel>, systems: Vec<SystemConfig>, mut gap: Option<(f64, f64)>) -> Run {
        let center = 155_000_000.0;
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }; sources],
            conventional: channels,
            systems,
            ..Default::default()
        };
        let e = Engine::new(cfg).unwrap();
        let sigma2 = 0.01f64;
        let mut rng = 0x2545_f491_4f6c_dd1du64;
        let mut u = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            ((rng >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        let total = (fs * secs) as usize;
        let chunk = 32768;
        let mut buf = vec![Complex32::default(); chunk];
        let (mut out, mut starts, mut skipped) = (Vec::new(), 0, Vec::new());
        let mut i0 = 0;
        while i0 < total {
            let n = chunk.min(total - i0);
            for (k, v) in buf[..n].iter_mut().enumerate() {
                let (a, b) = (u(), u());
                let r = ((-a.ln()) * sigma2).sqrt();
                let mut x = Complex32::from_polar(r as f32, (2.0 * PI * b) as f32);
                let t = (i0 + k) as f64 / fs;
                for tx in txs.iter_mut() {
                    let on = tx.on.iter().find(|&&(s, e)| t >= s && t < e);
                    let i = on.map_or(usize::MAX, |&(s, _)| ((t - s) * 8000.0) as usize);
                    let dev = if tx.am { 0.0 } else { tx.audio.get(i).map_or(2500.0 * (2.0 * PI * 1000.0 * t).sin(), |&a| 5000.0 * a as f64) };
                    tx.ph += 2.0 * PI * (tx.offset_hz + dev) / fs;
                    if on.is_some() {
                        let p = sigma2 * 10_000.0 / fs * 10f64.powf(tx.snr_db / 10.0);
                        let env = if tx.am { 1.0 + 0.5 * tx.audio.get(i).map_or((2.0 * PI * 1000.0 * t).sin(), |&a| a as f64) } else { 1.0 };
                        x += Complex32::from_polar((p.sqrt() * env) as f32, tx.ph as f32);
                    }
                }
                *v = x;
            }
            for src in 0..sources {
                e.push_iq(src, &buf[..n]);
            }
            i0 += n;
            if let Some((_, len)) = gap.filter(|&(at, _)| i0 as f64 / fs >= at) {
                for src in 0..sources {
                    e.push_gap(src, (len * fs) as u64);
                }
                gap = None;
            }
            for ev in e.drain_events() {
                match ev {
                    Event::Concluded(k) => out.push((k.call, k.audio.len(), k.record.to_json())),
                    Event::CallStart(_) => starts += 1,
                    Event::ConvSkipped { freq_hz, code } => skipped.push((freq_hz, code)),
                    Event::TonePattern(t) => TONES.with(|v| v.borrow_mut().push(t)),
                    _ => {}
                }
            }
        }
        e.finish();
        for ev in e.drain_events() {
            if let Event::Concluded(k) = ev {
                out.push((k.call, k.audio.len(), k.record.to_json()));
            }
        }
        (out, starts, skipped)
    }

    fn fm(freq_hz: f64, tg: u32) -> ConvChannel {
        ConvChannel { talkgroup: Some(tg), ..ConvChannel::new(freq_hz, ConvMode::Fm) }
    }

    /// An encrypted P25 transmission on a conventional channel whose system
    /// has the key: one call, decrypted, naming its cipher (the HDU that
    /// carries it is often decoded in a run of its own, ahead of the voice).
    #[test]
    fn p25_decrypted_calls_name_their_cipher() {
        // Low rates too: their noise-floor slices once filled with the signal,
        // and no channel opened.
        for (fs, off) in [(2_400_000.0, 200_000.0), (480_000.0, 50_000.0), (240_000.0, 30_000.0)] {
            p25_decrypted_call_at(fs, off);
        }
    }

    fn p25_decrypted_call_at(fs: f64, off: f64) {
        use crate::p25::crypt::{Keyring, ALGID_AES_256};
        use crate::p25::synth::{imbe, Tx};
        use crate::p25::voice::EncryptionSync;
        let key = vec![0x5a; 32];
        let es = EncryptionSync { algid: ALGID_AES_256, keyid: 0x4319, mi: [9, 8, 7, 6, 5, 4, 3, 2, 0] };
        let tx = Tx { nac: 0x293, talkgroup: 716, source: 42, cipher: Some((es, key.clone())), voice: (0..72).map(imbe).collect() };
        let mut keys = Keyring::default();
        keys.add(ALGID_AES_256, Some(0x4319), key, vec![]).unwrap();
        let ev = p25_heard(fs, off, &tx.frames(), Some(Arc::new(keys)));
        let calls: Vec<Call> = ev.into_iter().filter_map(|ev| if let Event::Concluded(k) = ev { Some(k.call) } else { None }).collect();
        let [c] = &calls[..] else { panic!("{fs} S/s: {} calls", calls.len()) };
        assert_eq!((c.talkgroup, c.talkgroup_ota), (716, Some(716)));
        assert!(c.encrypted && c.decrypted);
        assert_eq!(c.cipher, Some(CipherId { algid: ALGID_AES_256, keyid: 0x4319 }));
    }

    /// What the engine says of P25 `frames` heard on a conventional channel `off` Hz from the centre.
    fn p25_heard(fs: f64, off: f64, frames: &[Vec<u8>], keys: Option<Arc<crate::p25::crypt::Keyring>>) -> Vec<Event> {
        use crate::p25::synth::{dibits, modulate};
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
        d.extend(dibits(frames));
        d.extend(pad(2400));
        heard_on(ConvMode::P25, fs, off, modulate(&d, fs, off, 0.3, &mut 0.0), keys)
    }

    /// What the engine says of `signal` heard on a conventional channel `off` Hz from the centre.
    fn heard_on(mode: ConvMode, fs: f64, off: f64, signal: Vec<Complex32>, keys: Option<Arc<crate::p25::crypt::Keyring>>) -> Vec<Event> {
        heard_by(SystemConfig { keys, ..SystemConfig::conventional("conv") }, mode, fs, off, signal)
    }

    /// [`heard_on`], as `system` has it.
    fn heard_by(system: SystemConfig, mode: ConvMode, fs: f64, off: f64, signal: Vec<Complex32>) -> Vec<Event> {
        let (center, freq) = (155_000_000.0, 155_000_000.0 + off);
        let mut iq = vec![Complex32::default(); (fs * 0.5) as usize];
        iq.extend(signal);
        iq.extend(vec![Complex32::default(); (fs * 3.0) as usize]);
        crate::nxdn::synth::add_noise(&mut iq, 0.003, &mut 9);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: vec![ConvChannel::new(freq, mode)],
            systems: vec![system],
            ..Default::default()
        };
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(32_768) {
            e.push_iq(0, c);
        }
        e.finish();
        e.drain_events()
    }

    /// Radios on one channel, some encrypted and some not (#547): each encrypted transmission is left out,
    /// and the clear ones after it are kept, whether its syncs are the standard's or not.
    #[test]
    fn p25_clear_transmissions_between_encrypted_ones_are_kept() {
        use crate::p25::crypt::ALGID_AES_256;
        use crate::p25::synth::{imbe, Tx};
        use crate::p25::voice::EncryptionSync;
        let es = EncryptionSync { algid: ALGID_AES_256, keyid: 1, mi: [9, 8, 7, 6, 5, 4, 3, 2, 0] };
        let clear = Tx { nac: 0x293, talkgroup: 716, source: 1, cipher: None, voice: (0..72).map(imbe).collect() };
        let secret = Tx { source: 277, cipher: Some((es, vec![0x5a; 32])), voice: clear.voice.clone(), ..clear };
        // Nobody talking for 0.8 s: one call.
        let quiet = vec![vec![0u8; 3840]];
        for ninth in [0, 0xa0] {
            let sent = |mut es: EncryptionSync| {
                es.mi[8] = ninth;
                es
            };
            let (c, s) = (clear.frames(), secret.frames_as(0, sent));
            for (order, kept) in [(vec![&c, &quiet, &s, &quiet, &c, &quiet, &s], 2), (vec![&s, &quiet, &c], 1)] {
                let frames: Vec<Vec<u8>> = order.into_iter().flatten().cloned().collect();
                let ev = p25_heard(240_000.0, 30_000.0, &frames, None);
                // Each talker is marked as its own transmission was.
                let marked: Vec<(u32, bool)> = ev.iter().filter_map(|e| if let Event::Concluded(k) = e { Some(k.call.sources.iter().map(|s| (s.src, s.flags.encrypted))) } else { None }).flatten().collect();
                assert_eq!(ev.iter().filter(|e| matches!(e, Event::Concluded(_) | Event::NotSaved(_))).count(), 1, "one call");
                assert!(marked.len() >= 2 && marked.iter().all(|&(src, encrypted)| encrypted == (src == 277)), "ninth octet {ninth:#x}: {marked:?}");
                let ms: i64 = ev.iter().filter_map(|e| if let Event::Concluded(k) = e { Some(k.record.call_length_ms as i64) } else { None }).sum();
                assert_eq!(ms, kept * 1440, "ninth octet {ninth:#x}");
            }
        }
    }

    /// NXDN alike: the clear answer to an encrypted transmission is kept.
    #[test]
    fn nxdn_clear_transmissions_after_encrypted_ones_are_kept() {
        use crate::nxdn::synth::{dibits, modulate, Tx};
        use crate::nxdn::{layer3::{CallHead, CALL_CONFERENCE}, Rate};
        let (fs, off) = (240_000.0, 30_000.0);
        let head = |source| CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source, destination: 3100 };
        let sent = |source, cipher| modulate(&dibits(&Tx { cipher, ..Tx::new(Rate::N48, 3, head(source), 2, 4) }.frames()), None, Rate::N48, fs, off, 0.3, &mut 0.0);
        let (secret, clear) = (sent(277, 3), sent(1, 0));
        // (Random symbols first: the receiver takes its levels from them.)
        let mut x = 3u32;
        let lead: Vec<u8> = (0..1200)
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x >> 30) as u8
            })
            .collect();
        let lead = modulate(&lead, None, Rate::N48, fs, off, 0.3, &mut 0.0);
        let quiet = vec![Complex32::default(); (fs * 0.8) as usize];
        let length = |signal: Vec<Complex32>| {
            let ev = heard_on(ConvMode::Nxdn(Rate::N48), fs, off, signal, None);
            assert_eq!(ev.iter().filter(|e| matches!(e, Event::Concluded(_) | Event::NotSaved(_))).count(), 1, "one call");
            ev.iter().find_map(|e| if let Event::Concluded(k) = e { Some((k.record.call_length_ms, k.call.sources.iter().map(|s| (s.src, s.flags.encrypted)).collect::<Vec<_>>())) } else { None }).expect("saved")
        };
        let (without, _) = length([&lead[..], &clear, &quiet, &clear].concat());
        assert_eq!(length([&lead[..], &clear, &quiet, &secret, &quiet, &clear].concat()), (without, vec![(1, false), (277, true), (1, false)]));
    }

    /// With encrypted calls off, one whose radio's syncs aren't the standard's isn't saved, though its
    /// link control says nothing (#547): neither where they name a cipher nor where only the voice tells.
    #[test]
    fn p25_encrypted_under_odd_syncs_is_not_saved() {
        use crate::p25::crypt::ALGID_AES_256;
        use crate::p25::synth::{imbe, Tx};
        use crate::p25::voice::EncryptionSync;
        let es = EncryptionSync { algid: ALGID_AES_256, keyid: 0x4319, mi: [9, 8, 7, 6, 5, 4, 3, 2, 0] };
        let tx = Tx { nac: 0x293, talkgroup: 716, source: 42, cipher: Some((es, vec![0x5a; 32])), voice: (0..72).map(imbe).collect() };
        for sent in [|es| EncryptionSync { mi: [0; 9], ..es }, |_| EncryptionSync::default()] {
            let ev = p25_heard(240_000.0, 30_000.0, &tx.frames_as(0, sent), None);
            assert!(!ev.iter().any(|e| matches!(e, Event::Concluded(_))));
            assert!(ev.iter().any(|e| matches!(e, Event::NotSaved(u) if u.call.encrypted)));
        }
    }

    /// A conventional system records encrypted calls to decrypt them by the trunked rule: only
    /// with a key in its keyring, not with an empty one.
    #[test]
    fn an_empty_keyring_decrypts_nothing() {
        use crate::p25::crypt::{Keyring, ALGID_AES_256};
        let mut one = Keyring::default();
        one.add(ALGID_AES_256, Some(0x4319), vec![0x5a; 32], vec![]).unwrap();
        for (keys, can) in [(None, false), (Some(Keyring::default()), false), (Some(one), true)] {
            let sys = SystemConfig { keys: keys.map(Arc::new), ..conv_system("conv") };
            let rules = CallRules::of(&sys);
            assert_eq!((rules.policy.can_decrypt, sys.policy().can_decrypt), (can, can), "{:?}", sys.keys.as_ref().map(|k| k.is_empty()));
        }
    }

    /// Plain P25 voice on a channel given as `mode`: its calls.
    fn p25_call_on(mode: ConvMode) -> Vec<Call> {
        p25_call_on_channel(ConvChannel::new(155_100_000.0, mode))
    }

    fn p25_call_on_channel(ch: ConvChannel) -> Vec<Call> {
        one_p25_transmission(ch, conv_system("conv"))
    }

    fn one_p25_transmission(ch: ConvChannel, sys: SystemConfig) -> Vec<Call> {
        p25_transmissions(ch, sys, 1)
    }

    /// `n` P25 transmissions (each with its TDU) on channel `ch` of system
    /// `sys`, the carrier gone 1.5 s between them: its calls.
    fn p25_transmissions(ch: ConvChannel, sys: SystemConfig, n: usize) -> Vec<Call> {
        use crate::p25::synth::{dibits, imbe, modulate, Tx};
        let (fs, center, freq) = (1_200_000.0, 155_000_000.0, 155_100_000.0);
        let tx = Tx { nac: 0x293, talkgroup: 716, source: 42, cipher: None, voice: (0..72).map(imbe).collect() };
        let mut d = vec![0u8; 2400];
        d.extend(dibits(&tx.frames()));
        d.extend(vec![0u8; 2400]);
        let mut ph = 0.0;
        let mut iq = vec![Complex32::default(); (fs * 0.5) as usize];
        for k in 0..n {
            iq.extend(modulate(&d, fs, freq - center, 0.3, &mut ph));
            iq.extend(vec![Complex32::default(); (fs * if k + 1 < n { 1.5 } else { 3.0 }) as usize]);
        }
        crate::nxdn::synth::add_noise(&mut iq, 0.003, &mut 9);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: vec![ch],
            systems: vec![sys],
            ..Default::default()
        };
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(32_768) {
            e.push_iq(0, c);
        }
        e.finish();
        e.drain_events().into_iter().filter_map(|ev| if let Event::Concluded(k) = ev { Some(k.call) } else { None }).collect()
    }

    /// A conventional P25 call ends on its TDU with conversations off, on the
    /// call timeout with them on; each says so.
    #[test]
    fn a_conventional_transmission_ends_on_its_terminator_with_conversations_off() {
        let ch = || ConvChannel::new(155_100_000.0, ConvMode::P25);
        let off = SystemConfig { calls: CallConfig { conversation: false, call_timeout_s: 1.0, ..Default::default() }, ..SystemConfig::conventional("conv") };
        let [c] = &one_p25_transmission(ch(), off)[..] else { panic!("one call") };
        assert_eq!((c.end, c.talkgroup), (Some(CallEnd::Terminator), 716));
        let [c] = &one_p25_transmission(ch(), conv_system("conv"))[..] else { panic!("one call") };
        assert_eq!(c.end, Some(CallEnd::Timeout));
        // Two, the carrier gone between them: each a call, whole, ended on its terminator. (A repeater's
        // carrier dropping in its hang time, as on the conv-dmr capture with --transmissions, is what
        // Open::held_until_s keeps the channel through: regress.sh's conv-dmr-tx.)
        let off = SystemConfig { calls: CallConfig { conversation: false, call_timeout_s: 3.0, ..Default::default() }, ..SystemConfig::conventional("conv") };
        let calls = p25_transmissions(ch(), off, 2);
        assert_eq!(calls.iter().map(|c| c.end).collect::<Vec<_>>(), [Some(CallEnd::Terminator); 2]);
        assert_eq!(calls[0].sources.len(), calls[1].sources.len(), "the second as whole as the first");
        assert!((calls[1].last_audio_s - calls[1].start_s - (calls[0].last_audio_s - calls[0].start_s)).abs() < 0.1);
    }

    /// Conversation mode off: a fade in the middle of a transmission doesn't make two calls of it, whatever the
    /// protocol. One that takes the terminator and the next transmission's header with it still does, where the
    /// radio's beat tells (P25 Phase 1).
    #[test]
    fn a_fade_doesnt_make_two_calls_of_a_transmission() {
        let (fs, off) = (240_000.0, 30_000.0);
        let calls = |mode: ConvMode, mut signal: Vec<Complex32>, faded: std::ops::Range<f64>| -> Vec<Option<CallEnd>> {
            signal[(faded.start * fs) as usize..(faded.end * fs) as usize].fill(Complex32::default());
            let sys = SystemConfig { calls: CallConfig { conversation: false, ..Default::default() }, ..SystemConfig::conventional("conv") };
            heard_by(sys, mode, fs, off, signal).into_iter().filter_map(|e| if let Event::Concluded(k) = e { Some(k.call.end) } else { None }).collect()
        };
        let whole = vec![Some(CallEnd::Terminator)];
        let p25 = {
            use crate::p25::synth::{dibits, imbe, modulate, Tx};
            let tx = Tx { nac: 0x293, talkgroup: 716, source: 42, cipher: None, voice: (0..216).map(imbe).collect() };
            move |apart: usize, n: usize| {
                let mut d = vec![0u8; 2400];
                for _ in 0..n {
                    d.extend(dibits(&tx.frames()));
                    d.extend(vec![0u8; apart]);
                }
                d.extend(vec![0u8; 2400]);
                modulate(&d, fs, off, 0.3, &mut 0.0)
            }
        };
        // Its voice is from 0.6 s to 4.9 s.
        for faded in [0.0..0.0, 1.5..2.2, 1.5..3.1] {
            assert_eq!(calls(ConvMode::P25, p25(0, 1), faded.clone()), whole, "P25, {faded:?}");
        }
        // The same radio again 0.2 s on, the end of the one and the start of the other lost.
        assert_eq!(calls(ConvMode::P25, p25(960, 2), 4.5..5.6), [Some(CallEnd::NextTransmission), Some(CallEnd::Terminator)]);
        let dmr = {
            use crate::dmr::synth::{dibits, modulate, Tx};
            let tx = Tx { cc: 5, slot: 1, talkgroup: 4321, source: 98765, superframes: 8, idle_before: 20, idle_after: 20, csbks: vec![], mobile: false };
            modulate(&dibits(&tx), fs, off, 0.3, &mut 0.0)
        };
        let nxdn = {
            use crate::nxdn::synth::{dibits, modulate, Tx};
            use crate::nxdn::layer3::{CallHead, CALL_CONFERENCE};
            let tx = Tx::new(crate::nxdn::Rate::N48, 3, CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source: 501, destination: 3100 }, 2, 12);
            // (Random symbols first: the receiver takes its levels from them.)
            let mut x = 3u32;
            let mut d: Vec<u8> = std::iter::repeat_with(|| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 30) as u8 }).take(1200).collect();
            d.extend(dibits(&tx.frames()));
            modulate(&d, None, crate::nxdn::Rate::N48, fs, off, 0.3, &mut 0.0)
        };
        for faded in [0.0..0.0, 1.9..2.6] {
            assert_eq!(calls(ConvMode::Dmr, dmr.clone(), faded.clone()), whole, "DMR, {faded:?}");
            assert_eq!(calls(ConvMode::Nxdn(crate::nxdn::Rate::N48), nxdn.clone(), faded.clone()), whole, "NXDN, {faded:?}");
        }
    }

    #[test]
    fn an_auto_channel_settles_on_p25() {
        let auto = p25_call_on(ConvMode::Auto);
        let p25 = p25_call_on(ConvMode::P25);
        let [a] = &auto[..] else { panic!("{} calls on auto: {auto:?}", auto.len()) };
        let [p] = &p25[..] else { panic!("{} calls on p25", p25.len()) };
        assert_eq!((a.voice, a.talkgroup, a.talkgroup_ota, a.nac), (Voice::P25, 716, Some(716), Some(0x293)));
        // As P25 hears it, from the same frames: the wait before settling costs it nothing.
        assert_eq!((a.sources.iter().map(|s| s.src).collect::<Vec<_>>(), a.voice, a.nac), (p.sources.iter().map(|s| s.src).collect::<Vec<_>>(), p.voice, p.nac));
        assert!((a.last_audio_s - p.last_audio_s).abs() < 0.05 && (a.start_s - p.start_s).abs() < 0.05, "{:.2}..{:.2} against {:.2}..{:.2}", a.start_s, a.last_audio_s, p.start_s, p.last_audio_s);
    }

    #[test]
    fn a_wide_auto_channel_opens_as_its_analog_receiver_and_still_hears_p25() {
        let mut wide = ConvChannel::new(155_100_000.0, ConvMode::Auto);
        wide.analog.half_bw_hz = 10_000.0;
        assert_eq!(ChannelShape::of(ConvMode::Auto, &wide.analog).head_cutoff_hz, ChannelShape::of(ConvMode::Fm, &wide.analog).head_cutoff_hz);
        let calls = p25_call_on_channel(wide);
        let [a] = &calls[..] else { panic!("{} calls: {calls:?}", calls.len()) };
        assert_eq!((a.voice, a.talkgroup, a.nac), (Voice::P25, 716, Some(0x293)));
    }

    #[test]
    fn a_mode_reads_and_writes_as_the_config_names_it() {
        for m in ConvMode::ALL {
            assert_eq!(ConvMode::parse(m.as_str()), Some(m));
        }
        assert_eq!((ConvMode::parse(" AUTO "), ConvMode::parse("tdma")), (Some(ConvMode::Auto), None));
        assert_eq!(ConvMode::ALL.map(ConvMode::talkgroup_mode), ["A", "A", "D", "D", "D", "D", "M"]);
    }

    #[test]
    fn an_auto_channel_records_analog_whole() {
        let (fs, c) = (2_400_000.0, 155_000_000.0);
        let mut txs = vec![Tx { offset_hz: 200_000.0, snr_db: 30.0, on: vec![(0.5, 2.5), (5.0, 5.25)], ph: 0.0, am: false, audio: Vec::new() }];
        let (calls, _, _) = run(fs, 8.0, &mut txs, vec![ConvChannel::new(c + 200_000.0, ConvMode::Auto)]);
        let secs = |n: usize| n as f64 / 8000.0;
        let [long, blip] = &calls[..] else { panic!("{} calls: {:?}", calls.len(), calls.iter().map(|(c, n, _)| (c.start_s, *n)).collect::<Vec<_>>()) };
        // The audio from the start, though what it was waited a second to be sure it wasn't digital.
        assert!((secs(long.1) - 2.0).abs() < 0.15, "{:.2} s of audio", secs(long.1));
        assert_eq!(long.0.voice, Voice::Fm);
        assert!(long.2.contains("\"audio_type\":\"analog\""), "{}", long.2);
        assert!((long.0.start_s - 0.5).abs() < 0.1, "starts at {:.2} s", long.0.start_s);
        // A key-up shorter than the wait is a call too.
        assert!(secs(blip.1) > 0.15, "{:.2} s of audio", secs(blip.1));
        assert_eq!(blip.0.voice, Voice::Fm);
        assert!((blip.0.start_s - 5.0).abs() < 0.1, "starts at {:.2} s", blip.0.start_s);
    }

    #[test]
    fn what_each_mode_can_say() {
        use ConvMode::*;
        let modes = [Fm, Am, P25, Dmr, Nxdn(Rate::N48), Nxdn(Rate::N96), Auto];
        let row = |f: fn(ConvMode) -> bool| modes.map(f);
        assert_eq!(row(ConvMode::takes_code), [true, false, true, true, true, true, false]);
        assert_eq!(row(ConvMode::matches_talkgroup), [false, false, true, true, true, true, false]);
        assert_eq!(row(ConvMode::air_names_talkgroup), [false, false, true, true, true, true, true]);
        assert_eq!(row(ConvMode::has_fm), [true, false, false, false, false, false, true]);
        assert_eq!(row(ConvMode::has_analog_receiver), [true, true, false, false, false, false, true]);
        // Each mode is what its decoder decodes, and says so; auto's is not any one's.
        for m in modes {
            assert_eq!(ConvMode::of(m.kind()), Some(m));
        }
        assert!(Auto.voice(0, None).is_none() && Fm.voice(0, None).is_some());
    }

    #[test]
    fn an_auto_channel_is_auto_until_it_settles() {
        let ch = ConvChannel::new(155_100_000.0, ConvMode::Auto);
        let c = Conventional::new(&[ch], &[SourceConfig { center_hz: 155_000_000.0, rate_hz: 1_200_000.0, guard_hz: 100_000.0, ..Default::default() }], ConvConfig::default(), BankConfig::default()).unwrap();
        assert_eq!(c.channels().map(|n| n.mode).collect::<Vec<_>>(), [ConvMode::Auto]);
        // (Nothing is known of what its calls will be until it has heard one: no talkgroup names are assumed.)
        assert!(ConvChannel::new(155_100_000.0, ConvMode::Auto).names_ahead().is_none());
    }

    #[test]
    fn auto_channels_have_no_codes_to_share_by() {
        let auto = |f: f64| ConvChannel::new(f, ConvMode::Auto);
        assert!(Conventional::check(&[auto(462.55e6)]).is_ok());
        assert!(Conventional::check(&[auto(462.55e6), auto(462.55e6)]).unwrap_err().contains("is auto"));
        let mut toned = auto(462.55e6);
        toned.access = Access::parse(ConvMode::Fm, "100.0").unwrap();
        assert!(Conventional::check(&[toned]).unwrap_err().contains("is auto"));
        assert!(Conventional::check(&[auto(462.55e6), ConvChannel::new(462.55e6, ConvMode::Fm)]).unwrap_err().contains("different modes"));
    }

    #[test]
    fn conventional_systems_keep_their_own_names_and_rules() {
        let (fs, c) = (2_400_000.0, 155_000_000.0);
        let mut txs = vec![
            Tx { offset_hz: 200_000.0, snr_db: 30.0, on: vec![(0.5, 2.5)], ph: 0.0, am: false, audio: Vec::new() },
            Tx { offset_hz: 312_500.0, snr_db: 30.0, on: vec![(0.5, 2.5)], ph: 0.0, am: false, audio: Vec::new() },
            Tx { offset_hz: -200_000.0, snr_db: 30.0, on: vec![(0.5, 2.5)], ph: 0.0, am: false, audio: Vec::new() },
        ];
        let police = ConvChannel { system: 1, ..fm(c + 312_500.0, 2) };
        let ems = ConvChannel { system: 2, ..fm(c - 200_000.0, 3) };
        // EMS keeps only calls of 3 s and more.
        let mut strict = conv_system("ems");
        strict.save.min_call_s = 3.0;
        let (calls, _, _) = run_systems(fs, 3.5, &mut txs, vec![fm(c + 200_000.0, 1), police, ems], vec![conv_system("fire"), conv_system("police"), strict]);
        let mut got: Vec<(u32, u16, bool)> = calls.iter().map(|(k, _, j)| (k.talkgroup, k.system, j.contains(r#""short_name":"fire""#) || j.contains(r#""short_name":"police""#))).collect();
        got.sort();
        assert_eq!(got, [(1, 0, true), (2, 1, true)], "EMS's 2 s call is under its minimum");
        assert!(calls.iter().any(|(k, _, j)| k.talkgroup == 2 && j.contains(r#""short_name":"police""#)));
        assert!(calls.iter().all(|(k, _, _)| k.site.is_none()), "a conventional call has no site");
    }

    /// Conventional calls go by the system's recording rules as its trunked
    /// calls do (CallConfig::gate, new_transmission, too_long): a talkgroup
    /// the file says to ignore isn't recorded (its call is still told),
    /// conversation off makes each transmission a call of its own, and a
    /// call past the length limit carries on in the next.
    #[test]
    fn conventional_calls_follow_the_systems_recording_rules() {
        let (fs, c) = (2_400_000.0, 155_000_000.0);
        let tx = |on: Vec<(f64, f64)>| Tx { offset_hz: 200_000.0, snr_db: 30.0, on, ph: 0.0, am: false, audio: Vec::new() };
        let ch = || vec![fm(c + 200_000.0, 1)];
        let with = |f: &dyn Fn(&mut SystemConfig)| {
            let mut s = conv_system("conv");
            f(&mut s);
            vec![s]
        };
        let ignored = with(&|s| {
            s.talkgroups.insert(1, Talkgroup { number: 1, ignore: true, ..Default::default() });
        });
        let (calls, starts, _) = run_systems(fs, 3.5, &mut [tx(vec![(0.5, 2.5)])], ch(), ignored);
        assert_eq!((calls.len(), starts), (0, 1), "told, not recorded");
        // Two transmissions 0.7 s apart, under the 1 s call timeout.
        let two = || [tx(vec![(0.5, 1.5), (2.2, 3.2)])];
        let ends = |calls: &[(Call, usize, String)]| calls.iter().map(|c| c.0.end).collect::<Vec<_>>();
        assert_eq!(ends(&run(fs, 4.5, &mut two(), ch()).0), [Some(CallEnd::Timeout)], "a conversation");
        let (calls, _, _) = run_systems(fs, 4.5, &mut two(), ch(), with(&|s| s.calls.conversation = false));
        assert_eq!(ends(&calls), [Some(CallEnd::Squelch); 2], "conversation off: a call each, over once its squelch has been shut the transmission gap");
        // A page, the carrier down 2 s, then the dispatch (#519): one call on the usual timeout, with neither lost.
        let page = || [tx(vec![(0.5, 1.5), (3.5, 5.0)])];
        let usual = |conversation| with(&|s| s.calls = CallConfig { conversation, ..Default::default() });
        let (calls, _, _) = run_systems(fs, 9.0, &mut page(), ch(), usual(true));
        assert_eq!(ends(&calls), [Some(CallEnd::Timeout)], "a page and its dispatch");
        assert!(calls[0].1 as f64 / 8000.0 > 2.3, "both are in it: {} samples", calls[0].1);
        assert_eq!(run_systems(fs, 9.0, &mut page(), ch(), usual(false)).0.len(), 2, "conversation off: a call each");
        let (calls, _, _) = run_systems(fs, 4.5, &mut [tx(vec![(0.5, 3.8)])], ch(), with(&|s| s.calls.max_call_s = 1.5));
        assert!(calls.len() >= 2, "{} call(s): past 1.5 s it carries on in another", calls.len());
    }

    #[test]
    fn a_channel_is_received_on_the_sources_it_is_pinned_to() {
        // Two sources overlap around 155.1 MHz.
        let spans = [155.0e6, 155.2e6].map(|center_hz| SourceConfig { center_hz, rate_hz: 2.4e6, guard_hz: 200_000.0, ..Default::default() });
        let new = |channels: &[ConvChannel]| Conventional::new(channels, &spans, ConvConfig::default(), BankConfig::default());
        let on = |channels: &[ConvChannel]| new(channels).unwrap().channels().map(|c| c.source).collect::<Vec<_>>();
        assert_eq!(on(&[fm(155.1e6, 1), fm(155.15e6, 2)]), [0, 0], "unpinned: the first that covers it");
        let pinned = |hz, pins: Vec<usize>| ConvChannel { pins: Pins::only(pins), ..fm(hz, 3) };
        assert_eq!(on(&[fm(155.1e6, 1), pinned(155.15e6, vec![1])]), [0, 1], "pinned to the second");
        assert!(new(&[pinned(156.1e6, vec![0])]).is_err(), "pinned to a source that doesn't reach it");
        let mixed = Conventional::check(&[pinned(155.1e6, vec![0]), pinned(155.1e6, vec![1])]).unwrap_err();
        assert!(mixed.contains("different sources"), "{mixed}");
    }

    /// Airband: AM calls on 25 kHz channels beside each other, one 2 kHz off
    /// frequency, one weak, an FM call beside them, and a strong AM neighbour
    /// that isn't a channel. (The source's centre is 155 MHz, so the AM
    /// channels take the VHF filter, as 118–137 MHz would. AM channels open
    /// from 3 s, once they know the spurs.)
    /// A call's `source_num` is the source its channel is received on: the
    /// second, for a channel kept on it, though the first reaches it too.
    #[test]
    fn a_call_names_the_source_it_was_heard_on() {
        let tx = || Tx { offset_hz: 200_000.0, snr_db: 30.0, on: vec![(0.5, 2.0)], ph: 0.0, am: false, audio: Vec::new() };
        let num = |pins: Pins| {
            let (calls, _, _) = run_on(2, 2_400_000.0, 3.5, &mut [tx()], vec![ConvChannel { pins, ..fm(155_200_000.0, 1) }], vec![conv_system("conv")], None);
            assert_eq!(calls.len(), 1);
            calls[0].2.split("\"source_num\":").nth(1).and_then(|x| x.split(',').next()).unwrap().to_string()
        };
        assert_eq!(num(Pins::any()), "0", "the first that reaches it");
        assert_eq!(num(Pins::only(vec![1])), "1");
    }

    #[test]
    fn am_calls_detected_beside_fm_and_neighbours() {
        let fs = 2_400_000.0;
        let c = 155_000_000.0;
        let am = |off: f64, snr_db: f64, on: Vec<(f64, f64)>| Tx { offset_hz: off, snr_db, on, ph: 0.0, am: true, audio: Vec::new() };
        let mut txs = vec![
            // Two transmissions 1.5 s apart (> the 1 s call timeout): two calls, 2 kHz off frequency.
            am(202_000.0, 30.0, vec![(3.5, 5.5), (7.0, 8.0)]),
            // A weak one, 15 dB above noise, on the next channel up.
            am(225_000.0, 15.0, vec![(4.0, 6.0)]),
            // A very strong neighbour (not a configured channel) 25 kHz from channel 3.
            am(-75_000.0, 50.0, vec![(3.2, 8.5)]),
            Tx { offset_hz: 300_000.0, snr_db: 25.0, on: vec![(1.0, 2.0)], ph: 0.0, am: false, audio: Vec::new() },
        ];
        let air = |freq: f64, tg: u32| ConvChannel { talkgroup: Some(tg), ..ConvChannel::new(freq, ConvMode::Am) };
        let chans = vec![air(c + 200_000.0, 1), air(c + 225_000.0, 2), air(c - 50_000.0, 3), fm(c + 300_000.0, 4)];
        let (calls, _, _) = run(fs, 9.0, &mut txs, chans);
        let mut got: Vec<(u32, bool, f64)> = calls.iter().map(|(k, n, _)| (k.talkgroup, k.voice.analog(), *n as f64 / 8000.0)).collect();
        got.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let tgs: Vec<u32> = got.iter().map(|g| g.0).collect();
        assert_eq!(tgs, [1, 1, 2, 4], "{got:?}");
        assert!(got.iter().all(|g| g.1), "all analog: {got:?}");
        // Each about as long as it was on the air.
        for (g, want) in got.iter().zip([1.0, 2.0, 2.0, 1.0]) {
            assert!((g.2 - want).abs() < 0.2, "talkgroup {}: {:.2} s of audio, wanted {want}", g.0, g.2);
        }
    }

    /// A distant aircraft: AM 3 dB over the noise in its channel, 5 dB under
    /// the 8 dB squelch by band power, opens by its carrier and is recorded
    /// whole; an idle AM channel beside it never opens on the noise.
    #[test]
    fn weak_am_opens_by_its_carrier() {
        let (fs, c) = (2_400_000.0, 155_000_000.0);
        let mut txs = vec![Tx { offset_hz: 201_000.0, snr_db: 3.0, on: vec![(3.5, 6.0)], ph: 0.0, am: true, audio: Vec::new() }];
        let air = |freq: f64, tg: u32| ConvChannel { talkgroup: Some(tg), ..ConvChannel::new(freq, ConvMode::Am) };
        let (calls, starts, _) = run(fs, 7.5, &mut txs, vec![air(c + 200_000.0, 1), air(c + 250_000.0, 2)]);
        let got: Vec<(u32, f64)> = calls.iter().map(|(k, n, _)| (k.talkgroup, *n as f64 / 8000.0)).collect();
        assert_eq!(starts, 1, "{got:?}");
        let [(1, secs)] = got[..] else { panic!("{got:?}") };
        assert!((secs - 2.5).abs() < 0.25, "{secs:.2} s of 2.5 s");
    }

    /// Speech-like audio, 8 kHz: syllables of a 600 Hz tone, 200 ms on and 200 ms off, for `secs`.
    fn syllables(secs: f64) -> Vec<f32> {
        (0..(secs * 8000.0) as usize).map(|i| if (i / 1600) % 2 == 0 { 0.8 * (2.0 * PI * 600.0 * i as f64 / 8000.0).sin() as f32 } else { 0.0 }).collect()
    }

    /// One steady sound from key-up to key-down on airband (here the test tone: a whistle, as two
    /// carriers beating make) isn't kept where noise isn't ([`SaveRules::drop_noise`]); speech beside it
    /// is; with noise kept, both are. On FM one tone held is a long-tone alert: kept.
    #[test]
    fn a_steady_analog_call_is_dropped_as_noise() {
        let txs = |am| vec![
            Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(0.5, 2.5)], ph: 0.0, am, audio: Vec::new() },
            Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(4.5, 6.5)], ph: 0.0, am, audio: syllables(2.0) },
        ];
        let sys = |drop_noise: bool| SystemConfig { save: crate::trunk::record::SaveRules { drop_noise, ..Default::default() }, ..conv_system("conv") };
        let air = || ConvChannel { talkgroup: Some(5), ..ConvChannel::new(155.2e6, ConvMode::Am) };
        let starts_of = |calls: &[(Call, usize, String)]| calls.iter().map(|(c, ..)| c.start_s.round()).collect::<Vec<_>>();
        let (calls, starts, _) = run_systems(2_400_000.0, 8.0, &mut txs(true), vec![air()], vec![sys(true)]);
        assert_eq!(starts, 2);
        assert_eq!(starts_of(&calls), [5.0], "only the speech");
        let (calls, ..) = run_systems(2_400_000.0, 8.0, &mut txs(true), vec![air()], vec![sys(false)]);
        assert_eq!(calls.len(), 2, "noise kept: both");
        let (calls, ..) = run_systems(2_400_000.0, 8.0, &mut txs(false), vec![fm(155.2e6, 5)], vec![sys(true)]);
        assert_eq!(starts_of(&calls), [1.0, 5.0], "FM: the long tone too");
    }

    /// An alert that is all a call carries is as steady as a whistle, and kept where it's one of the
    /// system's signals: a 1 s tone heard a little short (a beep), a beep that is one, and on airband
    /// too. The same tone that is nobody's signal is dropped.
    #[test]
    fn a_steady_call_that_is_a_signal_is_kept() {
        use crate::dsp::inband::signal::Signal;
        let kept = |am: bool, secs: f64, named: Option<PatternKind>| {
            let mut txs = [Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(0.5, 0.5 + secs)], ph: 0.0, am, audio: Vec::new() }];
            let signals = named.map(|pattern| Signal { id: "ALERT".into(), pattern, hz: vec![1000.0], digits: String::new(), knox: false, extra_pct: 0.0, talkgroups: vec!["5".into()] });
            let sys = SystemConfig { signals: signals.into_iter().collect(), save: crate::trunk::record::SaveRules { drop_noise: true, ..Default::default() }, ..conv_system("conv") };
            let row = ConvChannel { talkgroup: Some(5), ..ConvChannel::new(155.2e6, if am { ConvMode::Am } else { ConvMode::Fm }) };
            let (calls, starts, _) = run_systems(2_400_000.0, 4.0, &mut txs, vec![row], vec![sys]);
            assert_eq!(starts, 1);
            assert!(calls.iter().all(|(.., json)| json.contains("\"signals\":[\"ALERT\"]")), "{calls:?}");
            calls.len()
        };
        assert_eq!(kept(false, 0.92, None), 0, "nobody's: judged by its level");
        assert_eq!(kept(false, 0.92, Some(PatternKind::Long)), 1, "a 1 s alert heard a little short");
        assert_eq!(kept(false, 0.7, Some(PatternKind::Beep)), 1, "a beep that is a signal");
        assert_eq!(kept(false, 0.7, Some(PatternKind::Long)), 0, "too short to be the alert");
        assert_eq!(kept(true, 2.0, Some(PatternKind::Long)), 1, "airband: named, so no whistle");
    }

    /// An airband channel that opens on weak steady carriers (a whistle, hiss) and hears strong speech
    /// learns to sit between them ([`AutoSquelch`]): later weak ones no longer open it, but for a probe.
    #[test]
    fn the_squelch_learns_to_keep_out_steady_openings() {
        let weak = |on: Vec<(f64, f64)>| Tx { offset_hz: 200_000.0, snr_db: 14.0, on, ph: 0.0, am: true, audio: Vec::new() };
        let mut txs = vec![
            weak(vec![(1.0, 2.5), (4.0, 5.5), (7.0, 8.5)]),
            Tx { offset_hz: 200_000.0, snr_db: 35.0, on: vec![(10.0, 12.0), (14.0, 16.0), (18.0, 20.0)], ph: 0.0, am: true, audio: syllables(2.0) },
            weak(vec![(22.0, 23.5), (25.0, 26.5), (28.0, 29.5), (31.0, 32.5)]),
        ];
        let air = |auto_squelch| ConvChannel { talkgroup: Some(1), auto_squelch, ..ConvChannel::new(155.2e6, ConvMode::Am) };
        let opened_after = |calls: &[(Call, usize, String)]| calls.iter().filter(|(c, ..)| c.start_s > 21.0).count();
        let (calls, ..) = run(1_200_000.0, 33.5, &mut txs, vec![air(true)]);
        assert_eq!(calls.iter().filter(|(c, ..)| c.start_s > 9.0 && c.start_s < 21.0).count(), 3, "the speech, all of it");
        assert_eq!(opened_after(&calls), 1, "after it: one probe of the four");
        // Not learning: every one opens.
        for t in txs.iter_mut() {
            t.ph = 0.0;
        }
        let (calls, ..) = run(1_200_000.0, 33.5, &mut txs, vec![air(false)]);
        assert_eq!(opened_after(&calls), 4);
    }

    /// A spur (a steady, unmodulated line) in an AM channel from the start,
    /// 4 dB over the channel's noise (under the squelch by band power, ~20 dB
    /// over it as a line): learned in the warm-up, it never opens the channel
    /// nor holds open the call of an aircraft beside it, 3 kHz away.
    #[test]
    fn am_spurs_are_learned() {
        let (fs, c) = (2_400_000.0, 155_000_000.0);
        let spur = |off: f64, on: (f64, f64)| Tx { offset_hz: off, snr_db: 4.0, on: vec![on], ph: 0.0, am: false, audio: vec![0.0; 8000 * 20] };
        let mut txs = vec![
            spur(200_000.0 - 3_000.0, (0.0, 12.0)),
            Tx { offset_hz: 200_000.0, snr_db: 15.0, on: vec![(6.0, 8.0)], ph: 0.0, am: true, audio: Vec::new() },
            // A channel with only a spur.
            spur(251_200.0, (0.0, 12.0)),
        ];
        let air = |freq: f64, tg: u32| ConvChannel { talkgroup: Some(tg), ..ConvChannel::new(freq, ConvMode::Am) };
        let (calls, starts, _) = run(fs, 12.0, &mut txs, vec![air(c + 200_000.0, 1), air(c + 250_000.0, 2)]);
        let got: Vec<(u32, f64)> = calls.iter().map(|(k, n, _)| (k.talkgroup, *n as f64 / 8000.0)).collect();
        assert_eq!(starts, 1, "{got:?}");
        let [(1, secs)] = got[..] else { panic!("{got:?}") };
        assert!((secs - 2.0).abs() < 0.25, "{secs:.2} s of 2 s");
    }

    #[test]
    fn am_rows_and_codes() {
        let f = 121_500_000.0;
        assert!(Access::parse(ConvMode::Am, "").unwrap().is_none());
        assert!(Access::parse(ConvMode::Am, "151.4").is_err());
        let a = ConvChannel::new(f, ConvMode::Am);
        assert_eq!(a.analog.half_bw_hz, crate::dsp::am::HALF_BW_VHF);
        assert_eq!(ConvChannel::new(243e6, ConvMode::Am).analog.half_bw_hz, crate::dsp::am::HALF_BW_UHF);
        let twice = Conventional::check(&[a.clone(), ConvChannel { talkgroup: Some(9), ..a.clone() }]).unwrap_err();
        assert!(twice.contains("is AM — it has no tone"), "{twice}");
        let mut narrow = ConvChannel::new(f, ConvMode::Fm);
        narrow.access = Access::parse(ConvMode::Fm, "100.0").unwrap();
        let mut wide = ConvChannel::new(f, ConvMode::Fm);
        wide.analog.half_bw_hz = 8000.0;
        let bw = Conventional::check(&[narrow, wide]).unwrap_err();
        assert!(bw.contains("different bandwidths"), "{bw}");
    }

    #[test]
    fn fm_calls_detected_split_and_leakage_ignored() {
        let fs = 2_400_000.0;
        let c = 155_000_000.0;
        let mut txs = vec![
            // Two transmissions 1.5 s apart (> the 1 s call timeout): two calls.
            Tx { offset_hz: 200_000.0, snr_db: 30.0, on: vec![(0.5, 2.5), (4.0, 5.0)], ph: 0.0, am: false, audio: Vec::new() },
            // A weak one, 15 dB above noise.
            Tx { offset_hz: 312_500.0, snr_db: 15.0, on: vec![(1.0, 3.0)], ph: 0.0, am: false, audio: Vec::new() },
            // A very strong neighbour (not a configured channel) 12.5 kHz from channel 3.
            Tx { offset_hz: -100_000.0, snr_db: 50.0, on: vec![(0.2, 5.5)], ph: 0.0, am: false, audio: Vec::new() },
        ];
        let chans = vec![fm(c + 200_000.0, 1), fm(c + 312_500.0, 2), fm(c - 87_500.0, 3), fm(c - 400_000.0, 4)];
        let (calls, starts, _) = run(fs, 6.0, &mut txs, chans);
        let by_tg = |tg: u32| calls.iter().filter(|(c, _, _)| c.talkgroup == tg).collect::<Vec<_>>();
        let a = by_tg(1);
        assert_eq!(a.len(), 2, "channel 1 calls: {:?}", calls.iter().map(|(c, n, _)| (c.talkgroup, c.start_s, *n)).collect::<Vec<_>>());
        let secs = |n: usize| n as f64 / 8000.0;
        assert!((secs(a[0].1) - 2.0).abs() < 0.15, "first call {:.2} s of audio", secs(a[0].1));
        assert!((secs(a[1].1) - 1.0).abs() < 0.15, "second call {:.2} s of audio", secs(a[1].1));
        assert!((a[0].0.start_s - 0.5).abs() < 0.1, "first call starts at {:.2} s", a[0].0.start_s);
        assert!(a[0].2.contains("\"audio_type\":\"analog\""));
        assert!(a[0].2.contains("\"error_count\":0,\"spike_count\":0}],\"errorList\":[],\"srcList\":["), "{}", a[0].2);
        let w = by_tg(2);
        assert_eq!(w.len(), 1);
        assert!((secs(w[0].1) - 2.0).abs() < 0.2, "weak call {:.2} s", secs(w[0].1));
        assert!(by_tg(3).is_empty(), "leakage from the neighbour made a call: {:?}", by_tg(3).iter().map(|(c, n, _)| (c.start_s, c.last_audio_s, *n)).collect::<Vec<_>>());
        assert!(by_tg(4).is_empty());
        assert_eq!(starts, 3);
    }

    /// The radio goes quiet for 5 s in the middle of a transmission: time
    /// goes on through the gap, so the call ends then (its 1 s timeout), the
    /// rest of the transmission is a call of its own at the right time, and
    /// the noise when the radio comes back opens nothing.
    #[test]
    fn a_gap_in_the_samples_moves_time_on() {
        let fs = 2_400_000.0;
        let c = 155_000_000.0;
        let mut txs = vec![Tx { offset_hz: 200_000.0, snr_db: 30.0, on: vec![(0.5, 2.0)], ph: 0.0, am: false, audio: Vec::new() }];
        let chans = vec![fm(c + 200_000.0, 1), fm(c + 312_500.0, 2), fm(c - 400_000.0, 3)];
        let (calls, starts, _) = run_gapped(fs, 4.0, &mut txs, chans, vec![conv_system("conv")], Some((1.2, 5.0)));
        let got: Vec<(u32, f64, f64)> = calls.iter().map(|(c, n, _)| (c.talkgroup, c.start_s, *n as f64 / 8000.0)).collect();
        assert_eq!(starts, 2, "calls: {got:?}");
        assert!(got.iter().all(|&(tg, _, _)| tg == 1), "the gap opened another channel: {got:?}");
        let (first, second) = (got[0], got[1]);
        assert!((first.1 - 0.5).abs() < 0.1 && (first.2 - 0.7).abs() < 0.2, "first call: {first:?}");
        // Air time 1.2 s + 5 s of gap.
        assert!((second.1 - 6.2).abs() < 0.2 && (second.2 - 0.8).abs() < 0.2, "second call: {second:?}");
    }

    #[test]
    fn fm_unit_ids_from_signalling() {
        use crate::dsp::inband::units::tests::{ffsk, fs_bits, mdc_bits, mdc_tones};
        // MDC1200 emergency at key-up, voice, a FleetSync 2400 ID at unkey.
        let mut audio = vec![0.0f32; 400];
        audio.extend(ffsk(&mdc_tones(&mdc_bits(0x00, 0x80, 0x1234)), 1200.0, 1800.0, 1200.0, 0.5));
        audio.extend((0..8000).map(|i| (2.0 * PI * 1000.0 * i as f64 / 8000.0).sin() as f32 * 0.5));
        audio.extend(ffsk(&fs_bits(101, 1234), 1200.0, 2400.0, 2400.0, 0.5));
        let secs = audio.len() as f64 / 8000.0;
        let c = 155_000_000.0;
        let mut txs = vec![Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(0.5, 0.5 + secs)], ph: 0.0, am: false, audio }];
        let (calls, _, _) = run(2_400_000.0, 3.5, &mut txs, vec![fm(c + 200_000.0, 1)]);
        assert_eq!(calls.len(), 1);
        let call = &calls[0].0;
        assert_eq!(call.sources.iter().map(|s| s.src).collect::<Vec<_>>(), vec![0x1234, 1011234]);
        assert!(call.emergency);
        assert!(calls[0].2.contains("\"src\":4660"), "{}", calls[0].2);
    }

    thread_local! {
        /// The [`Event::TonePattern`]s of this thread's last [`run_gapped`]s.
        static TONES: std::cell::RefCell<Vec<crate::trunk::PatternHeard>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Woodbridge FD's page as an FM channel carries it: told live, named
    /// by the system's signal (the chart's Quick Call II 147 / 131), and in
    /// the call JSON.
    #[test]
    fn fm_page_is_a_signal() {
        use crate::dsp::inband::pattern::PatternKind;
        use crate::dsp::inband::signal::Signal;
        TONES.with(|v| v.borrow_mut().clear());
        let mut audio = vec![0.0f32; 4000];
        for (f, secs) in [(467.2f64, 1.0f64), (1032.3, 3.0)] {
            let n0 = audio.len();
            audio.extend((0..(secs * 8000.0) as usize).map(|n| (0.4 * (2.0 * PI * f * (n0 + n) as f64 / 8000.0).sin()) as f32));
        }
        audio.extend(vec![0.0f32; 12000]);
        let secs = audio.len() as f64 / 8000.0;
        let c = 155_000_000.0;
        let mut txs = vec![Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(0.5, 0.5 + secs)], ph: 0.0, am: false, audio }];
        let page = Signal { id: "FD_PAGE".into(), pattern: PatternKind::TwoTone, hz: vec![470.5, 1034.7], digits: String::new(), knox: false, extra_pct: 0.0, talkgroups: vec!["1".into()] };
        let sys = SystemConfig { signals: vec![page], ..conv_system("wood") };
        // (The channel's row names it: a conventional system's talkgroup list doesn't.)
        let row = ConvChannel { info: Some(crate::trunk::Talkgroup { alpha_tag: "Fire Dispatch".into(), ..Default::default() }), ..fm(c + 200_000.0, 1) };
        let (calls, _, _) = run_systems(2_400_000.0, secs + 3.0, &mut txs, vec![row], vec![sys]);
        let tones = TONES.with(|v| v.borrow().clone());
        let pages: Vec<_> = tones.iter().filter(|t| t.pattern.kind == PatternKind::TwoTone).collect();
        assert_eq!(pages.len(), 1, "{tones:?}");
        assert_eq!((pages[0].signals.clone(), pages[0].talkgroup), (vec!["FD_PAGE".to_string()], 1));
        assert_eq!(pages[0].alpha_tag, "Fire Dispatch", "the tone names its talkgroup as the call does");
        assert_eq!(pages[0].pattern.format, Some("Quick Call II"));
        assert!((pages[0].pattern.hz[0] - 467.2).abs() < 3.0 && (pages[0].pattern.hz[1] - 1032.3).abs() < 5.0, "{:?}", pages[0].pattern);
        assert_eq!(calls.len(), 1);
        assert!(calls[0].2.contains("\"signals\":[\"FD_PAGE\"]"), "{}", calls[0].2);
    }

    #[test]
    fn fm_tone_heard() {
        use crate::dsp::inband::subaudible::{tests::dcs_dev, Tone};
        let c = 155_000_000.0;
        // 2 s of voice over a 151.4 Hz tone (500 Hz deviation), and over D023N (700 Hz).
        let voice = |i: usize| (2.0 * PI * 1000.0 * i as f64 / 8000.0).sin() * 0.5;
        let ctcss: Vec<f32> = (0..16_000).map(|i| (voice(i) + 0.1 * (2.0 * PI * 151.4 * i as f64 / 8000.0).sin()) as f32).collect();
        let dcs: Vec<f32> = dcs_dev(23, false, 700.0, 2.0, 8000.0).iter().enumerate().map(|(i, d)| (voice(i) + d / 5000.0) as f32).collect();
        let mut txs = vec![
            Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(0.5, 2.5)], ph: 0.0, am: false, audio: ctcss },
            Tx { offset_hz: 300_000.0, snr_db: 25.0, on: vec![(0.5, 2.5)], ph: 0.0, am: false, audio: dcs },
        ];
        let (calls, _, _) = run(2_400_000.0, 4.0, &mut txs, vec![fm(c + 200_000.0, 1), fm(c + 300_000.0, 2)]);
        let tone = |tg: u32| calls.iter().find(|(c, _, _)| c.talkgroup == tg).and_then(|(c, _, _)| c.tone).map(|h| h.tone);
        assert_eq!(tone(1), Some(Tone::Ctcss(1514)));
        assert_eq!(tone(2), Some(Tone::Dcs(23, false)));
        let json = &calls.iter().find(|(c, _, _)| c.talkgroup == 1).unwrap().2;
        assert!(json.contains("\"tone_mode\":\"search\",\"tone_detected\":\"151.4\",\"tone_confidence\":"), "{json}");
    }

    /// 8 kHz modulation: `secs` of a 1 kHz voice over `tone`.
    fn voice_over(tone: Option<Tone>, secs: f64) -> Vec<f32> {
        use crate::dsp::inband::subaudible::tests::dcs_dev;
        let n = (secs * 8000.0) as usize;
        let sub: Vec<f64> = match tone {
            Some(Tone::Ctcss(t)) => (0..n).map(|i| 500.0 * (2.0 * PI * t as f64 / 10.0 * i as f64 / 8000.0).sin()).collect(),
            Some(Tone::Dcs(c, inv)) => dcs_dev(c, inv, 700.0, secs, 8000.0),
            None => vec![0.0; n],
        };
        (0..n).map(|i| ((2.0 * PI * 1000.0 * i as f64 / 8000.0).sin() * 0.5 + sub[i] / 5000.0) as f32).collect()
    }

    /// Transmissions on one frequency, each (start s, tone), 1.5 s long.
    fn shared_run(rows: Vec<ConvChannel>, txs: &[(f64, Option<Tone>)], secs: f64) -> Run {
        let mut t: Vec<Tx> =
            txs.iter().map(|&(at, tone)| Tx { offset_hz: 200_000.0, snr_db: 25.0, on: vec![(at, at + 1.5)], ph: 0.0, am: false, audio: voice_over(tone, 1.5) }).collect();
        run(2_400_000.0, secs, &mut t, rows)
    }

    /// [`shared_run`]: (talkgroup, seconds) of each call, and the codes of transmissions no row took.
    fn shared_skipped(rows: Vec<ConvChannel>, txs: &[(f64, Option<Tone>)], secs: f64) -> (Vec<(u32, f64)>, Vec<String>) {
        let (calls, _, skipped) = shared_run(rows, txs, secs);
        (calls.iter().map(|(c, n, _)| (c.talkgroup, *n as f64 / 8000.0)).collect(), skipped.into_iter().map(|s| s.1).collect())
    }

    fn shared(rows: Vec<ConvChannel>, txs: &[(f64, Option<Tone>)], secs: f64) -> Vec<(u32, f64)> {
        shared_skipped(rows, txs, secs).0
    }

    fn toned(tone: &str, tg: u32) -> ConvChannel {
        ConvChannel { access: Access::parse(ConvMode::Fm, tone).unwrap(), ..fm(155_200_000.0, tg) }
    }

    #[test]
    fn rows_sharing_a_frequency_split_it_by_tone() {
        let ct = Some(Tone::Ctcss(1514));
        let dcs = Some(Tone::Dcs(23, false));
        let other = Some(Tone::Ctcss(1273));
        let rows = vec![toned("151.4", 1), toned("D023N", 2), toned("", 3)];
        let calls = shared(rows.clone(), &[(0.5, ct), (3.5, dcs), (6.5, None), (9.5, other)], 12.0);
        assert_eq!(calls.iter().map(|c| c.0).collect::<Vec<_>>(), vec![1, 2, 3, 3], "{calls:?}");
        // Nothing lost while the tone was found (all but the gate's attack).
        assert!(calls.iter().all(|c| c.1 > 1.4), "{calls:?}");
        // Back to back (0.5 s apart, inside the call timeout): still two calls.
        let calls = shared(rows, &[(0.5, ct), (2.5, dcs)], 5.0);
        assert_eq!(calls.iter().map(|c| c.0).collect::<Vec<_>>(), vec![1, 2], "{calls:?}");
        // No row without a tone: the others aren't recorded, but are reported (once each).
        let (calls, skipped) = shared_skipped(vec![toned("151.4", 1), toned("D023N", 2)], &[(0.5, other), (3.5, None), (6.5, dcs)], 9.0);
        assert_eq!(calls.iter().map(|c| c.0).collect::<Vec<_>>(), vec![2], "{calls:?}");
        assert_eq!(skipped, ["127.3", ""]);
    }

    /// Each call takes its own row's [`ConvChannel::denoise_db`], on one frequency too.
    #[test]
    fn a_call_is_denoised_as_its_row_says() {
        let rows = vec![ConvChannel { denoise_db: Some(12.0), ..toned("151.4", 1) }, toned("D023N", 2)];
        let (calls, ..) = shared_run(rows, &[(0.5, Some(Tone::Ctcss(1514))), (3.5, Some(Tone::Dcs(23, false)))], 6.0);
        assert_eq!(calls.iter().map(|(c, ..)| (c.talkgroup, c.denoise_db)).collect::<Vec<_>>(), [(1, Some(12.0)), (2, None)]);
    }

    #[test]
    fn access_codes_as_people_write_them() {
        let p25 = |t: &str| Access::parse(ConvMode::P25, t);
        let nac = |n| Ok(Some(Access::P25 { nac: Some(n), tg: None }));
        for t in ["293", "293 NAC", "NAC 293", "$293", "0x293", "nac 293"] {
            assert_eq!(p25(t), nac(0x293), "{t}");
        }
        assert_eq!(p25("1a2"), nac(0x1a2));
        for t in ["", "F7E", "$F7F", "S"] {
            assert_eq!(p25(t), Ok(None), "{t}");
        }
        assert!(p25("1234").is_err() && p25("xyz").is_err() && p25("NAC").is_err() && p25("TG 70000").is_err());
        assert_eq!(p25("NAC 293 TG 1"), Ok(Some(Access::P25 { nac: Some(0x293), tg: Some(1) })));
        assert_eq!(p25("293, TG1"), Ok(Some(Access::P25 { nac: Some(0x293), tg: Some(1) })));
        assert_eq!(p25("TG 46"), Ok(Some(Access::P25 { nac: None, tg: Some(46) })));
        assert_eq!(p25("F7E TG 46"), Ok(Some(Access::P25 { nac: None, tg: Some(46) })));
        assert_eq!(Access::P25 { nac: Some(0x2a), tg: None }.to_string(), "NAC 02A");
        assert_eq!(Access::P25 { nac: Some(0x2a), tg: Some(7) }.to_string(), "NAC 02A TG 7");
        // Code, Slot and Match TG: joined, and split back.
        let join = Access::join;
        assert_eq!(join(ConvMode::P25, "293", None, Some(1)), Ok(Some(Access::P25 { nac: Some(0x293), tg: Some(1) })));
        assert_eq!(join(ConvMode::P25, "", None, None), Ok(None));
        assert_eq!(join(ConvMode::Dmr, "CC1", Some(2), Some(201)), Ok(Some(Access::Dmr { cc: Some(1), slot: Some(2), tg: Some(201) })));
        assert_eq!(join(ConvMode::Dmr, "CC1 TS2 TG201", Some(2), None), Ok(Some(Access::Dmr { cc: Some(1), slot: Some(2), tg: Some(201) })));
        assert!(join(ConvMode::Dmr, "CC1 TS2", Some(1), None).is_err(), "two slots");
        assert!(join(ConvMode::P25, "293", Some(1), None).is_err(), "P25 has no slots");
        assert!(join(ConvMode::Fm, "151.4", None, Some(1)).is_err(), "FM names no talkgroup");
        assert!(join(ConvMode::Am, "", None, Some(1)).is_err());
        assert!(join(ConvMode::Nxdn(crate::nxdn::Rate::N48), "5", None, Some(70_000)).is_err());
        for (mode, a) in [
            (ConvMode::P25, Access::P25 { nac: Some(0x293), tg: Some(1) }),
            (ConvMode::P25, Access::P25 { nac: None, tg: Some(1) }),
            (ConvMode::Dmr, Access::Dmr { cc: Some(1), slot: Some(2), tg: None }),
            (ConvMode::Nxdn(crate::nxdn::Rate::N48), Access::Nxdn { ran: Some(5), tg: Some(201) }),
            (ConvMode::Fm, Access::parse(ConvMode::Fm, "D023N").unwrap().unwrap()),
        ] {
            let (code, slot, tg) = a.parts();
            assert_eq!(join(mode, &code, slot, tg), Ok(Some(a)), "{a}");
        }
        assert_eq!(Access::P25 { nac: Some(0x293), tg: Some(1) }.parts(), ("293".into(), None, Some(1)));
        let dmr = |t: &str| Access::parse(ConvMode::Dmr, t);
        let d = |cc, slot, tg| Ok(Some(Access::Dmr { cc, slot, tg }));
        assert_eq!(dmr("CC1"), d(Some(1), None, None));
        assert_eq!(dmr("1"), d(Some(1), None, None));
        assert_eq!(dmr("CC1 TS2 TG201"), d(Some(1), Some(2), Some(201)));
        assert_eq!(dmr("CC 1 TG 201 SL 2"), d(Some(1), None, Some(201)));
        assert_eq!(dmr("cc 7, slot 1"), d(Some(7), Some(1), None));
        assert_eq!(dmr("TG 3100"), d(None, None, Some(3100)));
        assert_eq!(dmr(""), Ok(None));
        assert_eq!(dmr("CC16"), Err("CC 16: a colour code is 0–15".into()));
        assert_eq!(dmr("TS3"), Err("TS 3: the slot is 1 or 2".into()));
        assert!(dmr("CC").is_err() && dmr("foo 2").is_err());
        assert_eq!(dmr("cc1 ts2 tg201").unwrap().unwrap().to_string(), "CC 1 TS 2 TG 201");
        assert_eq!(Access::parse(ConvMode::Fm, "023 DPL"), Ok(Some(Access::Tone(Tone::Dcs(23, false)))));
    }

    #[test]
    fn rows_that_cant_share() {
        let p25 = ConvChannel { mode: ConvMode::P25, ..toned("", 9) };
        assert!(check_channels(&[toned("151.4", 1), p25.clone()]).unwrap_err().contains("different modes"));
        assert!(check_channels(&[p25.clone(), p25.clone()]).unwrap_err().contains("listed twice without a NAC"));
        let nac = |t: &str| ConvChannel { access: Access::parse(ConvMode::P25, t).unwrap(), ..p25.clone() };
        assert!(check_channels(&[nac("293"), nac("$293")]).unwrap_err().contains("two rows for NAC 293"));
        assert!(check_channels(&[nac("293"), nac("1A2"), p25.clone()]).is_ok());
        assert!(check_channels(&[toned("151.4", 1), toned("151.4", 2)]).unwrap_err().contains("two rows for 151.4"));
        assert!(check_channels(&[toned("151.4", 1), toned("", 2), toned("D023N", 3)]).is_ok());
    }

    /// Unencrypted P25 transmissions `(start s, NAC, talkgroup)` on the
    /// frequency of `rows` (155.05 MHz): the calls concluded with their JSON,
    /// and the codes no row took.
    /// A P25 repeater 700 Hz high (4.5 ppm at 155.05 MHz), heard twice on a
    /// source with AutoTune: a row asked to scores the source from its calls,
    /// and its calls keep saying the whole offset once the channel is
    /// corrected; a row not asked to leaves the source alone.
    #[test]
    fn a_tune_ref_row_scores_its_source_and_keeps_the_whole_offset() {
        use crate::p25::synth::{dibits, imbe, modulate, Tx};
        let run = |tune_ref: bool| {
            let (fs, center, freq, err_hz) = (480_000.0, 155_000_000.0, 155_050_000.0, 700.0);
            let mut x = 3u32;
            let mut pad = |n: usize| -> Vec<u8> {
                (0..n)
                    .map(|_| {
                        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                        (x >> 30) as u8
                    })
                    .collect()
            };
            let mut iq = vec![Complex32::default(); (fs * 9.0) as usize];
            for at in [0.3, 5.0] {
                let tx = Tx { nac: 0x293, talkgroup: 1, source: 42, cipher: None, voice: (0..90).map(imbe).collect() };
                let mut d = pad(1200);
                d.extend(dibits(&tx.frames()));
                d.extend(pad(1200));
                let mut ph = 0.0;
                for (k, v) in modulate(&d, fs, freq - center + err_hz, 0.3, &mut ph).into_iter().enumerate() {
                    if let Some(s) = iq.get_mut((at * fs) as usize + k) {
                        *s += v;
                    }
                }
            }
            crate::nxdn::synth::add_noise(&mut iq, 0.003, &mut 9);
            let row = ConvChannel { talkgroup: Some(1), tune_ref, ..ConvChannel::new(freq, ConvMode::P25) };
            let cfg = EngineConfig {
                sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: true, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
                conventional: vec![row],
                systems: vec![conv_system("conv")],
                ..Default::default()
            };
            let e = Engine::new(cfg).unwrap();
            for c in iq.chunks(32_768) {
                e.push_iq(0, c);
            }
            e.finish();
            let errs: Vec<f64> = e.drain_events().into_iter().filter_map(|ev| if let Event::Concluded(k) = ev { Some(k.record.freq_error as f64) } else { None }).collect();
            (e.status().sources[0], errs)
        };
        let (tuned, errs) = run(true);
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(errs.iter().all(|e| (e - 700.0).abs() < 120.0), "the whole offset, corrected or not: {errs:?}");
        let ppm = tuned.error_ppm.expect("scored");
        assert!((ppm - 4.51).abs() < 0.8 && tuned.applied_ppm == ppm, "{tuned:?}");
        let (left, _) = run(false);
        assert_eq!((left.error_ppm, left.applied_ppm), (None, 0.0));
    }

    fn p25_calls(txs: &[(f64, u16, u16)], rows: Vec<ConvChannel>, secs: f64) -> (Vec<(Call, String)>, Vec<String>) {
        p25_calls_of(txs, rows, secs, Talkgroups::new())
    }

    /// [`p25_calls`], with the system's talkgroup file.
    fn p25_calls_of(txs: &[(f64, u16, u16)], rows: Vec<ConvChannel>, secs: f64, talkgroups: Talkgroups) -> (Vec<(Call, String)>, Vec<String>) {
        let e = p25_engine(txs, rows, secs, talkgroups, false);
        let (mut calls, mut skipped) = (Vec::new(), Vec::new());
        for ev in e.drain_events() {
            match ev {
                Event::Concluded(k) => calls.push((k.call.clone(), k.record.to_json())),
                Event::ConvSkipped { code, .. } => skipped.push(code),
                _ => {}
            }
        }
        (calls, skipped)
    }

    /// [`p25_calls_of`]'s engine, run to the end (`tapes`: its channels taped).
    fn p25_engine(txs: &[(f64, u16, u16)], rows: Vec<ConvChannel>, secs: f64, talkgroups: Talkgroups, tapes: bool) -> Engine {
        use crate::p25::synth::{dibits, imbe, modulate, Tx};
        let (fs, center, freq) = (480_000.0, 155_000_000.0, 155_050_000.0);
        let mut x = 3u32;
        let mut pad = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 30) as u8
                })
                .collect()
        };
        let mut iq = vec![Complex32::default(); (fs * secs) as usize];
        for &(at, nac, talkgroup) in txs {
            let tx = Tx { nac, talkgroup, source: 42, cipher: None, voice: (0..36).map(imbe).collect() };
            let mut d = pad(1200);
            d.extend(dibits(&tx.frames()));
            d.extend(pad(1200));
            let mut ph = 0.0;
            for (k, v) in modulate(&d, fs, freq - center, 0.3, &mut ph).into_iter().enumerate() {
                if let Some(s) = iq.get_mut((at * fs) as usize + k) {
                    *s += v;
                }
            }
        }
        crate::nxdn::synth::add_noise(&mut iq, 0.003, &mut 9);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: rows.into_iter().map(|r| ConvChannel { freq_hz: freq, ..r }).collect(),
            systems: vec![SystemConfig { talkgroups, ..conv_system("conv") }],
            tapes,
            ..Default::default()
        };
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(32_768) {
            e.push_iq(0, c);
        }
        e.finish();
        e
    }

    /// A P25 row: its code (NAC / talkgroup), the number it files under, its name.
    fn p25_row(code: &str, tg: Option<u32>, name: &str) -> ConvChannel {
        let info = (!name.is_empty()).then(|| Talkgroup { alpha_tag: name.into(), ..Default::default() });
        ConvChannel { access: Access::parse(ConvMode::P25, code).unwrap(), talkgroup: tg, info, ..ConvChannel::new(155_050_000.0, ConvMode::P25) }
    }

    /// (filed under, the air's, name) of each call.
    fn filed(calls: &[(Call, String)]) -> Vec<(u32, Option<u32>, String)> {
        calls.iter().map(|(c, _)| (c.talkgroup, c.talkgroup_ota, c.talkgroup_info.as_ref().map_or(String::new(), |t| t.alpha_tag.clone()))).collect()
    }

    #[test]
    fn p25_rows_file_under_their_number_and_keep_the_airs() {
        // No number: the air's, which the record names as the air's too.
        let (calls, _) = p25_calls(&[(0.3, 0x293, 1)], vec![p25_row("", None, "")], 3.0);
        assert_eq!(filed(&calls), [(1, Some(1), String::new())]);
        assert!(calls[0].1.contains(r#""talkgroup":1,"talkgroup_ota":1,"#), "{}", calls[0].1);
        // The NAC the frames carried, and what kind of call it was.
        assert!(calls[0].1.contains(r#""nac":"293","#) && calls[0].1.contains(r#""system_type":"conventional","voice_mode":"p25","#), "{}", calls[0].1);
        // A number of its own: filed under it, the air's kept.
        let (calls, _) = p25_calls(&[(0.3, 0x293, 1)], vec![p25_row("", Some(46012), "Townville PD")], 3.0);
        assert_eq!(filed(&calls), [(46012, Some(1), "Townville PD".into())]);
        assert!(calls[0].1.contains(r#""talkgroup":46012,"talkgroup_ota":1,"#), "{}", calls[0].1);
    }

    #[test]
    fn p25_rows_split_a_frequency_by_talkgroup() {
        let rows = vec![p25_row("293 TG 1", Some(45351), "Townville PW"), p25_row("293 TG 2", Some(45353), "Townville Parks"), p25_row("293", None, "Townville (other)")];
        let txs = [(0.3, 0x293, 1), (3.3, 0x293, 2), (6.3, 0x293, 7), (9.3, 0x4f1, 1)];
        let (calls, skipped) = p25_calls(&txs, rows, 12.0);
        assert_eq!(
            filed(&calls),
            [(45351, Some(1), "Townville PW".into()), (45353, Some(2), "Townville Parks".into()), (7, Some(7), "Townville (other)".into())]
        );
        assert_eq!(skipped, ["NAC 4F1 TG 1"]);
    }

    /// A conventional channel's tape marks a slot on from the block its call opened in, and off
    /// while no row takes its traffic: what a replay keeps is what the recorder did.
    #[test]
    fn a_conventional_tape_marks_what_its_rows_refused() {
        let slot0 = |rows: Vec<ConvChannel>| {
            let e = p25_engine(&[(0.3, 0x293, 1), (3.3, 0x293, 2)], rows, 6.0, Talkgroups::default(), true);
            let tapes = e.take_voice_tapes();
            assert!(!tapes.is_empty() && tapes.iter().all(|t| t.preroll_s.is_none()), "conventional");
            tapes.iter().map(|t| t.marks.iter().map(|m| m.slots[0]).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let marks = slot0(vec![p25_row("293 TG 1", None, "")]);
        assert!(marks.iter().all(|m| m[0]), "on from the first block: {marks:?}");
        assert!(marks.iter().flatten().any(|on| !on), "TG 2 refused: {marks:?}");
        let marks = slot0(vec![p25_row("293", None, "")]);
        assert!(marks.iter().flatten().all(|&on| on), "nothing refused: {marks:?}");
    }

    /// The talkgroup file's Ignore holds for a row with names of its own, and
    /// for a talkgroup only the air names.
    #[test]
    fn an_ignored_talkgroup_is_not_recorded_whatever_names_it() {
        let file = |tg: u32, ignore: bool| Talkgroups::from([(tg, Talkgroup { number: tg, alpha_tag: "File".into(), ignore, ..Default::default() })]);
        let named = || vec![p25_row("", Some(46012), "Townville PD")];
        let (calls, _) = p25_calls_of(&[(0.3, 0x293, 1)], named(), 3.0, file(46012, false));
        assert_eq!(filed(&calls), [(46012, Some(1), "Townville PD".into())]);
        let (calls, _) = p25_calls_of(&[(0.3, 0x293, 1)], named(), 3.0, file(46012, true));
        assert_eq!(filed(&calls), []);
        let (calls, _) = p25_calls_of(&[(0.3, 0x293, 1)], vec![p25_row("", None, "")], 3.0, file(1, true));
        assert_eq!(filed(&calls), []);
    }

    #[test]
    fn a_new_talkgroup_on_a_folding_row_is_a_new_call() {
        // Back to back, within the call timeout: two calls, one number.
        let (calls, _) = p25_calls(&[(0.3, 0x293, 1), (1.5, 0x293, 2)], vec![p25_row("", Some(46012), "")], 4.0);
        assert_eq!(filed(&calls), [(46012, Some(1), String::new()), (46012, Some(2), String::new())]);
    }

    #[test]
    fn analog_records_name_no_air_talkgroup() {
        let mut txs = [Tx { offset_hz: 200_000.0, snr_db: 30.0, on: vec![(0.5, 2.0)], ph: 0.0, am: false, audio: Vec::new() }];
        let (calls, ..) = run(2_400_000.0, 4.0, &mut txs, vec![fm(155.2e6, 5)]);
        let [(c, _, json)] = &calls[..] else { panic!("{} calls", calls.len()) };
        assert_eq!((c.talkgroup, c.talkgroup_ota), (5, None));
        assert!(!json.contains("talkgroup_ota"), "{json}");
        assert!(json.contains(r#""nac":"","#) && json.contains(r#""voice_mode":"fm","#), "{json}");
    }
}

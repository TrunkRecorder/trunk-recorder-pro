//! In-band signalling: what a call's voice carries besides speech, and the
//! detectors that find it, each a [`Detector`] over the call's audio:
//!
//! - [`units`]: MDC1200 and FleetSync unit IDs (analog FM);
//! - [`subaudible`]: the CTCSS tone or DCS code under the voice (analog FM);
//! - [`audio`]: DTMF and KNOX digits, call progress tones and the single
//!   tones paging is made of (P25 Phase 1, analog, and a half-rate radio
//!   that sends no tone frames).
//!
//! A half-rate (AMBE+2) radio whose vocoder recognises a tone sends a tone
//! frame naming it (TIA-102.BABA-A §16) instead, which the vocoder plays
//! ([`crate::mbe::Decoder::tone`]) and the frame carries
//! ([`crate::trunk::frames::VoiceFrame::tone`]). A call gathers all of it in
//! one place ([`crate::trunk::inband::InBand`]). [`pattern`] makes its tones
//! into the signals they are (a page, a DTMF string, a Morse ID), [`signal`]
//! names those by a system's signals, and [`tables`] has the paging plans.

use std::fmt;
use std::ops::Range;

pub mod audio;
pub mod pattern;
pub mod signal;
pub mod subaudible;
pub mod tables;
pub mod units;

/// What a detector listens to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    /// The call's audio.
    Voice,
    /// FM: the audio before the voice high-pass (where CTCSS and DCS are).
    Subaudible,
}

/// Some of a call's audio, for its detectors.
pub struct Chunk<'a> {
    pub audio: &'a [f32],
    /// The call's sample `audio` starts at.
    pub at: usize,
    /// What the vocoder's tone frames already named (samples of the call's
    /// audio): a detector leaves those alone.
    pub named: &'a [Range<usize>],
}

/// Something a call's voice carried.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    /// A unit ID burst: who is talking.
    Unit(units::UnitId),
    /// The sub-audible tone or code, as now read (each new reading).
    Code(subaudible::ToneHeard),
    /// A tone that ended.
    Tone(ToneSeg),
}

/// A detector of one kind of in-band signalling, one per call.
pub trait Detector: Send {
    fn tap(&self) -> Tap {
        Tap::Voice
    }
    fn push(&mut self, chunk: &Chunk, out: &mut Vec<Found>);
    /// The call's audio is all in: what it was still in the middle of.
    fn finish(&mut self, _out: &mut Vec<Found>) {}
    /// In the middle of something since this sample of the call's audio:
    /// what came just before it may still belong with it.
    fn busy_since(&self) -> Option<usize> {
        None
    }
}

/// DTMF's and KNOX's low (row) and high (column) tones, Hz, and the key at
/// each row and column.
pub const DTMF_HZ: ([f32; 4], [f32; 4]) = ([697.0, 770.0, 852.0, 941.0], [1209.0, 1336.0, 1477.0, 1633.0]);
pub const KNOX_HZ: ([f32; 4], [f32; 4]) = ([606.0, 672.0, 743.0, 820.0], [1052.0, 1162.0, 1279.0, 1430.0]);
pub const KEYS: [[char; 4]; 4] = [['1', '2', '3', 'A'], ['4', '5', '6', 'B'], ['7', '8', '9', 'C'], ['*', '0', '#', 'D']];

/// The tones the audio detector hears, Hz (lowest, highest).
pub const AUDIO_TONE_HZ: (f32, f32) = (300.0, 3500.0);
/// The tones a P25 Phase 2 tone frame can name, Hz: IDs 5–122, 31.25 Hz apart
/// ([`ToneKind::from_tone_id`]).
pub const FRAME_TONE_HZ: (f32, f32) = (31.25 * 5.0, 31.25 * 122.0);

/// Two tones from the audio this far apart at least, a share of the higher, are two; nearer, one
/// ([`audio_same`]). The audio measures a tone to a few tenths of a percent (a short one less
/// closely): Quick Call II's neighbours are 2.7 % apart, 321.7 → 339.6 Hz only 18 Hz (140/141, a
/// page on the air), and a long alert's reading may move 1.8 % part way. (From tone frames, their
/// 31.25 Hz steps say it: `pattern`'s.)
pub const AUDIO_APART: f32 = 0.02;

/// Whether two tones from the audio, `a` and `b` Hz, are one ([`AUDIO_APART`]).
pub fn audio_same(a: f32, b: f32) -> bool {
    (a - b).abs() < AUDIO_APART * a.max(b)
}

/// A tone broken by a gap this short, s, is one: a vocoder's frame, or a block of the audio (20 ms).
pub const BRIDGE_S: f32 = 0.021;
/// A tone held this long at least, s, broken by a gap this long at most, s, is one: pages heard on
/// the air drop out that long. (A pulsed tone's gaps are longer than a frame, its pulses mostly shorter.)
pub const LONG_BRIDGE_S: (f32, f32) = (0.5, 0.1);

/// Whether a tone held `held_s`, a gap of `gap_s`, then the same tone again, is one tone: the one rule
/// for bridging a gap, the audio detector's for its tones (at the tone's level) and `pattern`'s for
/// tone frames'.
pub fn bridges(held_s: f32, gap_s: f32) -> bool {
    gap_s <= BRIDGE_S || (gap_s <= LONG_BRIDGE_S.1 && held_s >= LONG_BRIDGE_S.0)
}

/// A tone shorter than this, s, is no signal alone: from the audio, a Morse dot at 13 WPM or
/// faster, as often a blip of speech (the detector's [`ToneSeg::doubtful`]); from tone frames, a
/// frame or two of the vocoder misreading speech. (Inside a pattern it still counts: a Morse dot.)
pub const MIN_TONE_S: f32 = 0.06;
/// From the audio, a beep alone this long at least, s: speech holds a harmonic steady for 60–80 ms
/// now and then (about one call in eight on CLMRN, 2026-10-21). Shorter ones still count inside a
/// pattern (a Morse dot, a warble's step).
pub const LONE_BEEP_S: f32 = 0.15;
/// From the audio, a DTMF or KNOX key alone this long at least, s.
pub const LONE_KEY_S: f32 = 0.1;

/// Where a signal's tone can be heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneReach {
    /// In the audio (and in tone frames, where it's within their range).
    Audio,
    /// Outside the audio band, within a tone frame's: only a P25 Phase 2 tone frame can carry it.
    FramesOnly,
    /// Neither: no source can ever match it.
    Nowhere,
}

impl ToneReach {
    /// Where a tone of `hz` can be heard: a tone heard within its tolerance
    /// ([`tables::tolerance`]) falls in the audio band, or a tone frame's range.
    pub fn of(hz: f32) -> ToneReach {
        let within = |(lo, hi): (f32, f32), tol: f32| hz > 0.0 && hz + tol >= lo && hz - tol <= hi;
        if within(AUDIO_TONE_HZ, tables::tolerance(hz, false)) {
            ToneReach::Audio
        } else if within(FRAME_TONE_HZ, tables::tolerance(hz, true)) {
            ToneReach::FramesOnly
        } else {
            ToneReach::Nowhere
        }
    }
}

/// A key's two tones on `grid` (DTMF_HZ or KNOX_HZ), Hz, low first.
pub fn key_hz(grid: &([f32; 4], [f32; 4]), key: char) -> Option<(f32, f32)> {
    (0..4).flat_map(|r| (0..4).map(move |c| (r, c))).find(|&(r, c)| KEYS[r][c] == key).map(|(r, c)| (grid.0[r], grid.1[c]))
}

/// What a tone is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToneKind {
    /// `0`–`9`, `A`–`D`, `*`, `#`.
    Dtmf(char),
    Knox(char),
    /// Its two frequencies, Hz, lower first (350+440 dial, 440+480 ringback, 480+620 busy).
    CallProgress(u16, u16),
    /// Hz.
    Single(f32),
}

/// Tone IDs 128–143 (DTMF) and 144–159 (KNOX): their digits, in ID order.
const DIGITS: [char; 16] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', '*', '#'];

impl ToneKind {
    /// A tone frame's tone (TIA-102.BABA-A Table 19). None: a reserved ID,
    /// or 255 (no tone: zero amplitude).
    pub fn from_tone_id(id: u8) -> Option<ToneKind> {
        Some(match id {
            5..=122 => ToneKind::Single(31.25 * id as f32),
            128..=143 => ToneKind::Dtmf(DIGITS[id as usize - 128]),
            144..=159 => ToneKind::Knox(DIGITS[id as usize - 144]),
            160 => ToneKind::CallProgress(350, 440),
            161 => ToneKind::CallProgress(440, 480),
            162 => ToneKind::CallProgress(480, 620),
            163 => ToneKind::CallProgress(350, 490),
            _ => return None,
        })
    }

    /// The call JSON's `type`.
    pub fn name(&self) -> &'static str {
        match self {
            ToneKind::Dtmf(_) => "dtmf",
            ToneKind::Knox(_) => "knox",
            ToneKind::CallProgress(..) => "call_progress",
            ToneKind::Single(_) => "tone",
        }
    }
}

/// The call JSON's `value`: `5`, `350+440`, `343.75`.
impl fmt::Display for ToneKind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ToneKind::Dtmf(c) | ToneKind::Knox(c) => write!(f, "{c}"),
            ToneKind::CallProgress(a, b) => write!(f, "{a}+{b}"),
            ToneKind::Single(hz) => write!(f, "{}", (hz * 100.0).round() / 100.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Named by the vocoder's tone frames.
    Frame,
    /// Found in the audio.
    Audio,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Origin::Frame => "frame",
            Origin::Audio => "audio",
        }
    }
}

/// One tone, unbroken, in a call's audio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneSeg {
    pub kind: ToneKind,
    /// Where it starts in the call's audio, and how long it lasts: samples.
    pub start: usize,
    pub len: usize,
    /// Tone frames: the loudest level they named (AD, 0–127).
    pub level: Option<u8>,
    pub origin: Origin,
    /// From the audio, but not a tone alone: too short (under 60 ms: a Morse dot at 13 WPM or
    /// faster, as often a blip of speech), or with a voice's pitch under it (speech's held
    /// harmonic, or a tone in hiss). Only Morse reads these, among tones at their pitch; a call's
    /// tones leave them out once read (`trunk::inband`'s settling).
    pub doubtful: bool,
}

impl ToneSeg {
    /// Where it is in the call's audio, samples.
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start..self.start + self.len
    }
}

/// Either side of a tone, what is changed of the audio around it but not of the tone ([`crate::denoise`],
/// [`crate::loudness`]) leaves this much as the tone is, then fades into the rest over [`TONE_FADE`].
const TONE_PAD: usize = 160;
pub const TONE_FADE: usize = 80;

/// The tone at `r` of `len` samples of audio, with what's left as it is either side of it.
pub fn beside_tone(r: &std::ops::Range<usize>, len: usize) -> std::ops::Range<usize> {
    r.start.saturating_sub(TONE_PAD)..r.end.saturating_add(TONE_PAD).min(len)
}

/// A tone frame's level AD as dBm0: 127 is +3.17 dBm0, 0.711 dB a step
/// (TIA-102.BABA-A §16.2).
pub fn level_dbm0(ad: u8) -> f64 {
    3.17 - 0.711 * (127 - ad.min(127)) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_ids_name_table_19() {
        assert_eq!(ToneKind::from_tone_id(128), Some(ToneKind::Dtmf('0')));
        assert_eq!(ToneKind::from_tone_id(143), Some(ToneKind::Dtmf('#')));
        assert_eq!(ToneKind::from_tone_id(138), Some(ToneKind::Dtmf('A')));
        assert_eq!(ToneKind::from_tone_id(145), Some(ToneKind::Knox('1')));
        assert_eq!(ToneKind::from_tone_id(162), Some(ToneKind::CallProgress(480, 620)));
        assert_eq!(ToneKind::from_tone_id(5), Some(ToneKind::Single(156.25)));
        assert_eq!(ToneKind::from_tone_id(11).map(|k| k.to_string()), Some("343.75".into()));
        for id in [0, 4, 123, 127, 164, 254, 255] {
            assert_eq!(ToneKind::from_tone_id(id), None, "{id}");
        }
    }

    /// Each dual tone's Annex T harmonics land near Table 19's frequencies:
    /// two harmonics of one fundamental only come close (KNOX's 1279 Hz
    /// comes out 1286–1299 Hz, ringback 425 + 496 Hz), so Table 19 names a
    /// tone and the vocoder's playback of it is that far off.
    #[test]
    fn dual_tones_match_annex_t() {
        for id in 128..=163u8 {
            let (f0, a, b) = crate::mbe::annex_t(id).unwrap();
            let want = match ToneKind::from_tone_id(id).unwrap() {
                ToneKind::Dtmf(c) => key_hz(&DTMF_HZ, c).map(|(a, b)| (a as f64, b as f64)).unwrap(),
                ToneKind::Knox(c) => key_hz(&KNOX_HZ, c).map(|(a, b)| (a as f64, b as f64)).unwrap(),
                ToneKind::CallProgress(lo, hi) => (lo as f64, hi as f64),
                ToneKind::Single(_) => unreachable!(),
            };
            let got = (f0 * a as f64, f0 * b as f64);
            let near = |g: f64, w: f64| (g / w - 1.0).abs() < 0.035;
            assert!(near(got.0, want.0) && near(got.1, want.1), "{id}: {got:?} vs {want:?}");
        }
    }

    #[test]
    fn levels_span_the_standards_range() {
        assert!((level_dbm0(127) - 3.17).abs() < 1e-9);
        assert!((level_dbm0(0) + 87.13).abs() < 0.01);
    }
}

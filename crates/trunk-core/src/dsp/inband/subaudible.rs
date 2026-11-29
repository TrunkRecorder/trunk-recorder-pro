//! Sub-audible tones on analog FM: which CTCSS tone or DCS code a call
//! carried, from the 8 kHz audio before the voice high-pass (Trunk
//! Recorder's `Tone` channel column; its PR #1137 names the JSON fields).
//!
//! ```text
//! audio (8 kHz) → low-pass, ÷8 → 1 kHz
//!   CTCSS: each of the 51 standard tones mixed to 0 Hz and summed over
//!          50 ms blocks. Every block: the strongest tone over the last
//!          250 ms against the median of all 51 (a real tone stands 20+ dB
//!          clear; voice, kept above 300 Hz by the radio, doesn't) and
//!          against the strongest more than 8 Hz away (DCS has many). Its
//!          frequency comes from how fast its sums turn from block to block
//!          (±10 Hz range, a fraction of a Hz after a few blocks), snapped
//!          to the nearest standard tone — so 150.0 and 151.4 Hz, or DCS's
//!          134.4 Hz turn-off and 136.5, aren't confused.
//!   DCS:   134.4 baud NRZ ([`crate::dsp::nrz`]), DC removed, summed over each bit by NPHASE
//!          slicers on staggered bit clocks; a slicer's last 23 bits within
//!          two bits of a code's 23-bit Golay word, and the same code again
//!          23 bits later, is a frame of that code. (Golay corrects three,
//!          but then a steady CTCSS tone, 192.8 Hz, reads as a DCS code.)
//! ```
//!
//! DCS words repeat continuously, so a word read from the wrong starting bit
//! can be another valid code (D023N and D047I are one signal): codes are
//! compared as classes of rotations, and a class is reported by its member
//! with normal polarity, first in the table.
//!
//! About 600 flops per 8 kHz sample (5 Mflop/s), on analog channels only,
//! while their carrier is up.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use num_complex::Complex32;

use super::{Chunk, Detector, Found, Tap};
use crate::dsp::nrz::{Decimator, Slicers, NPHASE};
use crate::dsp::fm::AUDIO_RATE;

/// The CTCSS tones, tenths of a hertz: the 38 every radio has (EIA), and
/// the 13 more that some do.
pub const CTCSS: [u16; 51] = merged(CTCSS_EIA, CTCSS_MORE);

/// The 38 CTCSS tones of the EIA standard, in order: the tones every radio
/// has, and FRS/GMRS privacy codes 1–38 on every brand.
pub const CTCSS_EIA: [u16; 38] = [
    670, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567,
    1622, 1679, 1738, 1799, 1862, 1928, 2035, 2107, 2181, 2257, 2336, 2418, 2503,
];

const CTCSS_MORE: [u16; 13] = [693, 1500, 1598, 1655, 1713, 1773, 1835, 1899, 1966, 1995, 2065, 2291, 2541];

/// The DCS codes, their octal digits read as a decimal number (D023 → 23):
/// Motorola's 83 (DPL) and scanners' extended set.
pub const DCS: [u16; 112] = merged(DPL, DCS_MORE);

/// Motorola's 83 DCS codes (DPL), in order: Motorola's FRS/GMRS privacy
/// codes 39–121 (other brands number them differently).
pub const DPL: [u16; 83] = [
    23, 25, 26, 31, 32, 43, 47, 51, 54, 65, 71, 72, 73, 74, 114, 115, 116, 125, 131, 132, 134, 143, 152, 155, 156, 162, 165, 172, 174, 205, 223,
    226, 243, 244, 245, 251, 261, 263, 265, 271, 306, 311, 315, 331, 343, 346, 351, 364, 365, 371, 411, 412, 413, 423, 431, 432, 445, 464, 465,
    466, 503, 506, 516, 532, 546, 565, 606, 612, 624, 627, 631, 632, 654, 662, 664, 703, 712, 723, 731, 732, 734, 743, 754,
];

const DCS_MORE: [u16; 29] = [6, 7, 15, 17, 21, 27, 36, 50, 53, 122, 145, 212, 225, 232, 246, 252, 255, 266, 274, 325, 332, 356, 446, 452, 454, 455, 462, 523, 526];

/// Two ascending lists as one (`N` = `A + B`).
const fn merged<const A: usize, const B: usize, const N: usize>(a: [u16; A], b: [u16; B]) -> [u16; N] {
    assert!(A + B == N);
    let mut out = [0; N];
    let (mut i, mut j, mut k) = (0, 0, 0);
    while k < N {
        if j == B || (i < A && a[i] < b[j]) {
            out[k] = a[i];
            i += 1;
        } else {
            out[k] = b[j];
            j += 1;
        }
        k += 1;
    }
    out
}

/// An FRS/GMRS privacy code: what those radios number a tone by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyCode {
    /// 1–38, a CTCSS tone: the same on every brand.
    Any(u8),
    /// 39–121, a DCS code: Motorola's number for it.
    Motorola(u8),
}

/// Whether `freq_hz` is an FRS/GMRS channel (1–22) or a GMRS repeater's
/// input: 462.550–462.725 MHz and 467.550–467.725 MHz, every 12.5 kHz.
pub fn frs_gmrs(freq_hz: f64) -> bool {
    [462_550_000.0, 467_550_000.0].iter().any(|&lo| {
        let off = freq_hz - lo;
        let step = (off / 12_500.0).round();
        (0.0..=14.0).contains(&step) && (off - step * 12_500.0).abs() <= 1_000.0
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Tenths of a hertz (151.4 Hz → 1514).
    Ctcss(u16),
    /// Code (octal digits as decimal), inverted ("I").
    Dcs(u16, bool),
}

impl fmt::Display for Tone {
    /// Trunk Recorder's form: `151.4`, `D023N`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match *self {
            Tone::Ctcss(t) => write!(f, "{}.{}", t / 10, t % 10),
            Tone::Dcs(c, inv) => write!(f, "D{c:03}{}", if inv { 'I' } else { 'N' }),
        }
    }
}

impl Tone {
    /// A channel's Tone as people write it — Trunk Recorder's `151.4` /
    /// `D023N`, RadioReference's `151.4 PL` / `023 DPL`, and `PL 151.4`,
    /// `151.4 Hz`, `D023`, `023`, `D023I`. Empty, `0`, `S` (Trunk Recorder's
    /// search) and `CSQ`: none. A bare number is a CTCSS tone when it is one
    /// (`100`), else a DCS code (`023`).
    pub fn parse(text: &str) -> Result<Option<Tone>, String> {
        let up = text.trim().to_uppercase();
        if ["", "0", "0.0", "S", "SEARCH", "CSQ", "NONE", "OFF", "ANY"].contains(&up.as_str()) {
            return Ok(None);
        }
        let words: Vec<&str> = up.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
        let dcs_word = words.iter().any(|w| ["DPL", "DCS", "CDCSS", "DTCS"].contains(w));
        let body: String = words.iter().filter(|w| !["PL", "TPL", "CTCSS", "CTC", "HZ", "TONE", "DPL", "DCS", "CDCSS", "DTCS"].contains(w)).copied().collect();
        let body = body.strip_suffix("HZ").unwrap_or(&body);
        let bad = || format!("\"{}\" isn't a CTCSS tone (67.0–254.1 Hz) or a DCS code (like D023N)", text.trim());
        // DCS: [D]ddd[N|I|R].
        let d = body.strip_prefix('D');
        let (digits, inverted) = {
            let b = d.unwrap_or(body);
            match b.chars().last() {
                Some('N') => (&b[..b.len() - 1], false),
                Some('I' | 'R') => (&b[..b.len() - 1], true),
                _ => (b, false),
            }
        };
        let octal = !digits.is_empty() && digits.len() <= 3 && digits.chars().all(|c| ('0'..='7').contains(&c));
        let marked = d.is_some() || dcs_word || digits.len() != body.len();
        if marked || (octal && !body.contains('.') && Self::ctcss_near(body).is_none()) {
            if !octal {
                return Err(bad());
            }
            let code: u16 = digits.parse().map_err(|_| bad())?;
            return if DCS.contains(&code) { Ok(Some(Tone::Dcs(code, inverted))) } else { Err(format!("D{code:03} isn't a DCS code")) };
        }
        let hz: f32 = body.parse().map_err(|_| bad())?;
        if let Some(t) = Self::ctcss_near(body) {
            return Ok(Some(Tone::Ctcss(t)));
        }
        let nearest = *CTCSS.iter().min_by(|&&a, &&b| (a as f32 / 10.0 - hz).abs().total_cmp(&(b as f32 / 10.0 - hz).abs())).unwrap();
        if (nearest as f32 / 10.0 - hz).abs() <= 3.0 {
            Err(format!("{hz} Hz isn't a standard CTCSS tone — {}?", Tone::Ctcss(nearest)))
        } else {
            Err(bad())
        }
    }

    /// As it's shown: `151.4 Hz`, `D023N`.
    pub fn label(self) -> String {
        match self {
            Tone::Ctcss(_) => format!("{self} Hz"),
            Tone::Dcs(..) => self.to_string(),
        }
    }

    /// What an FRS/GMRS radio calls it on `freq_hz`: none off those
    /// channels, or for a tone they don't have. A DCS code by another name
    /// (D047I is D023N) is the code it is.
    pub fn privacy_code(self, freq_hz: f64) -> Option<PrivacyCode> {
        if !frs_gmrs(freq_hz) {
            return None;
        }
        let n = |i: usize, base: usize| (i + base + 1) as u8;
        match self {
            Tone::Ctcss(t) => CTCSS_EIA.iter().position(|&x| x == t).map(|i| PrivacyCode::Any(n(i, 0))),
            Tone::Dcs(..) => DPL.iter().position(|&c| Tone::Dcs(c, false).matches(self)).map(|i| PrivacyCode::Motorola(n(i, CTCSS_EIA.len()))),
        }
    }

    fn ctcss_near(body: &str) -> Option<u16> {
        let hz: f32 = body.parse().ok()?;
        CTCSS.iter().copied().find(|&t| (t as f32 / 10.0 - hz).abs() < 0.05)
    }

    /// Whether `heard` on the air satisfies a channel set to `self` (a DCS
    /// code is satisfied by any code that is the same signal).
    pub fn matches(self, heard: Tone) -> bool {
        match (self, heard) {
            (Tone::Dcs(c, i), Tone::Dcs(..)) => dcs_aliases(c, i).contains(&heard),
            _ => self == heard,
        }
    }
}

/// The tone a call carried, and the share of it that carried the tone (0–1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneHeard {
    pub tone: Tone,
    pub confidence: f32,
}

const DECIM: usize = 8;
const RATE: f32 = (AUDIO_RATE / DECIM as f64) as f32;
const DECIM_TAPS: usize = 129;
/// CTCSS block, samples at 1 kHz (50 ms), and blocks per decision window.
const BLOCK: usize = 50;
const WINDOW: usize = 5;
/// The strongest tone's power over the median of all of them, to count (a
/// power ratio: 20× is 13 dB, well under the 20+ dB a real tone stands clear).
const CTCSS_OVER_MEDIAN: f32 = 20.0;
/// … and over the strongest tone more than 8 Hz away.
const CTCSS_OVER_OTHERS: f32 = 10.0;
/// Snapped only this close to a standard tone, Hz.
const CTCSS_SNAP_HZ: f32 = 1.0;
const DCS_BAUD: f32 = 134.4;
/// A DCS frame is 23 bits (171 ms); one counts per code at most this often, samples.
const DCS_FRAME_GAP: u32 = 150;
/// A verdict needs at least this share of the call, and this many frames (DCS) or windows (CTCSS).
const MIN_CONFIDENCE: f32 = 0.3;
const MIN_COUNT: u32 = 2;

/// A DCS code's 23 bits as a slicer holds them: the first bit sent in bit
/// 22. Sent: the 9 code bits low first, then 0 0 1, then the 11 parity bits
/// of the Golay (23,12) code (generator 0xC75) over those 12, low first.
pub fn dcs_pattern(code: u16, inverted: bool) -> u32 {
    let data = (code / 100 % 10) << 6 | (code / 10 % 10) << 3 | (code % 10);
    let msg = 0b100 << 9 | data as u32;
    let mut reg = msg << 11;
    for i in (11..23).rev() {
        if reg >> i & 1 == 1 {
            reg ^= 0xc75 << (i - 11);
        }
    }
    let sent = (0..12).map(|i| msg >> i & 1).chain((0..11).map(|i| reg >> i & 1));
    let p = sent.enumerate().fold(0u32, |p, (i, b)| p | b << (22 - i));
    if inverted { !p & 0x7f_ffff } else { p }
}

/// The Golay (23,12) generator as a slicer holds a word: 0xC75 reversed.
const GOLAY_SLICED: u32 = 0xae3;

/// A slicer's word mod the generator: 0 for a Golay code word.
fn golay_syndrome(mut w: u32) -> usize {
    for i in (11..23).rev() {
        if w >> i & 1 == 1 {
            w ^= GOLAY_SLICED << (i - 11);
        }
    }
    w as usize
}

fn rotations(p: u32) -> impl Iterator<Item = u32> {
    (0..23).map(move |r| (p << r | p >> (23 - r)) & 0x7f_ffff)
}

/// The most wrong bits a DCS word is read through.
const DCS_FIX_BITS: u32 = 2;

struct DcsTable {
    /// Every code word → index (code × 2 + inverted).
    lookup: HashMap<u32, u16>,
    /// Syndrome → the errors (≤ DCS_FIX_BITS) that make it, or u32::MAX:
    /// more wrong than that (the code is perfect: one pattern ≤ 3 bits each).
    fix: Vec<u32>,
    /// Each index's class: the lowest index whose word is a rotation of its own.
    class: Vec<u16>,
}

fn dcs_table() -> &'static DcsTable {
    static T: OnceLock<DcsTable> = OnceLock::new();
    T.get_or_init(|| {
        let words: Vec<u32> = (0..2 * DCS.len()).map(|i| dcs_pattern(DCS[i / 2], i % 2 == 1)).collect();
        let lookup = words.iter().enumerate().map(|(i, &w)| (w, i as u16)).collect();
        let mut fix = vec![u32::MAX; 1 << 11];
        // (Every pattern of up to 3 wrong bits, each as a+b+c with a ≥ b ≥ c: a repeat is fewer.)
        let threes = (0..23).flat_map(|a| (0..=a).flat_map(move |b| (0..=b).map(move |c| 1u32 << a | 1 << b | 1 << c)));
        for e in std::iter::once(0).chain(threes).filter(|e| e.count_ones() <= DCS_FIX_BITS) {
            fix[golay_syndrome(e)] = e;
        }
        let class = words.iter().map(|&w| words.iter().position(|&v| rotations(w).any(|r| r == v)).unwrap() as u16).collect();
        DcsTable { lookup, fix, class }
    })
}

impl DcsTable {
    /// The index of the code `w` reads as, if any.
    fn decode(&self, w: u32) -> Option<u16> {
        let e = self.fix[golay_syndrome(w)];
        if e == u32::MAX { None } else { self.lookup.get(&(w ^ e)).copied() }
    }
}

/// The DCS codes that are the same signal as `code` (itself included).
pub fn dcs_aliases(code: u16, inverted: bool) -> Vec<Tone> {
    let t = dcs_table();
    let Some(i) = DCS.iter().position(|&c| c == code) else { return vec![Tone::Dcs(code, inverted)] };
    let k = t.class[2 * i + inverted as usize];
    (0..2 * DCS.len()).filter(|&j| t.class[j] == k).map(|j| Tone::Dcs(DCS[j / 2], j % 2 == 1)).collect()
}

/// What one slicer ([`Slicers`]) has read of DCS.
#[derive(Clone, Copy, Default)]
struct DcsReader {
    reg: u32,
    bits: u32,
    /// Index + 1 of the code read when `bits % 23` was last this.
    seen: [u16; 23],
}

pub struct ToneDetector {
    decim: Decimator,
    /// 1 kHz samples taken.
    n: u32,
    lo: Vec<Complex32>,
    lo_step: Vec<Complex32>,
    acc: Vec<Complex32>,
    /// The last WINDOW blocks' sums per tone (block-major).
    blocks: Vec<Complex32>,
    nblocks: usize,
    windows: u32,
    wins: Vec<u32>,
    /// Per tone, Σ block × conj(block before) while it was the winner.
    turn: Vec<Complex32>,
    power: Vec<f32>,
    slicers: Slicers,
    readers: [DcsReader; NPHASE],
    /// Per code index: frames counted, and the sample of the last.
    frames: Vec<(u32, u32)>,
    /// The reading last told ([`Detector`]).
    told: Option<ToneHeard>,
}

impl Default for ToneDetector {
    fn default() -> Self {
        let lo_step = CTCSS
            .iter()
            .map(|&t| {
                let w = -2.0 * std::f32::consts::PI * t as f32 / 10.0 / RATE;
                Complex32::new(w.cos(), w.sin())
            })
            .collect();
        let n = CTCSS.len();
        ToneDetector {
            decim: Decimator::new(DECIM_TAPS, 320.0 / AUDIO_RATE, DECIM),
            n: 0,
            lo: vec![Complex32::new(1.0, 0.0); n],
            lo_step,
            acc: vec![Complex32::default(); n],
            blocks: vec![Complex32::default(); n * WINDOW],
            nblocks: 0,
            windows: 0,
            wins: vec![0; n],
            turn: vec![Complex32::default(); n],
            power: vec![0.0; n],
            // DC (the carrier's offset) out with a ~1.5 Hz high-pass.
            slicers: Slicers::new(DCS_BAUD, RATE, 0.0094),
            readers: [DcsReader::default(); NPHASE],
            frames: vec![(0, 0); 2 * DCS.len()],
            told: None,
        }
    }
}

/// A call's sub-audible tone or code: each new reading.
impl Detector for ToneDetector {
    fn tap(&self) -> Tap {
        Tap::Subaudible
    }
    fn push(&mut self, c: &Chunk, out: &mut Vec<Found>) {
        ToneDetector::push(self, c.audio);
        let now = self.heard();
        if now.is_some() && now != self.told {
            self.told = now;
            out.extend(now.map(Found::Code));
        }
    }
}

impl ToneDetector {
    /// Take 8 kHz audio (before the voice high-pass).
    pub fn push(&mut self, audio: &[f32]) {
        let mut low = Vec::with_capacity(audio.len() / DECIM + 1);
        self.decim.push(audio, |y| low.push(y));
        for y in low {
            self.sample(y);
        }
    }

    fn sample(&mut self, y: f32) {
        self.n += 1;
        for k in 0..CTCSS.len() {
            self.acc[k] += self.lo[k] * y;
            self.lo[k] *= self.lo_step[k];
        }
        if (self.n as usize).is_multiple_of(BLOCK) {
            self.block();
        }
        let table = dcs_table();
        let ToneDetector { slicers, readers, frames, n, .. } = self;
        slicers.push(y, |k, b| {
            let s = &mut readers[k];
            s.reg = (s.reg << 1 | b as u32) & 0x7f_ffff;
            s.bits += 1;
            let at = (s.bits % 23) as usize;
            let hit = if s.bits >= 23 { table.decode(s.reg) } else { None };
            let again = hit.is_some_and(|i| s.seen[at] == i + 1);
            s.seen[at] = hit.map_or(0, |i| i + 1);
            if let Some(i) = hit.filter(|_| again) {
                let f = &mut frames[i as usize];
                if f.0 == 0 || *n - f.1 >= DCS_FRAME_GAP {
                    *f = (f.0 + 1, *n);
                }
            }
        });
    }

    fn block(&mut self) {
        let n = CTCSS.len();
        let slot = self.nblocks % WINDOW;
        let prev = (self.nblocks + WINDOW - 1) % WINDOW;
        for k in 0..n {
            self.blocks[slot * n + k] = std::mem::take(&mut self.acc[k]);
            let a = self.lo[k].norm();
            self.lo[k] /= a;
        }
        self.nblocks += 1;
        if self.nblocks < WINDOW {
            return;
        }
        self.windows += 1;
        for k in 0..n {
            let s: Complex32 = (0..WINDOW).map(|b| self.blocks[b * n + k]).sum();
            self.power[k] = s.norm_sqr();
        }
        let best = (0..n).max_by(|&a, &b| self.power[a].total_cmp(&self.power[b])).unwrap();
        let mut sorted = self.power.clone();
        sorted.sort_by(f32::total_cmp);
        // One line, not one of many (DCS's words repeat every 171 ms: lines
        // every 5.84 Hz, some within 0.1 Hz of a standard tone).
        let f = |k: usize| CTCSS[k] as i32;
        let other = (0..n).filter(|&k| (f(k) - f(best)).abs() > 80).map(|k| self.power[k]).fold(0.0, f32::max);
        if self.power[best] > CTCSS_OVER_MEDIAN * sorted[n / 2] && self.power[best] > CTCSS_OVER_OTHERS * other {
            self.wins[best] += 1;
            self.turn[best] += self.blocks[slot * n + best] * self.blocks[prev * n + best].conj();
        }
    }

    /// The tone heard so far, if any held for enough of the call.
    pub fn heard(&self) -> Option<ToneHeard> {
        let table = dcs_table();
        // DCS: the class read on the most frames, by its preferred member.
        let mut by_class: HashMap<u16, u32> = HashMap::new();
        for (i, f) in self.frames.iter().enumerate() {
            let c = by_class.entry(table.class[i]).or_default();
            *c = (*c).max(f.0);
        }
        let dcs = by_class.into_iter().max_by_key(|&(k, c)| (c, std::cmp::Reverse(k))).filter(|&(_, c)| c >= MIN_COUNT).map(|(k, c)| {
            let first = (0..2 * DCS.len()).filter(|&j| table.class[j] == k).min_by_key(|&j| (j % 2, j)).unwrap();
            let expected = (self.n as f32 / (23.0 / DCS_BAUD * RATE)).max(1.0);
            ToneHeard { tone: Tone::Dcs(DCS[first / 2], first % 2 == 1), confidence: (c as f32 / expected).min(1.0) }
        });
        let ctcss = (0..CTCSS.len()).max_by_key(|&k| self.wins[k]).filter(|&k| self.wins[k] >= MIN_COUNT).and_then(|k| {
            let block_s = BLOCK as f32 / RATE;
            let hz = CTCSS[k] as f32 / 10.0 + self.turn[k].arg() / (2.0 * std::f32::consts::PI * block_s);
            let near = *CTCSS.iter().min_by(|&&a, &&b| (a as f32 / 10.0 - hz).abs().total_cmp(&(b as f32 / 10.0 - hz).abs())).unwrap();
            ((near as f32 / 10.0 - hz).abs() <= CTCSS_SNAP_HZ)
                .then(|| ToneHeard { tone: Tone::Ctcss(near), confidence: self.wins[k] as f32 / self.windows.max(1) as f32 })
        });
        [dcs, ctcss].into_iter().flatten().filter(|h| h.confidence >= MIN_CONFIDENCE).max_by(|a, b| a.confidence.total_cmp(&b.confidence))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// FRS/GMRS privacy codes: Motorola Talkabout's numbers (1–38 the EIA
    /// tones, 39–121 DPL), on those channels only. (Cases from PR #205, by devicenull.)
    #[test]
    fn privacy_codes_on_frs_gmrs() {
        let gmrs = 462_562_500.0;
        let code = |t: &str| Tone::parse(t).unwrap().unwrap().privacy_code(gmrs);
        assert_eq!([code("67.0"), code("151.4 Hz"), code("250.3")], [Some(PrivacyCode::Any(1)), Some(PrivacyCode::Any(24)), Some(PrivacyCode::Any(38))]);
        assert_eq!([code("D023N"), code("D754N")], [Some(PrivacyCode::Motorola(39)), Some(PrivacyCode::Motorola(121))]);
        assert_eq!(code("D047I"), Some(PrivacyCode::Motorola(39)), "an alias of D023N");
        assert_eq!([code("69.3"), code("D036N")], [None, None], "not on GMRS radios");
        assert_eq!(Tone::Ctcss(1514).privacy_code(154_430_000.0), None, "off FRS/GMRS");
        // Channels 1, 15, 7, 22, a repeater input; not between them or past the band.
        for f in [462_562_500.0, 462_550_000.0, 462_712_500.0, 462_725_000.0, 467_675_000.0, 462_563_000.0] {
            assert!(frs_gmrs(f), "{f}");
        }
        for f in [462_537_500.0, 462_556_250.0, 462_737_500.0, 467_000_000.0, 154_430_000.0] {
            assert!(!frs_gmrs(f), "{f}");
        }
        assert_eq!((Tone::Ctcss(1514).label(), Tone::Dcs(23, false).label()), ("151.4 Hz".to_string(), "D023N".to_string()));
        assert!(CTCSS.windows(2).all(|w| w[0] < w[1]) && DCS.windows(2).all(|w| w[0] < w[1]), "the merged tables stay in order");
    }
    use crate::dsp::fm::Nbfm;
    use std::f64::consts::PI;

    /// The deviation (Hz) of `secs` of a DCS code: NRZ at 134.4 baud, ±`dev`.
    pub fn dcs_dev(code: u16, inverted: bool, dev: f64, secs: f64, rate: f64) -> Vec<f64> {
        let p = dcs_pattern(code, inverted);
        (0..(secs * rate) as usize)
            .map(|i| {
                let bit = (i as f64 * 134.4 / rate) as u32 % 23;
                if p >> (22 - bit) & 1 == 1 { dev } else { -dev }
            })
            .collect()
    }

    /// FM at 39 kHz carrying `dev` (Hz per channel sample) plus a 1 kHz-ish
    /// "voice" at 2.5 kHz, in noise; the 8 kHz audio before the high-pass.
    pub fn over_fm(dev: &[f64], noise_sd: f32, seed: u32) -> Vec<f32> {
        let rate = 39_062.5;
        let mut x = seed.wrapping_mul(2654435761) | 1;
        let mut u = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32 - 0.5
        };
        let mut ph = 0.0f64;
        let iq: Vec<Complex32> = dev
            .iter()
            .enumerate()
            .map(|(i, &d)| {
                let t = i as f64 / rate;
                let voice = 2500.0 * (2.0 * PI * (800.0 + 300.0 * (3.0 * t).sin()) * t).sin();
                ph += 2.0 * PI * (d + voice) / rate;
                let n = Complex32::new((0..12).map(|_| u()).sum(), (0..12).map(|_| u()).sum());
                Complex32::from_polar(0.5, ph as f32) + n * noise_sd
            })
            .collect();
        let mut fm = Nbfm::new(rate);
        let (mut out, mut low) = (Vec::new(), Vec::new());
        fm.push_low(&iq, 1e-3, &mut out, Some(&mut low));
        low
    }

    fn ctcss_dev(tenths: u16, secs: f64, rate: f64) -> Vec<f64> {
        (0..(secs * rate) as usize).map(|i| 500.0 * (2.0 * PI * tenths as f64 / 10.0 * i as f64 / rate).sin()).collect()
    }

    fn heard(low: &[f32]) -> Option<ToneHeard> {
        let mut d = ToneDetector::default();
        d.push(low);
        d.heard()
    }

    #[test]
    fn every_ctcss_tone() {
        for &t in &CTCSS {
            let h = heard(&over_fm(&ctcss_dev(t, 1.0, 39_062.5), 0.02, t as u32));
            assert_eq!(h.map(|h| h.tone), Some(Tone::Ctcss(t)), "{t}");
            assert!(h.unwrap().confidence > 0.7, "{t}: {:?}", h);
        }
    }

    #[test]
    fn every_dcs_code_as_its_class() {
        for &c in &DCS {
            for inv in [false, true] {
                let h = heard(&over_fm(&dcs_dev(c, inv, 700.0, 1.0, 39_062.5), 0.02, c as u32));
                let tone = h.map(|h| h.tone);
                assert!(tone.is_some_and(|t| dcs_aliases(c, inv).contains(&t)), "D{c:03}{}: {h:?}", if inv { 'I' } else { 'N' });
            }
        }
    }

    /// Up to 2 bits wrong in every frame still reads; 3 or 4 wrong reads as nothing.
    #[test]
    fn dcs_through_two_bit_errors() {
        let t = dcs_table();
        for (code, inv) in [(23, false), (754, true)] {
            let (w, i) = (dcs_pattern(code, inv), 2 * DCS.iter().position(|&c| c == code).unwrap() as u16 + inv as u16);
            for e in (0..1u32 << 23).filter(|e| e.count_ones() <= 4) {
                assert_eq!(t.decode(w ^ e), (e.count_ones() <= 2).then_some(i), "D{code:03} ^ {e:06x}");
            }
        }
        // On the air: a different 2 bits wrong in each repeat of D411N.
        let (rate, p) = (39_062.5, dcs_pattern(411, false));
        let dev: Vec<f64> = (0..rate as usize)
            .map(|i| {
                let k = (i as f64 * 134.4 / rate) as u32;
                let (frame, bit) = (k / 23, k % 23);
                let wrong = [frame % 23, (frame * 7 + 3) % 23].contains(&bit);
                if (p >> (22 - bit) & 1 == 1) != wrong { 700.0 } else { -700.0 }
            })
            .collect();
        let h = heard(&over_fm(&dev, 0.02, 3));
        assert!(h.is_some_and(|h| dcs_aliases(411, false).contains(&h.tone)), "{h:?}");
    }

    /// A steady CTCSS tone is no DCS code, even were CTCSS not heard: at
    /// three bits corrected, 192.8 Hz read as one 12 times in 4 s.
    #[test]
    fn no_dcs_code_from_a_ctcss_tone() {
        let (rate, class) = (39_062.5, &dcs_table().class);
        for &t in &CTCSS {
            for (dev, sd) in [(300.0, 0.02), (700.0, 0.02), (700.0, 0.3)] {
                let tone: Vec<f64> = (0..(rate * 4.0) as usize).map(|i| dev * (2.0 * PI * t as f64 / 10.0 * i as f64 / rate).sin()).collect();
                let mut d = ToneDetector::default();
                d.push(&over_fm(&tone, sd, t as u32));
                // (Frames of each class: a verdict needs MIN_COUNT of one.)
                let mut by = HashMap::new();
                for (i, f) in d.frames.iter().enumerate() {
                    *by.entry(class[i]).or_insert(0) += f.0;
                }
                assert!(by.values().all(|&n| n < MIN_COUNT), "{t} at {dev} Hz, noise {sd}: {by:?}");
            }
        }
    }

    #[test]
    fn aliases_and_names() {
        assert!(dcs_aliases(23, false).contains(&Tone::Dcs(47, true)));
        assert!(!dcs_aliases(23, false).contains(&Tone::Dcs(23, true)));
        assert_eq!(Tone::Dcs(23, false).to_string(), "D023N");
        assert_eq!(Tone::Ctcss(1514).to_string(), "151.4");
        // A class is named by its first normal-polarity member.
        let h = heard(&over_fm(&dcs_dev(47, true, 700.0, 1.0, 39_062.5), 0.02, 1));
        assert_eq!(h.map(|h| h.tone), Some(Tone::Dcs(23, false)));
    }

    #[test]
    fn parses_what_people_write() {
        let p = |s: &str| Tone::parse(s);
        for s in ["151.4", "151.4 PL", "PL 151.4", "151.4 Hz", "151.4Hz", "CTCSS 151.4", " 151.40 "] {
            assert_eq!(p(s), Ok(Some(Tone::Ctcss(1514))), "{s}");
        }
        assert_eq!(p("100"), Ok(Some(Tone::Ctcss(1000))));
        for s in ["D023N", "d023n", "023 DPL", "D023", "023", "D23N", "DPL 023", "D023 N", "023N", "DCS 23"] {
            assert_eq!(p(s), Ok(Some(Tone::Dcs(23, false))), "{s}");
        }
        assert_eq!(p("D023I"), Ok(Some(Tone::Dcs(23, true))));
        assert_eq!(p("D754R"), Ok(Some(Tone::Dcs(754, true))));
        for s in ["", "0", "S", "s", "CSQ"] {
            assert_eq!(p(s), Ok(None), "{s}");
        }
        assert_eq!(p("151.5"), Err("151.5 Hz isn't a standard CTCSS tone — 151.4?".into()));
        assert_eq!(p("D024N"), Err("D024 isn't a DCS code".into()));
        assert!(p("D089").is_err() && p("hello").is_err() && p("1000").is_err());
        assert!(Tone::Dcs(23, false).matches(Tone::Dcs(47, true)));
        assert!(!Tone::Dcs(23, false).matches(Tone::Dcs(23, true)));
        assert!(Tone::Ctcss(1514).matches(Tone::Ctcss(1514)) && !Tone::Ctcss(1514).matches(Tone::Ctcss(1500)));
    }

    #[test]
    fn nothing_without_a_tone_and_not_dcs_turn_off() {
        let rate = 39_062.5;
        assert_eq!(heard(&over_fm(&vec![0.0; (rate * 2.0) as usize], 0.05, 9)), None);
        // DCS's turn-off: 134.4 Hz, between 131.8 and 136.5.
        let off: Vec<f64> = (0..(rate * 1.0) as usize).map(|i| 500.0 * (2.0 * PI * 134.4 * i as f64 / rate).sin()).collect();
        assert_eq!(heard(&over_fm(&off, 0.02, 5)), None);
    }
}

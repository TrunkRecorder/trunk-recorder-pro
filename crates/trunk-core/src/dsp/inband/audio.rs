//! Tones found in a call's audio: what P25 Phase 1 (whose vocoder has no
//! tone frames), analog FM and a half-rate radio that doesn't send tone
//! frames carry. Every 20 ms the last 40 ms is looked at:
//!
//! ```text
//! 8 kHz audio → 40 ms Hann window every 20 ms → 512-point spectrum
//!   one tone:  the strongest peak in 300–3500 Hz holds ≥ 80 % of the energy
//!              from 100 Hz up
//!   DTMF/KNOX: (looked for first) the two strongest hold ≥ 80 %, on the grid within
//!              1.5 %, the high tone at most 12 dB under the low (FM's
//!              de-emphasis takes 3–7) and not a harmonic of it (speech)
//! → runs of blocks alike (one tone within 1 %, or one key; one block of a
//!   tone that hears nothing is bridged) → a tone when long enough: a key
//!   40 ms; one tone 60 ms, steady in frequency (a vowel holds its pitch
//!   harmonic only roughly) and, throughout or for 0.3 s of it, in level. One shorter, or speech's, as steady: a
//!   doubtful one ([`ToneSeg::doubtful`]), which only Morse reads.
//! → a tone and the next, the same tone ([`super::audio_same`]) after a gap
//!   that [`super::bridges`], at its level: one tone. (The patterns take
//!   these as they are: what the audio left apart is two.)
//! ```
//!
//! A frequency is the median of its blocks' (each interpolated between
//! spectrum bins): within a few tenths of a percent on clean audio, as
//! paging decoders need (±1.5 %). About 15 k flops per 20 ms.

use std::sync::{Arc, OnceLock};

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::{audio_same, bridges, Chunk, Detector, Found, Origin, ToneKind, ToneSeg, AUDIO_APART, DTMF_HZ, KEYS, KNOX_HZ, MIN_TONE_S};

/// Samples a block (20 ms), and the window looked at each block (40 ms).
pub const BLOCK: usize = 160;
const WINDOW: usize = 320;
const N: usize = 512;
const HZ_PER_BIN: f32 = 8000.0 / N as f32;
const BAND: (f32, f32) = super::AUDIO_TONE_HZ;
/// A peak's share is of everything from here up: a voice's harmonic just
/// above the band stands alone in it, not beside the voice's lower ones.
const FLOOR_HZ: f32 = 100.0;
/// Quieter than this, dBFS: nothing (a tone remote's guard tone sits ~55 dB down).
const MIN_LEVEL_DB: f32 = -40.0;
const PURE: f32 = 0.8;
const KEY_TOL: f32 = 0.015;
const MIN_TWIST_DB: f32 = -12.0;
const MAX_TWIST_DB: f32 = 6.0;
const MIN_KEY_BLOCKS: usize = 2;
/// [`MIN_TONE_S`] in blocks (3).
const MIN_TONE_BLOCKS: usize = (MIN_TONE_S * 8000.0 / BLOCK as f32 + 0.5) as usize;
/// A block's reading is its run's tone within this share of the run's first: half
/// [`AUDIO_APART`], so a tone whose reading moves part way by less than that is two steady runs,
/// made one again ([`AudioTones::tell`]).
const BLOCK_ALIKE: f32 = AUDIO_APART / 2.0;
/// A tone's blocks within this of their median frequency, and this many dB
/// apart at most (its first and last left out: the window half on it, a
/// frequency off by up to 1 % on a tone near 340 Hz, under 7 cycles of it).
const STEADY_HZ: f32 = 0.006;
/// Of a tone's blocks, this share may stray further: a block's frequency
/// moves ±0.3 % with the noise, and one in 150 past 0.6 % lost a page's 3 s
/// B tone (so did DC Fire's long 1010 Hz alerts). Under ten blocks, none.
const STRAY: f32 = 0.1;
/// The most a tone's level may vary by default, dB (a system may set its own: its
/// `toneSteadyDb`, 6–20). 12: a patched analog feed's tones fade and dip by more than 6, and so,
/// on a recorder's saved calls, did DC Fire's alert tone; 12 found those for one short tone in
/// 3,000 calls' speech, and 20 found nothing more.
pub const TONE_STEADY_DB: f32 = 12.0;
/// A short tone (under [`SHORT_BLOCKS`]) with this much or more at ½, ⅓ or ¼ its frequency
/// (its blocks' median), dB from it, is a voice's harmonic, its pitch below it: on saved P25
/// and DMR calls speech's held harmonics had −7 to −27 dB there, and real tones (pages, a hi-low's
/// 0.1 s steps) −44 to −60.
const SPEECH_UNDER_DB: f32 = -30.0;
/// A voice's pitch stands this far over the window's median bin at least, dB: in hiss alone, the
/// strongest of a few bins rarely reaches 8 over it (a tone in hiss 13 dB down had its ½–¼ within
/// 30 dB of it).
const PITCH_OVER_FLOOR_DB: f32 = 10.0;
/// Under this many blocks (0.3 s), a tone may be speech ([`SPEECH_UNDER_DB`]); held level this
/// long, it is a tone however its level moved before and after ([`steadiest`]).
const SHORT_BLOCKS: usize = 15;

/// The longest stretch of `db` that varies by `limit` dB at most: how many readings it is, and its
/// lowest and highest. (All of a steady tone; what a tone that swells or fades holds.)
fn steadiest(db: &[f32], limit: f32) -> (usize, (f32, f32)) {
    let span = |v: &[f32]| v.iter().fold((f32::MAX, f32::MIN), |(l, h), &d| (l.min(d), h.max(d)));
    let mut best = (0, (0.0, 0.0));
    let (mut from, mut now) = (0, (f32::MAX, f32::MIN));
    for (i, &d) in db.iter().enumerate() {
        now = (now.0.min(d), now.1.max(d));
        if now.1 - now.0 > limit {
            // On from the last reading too far from this one.
            from = db[from..i].iter().rposition(|&x| (x - d).abs() > limit).map_or(from, |k| from + k + 1);
            now = span(&db[from..=i]);
        }
        if i + 1 - from > best.0 {
            best = (i + 1 - from, now);
        }
    }
    best
}

/// What one block heard.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Heard {
    /// `under`: the strongest of ½, ⅓ and ¼ its frequency, dB from it ([`SPEECH_UNDER_DB`]).
    Tone { hz: f32, db: f32, under: f32 },
    Key(ToneKind),
}

/// The FFT and window every call's detector shares.
fn plan() -> &'static (Arc<dyn Fft<f32>>, Vec<f32>) {
    static PLAN: OnceLock<(Arc<dyn Fft<f32>>, Vec<f32>)> = OnceLock::new();
    PLAN.get_or_init(|| {
        let window = (0..WINDOW).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / WINDOW as f32).cos()).collect();
        (FftPlanner::new().plan_fft_forward(N), window)
    })
}

pub struct AudioTones {
    buf: Vec<Complex32>,
    /// The last 40 ms (a ring: `head` is where the next sample goes), and how much of it is filled.
    hist: [f32; WINDOW],
    head: usize,
    filled: usize,
    /// Samples taken in since the last whole block.
    part: usize,
    /// The sample of the call's audio the next sample is.
    at: usize,
    /// The run of alike blocks: its first block's sample, and each block's.
    run: Vec<(usize, Heard)>,
    /// A tone's run has just had one block that heard nothing: bridged if the tone goes on in the
    /// next, at its level, and holds a tone's length ([`MIN_TONE_BLOCKS`]) after it. (A Morse
    /// dash's on an FM channel dipped under [`PURE`] for one block mid-tone, and was read as two
    /// dots; a gap between its elements, 50 ms at 20 WPM, is two blocks or more. A faint whine
    /// near the floor, every other block impure, is not made a tone of.)
    hole: bool,
    /// Where in `run` the blocks after its last bridged one start.
    bridged: Option<usize>,
    /// The most a tone's level may vary, dB, and still be one ([`TONE_STEADY_DB`] unless set).
    steady_db: f32,
    /// The last tone found, held while the next may still be the same tone after a gap
    /// ([`AudioTones::tell`]).
    told: Option<Told>,
}

/// A tone found, and the lowest and highest level, dB, of what it held steady ([`steadiest`]).
#[derive(Clone, Copy, Debug)]
struct Told {
    seg: ToneSeg,
    db: (f32, f32),
}

/// Samples as seconds.
fn secs(n: usize) -> f32 {
    n as f32 / 8000.0
}

impl Default for AudioTones {
    fn default() -> Self {
        AudioTones { buf: vec![Complex32::default(); N], hist: [0.0; WINDOW], head: 0, filled: 0, part: 0, at: 0, run: Vec::new(), hole: false, bridged: None, steady_db: TONE_STEADY_DB, told: None }
    }
}

impl AudioTones {
    /// A detector whose tones may vary by `db` (a patched analog feed's fade and dip: see the
    /// system's `toneSteadyDb`).
    pub fn with_steady_db(db: f32) -> Self {
        AudioTones { steady_db: db, ..Default::default() }
    }
}

impl Detector for AudioTones {
    /// Tones that ended go to `out`; blocks the tone frames named are left alone.
    fn push(&mut self, c: &Chunk, out: &mut Vec<Found>) {
        self.feed(c.audio, c.at, |p| c.named.iter().any(|r| r.contains(&p)), out);
    }

    /// The tone running at the end of the call, if it is one, and the one held.
    fn finish(&mut self, out: &mut Vec<Found>) {
        self.close(out);
        self.flush(out);
    }

    /// Where the tone being heard now began (or the one held, which it may go on).
    fn busy_since(&self) -> Option<usize> {
        self.told.map(|t| t.seg.start).or(self.run.first().map(|r| r.0))
    }
}

impl AudioTones {
    /// `samples` of the call's audio, starting at its sample `at`; `skip(p)`:
    /// the block at sample `p` is accounted for (a tone frame named it).
    fn feed(&mut self, samples: &[f32], at: usize, skip: impl Fn(usize) -> bool, out: &mut Vec<Found>) {
        if at != self.at {
            // A gap in the audio (or a call's first): start afresh.
            self.close(out);
            self.flush(out);
            self.filled = 0;
            self.part = 0;
            self.at = at;
        }
        for &x in samples {
            self.hist[self.head] = x;
            self.head = (self.head + 1) % WINDOW;
            self.filled = (self.filled + 1).min(WINDOW);
            self.at += 1;
            self.part += 1;
            if self.part < BLOCK {
                continue;
            }
            self.part = 0;
            let block = self.at - BLOCK;
            if self.filled < WINDOW || skip(block) {
                self.close(out);
                self.flush(out);
                continue;
            }
            let heard = self.look();
            self.add(block, heard, out);
            // The tone held is told once what comes next can't go on with it.
            if let Some(t) = self.told {
                let next = self.run.first().map_or(self.at, |r| r.0);
                if !bridges(secs(t.seg.len), secs(next.saturating_sub(t.seg.start + t.seg.len))) {
                    self.flush(out);
                }
            }
        }
    }

    fn add(&mut self, block: usize, heard: Option<Heard>, out: &mut Vec<Found>) {
        let alike = |a: &Heard, b: &Heard| match (a, b) {
            (Heard::Tone { hz: x, .. }, Heard::Tone { hz: y, .. }) => (x - y).abs() <= BLOCK_ALIKE * x.max(*y),
            (Heard::Key(x), Heard::Key(y)) => x == y,
            _ => false,
        };
        // Across a block that heard nothing, only at the tone's level: a 1010 Hz alert's quieter
        // tail after a dropout is a tone of its own, not one too unsteady to be any (#375).
        let level = |h: &Heard| if let Heard::Tone { db, .. } = h { *db } else { 0.0 };
        let steady = |h: &Heard| self.run.iter().all(|r| (level(&r.1) - level(h)).abs() <= self.steady_db);
        match heard {
            Some(h) if self.run.first().is_some_and(|r| alike(&r.1, &h)) && (!self.hole || steady(&h)) => {
                if std::mem::take(&mut self.hole) {
                    self.bridged = Some(self.run.len());
                }
                self.run.push((block, h));
            }
            Some(h) => {
                self.close(out);
                self.run.push((block, h));
            }
            None if !self.hole && matches!(self.run.first(), Some((_, Heard::Tone { .. }))) && self.held() => self.hole = true,
            None => self.close(out),
        }
    }

    /// The run held a tone's length since its last bridged block (if it has one).
    fn held(&self) -> bool {
        self.bridged.is_none_or(|i| self.run.len() - i >= MIN_TONE_BLOCKS)
    }

    /// The run is over: its tone, or its two either side of a block bridged too soon before its end.
    fn close(&mut self, out: &mut Vec<Found>) {
        let held = self.held();
        self.hole = false;
        let run = std::mem::take(&mut self.run);
        match std::mem::take(&mut self.bridged) {
            Some(i) if !held => {
                self.judge(&run[..i], out);
                self.judge(&run[i..], out);
            }
            _ => self.judge(&run, out),
        }
    }

    fn judge(&mut self, run: &[(usize, Heard)], out: &mut Vec<Found>) {
        let Some(&(start, first)) = run.first() else { return };
        // (From its first block to its last: a bridged block counts.)
        let len = run[run.len() - 1].0 + BLOCK - start;
        match first {
            Heard::Key(kind) if run.len() >= MIN_KEY_BLOCKS => {
                self.flush(out);
                out.push(Found::Tone(ToneSeg { kind, start, len, level: None, origin: Origin::Audio, doubtful: false }));
            }
            Heard::Tone { .. } => {
                let (mut hz, mut db, mut under) = (Vec::new(), Vec::new(), Vec::new());
                for r in run {
                    if let Heard::Tone { hz: h, db: d, under: u } = r.1 {
                        hz.push(h);
                        db.push(d);
                        under.push(u);
                    }
                }
                let inner = |v: &[f32]| if v.len() > 2 { v[1..v.len() - 1].to_vec() } else { v.to_vec() };
                let (mut hz, db, mut under) = (inner(&hz), inner(&db), inner(&under));
                under.sort_by(f32::total_cmp);
                let speech = run.len() < SHORT_BLOCKS && under[under.len() / 2] > SPEECH_UNDER_DB;
                hz.sort_by(f32::total_cmp);
                let f = hz[hz.len() / 2];
                // A tone that swells or fades by more than its level may vary is one, all of it, for
                // the stretch it held: a 3 s page tone rising 23 dB at its start was lost whole (#491).
                let (level_for, level) = steadiest(&db, self.steady_db);
                let strays = hz.iter().filter(|&&x| (x - f).abs() > STEADY_HZ * f).count();
                // (The allowance from the whole run: leaving the edges out takes none of it.)
                let steady = strays <= (STRAY * run.len() as f32) as usize && (level_for == db.len() || level_for >= SHORT_BLOCKS);
                if steady {
                    // A short one, or speech's, only Morse reads: a CW ID's dot in hiss 10 dB down
                    // had −19 dB at ½ its pitch, a dash a burst there in two of its four blocks.
                    let doubtful = run.len() < MIN_TONE_BLOCKS || speech;
                    let seg = ToneSeg { kind: ToneKind::Single(f), start, len, level: None, origin: Origin::Audio, doubtful };
                    if doubtful {
                        out.push(Found::Tone(seg));
                    } else {
                        self.tell(seg, level, out);
                    }
                }
            }
            _ => {}
        }
    }

    /// A tone found (not a doubtful one): the one held goes on in it when it is the same tone, after
    /// a gap that [`bridges`], and the two together are as steady in level as a tone may be (a 1010 Hz
    /// alert's quieter tail after a dropout is a tone of its own, #375); else that one is told and
    /// this one held.
    fn tell(&mut self, seg: ToneSeg, db: (f32, f32), out: &mut Vec<Found>) {
        if let Some(t) = &mut self.told
            && let (ToneKind::Single(a), ToneKind::Single(b)) = (t.seg.kind, seg.kind)
            && audio_same(a, b)
            && bridges(secs(t.seg.len), secs(seg.start.saturating_sub(t.seg.start + t.seg.len)))
            && t.db.1.max(db.1) - t.db.0.min(db.0) <= self.steady_db
        {
            t.seg.len = seg.start + seg.len - t.seg.start;
            t.db = (t.db.0.min(db.0), t.db.1.max(db.1));
            return;
        }
        self.flush(out);
        self.told = Some(Told { seg, db });
    }

    /// The tone held, told.
    fn flush(&mut self, out: &mut Vec<Found>) {
        if let Some(t) = self.told.take() {
            out.push(Found::Tone(t.seg));
        }
    }

    /// The window now: one tone, a key, or neither.
    fn look(&mut self) -> Option<Heard> {
        let energy: f32 = self.hist.iter().map(|x| x * x).sum::<f32>() / WINDOW as f32;
        let (fft, window) = plan();
        let db = 10.0 * energy.max(1e-12).log10();
        if db < MIN_LEVEL_DB {
            return None;
        }
        // (Oldest first: the ring from `head` round.)
        let ordered = self.hist[self.head..].iter().chain(&self.hist[..self.head]);
        for (b, (x, w)) in self.buf.iter_mut().zip(ordered.zip(window)) {
            *b = Complex32::new(x * w, 0.0);
        }
        self.buf[WINDOW..].fill(Complex32::default());
        fft.process(&mut self.buf);
        let (k0, k1) = ((BAND.0 / HZ_PER_BIN) as usize, (BAND.1 / HZ_PER_BIN) as usize);
        let p: Vec<f32> = self.buf[..N / 2].iter().map(|c| c.norm_sqr()).collect();
        // (To the spectrum's end, not the band's: a tone just past the band is not its skirt's
        // share of what little the band holds.)
        let total: f32 = p[(FLOOR_HZ / HZ_PER_BIN) as usize..].iter().sum::<f32>().max(1e-20);
        let peak = |skip: Option<usize>| (k0..=k1).filter(|&k| skip.is_none_or(|s| k.abs_diff(s) > 6)).max_by(|&a, &b| p[a].total_cmp(&p[b])).unwrap();
        // A Hann window's main lobe spans ±3 of these bins.
        let share = |k: usize| p[k.saturating_sub(3)..=(k + 3).min(N / 2 - 1)].iter().sum::<f32>() / total;
        // (Asked only of a peak, [`peaked`]: there within half a bin of `k`.)
        let hz = |k: usize| {
            let (a, b, c) = (p[k - 1].max(1e-30).ln(), p[k].max(1e-30).ln(), p[k + 1].max(1e-30).ln());
            let d = a - 2.0 * b + c;
            (k as f32 + if d.abs() > 1e-12 { 0.5 * (a - c) / d } else { 0.0 }) * HZ_PER_BIN
        };
        // The strongest bin in the band is a tone's only where the spectrum peaks: under energy
        // just past the band's edge it is that energy's skirt, where `hz` lands anywhere (a
        // 3607 Hz tone read 16 kHz, and its pitch was looked for past the spectrum's end, #358).
        let peaked = |k: usize| p[k] >= p[k - 1] && p[k] >= p[k + 1];
        // A key first: its low tone alone, the high one well down (FM's
        // de-emphasis), would pass for one tone.
        let k = peak(None);
        let j = peak(Some(k));
        let (s1, s2) = (share(k), share(j));
        if s1 + s2 >= PURE && s1.min(s2) >= 0.02 && peaked(k) && peaked(j) {
            let ((lo, plo), (hi, phi)) = if hz(k) < hz(j) { ((hz(k), p[k]), (hz(j), p[j])) } else { ((hz(j), p[j]), (hz(k), p[k])) };
            let twist = 10.0 * (phi / plo.max(1e-30)).log10();
            let ratio = hi / lo;
            let on = |grid: &[f32; 4], f: f32| grid.iter().position(|&g| (f - g).abs() <= KEY_TOL * g);
            if (MIN_TWIST_DB..=MAX_TWIST_DB).contains(&twist) && (ratio - ratio.round()).abs() >= 0.04 {
                for (grid, knox) in [(DTMF_HZ, false), (KNOX_HZ, true)] {
                    if let (Some(r), Some(c)) = (on(&grid.0, lo), on(&grid.1, hi)) {
                        let key = KEYS[r][c];
                        return Some(Heard::Key(if knox { ToneKind::Knox(key) } else { ToneKind::Dtmf(key) }));
                    }
                }
            }
        }
        (s1 >= PURE && peaked(k)).then(|| {
            let f = hz(k);
            // The voice's pitch, if it is a harmonic: ½, ⅓ or ¼ its frequency (±4 %, a bin at
            // least), a peak over the hiss ([`PITCH_OVER_FLOOR_DB`]), else none.
            let under = [2.0, 3.0, 4.0]
                .iter()
                .map(|m| f / m)
                .filter(|&g| g >= 70.0)
                .flat_map(|g| ((g * 0.96 / HZ_PER_BIN) as usize..=((g * 1.04 / HZ_PER_BIN).ceil() as usize)).map(|b| p[b]))
                .fold(0.0f32, f32::max);
            let mut rest: Vec<f32> = (k0..=k1).filter(|&b| b.abs_diff(k) > 6).map(|b| p[b]).collect();
            let mid = rest.len() / 2;
            let floor = if rest.is_empty() { 0.0 } else { *rest.select_nth_unstable_by(mid, f32::total_cmp).1 };
            let under = if under > floor * 10f32.powf(PITCH_OVER_FLOOR_DB / 10.0) { 10.0 * (under / p[k].max(1e-30)).log10() } else { f32::NEG_INFINITY };
            Heard::Tone { hz: f, db, under }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 8000.0;
    const WAVER: f32 = 0.009;

    fn tone(out: &mut Vec<f32>, hz: &[f32], amp: &[f32], secs: f32) {
        let n0 = out.len();
        for n in 0..(secs * SR) as usize {
            let t = (n0 + n) as f32 / SR;
            out.push(hz.iter().zip(amp).map(|(f, a)| a * (2.0 * std::f32::consts::PI * f * t).sin()).sum());
        }
    }

    fn quiet(out: &mut Vec<f32>, secs: f32) {
        out.extend(std::iter::repeat_n(0.0, (secs * SR) as usize));
    }

    /// The tones found (the short ones left out).
    fn segs(found: Vec<Found>) -> Vec<ToneSeg> {
        found.into_iter().filter_map(|f| if let Found::Tone(t) = f { (!t.doubtful).then_some(t) } else { None }).collect()
    }

    fn run(audio: &[f32], chunk: usize) -> Vec<ToneSeg> {
        let mut d = AudioTones::default();
        let mut out = Vec::new();
        for (i, c) in audio.chunks(chunk).enumerate() {
            d.push(&Chunk { audio: c, at: i * chunk, named: &[] }, &mut out);
        }
        d.finish(&mut out);
        segs(out)
    }

    /// A tone just over the band (3500 Hz) is none: the band's strongest bin is its skirt, not a
    /// peak. (3607.5 Hz read 16 kHz and stopped the DSP thread, #358.) One inside it still is.
    #[test]
    fn a_tone_past_the_band_is_none() {
        for amp in [0.02, 0.4, 0.9] {
            let mut f = 3520.0;
            while f < 4000.0 {
                let mut a = Vec::new();
                quiet(&mut a, 0.1);
                tone(&mut a, &[f], &[amp], 0.5);
                quiet(&mut a, 0.1);
                let segs = run(&a, 333);
                assert!(segs.is_empty(), "{f} Hz at {amp}: {segs:?}");
                f += 2.5;
            }
        }
        let mut a = Vec::new();
        quiet(&mut a, 0.1);
        tone(&mut a, &[3450.0], &[0.4], 0.5);
        quiet(&mut a, 0.1);
        let segs = run(&a, 333);
        assert!(matches!(segs[..], [ToneSeg { kind: ToneKind::Single(f), .. }] if (f - 3450.0).abs() < 3.0), "{segs:?}");
        // Under the band's low edge: never read below its first bin's half.
        let edge = (BAND.0 / HZ_PER_BIN).floor() * HZ_PER_BIN - 0.51 * HZ_PER_BIN;
        for f in (0..400).map(|i| 280.0 + 0.1 * i as f32) {
            let mut a = Vec::new();
            tone(&mut a, &[f], &[0.4], 0.2);
            for s in run(&a, 160) {
                assert!(!matches!(s.kind, ToneKind::Single(hz) if hz < edge), "{f} Hz read as {:?}", s.kind);
            }
        }
    }

    #[test]
    fn a_page_is_two_tones_measured_closely() {
        // Woodbridge FD's page as Phase 1 voice brings it: 467.2 Hz 1 s, 1032.3 Hz 3 s.
        let mut a = Vec::new();
        quiet(&mut a, 0.3);
        tone(&mut a, &[467.2], &[0.4], 1.0);
        tone(&mut a, &[1032.3], &[0.4], 3.0);
        quiet(&mut a, 0.3);
        let segs = run(&a, 333);
        assert_eq!(segs.len(), 2, "{segs:?}");
        let f = |s: &ToneSeg| if let ToneKind::Single(f) = s.kind { f } else { 0.0 };
        assert!((f(&segs[0]) - 467.2).abs() < 1.0 && (f(&segs[1]) - 1032.3).abs() < 1.0, "{segs:?}");
        assert!((segs[0].len as f32 / SR - 1.0).abs() < 0.06 && (segs[1].len as f32 / SR - 3.0).abs() < 0.06, "{segs:?}");
    }

    /// A Quick Call II page 140/141 (321.7 Hz 1 s, 339.6 Hz 3 s, 18 Hz apart) as a conventional
    /// channel heard it: the encoder's tones waver, a block's frequency ±0.3 % and now and then a
    /// long tone's past 0.6 %. The two tones are a page.
    #[test]
    fn a_wavering_page_of_close_tones() {
        let mut a = Vec::new();
        quiet(&mut a, 0.3);
        let (mut seed, mut drift, mut phase) = (1u32, 0.0f32, 0.0f32);
        for n in 0..(4.0 * SR) as usize {
            if n % 40 == 0 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                drift = 0.7 * drift + 0.3 * WAVER * ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0);
            }
            let f = if n < SR as usize { 321.7 } else { 339.6 };
            phase += 2.0 * std::f32::consts::PI * f * (1.0 + drift) / SR;
            a.push(0.5 * phase.sin());
        }
        quiet(&mut a, 0.3);
        let segs = run(&a, 160);
        assert_eq!(segs.len(), 2, "{segs:?}");
        let p = super::super::pattern::patterns(&segs);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].kind.name(), p[0].format), ("two_tone", Some("Quick Call II")), "{p:?}");
    }

    /// A tone's first and last readings, their window half on it, are off by more than a steady
    /// tone's may be (up to 1 % on a 340 Hz tone in hiss): a short tone, where no reading may
    /// stray, is still a tone.
    #[test]
    fn a_short_tone_whose_edges_are_off() {
        let mut seed = 7u32;
        let (mut lost, mut n) = (Vec::new(), 0);
        for f in [321.7f32, 339.6, 368.5, 643.0, 900.0] {
            for lead in (0..160).step_by(10) {
                for ph in [0.0f32, 1.0, 2.0] {
                    // 0.18 s of the tone over hiss (about 14 dB down), which is on it too.
                    let on = 2400 + lead..2400 + lead + (0.18 * SR) as usize;
                    let mut a = Vec::new();
                    for k in 0..on.end + 2400 {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        let hiss = 0.1 * ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0);
                        a.push(hiss + if on.contains(&k) { 0.5 * (2.0 * std::f32::consts::PI * f * k as f32 / SR + ph).sin() } else { 0.0 });
                    }
                    n += 1;
                    if run(&a, 160).len() != 1 {
                        lost.push((f, lead, ph));
                    }
                }
            }
        }
        assert!(lost.is_empty(), "lost {} of {n}: {lost:?}", lost.len());
    }

    /// A voice holding a note for 0.18 s, its second or third harmonic standing alone in the band
    /// (as on saved calls: 186 Hz → 372, 114 → 346): the pitch below it marks it as speech. The
    /// same harmonic alone is a tone.
    #[test]
    fn a_held_harmonic_of_speech_is_no_tone() {
        for (f0, k) in [(186.0f32, 2.0f32), (250.0, 2.0), (115.0, 3.0), (190.0, 4.0)] {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            quiet(&mut a, 0.3);
            tone(&mut a, &[f0, k * f0, (k + 1.0) * f0], &[0.12, 0.5, 0.08], 0.18);
            quiet(&mut a, 0.3);
            assert!(run(&a, 160).is_empty(), "{f0} Hz × {k}");
            quiet(&mut b, 0.3);
            tone(&mut b, &[k * f0], &[0.5], 0.18);
            quiet(&mut b, 0.3);
            assert_eq!(run(&b, 160).len(), 1, "{} Hz alone", k * f0);
        }
    }

    /// Short tones in hiss about 9 dB down: what of the hiss lies at ½–¼ a tone's frequency is
    /// within 30 dB of it, but no pitch stands over the rest, so they are tones, not speech.
    #[test]
    fn short_tones_in_heavy_hiss() {
        let mut seed = 11u32;
        let mut lost = Vec::new();
        for f in [321.7f32, 349.0, 488.0, 643.0, 900.0, 1500.0, 2400.0] {
            let on = 2400..2400 + (0.18 * SR) as usize;
            let mut a = Vec::new();
            for k in 0..on.end + 2400 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = 0.22 * ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0);
                a.push(hiss + if on.contains(&k) { 0.5 * (2.0 * std::f32::consts::PI * f * k as f32 / SR).sin() } else { 0.0 });
            }
            if run(&a, 160).len() != 1 {
                lost.push(f);
            }
        }
        assert!(lost.is_empty(), "lost: {lost:?}");
    }

    #[test]
    fn dtmf_with_fm_twist() {
        // Woodbridge's siren code: 0.24 s keys every 0.4 s, the high tone 6 dB down.
        let mut a = Vec::new();
        quiet(&mut a, 0.2);
        for key in [(941.0, 1336.0), (852.0, 1477.0), (697.0, 1209.0)] {
            tone(&mut a, &[key.0, key.1], &[0.3, 0.15], 0.24);
            quiet(&mut a, 0.16);
        }
        let keys: String = run(&a, 160).iter().filter_map(|s| if let ToneKind::Dtmf(c) = s.kind { Some(c) } else { None }).collect();
        assert_eq!(keys, "091");
    }

    #[test]
    fn harmonics_and_wobble_are_not_tones() {
        // A vowel: a 120 Hz voice's harmonics, its pitch wandering.
        let mut a = Vec::new();
        for n in 0..(1.0 * SR) as usize {
            let t = n as f32 / SR;
            let f0 = 120.0 + 15.0 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
            a.push((1..=8).map(|h| (0.3 / h as f32) * (2.0 * std::f32::consts::PI * f0 * h as f32 * t).sin()).sum());
        }
        let v = run(&a, 160);
        assert!(v.is_empty(), "{v:?}");
        // A pair in 2:1 (a voice's harmonic) is no key, even near the grid.
        let mut a = Vec::new();
        tone(&mut a, &[697.0, 1394.0], &[0.3, 0.3], 0.5);
        assert!(run(&a, 160).iter().all(|s| !matches!(s.kind, ToneKind::Dtmf(_))));
        // Too quiet: nothing (a tone remote's guard tone).
        let mut a = Vec::new();
        tone(&mut a, &[2175.0], &[0.003], 1.0);
        assert!(run(&a, 160).is_empty());
    }

    #[test]
    fn skipped_blocks_are_left_to_tone_frames() {
        let mut a = Vec::new();
        tone(&mut a, &[1000.0], &[0.4], 1.0);
        let mut d = AudioTones::default();
        let mut out = Vec::new();
        d.push(&Chunk { audio: &a, at: 0, named: &[4000..usize::MAX] }, &mut out);
        d.finish(&mut out);
        let out = segs(out);
        assert_eq!(out.len(), 1);
        assert!(out[0].len <= 4000);
    }

    /// A CW ID heard on 461.825 MHz FM, 2026-12-07: "WQCVA8" at 800 Hz, 20 WPM (50 ms dots,
    /// 150 ms dashes), in hiss about 10 dB down. Its 12 dashes are read whole: none of them two,
    /// split where one block dipped under [`PURE`] (at 0.96 s and 3.08 s). Its dots, one or two
    /// blocks, are doubtful, and so is V's dash, a burst at ½ its pitch in two of its four blocks
    /// (Morse reads them all: `trunk::inband`'s `a_cw_id_reads`).
    #[test]
    fn a_cw_ids_dashes_and_dots() {
        let (rate, a) = crate::wav::decode(include_bytes!("testdata/cw-id-800hz.wav")).unwrap();
        assert_eq!(rate, 8000);
        let mut d = AudioTones::default();
        let mut found = Vec::new();
        for (i, c) in a.chunks(160).enumerate() {
            d.push(&Chunk { audio: c, at: i * 160, named: &[] }, &mut found);
        }
        d.finish(&mut found);
        let all: Vec<ToneSeg> = found.iter().map(|f| if let Found::Tone(t) = f { *t } else { unreachable!() }).collect();
        assert!(all.iter().all(|s| matches!(s.kind, ToneKind::Single(f) if (f - 800.0).abs() < 4.0)), "{all:?}");
        let (dashes, dots): (Vec<ToneSeg>, Vec<ToneSeg>) = all.iter().partition(|s| s.len > 2 * BLOCK);
        assert!(dashes.iter().all(|s| (0.12..=0.18).contains(&(s.len as f32 / SR))), "{dashes:?}");
        assert_eq!(dashes.len(), 12, "{dashes:?}");
        assert_eq!(dashes.iter().filter(|s| s.doubtful).map(|s| s.start / 80).collect::<Vec<_>>(), [306], "V's, at 3.06 s");
        // Its 10 dots (W's, Q's, C's two, V's three, A's, 8's two).
        assert_eq!(dots.len(), 10, "{dots:?}");
        assert!(dots.iter().all(|s| s.doubtful), "{dots:?}");
    }

    /// A tone that drops out for one block goes on across it at its level, and is two tones
    /// when it comes back 14 dB down (an alert's tail, DC Fire's 1010 Hz): the first kept, not
    /// one lost for its level varying too much.
    #[test]
    fn a_dropout_is_bridged_at_the_tones_level() {
        let tone = |db| Some(Heard::Tone { hz: 1010.0, db, under: f32::NEG_INFINITY });
        for (tail_db, want) in [(-12.0, vec![10 * BLOCK]), (-26.0, vec![6 * BLOCK, 3 * BLOCK])] {
            let mut d = AudioTones::default();
            let mut out = Vec::new();
            for k in 0..10 {
                d.add(k * BLOCK, if k == 6 { None } else if k < 6 { tone(-12.0) } else { tone(tail_db) }, &mut out);
            }
            d.finish(&mut out);
            assert_eq!(segs(out).iter().map(|s| s.len).collect::<Vec<_>>(), want, "tail at {tail_db} dB");
        }
    }

    /// A block bridged only when the tone holds a tone's length after it: a faint whine whose
    /// every other block is impure (a P25 call's near 3 kHz, at −38 dBFS) is no tone, but one
    /// block of it before the dropout is enough.
    #[test]
    fn a_dropout_is_bridged_when_the_tone_holds_after_it() {
        let t = Some(Heard::Tone { hz: 3050.0, db: -38.0, under: f32::NEG_INFINITY });
        for (blocks, want) in [("TT.T..", vec![]), ("TT.TT..", vec![]), ("T.TTT..", vec![5 * BLOCK]), ("TTT.TTT.T..", vec![7 * BLOCK])] {
            let mut d = AudioTones::default();
            let mut out = Vec::new();
            for (k, c) in blocks.chars().enumerate() {
                d.add(k * BLOCK, if c == 'T' { t } else { None }, &mut out);
            }
            d.finish(&mut out);
            assert_eq!(segs(out).iter().map(|s| s.len).collect::<Vec<_>>(), want, "{blocks}");
        }
    }

    /// A long alert whose reading moves 1.8 % part way (1000 → 1018 Hz), and a long tone that drops
    /// out for 80 ms: each one tone. Its tail after the dropout 18 dB down, or a tone 2 % off, is
    /// another; a short tone isn't bridged across more than a block.
    #[test]
    fn a_tone_is_one_across_what_bridges() {
        let lens = |parts: &[(f32, f32, f32)]| {
            let mut a = Vec::new();
            quiet(&mut a, 0.2);
            for &(hz, amp, secs) in parts {
                if hz > 0.0 { tone(&mut a, &[hz], &[amp], secs) } else { quiet(&mut a, secs) }
            }
            quiet(&mut a, 0.3);
            run(&a, 160).iter().map(|s| (s.len as f32 / SR * 10.0).round() / 10.0).collect::<Vec<_>>()
        };
        assert_eq!(lens(&[(1000.0, 0.4, 1.2), (1018.0, 0.4, 2.0)]), [3.2], "a reading that moves 1.8 %");
        assert_eq!(lens(&[(1000.0, 0.4, 1.2), (1025.0, 0.4, 2.0)]), [1.2, 2.0], "2.5 % off: two");
        assert_eq!(lens(&[(1000.0, 0.4, 1.0), (0.0, 0.0, 0.08), (1000.0, 0.4, 1.0)]), [2.1], "an 80 ms dropout in a long tone");
        assert_eq!(lens(&[(1000.0, 0.4, 1.0), (0.0, 0.0, 0.08), (1000.0, 0.05, 1.0)]), [1.0, 1.0], "its tail 18 dB down");
        assert_eq!(lens(&[(1000.0, 0.4, 0.3), (0.0, 0.0, 0.08), (1000.0, 0.4, 0.3)]), [0.3, 0.3], "a short tone, 80 ms apart");
    }

    /// `secs` of a tone at `hz`, its level at each moment `db(s)` dB from 0.4.
    fn moving(out: &mut Vec<f32>, hz: f32, secs: f32, db: impl Fn(f32) -> f32) {
        for n in 0..(secs * SR) as usize {
            let amp = 0.4 * 10f32.powf(db(n as f32 / SR) / 20.0);
            out.push(amp * (2.0 * std::f32::consts::PI * hz * out.len() as f32 / SR).sin());
        }
    }

    /// The tones heard in `tone` (quiet either side of it) where a tone may vary by `db`.
    fn at_steadiness(db: f32, tone: impl Fn(&mut Vec<f32>)) -> Vec<ToneSeg> {
        let mut a = Vec::new();
        quiet(&mut a, 0.2);
        tone(&mut a);
        quiet(&mut a, 0.3);
        let mut d = AudioTones::with_steady_db(db);
        let mut out = Vec::new();
        for (i, c) in a.chunks(160).enumerate() {
            d.push(&Chunk { audio: c, at: i * 160, named: &[] }, &mut out);
        }
        d.finish(&mut out);
        segs(out)
    }

    /// A tone whose level moves by more than it may vary is one, at its full length, where it holds
    /// level for 0.3 s (#491): a page's A tone fading 10 dB at its end, as a patched analog feed sent
    /// it, and tones that swell 23 dB at their start or fade as much.
    #[test]
    fn a_tone_that_swells_or_fades_is_one_whole() {
        type Level = fn(f32) -> f32;
        let cases: [(f32, f32, Level); 4] = [
            (6.0, 1.1, |s| -10.0 * ((s - 0.8) / 0.3).max(0.0)),
            (12.0, 3.0, |s| -23.0 * (1.0 - s / 1.5).max(0.0)),
            (12.0, 1.0, |s| -23.0 * (1.0 - s / 0.3).max(0.0)),
            (12.0, 3.0, |s| -23.0 * ((s - 1.5) / 1.5).max(0.0)),
        ];
        for (k, &(db, len, level)) in cases.iter().enumerate() {
            let heard = at_steadiness(db, |a| moving(a, 660.0, len, level));
            assert_eq!(heard.len(), 1, "case {k}: {heard:?}");
            assert!(matches!(heard[0].kind, ToneKind::Single(f) if (f - 660.0).abs() < 1.0), "case {k}: {heard:?}");
            assert!((secs(heard[0].len) - len).abs() < 0.06, "case {k}, its full length: {heard:?}");
        }
    }

    /// One that never holds level for 0.3 s is none, at the system's own limit: 30 dB up and down
    /// each 0.4 s; and 10 dB each 0.4 s, which only a 6 dB limit rejects.
    #[test]
    fn a_tone_never_level_is_none() {
        let sways = |by: f32| move |a: &mut Vec<f32>| moving(a, 660.0, 2.0, |s| -by * (0.5 - 0.5 * (2.0 * std::f32::consts::PI * s / 0.4).cos()));
        assert!(at_steadiness(TONE_STEADY_DB, sways(30.0)).is_empty(), "{:?}", at_steadiness(TONE_STEADY_DB, sways(30.0)));
        assert!(at_steadiness(6.0, sways(10.0)).is_empty(), "{:?}", at_steadiness(6.0, sways(10.0)));
        assert_eq!(at_steadiness(TONE_STEADY_DB, sways(10.0)).len(), 1);
    }

    /// A page whose A tone swells is a page, not its B tone alone.
    #[test]
    fn a_page_whose_first_tone_swells() {
        let segs = at_steadiness(TONE_STEADY_DB, |a| {
            moving(a, 660.0, 1.0, |s| -23.0 * (1.0 - s / 0.3).max(0.0));
            moving(a, 1032.3, 3.0, |_| 0.0);
        });
        let p = super::super::pattern::patterns(&segs);
        assert_eq!(p.iter().map(|p| (p.kind.name(), p.format)).collect::<Vec<_>>(), [("two_tone", Some("Quick Call II"))], "{p:?}");
    }

    #[test]
    fn the_steadiest_stretch() {
        assert_eq!(steadiest(&[], 6.0).0, 0);
        assert_eq!(steadiest(&[-10.0, -12.0, -9.0], 6.0), (3, (-12.0, -9.0)));
        // Each longest stretch, however it starts: against every stretch there is.
        let mut seed = 3u32;
        for _ in 0..300 {
            let v: Vec<f32> = (0..24)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    -(((seed >> 8) % 20) as f32)
                })
                .collect();
            let span = |s: &[f32]| s.iter().copied().fold(f32::MIN, f32::max) - s.iter().copied().fold(f32::MAX, f32::min);
            let want = (0..v.len()).flat_map(|i| (i + 1..=v.len()).map(move |j| (i, j))).filter(|&(i, j)| span(&v[i..j]) <= 12.0).map(|(i, j)| j - i).max();
            let (n, (lo, hi)) = steadiest(&v, 12.0);
            assert_eq!(Some(n), want, "{v:?}");
            assert!(hi - lo <= 12.0);
        }
    }
}

//! Steady noise (hiss, hum) taken out of a finished analog call.
//!
//! ```text
//! 32 ms frames, half overlapped → each bin's noise: a low percentile of its power over ±1.5 s
//! → Wiener gain (decision-directed), never under the reduction asked for → frames added back
//! ```
//!
//! The noise is judged over a window that moves with the call, looking both ways: two radios in one
//! conversation have different hiss, and a call that opens on speech has none before it to learn from.
//! The tones it is told of are left as they are: a page's, held for seconds, looks just like steady noise.
//!
//! A call asks for it where it's saved ([`Cleaning`], with its audio before levelling); it's done where
//! its .m4a is made, off the engine's thread, and only if one is.

use crate::loudness::Level;
use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

const N: usize = 256;
const HOP: usize = N / 2;
const BINS: usize = N / 2 + 1;
/// Frames whose mean power is one reading of the noise (64 ms), and readings either side of a point (1.5 s).
const BLOCK: usize = 4;
const REACH: usize = 23;
/// The noise is worked out every this many readings (256 ms), and drawn straight between.
const STEP: usize = 4;
/// The share of the readings taken to be below the noise's level.
const PERCENTILE: f32 = 0.2;
const RANKS: usize = ((2 * REACH + 1) as f32 * PERCENTILE) as usize + 1;
/// The noise's mean power over that percentile (measured on white noise: the test `bias`).
const BIAS: f32 = 1.79;
/// How much of a bin's signal-to-noise is carried over from the frame before.
const CARRY: f32 = 0.98;
/// Too few readings to judge noise from: under 0.5 s.
const MIN_BLOCKS: usize = 8;
const MIN_LEN: usize = 4000;
/// A reading this quiet is silence, not noise (mean power of the samples: −90 dBFS).
const SILENCE: f32 = 1e-9;
/// Either side of a tone: kept as it is, then faded into the rest.
const TONE_PAD: usize = 160;
const TONE_FADE: usize = 80;
const TINY: f32 = 1e-12;

type Bins = [f32; BINS];

struct Plan {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    /// Square root of a Hann window: on the way in and out, two halves add up to one.
    window: [f32; N],
}

fn plan() -> &'static Plan {
    static PLAN: OnceLock<Plan> = OnceLock::new();
    PLAN.get_or_init(|| {
        let mut p = FftPlanner::new();
        Plan { forward: p.plan_fft_forward(N), inverse: p.plan_fft_inverse(N), window: std::array::from_fn(|i| (std::f32::consts::PI * i as f32 / N as f32).sin()) }
    })
}

/// A finished call's cleaned copy, still to be made: its audio before levelling, how far its noise is
/// reduced, its tones (left as they are), and how it's levelled then, as the call itself was.
#[derive(Clone, Debug, PartialEq)]
pub struct Cleaning {
    pub audio: Vec<f32>,
    pub max_db: f32,
    pub tones: Vec<Range<usize>>,
    pub level: Level,
}

impl Cleaning {
    /// The cleaned copy: as long as the call, and levelled as it is.
    pub fn cleaned(&self) -> Vec<f32> {
        let mut x = reduce(&self.audio, self.max_db, &self.tones);
        self.level.apply(&mut x);
        x
    }
}

/// `x` (8 kHz) with its steady noise reduced by up to `max_db`; `tones` (sample ranges) are left as they are.
pub fn reduce(x: &[f32], max_db: f32, tones: &[Range<usize>]) -> Vec<f32> {
    if x.len() < MIN_LEN {
        return x.to_vec();
    }
    let Plan { forward, inverse, window } = plan();
    // Frame `f` starts half a frame before sample `f * HOP`: each sample is in two. Frames go through the
    // FFT in pairs, one as the real part and one as the imaginary.
    let pairs = (x.len().div_ceil(HOP) + 1).div_ceil(2);
    let mut scratch = vec![Complex32::default(); forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len())];
    let mut spectra = vec![Complex32::default(); pairs * N];
    let blocks = (2 * pairs).div_ceil(BLOCK);
    let mut power: Vec<Bins> = vec![[0.0; BINS]; blocks];
    for (p, z) in spectra.chunks_exact_mut(N).enumerate() {
        // Sample `i` of the pair's first frame is `x[2p·HOP − HOP + i]`.
        let at = |i: usize| (2 * p * HOP + i).checked_sub(HOP).and_then(|i| x.get(i)).copied().unwrap_or(0.0);
        for (i, (z, w)) in z.iter_mut().zip(window).enumerate() {
            *z = Complex32::new(at(i) * w, at(i + HOP) * w);
        }
        forward.process_with_scratch(z, &mut scratch);
        // Both frames' power: |A|² + |B|² = (|Z[k]|² + |Z[−k]|²) / 2.
        let sum = &mut power[2 * p / BLOCK];
        for k in 0..BINS {
            sum[k] += (z[k].norm_sqr() + z[(N - k) % N].norm_sqr()) * (0.5 / BLOCK as f32);
        }
    }
    let kept = |r: &Range<usize>| r.start.saturating_sub(TONE_PAD)..r.end.saturating_add(TONE_PAD).min(x.len());
    let heard: Vec<bool> = power
        .iter()
        .enumerate()
        .map(|(b, p)| {
            let span = (b * BLOCK * HOP).saturating_sub(HOP)..((b + 1) * BLOCK * HOP).min(x.len());
            // (The window's mean square is ½, and the bins are half the spectrum.)
            let level = p.iter().sum::<f32>() * 4.0 / (N * N) as f32;
            level > SILENCE && span.len() >= BLOCK * HOP && !tones.iter().map(kept).any(|t| t.start < span.end && span.start < t.end)
        })
        .collect();
    let Some(noise) = noise_floor(&power, &heard) else { return x.to_vec() };

    let floor = 10f32.powf(-max_db / 20.0);
    let mut out = vec![0.0f32; x.len()];
    let (mut before, mut gains): (Bins, [Bins; 2]) = ([1.0; BINS], [[1.0; BINS]; 2]);
    for (p, z) in spectra.chunks_exact_mut(N).enumerate() {
        let mut pw = [[0.0f32; BINS]; 2];
        for k in 0..BINS {
            let (a, b) = apart(z[k], z[(N - k) % N]);
            pw[0][k] = a.norm_sqr();
            pw[1][k] = b.norm_sqr();
        }
        for (i, (gain, pw)) in gains.iter_mut().zip(&pw).enumerate() {
            let at = ((2 * p + i) as f32 / BLOCK as f32 - 0.5).max(0.0) / STEP as f32;
            let j = at as usize;
            let (n0, n1, t) = (&noise[j], &noise[j + 1], at - j as f32);
            for k in 0..BINS {
                let snr = pw[k] / (n0[k] + (n1[k] - n0[k]) * t + TINY);
                let prior = CARRY * before[k] + (1.0 - CARRY) * (snr - 1.0).max(0.0);
                let g = (prior / (1.0 + prior)).max(floor);
                before[k] = g * g * snr;
                gain[k] = g;
            }
        }
        for k in 0..BINS {
            let m = (N - k) % N;
            let (a, b) = apart(z[k], z[m]);
            let (a, b) = (a * gains[0][k], b * gains[1][k]);
            z[k] = Complex32::new(a.re - b.im, a.im + b.re);
            z[m] = Complex32::new(a.re + b.im, b.re - a.im);
        }
        inverse.process_with_scratch(z, &mut scratch);
        for (i, (z, w)) in z.iter().zip(window).enumerate() {
            let w = w / N as f32;
            if let Some(o) = (2 * p * HOP + i).checked_sub(HOP).and_then(|i| out.get_mut(i)) {
                *o += z.re * w;
            }
            if let Some(o) = out.get_mut(2 * p * HOP + i) {
                *o += z.im * w;
            }
        }
    }
    for r in tones.iter().map(kept) {
        for i in r.start.saturating_sub(TONE_FADE)..(r.end + TONE_FADE).min(x.len()) {
            let away = r.start.saturating_sub(i).max((i + 1).saturating_sub(r.end));
            let t = (away as f32 / TONE_FADE as f32).min(1.0);
            out[i] = x[i] + (out[i] - x[i]) * t;
        }
    }
    out
}

/// The two real frames' values at a bin, from the pair's there and at its mirror.
#[inline(always)]
fn apart(z: Complex32, m: Complex32) -> (Complex32, Complex32) {
    (Complex32::new(z.re + m.re, z.im - m.im) * 0.5, Complex32::new(z.im + m.im, m.re - z.re) * 0.5)
}

/// Each bin's noise power, every [`STEP`] readings: `None` with too few `heard` to tell.
fn noise_floor(power: &[Bins], heard: &[bool]) -> Option<Vec<Bins>> {
    // Only what was heard counts, so a tone or a silence doesn't shorten the window's reach into noise.
    let (at, used): (Vec<usize>, Vec<&Bins>) = power.iter().enumerate().filter(|(b, _)| heard[*b]).unzip();
    if used.len() < MIN_BLOCKS {
        return None;
    }
    let width = (2 * REACH + 1).min(used.len());
    let rank = (width as f32 * PERCENTILE) as usize;
    // Each point's window: where in `used` it starts.
    let from: Vec<usize> = (0..power.len().div_ceil(STEP) + 1)
        .map(|i| at.partition_point(|&a| a < i * STEP).saturating_sub(REACH).min(used.len() - width))
        .collect();
    let mut noise = vec![[0.0; BINS]; from.len()];
    lowest(&used, &from, width, &Low { rows: [[f32::MAX; BINS]; RANKS], of: 0..0 }, rank, &mut noise);
    Some(noise)
}

/// The lowest readings of each bin, lowest first, among those in `of`.
#[derive(Clone)]
struct Low {
    rows: [Bins; RANKS],
    of: Range<usize>,
}

/// Each window's reading of this `rank`, as noise. Windows next to each other hold mostly the same
/// readings: those all of them hold are sorted once, then each half's go on from there.
fn lowest(used: &[&Bins], from: &[usize], width: usize, low: &Low, rank: usize, noise: &mut [Bins]) {
    let mut low = low.clone();
    let all = from[from.len() - 1]..from[0] + width;
    if all.start < all.end {
        let had = if low.of.is_empty() { all.start..all.start } else { low.of.clone() };
        for i in (all.start..had.start).chain(had.end..all.end) {
            let mut v = *used[i];
            // (Whole rows at a time, by min and max: that vectorises, a comparison here doesn't.)
            for row in &mut low.rows[..=rank] {
                for (l, v) in row.iter_mut().zip(&mut v) {
                    let (a, b) = (*l, *v);
                    *l = a.min(b);
                    *v = a.max(b);
                }
            }
        }
        low.of = all;
    }
    if from[0] == from[from.len() - 1] {
        noise.fill(low.rows[rank].map(|v| v * BIAS));
        return;
    }
    let half = from.len() / 2;
    let (a, b) = noise.split_at_mut(half);
    lowest(used, &from[..half], width, &low, rank, a);
    lowest(used, &from[half..], width, &low, rank, b);
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 8000.0;

    /// White noise, `rms` loud.
    fn hiss(n: usize, rms: f32) -> Vec<f32> {
        crate::dsp::inband::units::tests::noise(n, 1).into_iter().map(|v| v * rms).collect()
    }

    /// Speech's stand-in: a gliding 120 Hz voice with its harmonics, 0.3 s on, 0.3 s off.
    fn voice(n: usize) -> Vec<f32> {
        let mut phase = 0.0f32;
        (0..n)
            .map(|i| {
                let t = i as f32 / RATE;
                phase += (120.0 + 25.0 * (t * 5.0).sin()) / RATE;
                let on = (std::f32::consts::PI * (t % 0.6) / 0.3).sin().max(0.0) * ((t % 0.6) < 0.3) as u8 as f32;
                on * (1..25).map(|h| (std::f32::consts::TAU * phase * h as f32).sin() / h as f32).sum::<f32>() * 0.2
            })
            .collect()
    }

    fn db(x: &[f32]) -> f32 {
        10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32 + 1e-20).log10()
    }

    fn reduced(x: &[f32], max_db: f32, tones: &[Range<usize>]) -> Vec<f32> {
        let y = reduce(x, max_db, tones);
        assert_eq!(y.len(), x.len());
        assert!(y.iter().all(|v| v.is_finite()));
        y
    }

    /// Every 0.6 s: (the voice's middle, the pause's).
    fn parts(x: &[f32], y: &[f32], pause: bool) -> f32 {
        let from = if pause { 3000 } else { 600 };
        let pick = |v: &[f32]| v.chunks_exact(4800).flat_map(|c| c[from..from + 1400].to_vec()).collect::<Vec<_>>();
        db(&pick(y)) - db(&pick(x))
    }

    #[test]
    fn bias() {
        let x = hiss(480_000, 0.05);
        let mut whole = vec![[0.0; BINS]; 0];
        let w = &plan().window;
        for c in x.chunks_exact(HOP * BLOCK + HOP) {
            let mut b = [0.0; BINS];
            for f in 0..BLOCK {
                let mut z: Vec<_> = (0..N).map(|i| Complex32::new(c[f * HOP + i] * w[i], 0.0)).collect();
                plan().forward.process(&mut z);
                (0..BINS).for_each(|k| b[k] += z[k].norm_sqr() / BLOCK as f32);
            }
            whole.push(b);
        }
        let noise = noise_floor(&whole, &vec![true; whole.len()]).unwrap();
        let mean = |v: &[Bins]| v.iter().map(|b| b[4..BINS - 4].iter().sum::<f32>()).sum::<f32>() / v.len() as f32;
        let r = mean(&noise) / mean(&whole);
        assert!((0.93..1.07).contains(&r), "{r}: BIAS should be {}", BIAS / r);
    }

    #[test]
    fn pauses_are_quieter_and_speech_is_not() {
        let n = 80_000;
        let x: Vec<f32> = voice(n).iter().zip(hiss(n, 0.01)).map(|(a, b)| a + b).collect();
        let y = reduced(&x, 12.0, &[]);
        assert!(parts(&x, &y, true) < -8.0, "{}", parts(&x, &y, true));
        assert!(parts(&x, &y, false).abs() < 1.0, "{}", parts(&x, &y, false));
        // The first word too, with no noise before it.
        let first = db(&y[600..2000]) - db(&x[600..2000]);
        assert!(first.abs() < 1.0, "{first}");
        let more = parts(&x, &reduced(&x, 20.0, &[]), true);
        assert!(more < parts(&x, &reduced(&x, 6.0, &[]), true) - 6.0, "{more}");
    }

    #[test]
    fn clean_audio_is_left_nearly_alone() {
        let x: Vec<f32> = voice(80_000).iter().zip(hiss(80_000, 1e-4)).map(|(a, b)| a + b).collect();
        let y = reduced(&x, 12.0, &[]);
        let off: Vec<f32> = x.iter().zip(&y).map(|(a, b)| a - b).collect();
        assert!(db(&off) < db(&x) - 20.0, "{}", db(&off) - db(&x));
    }

    #[test]
    fn hiss_that_steps_up_is_followed() {
        let (n, h) = (80_000, 40_000);
        let mut x = hiss(n, 0.003);
        x[h..].iter_mut().for_each(|v| *v *= 10.0);
        let y = reduced(&x, 12.0, &[]);
        for r in [0..h - 12_000, h + 12_000..n] {
            let d = db(&y[r.clone()]) - db(&x[r]);
            assert!(d < -8.0, "{d}");
        }
    }

    #[test]
    fn a_tone_keeps_its_level() {
        let mut x = hiss(80_000, 0.01);
        let r = 16_000..64_000;
        r.clone().for_each(|i| x[i] += 0.2 * (std::f32::consts::TAU * 1000.0 * i as f32 / RATE).sin());
        let y = reduced(&x, 12.0, std::slice::from_ref(&r));
        assert_eq!(x[r.clone()], y[r.clone()]);
        assert!(db(&y[66_000..]) - db(&x[66_000..]) < -8.0);
        // Not told of it, it goes: what the ranges are for.
        let y = reduced(&x, 12.0, &[]);
        assert!(db(&y[r.clone()]) - db(&x[r]) < -3.0);
    }

    #[test]
    fn nothing_to_judge_by_is_left_alone() {
        for x in [vec![], vec![0.1; 10], hiss(3999, 0.1), vec![0.0; 40_000]] {
            assert_eq!(reduced(&x, 12.0, &[]), x);
        }
        let x = hiss(40_000, 0.1);
        assert_eq!(reduced(&x, 12.0, std::slice::from_ref(&(0..40_000))), x);
        // Nothing asked for: the frames add back to what they were.
        let y = reduced(&x, 0.0, &[]);
        assert!(x.iter().zip(&y).all(|(a, b)| (a - b).abs() < 1e-5));
    }
}

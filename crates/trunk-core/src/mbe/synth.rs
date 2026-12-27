//! What plays a frame's decoded parameters ([`Parms`]): the standard's synthesis
//! ([`Standard`]) and one shaped like a radio's own decoder ([`Radio`]). Both take IMBE and
//! AMBE+2 frames alike, in the standard's units: a voiced harmonic of magnitude M is a cosine
//! of amplitude 2M, an unvoiced band noise of 4/3·M² a bin of [`BINS`]. (mbelib's synthesis,
//! and Trunk Recorder's on top of it, are `synthesize_speech`, beside the decoder.)
//!
//! How they were compared, and with what: research/vocoder-quality.md.

use std::f64::consts::PI;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::{envelope_phase, unvoiced_factor, Parms, Rng, ENHANCED, FRAME_SAMPLES, NL};

const N: usize = FRAME_SAMPLES;
/// The transform the unvoiced bands are shaped in.
const BINS: usize = 256;
/// 1/2π: a pitch in radians a sample as cycles a sample.
const CYCLES: f64 = 0.5 / PI;

/// Adds `amp(n) · cos 2π(phase + step·n + bend·n²)` to `out`: turned a sample at a time, not a cosine each.
fn add_wave(out: &mut [f64], phase: f64, step: f64, bend: f64, amp: impl Fn(usize) -> f64) {
    let turn = |t: f64| Complex::from_polar(1.0, 2.0 * PI * t);
    let (mut c, mut r, rr) = (turn(phase.fract()), turn(step + bend), turn(2.0 * bend));
    for (n, o) in out.iter_mut().enumerate() {
        *o += amp(n) * c.re;
        c *= r;
        if bend != 0.0 {
            r *= rr;
        }
    }
}

/// Uniform noise, −1…1.
fn white(rand: &mut Rng) -> f64 {
    2.0 * rand() - 1.0
}

/// The bins of [`BINS`] that harmonic `l` of a pitch of `f` cycles a sample spans, by `edge`'s rounding.
fn band(l: usize, f: f64, edge: fn(f64) -> f64) -> std::ops::Range<usize> {
    let at = |x: f64| (edge(x * f * BINS as f64) as usize).clamp(1, BINS / 2);
    at(l as f64 - 0.5)..at(l as f64 + 0.5)
}

/// The synthesis of TIA-102.BABA-A as Pavel Yazev's fixed-point decoder does it (2009; Trunk
/// Recorder's `softVocoder: false`), which listeners found the most natural: the first 7
/// harmonics interpolated while the pitch is steady, the others cross-faded, the upper
/// three quarters' phase shaken by half as much as the standard says, and the unvoiced bands
/// white noise overlap-added under the same window.
///
/// Speech comes out as that decoder's does. What was near silence there was its arithmetic: a
/// 16-bit transform that halves its values eight times leaves a pause as a few samples of ±8
/// among zeros, which sounds "pixelated" (issue #504). There is none of that here.
pub(super) struct Standard {
    fft: Arc<dyn Fft<f64>>,
    /// The frame before: its pitch (cycles a sample), its harmonics and their phases (turns) at its end.
    f: f64,
    l: usize,
    voiced: [bool; NL],
    m: [f64; NL],
    phase: [f64; NL],
    /// The rest of its noise, under this frame's.
    noise: [f64; Standard::OVERLAP],
}

impl Standard {
    /// The window wS overlaps two frames over samples 56 to 104.
    const OVERLAP: usize = 105;
    /// A partly voiced frame's phases are shaken by up to this times its unvoiced share, turns (the standard: half a turn).
    const SHAKE: f64 = 0.25;

    /// Its harmonics start at phases of `rand`'s: the lowest quarter keep theirs for the whole call, and all at
    /// zero they'd peak together, once a pitch period, which buzzes.
    pub fn new(rand: &mut Rng) -> Self {
        let phase = std::array::from_fn(|_| 0.5 * white(rand));
        Standard { fft: FftPlanner::new().plan_fft_forward(BINS), f: 0.0, l: 0, voiced: [false; NL], m: [0.0; NL], phase, noise: [0.0; Self::OVERLAP] }
    }

    /// wS's rising side.
    fn rise(n: usize) -> f64 {
        ((n as f64 - 55.0) / 50.0).clamp(0.0, 1.0)
    }

    pub fn play(&mut self, p: &Parms, rand: &mut Rng, out: &mut [f64; N]) {
        out.fill(0.0);
        let (f, f_was) = (p.w0 * CYCLES, self.f);
        let unvoiced = (1..=p.l).filter(|&l| p.vl[l] == 0).count() as f64 / p.l as f64;
        let shake = if unvoiced == 1.0 { 0.5 } else { Self::SHAKE * unvoiced };
        let steady = (f - f_was).abs() < 0.1 * f;
        let most = p.l.max(self.l);
        for l in 1..=most {
            let lf = l as f64;
            let was = self.phase[l];
            let turned = if l > most / 4 + 1 { shake * white(rand) } else { 0.0 };
            let phase = was + lf * (f + f_was) * N as f64 / 2.0 + turned;
            self.phase[l] = phase.fract();
            let (on, was_on) = (l <= p.l && p.vl[l] != 0, self.voiced[l]);
            let (m, m_was) = (2.0 * p.ml[l], 2.0 * self.m[l]);
            if on && was_on && l < 8 && steady {
                let slope = (m - m_was) / N as f64;
                add_wave(out, was, f_was * lf + turned / N as f64, (f - f_was) * lf / (2 * N) as f64, |n| m_was + slope * n as f64);
                continue;
            }
            if was_on {
                add_wave(&mut out[..Self::OVERLAP], was, f_was * lf, 0.0, |n| (1.0 - Self::rise(n)) * m_was);
            }
            if on {
                add_wave(&mut out[56..], phase - (N - 56) as f64 * f * lf, f * lf, 0.0, |n| Self::rise(n + 56) * m);
            }
        }
        for l in most + 1..NL {
            self.phase[l] = (self.phase[l] + l as f64 * (f + f_was) * N as f64 / 2.0).fract();
        }
        for l in 1..NL {
            self.voiced[l] = l <= p.l && p.vl[l] != 0;
            self.m[l] = p.ml[l];
        }
        (self.f, self.l) = (f, p.l);

        let mut bins = [Complex::default(); BINS];
        for l in (1..=p.l).filter(|&l| p.vl[l] == 0) {
            for k in band(l, f, f64::ceil) {
                bins[k] = Complex::new(white(rand), white(rand)) * p.ml[l];
                bins[BINS - k] = bins[k].conj();
            }
        }
        self.fft.process(&mut bins);
        // The transform's middle is the frame's end.
        for (n, o) in out.iter_mut().enumerate() {
            let before = self.noise.get(n).map_or(0.0, |v| v * (1.0 - Self::rise(n)));
            *o += before + if n >= 56 { Self::rise(n) * bins[n + BINS / 2 - N].re } else { 0.0 };
        }
        for (v, b) in self.noise.iter_mut().zip(&bins[BINS / 2..]) {
            *v = b.re;
        }
    }
}

/// The model of speech at one instant: [`Parms`] at a frame's end, or what lies between two of them.
#[derive(Clone)]
struct Model {
    /// Cycles a sample.
    f: f64,
    l: usize,
    voiced: [bool; NL],
    m: [f64; NL],
    /// [`Parms::envelope`].
    envelope: [f64; NL],
    /// Each harmonic's phase where a pulse peaks, turns.
    phase: [f64; NL],
}

impl Model {
    fn new(f: f64, l: usize) -> Self {
        Model { f, l, voiced: [false; NL], m: [0.0; NL], envelope: [0.0; NL], phase: [0.0; NL] }
    }

    fn of(p: &Parms) -> Self {
        let mut s = Model::new(p.w0 * CYCLES, p.l);
        for l in 1..=p.l {
            (s.voiced[l], s.m[l], s.envelope[l]) = (p.vl[l] != 0, p.ml[l], p.envelope[l]);
        }
        s.phased()
    }

    fn phased(mut self) -> Self {
        for (p, e) in self.phase.iter_mut().zip(envelope_phase(&self.envelope, self.l, self.l, &ENHANCED)) {
            *p = ENHANCED.c_env * e * CYCLES;
        }
        self
    }

    fn any_voiced(&self) -> bool {
        self.voiced.contains(&true)
    }

    /// At `f` cycles a sample: the log2 magnitude as if voiced, the envelope, and whether it's voiced.
    fn at(&self, f: f64) -> (f64, f64, bool) {
        let x = (f / self.f).clamp(1.0, self.l as f64);
        let i = (x as usize).min(self.l - 1);
        let t = x - i as f64;
        let level = |l: usize| (self.m[l] / if self.voiced[l] { 1.0 } else { unvoiced_factor(self.f / CYCLES) }).max(1e-6).log2();
        let between = |a: f64, b: f64| a * (1.0 - t) + b * t;
        (between(level(i), level(i + 1)), between(self.envelope[i], self.envelope[i + 1]), self.voiced[x.round() as usize])
    }

    /// Half-way from `a` to `b`. Its level is the two frames' geometric mean, as speech decays; how
    /// far each harmonic stands from that level, their plain mean: a geometric one is always the lower, and
    /// dips 50 times a second where the harmonics only waver.
    fn between(a: &Model, b: &Model) -> Self {
        let (av, bv) = (a.any_voiced(), b.any_voiced());
        // (A frame with no voiced band has no pitch to speak of.)
        let f = match (av, bv) {
            (true, false) => a.f,
            (false, true) => b.f,
            _ => (a.f * b.f).sqrt(),
        };
        let mut mid = Model::new(f, ((0.9254 * 0.5 / f) as usize).clamp(9, 56));
        let read: Vec<_> = (1..=mid.l).map(|l| (a.at(l as f64 * f), b.at(l as f64 * f))).collect();
        let mean = |get: fn(&((f64, f64, bool), (f64, f64, bool))) -> f64| read.iter().map(get).sum::<f64>() / read.len() as f64;
        let (la, lb) = (mean(|r| r.0 .0), mean(|r| r.1 .0));
        let level = 2f64.powf((la + lb) / 2.0) / 2.0;
        for (l, &((ma, ea, va), (mb, eb, vb))) in (1..).zip(&read) {
            mid.voiced[l] = vb && (bv || va);
            mid.m[l] = level * (2f64.powf(ma - la) + 2f64.powf(mb - lb)) * if mid.voiced[l] { 1.0 } else { unvoiced_factor(f / CYCLES) };
            mid.envelope[l] = (ea + eb) / 2.0;
        }
        mid.phased()
    }
}

/// A synthesis shaped like the decoder in the radios themselves (DVSI's), after what its published
/// output and US 8,200,497 and 5,701,390 show of it, as mbelib-neo's authors measured and wrote down
/// (docs/dvsi-parity.md there). Two models a frame, 10 ms apart, each faded into the next, so onsets are
/// sharper than the standard's. The voiced part is a train of pitch pulses, each the
/// harmonics in the phases their envelope gives them (all of a voice's pulses alike, where the standard's phases
/// drift); the unvoiced, one stream of white noise shaped 10 ms at a time.
pub(super) struct Radio {
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    last: Model,
    /// When the latest two pulses began and the next one does, samples from this half frame's start; none: no
    /// voice before it.
    pulses: Option<[f64; 3]>,
    white: [f64; N],
    /// The rest of the noise's last window.
    noise: [f64; Radio::HALF],
    low_cut: LowCut,
}

impl Radio {
    /// Half a frame, 10 ms.
    const HALF: usize = N / 2;
    /// A pulse fades in over this many samples, peaks at their end, and fades out as the next one fades in.
    const LEAD: f64 = 16.0;

    pub fn new() -> Self {
        let mut plan = FftPlanner::new();
        Radio {
            forward: plan.plan_fft_forward(BINS),
            inverse: plan.plan_fft_inverse(BINS),
            last: Model::new(0.02, 9),
            pulses: None,
            white: [0.0; N],
            noise: [0.0; Self::HALF],
            low_cut: LowCut::default(),
        }
    }

    pub fn play(&mut self, p: &Parms, rand: &mut Rng, out: &mut [f64; N]) {
        let own = Model::of(p);
        let mid = Model::between(&self.last, &own);
        let last = std::mem::replace(&mut self.last, own.clone());
        let (first, second) = out.split_at_mut(Self::HALF);
        for (from, to, half) in [(&last, &mid, first), (&mid, &own, second)] {
            half.fill(0.0);
            self.pulses(from, to, half);
            self.unvoiced(to, rand, half);
        }
        for s in out {
            *s = self.low_cut.next(*s);
        }
    }

    /// The voiced part from model `a` to model `b`.
    fn pulses(&mut self, a: &Model, b: &Model, out: &mut [f64]) {
        let (av, bv) = (a.any_voiced(), b.any_voiced());
        if !av && !bv {
            self.pulses = None;
            return;
        }
        let end = Self::HALF as f64;
        let (mut from, to) = (if av { a.f } else { b.f }, if bv { b.f } else { a.f });
        // A pitch that jumps an octave: twice or half the pulses from here on, not a slide.
        from *= match to / from {
            r if (1.6..=2.4).contains(&r) => 2.0,
            r if (0.4..=0.6).contains(&r) => 0.5,
            _ => 1.0,
        };
        let slope = (to - from) / end;
        let mut starts = match self.pulses {
            Some(p) => p.to_vec(),
            None => vec![0.0],
        };
        while *starts.last().unwrap() < end {
            let at = *starts.last().unwrap();
            // The next: a whole turn on, at a rate that slides.
            let rate = from + slope * at.max(0.0);
            starts.push(at + if slope.abs() < 1e-9 { 1.0 / rate } else { ((rate * rate + 2.0 * slope).max(0.0).sqrt() - rate) / slope });
        }
        let up = |x: f64| 0.5 - 0.5 * (PI * (x / Self::LEAD).clamp(0.0, 1.0)).cos();
        for (model, sounds, falls) in [(a, av, true), (b, bv, false)] {
            if !sounds {
                continue;
            }
            for w in starts.windows(2) {
                let lo = w[0].ceil().max(0.0) as usize;
                let hi = (w[1] + Self::LEAD).ceil().clamp(0.0, end) as usize;
                if lo >= hi {
                    continue;
                }
                let mut pulse = [0.0; Self::HALF];
                for l in (1..=model.l).filter(|&l| model.voiced[l]) {
                    let step = model.f * l as f64;
                    add_wave(&mut pulse[lo..hi], step * (lo as f64 - w[0] - Self::LEAD) + model.phase[l], step, 0.0, |_| 2.0 * model.m[l]);
                }
                for n in lo..hi {
                    let x = n as f64;
                    out[n] += pulse[n] * (up(x - w[0]) - up(x - w[1])) * if falls { 1.0 - x / end } else { x / end };
                }
            }
        }
        let n = starts.len();
        let back = |i: usize| starts.get(n.wrapping_sub(i)).map_or(f64::NEG_INFINITY, |v| v - end);
        self.pulses = Some([back(3), back(2), back(1)]);
    }

    /// The unvoiced bands of model `b`, over the 160 samples centred on the half frame's end less
    /// half of one: this half frame gets the window's first half and the rest of the last one's.
    fn unvoiced(&mut self, b: &Model, rand: &mut Rng, out: &mut [f64]) {
        self.white.copy_within(Self::HALF.., 0);
        self.white[Self::HALF..].fill_with(|| white(rand));
        // Its square is a triangle: two of them, half a window apart, add up to one.
        let window = |n: usize| (1.0 - (n as f64 + 0.5 - Self::HALF as f64).abs() / Self::HALF as f64).sqrt();
        let mut bins = [Complex::default(); BINS];
        for (n, (b, w)) in bins.iter_mut().zip(&self.white).enumerate() {
            b.re = w * window(n);
        }
        self.forward.process(&mut bins);
        let mut shaped = [Complex::default(); BINS];
        for l in (1..=b.l).filter(|&l| !b.voiced[l]) {
            let span = band(l, b.f, f64::round);
            let power = bins[span.clone()].iter().map(|c| c.norm_sqr()).sum::<f64>() / span.len().max(1) as f64;
            // (The window holds 80 samples' worth of the transform's 256.)
            let g = b.m[l] * (4.0 / 3.0 / 2.0 / power * Self::HALF as f64 / BINS as f64).sqrt();
            for k in span {
                shaped[k] = bins[k] * g;
                shaped[BINS - k] = shaped[k].conj();
            }
        }
        self.inverse.process(&mut shaped);
        for n in 0..Self::HALF {
            out[n] += self.noise[n] + shaped[n].re * window(n);
            self.noise[n] = shaped[n + Self::HALF].re * window(n + Self::HALF);
        }
    }
}

/// What radios take off under the voice: a third-order Butterworth high-pass at 75 Hz.
#[derive(Default)]
struct LowCut {
    /// The first-order section's input and output before, and the second-order's two of each.
    x: f64,
    y: [f64; 2],
    z: [f64; 2],
}

impl LowCut {
    fn next(&mut self, x: f64) -> f64 {
        let k = (PI * 75.0 / super::SAMPLE_RATE as f64).tan();
        let y = (x - self.x + (1.0 - k) * self.y[0]) / (1.0 + k);
        let z = (y - 2.0 * self.y[0] + self.y[1] - 2.0 * (k * k - 1.0) * self.z[0] - (1.0 - k + k * k) * self.z[1]) / (1.0 + k + k * k);
        (self.x, self.y, self.z) = (x, [y, self.y[0]], [z, self.z[0]]);
        z
    }
}

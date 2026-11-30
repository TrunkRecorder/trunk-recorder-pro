//! Real samples to IQ: an Airspy's ADC samples a low IF at twice the IQ
//! rate; this gives the complex baseband at half that rate, as libairspy's
//! own conversion would (same orientation, same scale) — but on whichever
//! thread calls it. libairspy converts on the thread that drains its USB
//! queue; when that thread runs late by more than its eight buffers
//! (~50 ms at 10 MS/s) it drops one. Taking real samples from it leaves that
//! thread a copy to do.
//!
//! The usual way: shift the IF at a quarter of the real rate to 0 Hz
//! (multiply by e^{+jπn/2}: 1, j, −1, −j), low-pass at half the band with a
//! half-band filter, keep every other sample. In a half-band filter every
//! tap at an even distance from the centre is zero, and after the shift the
//! even samples are real and the odd ones imaginary: so I is the even
//! samples through the filter's side taps and Q the odd ones through its
//! centre tap alone.

use num_complex::Complex32;

#[cfg(target_arch = "x86_64")]
use super::simd;

/// Side taps each side of the centre (79 taps in all): flat to about 0.43 of
/// the IQ rate either side, images 80 dB down.
const SIDE: usize = 20;
/// Kaiser window β (about 80 dB stopband).
const BETA: f64 = 8.0;
/// Full scale: libairspy's 12-bit samples, as its 16-bit ones (shifted up 4).
const SCALE: f32 = 1.0 / 32768.0;
/// The DC estimate is updated every DC_BLOCK samples (whatever the pushes'
/// lengths), by DC_ALPHA of the difference: a time constant of ~0.3 s at 20 MS/s.
const DC_BLOCK: usize = 65536;
const DC_ALPHA: f32 = 0.01;
/// Outputs summed together in [`RealToIq::run`], per code path: the count
/// that took the least CPU where it was measured (16, 32, 64 and 128 were
/// tried; see the commit). The portable code on 64-bit ARM:
#[cfg(target_arch = "aarch64")]
const LANES: usize = 64;
/// The portable code on x86-64 (SSE2):
#[cfg(target_arch = "x86_64")]
const LANES: usize = 16;
/// The portable code elsewhere (32-bit ARM, WebAssembly, …), not measured
/// here: as on x86-64.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const LANES: usize = 16;
/// x86-64's AVX2 copy:
#[cfg(target_arch = "x86_64")]
const LANES_AVX2: usize = 64;
/// A group's window: LANES outputs need LANES + 2·SIDE − 1 samples.
const fn window(lanes: usize) -> usize {
    lanes + 2 * SIDE - 1
}

pub struct RealToIq {
    /// Side tap i: the half-band filter's tap at distance 2i + 1 from the centre.
    g: [f32; SIDE],
    /// Even and odd samples, signed for the shift, from pair `base` on.
    e: Vec<f32>,
    o: Vec<f32>,
    /// Pairs taken in (the shift's sign alternates per pair).
    pairs: u64,
    /// A sample left over from an odd-length push.
    carry: Option<i16>,
    dc: f32,
    /// This DC block's sum and samples so far.
    dc_sum: f64,
    dc_n: usize,
}

impl Default for RealToIq {
    fn default() -> Self {
        Self::new()
    }
}

impl RealToIq {
    pub fn new() -> Self {
        // Half-band: sinc at a quarter of the rate, Kaiser-windowed, 4·SIDE − 1 taps.
        let half = (2 * SIDE - 1) as f64;
        let i0 = |x: f64| {
            let (mut s, mut t, mut k) = (1.0f64, 1.0f64, 1.0f64);
            while t > 1e-12 * s {
                t *= (x / (2.0 * k)).powi(2);
                s += t;
                k += 1.0;
            }
            s
        };
        let mut g = [0.0f64; SIDE];
        for (i, v) in g.iter_mut().enumerate() {
            let d = (2 * i + 1) as f64;
            let sinc = (std::f64::consts::PI * d / 2.0).sin() / (std::f64::consts::PI * d / 2.0) * 0.5;
            let w = i0(BETA * (1.0 - (d / half).powi(2)).max(0.0).sqrt()) / i0(BETA);
            *v = sinc * w;
        }
        // DC gain 1: the centre (½) and both sides' taps (½ between them).
        let sum: f64 = g.iter().sum();
        let mut gf = [0.0f32; SIDE];
        for (o, v) in gf.iter_mut().zip(g) {
            *o = (v * 0.25 / sum) as f32;
        }
        // (Zeros before the first pair: the output starts on time.)
        RealToIq { g: gf, e: vec![0.0; SIDE], o: vec![0.0; SIDE], pairs: 0, carry: None, dc: 0.0, dc_sum: 0.0, dc_n: 0 }
    }

    /// Real samples (libairspy's INT16_REAL) in; IQ at half their rate onto
    /// `out`, SIDE samples behind (the filter's look-ahead).
    pub fn push(&mut self, x: &[i16], out: &mut Vec<Complex32>) {
        #[cfg(target_arch = "x86_64")]
        if simd::avx2() {
            // SAFETY: the CPU has AVX2 and FMA.
            return unsafe { self.push_avx2(x, out) };
        }
        self.push_portable(x, out)
    }

    /// [`RealToIq::push`] compiled for AVX2 and FMA ([`simd`]).
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn push_avx2(&mut self, x: &[i16], out: &mut Vec<Complex32>) {
        self.push_with::<LANES_AVX2, { window(LANES_AVX2) }>(x, out)
    }

    #[inline(always)]
    fn push_portable(&mut self, x: &[i16], out: &mut Vec<Complex32>) {
        self.push_with::<LANES, { window(LANES) }>(x, out)
    }

    /// The conversion, summing L outputs per group (W = window(L)).
    #[inline(always)]
    fn push_with<const L: usize, const W: usize>(&mut self, x: &[i16], out: &mut Vec<Complex32>) {
        // The ADC's offset (it would sit at the band's edge): a slowly
        // followed mean, updated at fixed sample counts.
        let mut x = x;
        while !x.is_empty() {
            let n = (DC_BLOCK - self.dc_n).min(x.len());
            let (seg, rest) = x.split_at(n);
            self.take(seg);
            self.dc_sum += seg.iter().map(|&v| v as f64).sum::<f64>();
            self.dc_n += n;
            if self.dc_n == DC_BLOCK {
                let mean = (self.dc_sum / DC_BLOCK as f64) as f32 * SCALE;
                self.dc += DC_ALPHA * (mean - self.dc);
                (self.dc_sum, self.dc_n) = (0.0, 0);
            }
            x = rest;
        }
        self.run::<L, W>(out);
    }

    /// Samples into the even / odd lines, signed for the shift, less the DC.
    #[inline(always)]
    fn take(&mut self, x: &[i16]) {
        let dc = self.dc;
        let mut x = x;
        if let Some(c) = self.carry.take() {
            let Some(&b) = x.first() else {
                self.carry = Some(c);
                return;
            };
            let sign = if self.pairs % 2 == 0 { 1.0f32 } else { -1.0 };
            self.e.push(sign * (c as f32 * SCALE - dc));
            self.o.push(sign * (b as f32 * SCALE - dc));
            self.pairs += 1;
            x = &x[1..];
        }
        let pairs = x.chunks_exact(2);
        self.carry = pairs.remainder().first().copied();
        let mut sign = if self.pairs % 2 == 0 { 1.0f32 } else { -1.0 };
        self.e.reserve(pairs.len());
        self.o.reserve(pairs.len());
        for p in pairs {
            self.e.push(sign * (p[0] as f32 * SCALE - dc));
            self.o.push(sign * (p[1] as f32 * SCALE - dc));
            sign = -sign;
        }
        self.pairs += (x.len() / 2) as u64;
    }

    /// Every output whose taps are all in: y[k] = −(Σ gᵢ (e[k−i] + e[k+1+i]) + j·½·o[k]).
    /// (The minus: libairspy's sign, so phases match its output.)
    #[inline(always)]
    fn run<const L: usize, const W: usize>(&mut self, out: &mut Vec<Complex32>) {
        const { assert!(W == window(L)) };
        let n = self.e.len();
        if n < 2 * SIDE + 1 {
            return;
        }
        // Outputs k = SIDE − 1 .. n − SIDE − 1 (need e[k − SIDE + 1 ..= k + SIDE]).
        let (k0, k1) = (SIDE - 1, n - SIDE);
        let count = k1 - k0;
        out.reserve(count);
        let (e, o, g) = (&self.e[..], &self.o[..], &self.g);
        // L outputs at a time, each summed over all the taps in registers
        // before the next L: one pass over the samples, not one per tap
        // over a buffer of partial sums (a USB block at a time: 128 KB of
        // samples and 128 KB of sums, gone over 20 times). Each output's sum
        // is still built from 0.0 tap by tap in tap order: the same
        // arithmetic, so the same result, bit for bit.
        // A group's samples, checked once: output k + l (l < L) takes
        // e[k + l + SIDE − 1 − i] and e[k + l + SIDE + i], all inside e[k .. k + W].
        let mut k = 0;
        while k + L <= count {
            let w: &[f32; W] = e[k..k + W].try_into().unwrap();
            let mut s = [0.0f32; L];
            for (i, &gi) in g.iter().enumerate() {
                let (a, b) = (&w[SIDE - 1 - i..SIDE - 1 - i + L], &w[SIDE + i..SIDE + i + L]);
                for ((s, &x), &y) in s.iter_mut().zip(a).zip(b) {
                    *s += gi * (x + y);
                }
            }
            out.extend(s.iter().zip(&o[k0 + k..k0 + k + L]).map(|(&i, &q)| Complex32::new(-i, -0.5 * q)));
            k += L;
        }
        for k in k..count {
            let mut s = 0.0f32;
            for (i, &gi) in g.iter().enumerate() {
                s += gi * (e[k0 - i + k] + e[k0 + 1 + i + k]);
            }
            out.push(Complex32::new(-s, -0.5 * o[k0 + k]));
        }
        // Keep the history the next outputs need.
        self.e.drain(..count);
        self.o.drain(..count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// A real tone at `hz` (the ADC's view) at `fs`, full scale ¼.
    fn tone(hz: f64, fs: f64, n: usize) -> Vec<i16> {
        (0..n).map(|i| (8192.0 * (2.0 * PI * hz * i as f64 / fs).cos()).round() as i16).collect()
    }

    /// The output's power at `hz` (by correlation) and in total.
    fn power_at(y: &[Complex32], hz: f64, fs: f64) -> (f64, f64) {
        let y = &y[200..];
        let mut acc = num_complex::Complex64::new(0.0, 0.0);
        for (k, v) in y.iter().enumerate() {
            let ph = -2.0 * PI * hz * k as f64 / fs;
            acc += num_complex::Complex64::new(v.re as f64, v.im as f64) * num_complex::Complex64::new(ph.cos(), ph.sin());
        }
        let tot: f64 = y.iter().map(|v| v.norm_sqr() as f64).sum::<f64>() / y.len() as f64;
        ((acc / y.len() as f64).norm_sqr(), tot)
    }

    fn convert(x: &[i16], chunk: usize) -> Vec<Complex32> {
        let mut c = RealToIq::new();
        let mut y = Vec::new();
        for p in x.chunks(chunk) {
            c.push(p, &mut y);
        }
        y
    }

    /// The IF a quarter of the real rate up is 0 Hz; a tone f above it comes
    /// out at −f, as libairspy has it (its IQ, for the same real samples, is
    /// the conjugate of a shift down by a quarter of the rate); at the level
    /// its float IQ has (a real tone of amplitude A: A/2).
    #[test]
    fn orientation_and_level() {
        let (fs, f) = (20e6, 1.234e6);
        for (rf, want) in [(5e6 + f, -f), (5e6 - f, f)] {
            let y = convert(&tone(rf, fs, 200_000), 4096);
            let (p, tot) = power_at(&y, want, fs / 2.0);
            let (q, _) = power_at(&y, -want, fs / 2.0);
            assert!((p / tot - 1.0).abs() < 0.01, "{rf}: tone at {want} is {:.4} of the power", p / tot);
            assert!(q < p * 1e-8, "{rf}: the image at {} is {:.1} dB down", -want, 10.0 * (q / p).log10());
            let amp = p.sqrt();
            assert!((amp - 0.125).abs() < 0.002, "level {amp}: libairspy's would be 0.125");
        }
    }

    /// Flat across the band a source uses (0.1 dB), each tone's mirror image far down.
    #[test]
    fn passband_and_images() {
        let fs = 20e6;
        for (off, image_db) in [(-4.3e6, 70.0), (-2e6, 80.0), (-0.5e6, 80.0), (0.3e6, 80.0), (2.5e6, 80.0), (4.3e6, 70.0)] {
            let y = convert(&tone(5e6 - off, fs, 100_000), 8192);
            let (p, _) = power_at(&y, off, fs / 2.0);
            let (q, _) = power_at(&y, -off, fs / 2.0);
            assert!((p.sqrt() - 0.125).abs() < 0.125 * 0.012, "{off}: level {} (flat to 0.1 dB)", p.sqrt());
            assert!(10.0 * (p / q).log10() > image_db, "{off}: image only {:.1} dB down", 10.0 * (p / q).log10());
        }
    }

    /// An NXDN48 signal as an Airspy's ADC would see it (real, a quarter of
    /// the rate up, 12 bits), back to IQ: decodes as the IQ it came from.
    #[test]
    fn a_real_if_decodes_as_its_iq() {
        use crate::dsp::c4fm::{C4fm, C4fmOptions};
        use crate::dsp::Receiver;
        use crate::nxdn::frame::Framer;
        use crate::nxdn::layer3::{CallHead, CALL_CONFERENCE};
        use crate::nxdn::synth::{dibits, modulate, Tx};
        use crate::nxdn::Rate;
        let fs_real = 96_000.0;
        let head = CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source: 77, destination: 3001 };
        let d = dibits(&Tx::new(Rate::N48, 5, head, 2, 12).frames());
        // Baseband at the real rate, 9 kHz off centre (the orientation shows), then the IF:
        // x = −2·Re{u·e^{−jπn/2}} (the converter gives y = −LPF(x·e^{+jπn/2}) = u).
        let mut ph = 0.0;
        let u = modulate(&d, None, Rate::N48, fs_real, 9_000.0, 0.25, &mut ph);
        let x: Vec<i16> = u
            .iter()
            .enumerate()
            .map(|(n, v)| {
                let rot = match n % 4 {
                    0 => Complex32::new(1.0, 0.0),
                    1 => Complex32::new(0.0, -1.0),
                    2 => Complex32::new(-1.0, 0.0),
                    _ => Complex32::new(0.0, 1.0),
                };
                // 12-bit, shifted up 4, as libairspy's INT16_REAL.
                ((-2.0 * (v * rot).re * 2048.0).round().clamp(-2048.0, 2047.0) as i16) << 4
            })
            .collect();
        let y = convert(&x, 4096);
        let direct: Vec<Complex32> = u.iter().step_by(2).copied().collect();
        let decode = |iq: &[Complex32]| {
            let mut rx = C4fm::with_options(fs_real / 2.0, C4fmOptions::nxdn(2400.0));
            let (mut syms, mut frames) = (Vec::new(), Vec::new());
            let mut framer = Framer::new();
            for c in iq.chunks(1024) {
                syms.clear();
                rx.push(c, &mut syms);
                for s in &syms {
                    framer.push(s, &mut frames);
                }
            }
            (frames.iter().filter(|f| crate::nxdn::channel::sacch(f).is_some()).count(), rx.offset_hz().unwrap_or(f32::NAN))
        };
        let ((got, off), (want, off_iq)) = (decode(&y), decode(&direct));
        assert!(want > 30 && got == want, "SACCH decoded: {got} through the real IF, {want} from the IQ");
        // The carrier where it was: 9 kHz up (the framer takes an inverted
        // signal too, so only the frequency tells a mirrored spectrum).
        assert!((off - 9_000.0).abs() < 300.0 && (off_iq - 9_000.0).abs() < 300.0, "carrier at {off} Hz (from the IQ: {off_iq})");
        let mirrored: Vec<Complex32> = y.iter().map(|v| v.conj()).collect();
        assert!((decode(&mirrored).1 + 9_000.0).abs() < 300.0, "the check tells a mirrored spectrum");
    }

    /// The same output however the samples come (odd lengths included).
    #[test]
    fn chunking_doesnt_matter() {
        let x = tone(5.3e6, 20e6, 50_001);
        let a = convert(&x, 50_001);
        for chunk in [1, 3, 4096, 7777] {
            let b = convert(&x, chunk);
            let n = a.len().min(b.len());
            assert!(n + 2 >= a.len() && a[..n] == b[..n], "chunks of {chunk}");
        }
    }

    /// The AVX2 copy gives the portable code's output, bit for bit (past a DC
    /// update, so that's covered too).
    #[test]
    fn same_on_both_paths() {
        let x: Vec<i16> = tone(5.3e6, 20e6, 400_003).iter().zip(tone(2.1e6, 20e6, 400_003)).map(|(a, b)| a.wrapping_add(b / 3).wrapping_add(700)).collect();
        for chunk in [1, 7777, 400_003] {
            let Some((p, a)) = crate::dsp::simd::both(|| convert(&x, chunk)) else { return };
            assert!(p.len() == a.len() && p.iter().zip(&a).all(|(p, a)| p.re.to_bits() == a.re.to_bits() && p.im.to_bits() == a.im.to_bits()), "chunks of {chunk}");
        }
    }

    /// v0.5.3's conversion: its filter loop as it was (a buffer of partial
    /// sums, one pass per tap), kept to check the new one against; `take`
    /// and the DC update are the code's own, which this loop doesn't change.
    struct Reference {
        c: RealToIq,
    }

    impl Reference {
        fn push(&mut self, x: &[i16], out: &mut Vec<Complex32>) {
            let c = &mut self.c;
            let mut x = x;
            while !x.is_empty() {
                let n = (DC_BLOCK - c.dc_n).min(x.len());
                let (seg, rest) = x.split_at(n);
                c.take(seg);
                c.dc_sum += seg.iter().map(|&v| v as f64).sum::<f64>();
                c.dc_n += n;
                if c.dc_n == DC_BLOCK {
                    let mean = (c.dc_sum / DC_BLOCK as f64) as f32 * SCALE;
                    c.dc += DC_ALPHA * (mean - c.dc);
                    (c.dc_sum, c.dc_n) = (0.0, 0);
                }
                x = rest;
            }
            let n = c.e.len();
            if n < 2 * SIDE + 1 {
                return;
            }
            let (k0, k1) = (SIDE - 1, n - SIDE);
            let count = k1 - k0;
            let mut acc = vec![0.0f32; count];
            for (i, &g) in c.g.iter().enumerate() {
                let (a, b) = (&c.e[k0 - i..k0 - i + count], &c.e[k0 + 1 + i..k0 + 1 + i + count]);
                for ((s, &x), &y) in acc.iter_mut().zip(a).zip(b) {
                    *s += g * (x + y);
                }
            }
            out.extend(acc.iter().zip(&c.o[k0..k1]).map(|(&i, &q)| Complex32::new(-i, -0.5 * q)));
            c.e.drain(..count);
            c.o.drain(..count);
        }
    }

    /// The same output as v0.5.3's conversion, bit for bit: across DC updates,
    /// odd lengths and pushes shorter than the filter or than a group, with
    /// full-scale and DC-heavy samples.
    #[test]
    fn same_as_v0_5_3() {
        let mut x: Vec<i16> = tone(5.3e6, 20e6, 300_007).iter().zip(tone(2.1e6, 20e6, 300_007)).map(|(a, b)| a.wrapping_add(b / 3).wrapping_add(700)).collect();
        x.extend((0..70_000).map(|i| if i % 3 == 0 { i16::MIN } else { i16::MAX }));
        x.extend(std::iter::repeat(-12_345i16).take(70_001));
        for chunk in [1, 2, 3, 15, 16, 17, 41, 127, 128, 129, 255, 256, 257, 4096, 65_536, 65_537, x.len()] {
            let mut r = Reference { c: RealToIq::new() };
            let mut want = Vec::new();
            for p in x.chunks(chunk) {
                r.push(p, &mut want);
            }
            let got = convert(&x, chunk);
            assert_eq!(got.len(), want.len(), "chunks of {chunk}");
            assert!(got.iter().zip(&want).all(|(a, b)| a.re.to_bits() == b.re.to_bits() && a.im.to_bits() == b.im.to_bits()), "chunks of {chunk}");
        }
    }

    /// Each group size a path uses, or might (16 to 128 outputs), gives
    /// v0.5.3's output, bit for bit, in this build's portable code (the AVX2
    /// copy is checked against that in `same_on_both_paths`).
    #[test]
    fn same_for_each_group_size() {
        fn conv<const L: usize, const W: usize>(x: &[i16], chunk: usize) -> Vec<Complex32> {
            let mut c = RealToIq::new();
            let mut y = Vec::new();
            for p in x.chunks(chunk) {
                c.push_with::<L, W>(p, &mut y);
            }
            y
        }
        let x: Vec<i16> = tone(5.3e6, 20e6, 200_003).iter().zip(tone(2.1e6, 20e6, 200_003)).map(|(a, b)| a.wrapping_add(b / 3).wrapping_add(700)).collect();
        for chunk in [7, 129, 257, 4096, x.len()] {
            let mut r = Reference { c: RealToIq::new() };
            let mut want = Vec::new();
            for p in x.chunks(chunk) {
                r.push(p, &mut want);
            }
            let got = [
                (16, conv::<16, { window(16) }>(&x, chunk)),
                (32, conv::<32, { window(32) }>(&x, chunk)),
                (64, conv::<64, { window(64) }>(&x, chunk)),
                (128, conv::<128, { window(128) }>(&x, chunk)),
            ];
            for (l, got) in got {
                assert_eq!(got.len(), want.len(), "{l} per group, chunks of {chunk}");
                assert!(got.iter().zip(&want).all(|(a, b)| a.re.to_bits() == b.re.to_bits() && a.im.to_bits() == b.im.to_bits()), "{l} per group, chunks of {chunk}");
            }
        }
    }
}

#[cfg(test)]
mod speed {
    /// ns per IQ sample (`cargo test --release -p trunk-core real_iq::speed -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn cost() {
        let x: Vec<i16> = (0..131072).map(|i| ((i * 7919) % 4096 - 2048) as i16 * 16).collect();
        let mut c = super::RealToIq::new();
        let mut y = Vec::new();
        let t = std::time::Instant::now();
        let mut n = 0;
        for _ in 0..200 {
            y.clear();
            c.push(&x, &mut y);
            n += y.len();
        }
        println!("{:.2} ns per IQ sample ({:.1} % of a core at 10 MS/s)", t.elapsed().as_nanos() as f64 / n as f64, t.elapsed().as_nanos() as f64 / n as f64 * 1e7 / 1e9 * 100.0);
    }
}

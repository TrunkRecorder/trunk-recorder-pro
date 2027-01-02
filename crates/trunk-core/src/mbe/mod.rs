//! IMBE 7200x4400 (P25 Phase 1, ProVoice) and AMBE+2 3600x2450 (P25 Phase 2, DMR, NXDN)
//! vocoders. A frame's bits become the parameters of speech ([`Parms`]: a pitch, and
//! a magnitude and a voicing for each harmonic; from mbelib 1.3.0, ISC), one way for every
//! [`Profile`], with TIA-102.BABA-A §7.7/§7.8's error concealment; the profile is
//! what plays them. Double precision throughout; the RNG is injectable, so output can be
//! compared sample by sample with a reference's.

mod synth;
mod tone_table;

pub use tone_table::annex_t;

use std::f64::consts::{E, PI};
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use crate::tables::{
    AMBE_DG, AMBE_HOCB5, AMBE_HOCB6, AMBE_HOCB7, AMBE_HOCB8, AMBE_LMPRBL, AMBE_LTABLE, AMBE_PRBA24, AMBE_PRBA58, AMBE_VUV, AMBE_W0TABLE, B2, BA, BO, HOBA,
    IMBE_JI, QUANTSTEP, STANDDEV, WS,
};

pub const FRAME_SAMPLES: usize = 160;
pub const SAMPLE_RATE: u32 = 8000;
/// One past mbelib's [57]: the prediction can read log2Ml[57].
const NL: usize = 58;

/// Uniform [0, 1) source (mbelib's `rand()/RAND_MAX`).
pub type Rng = Box<dyn FnMut() -> f64 + Send>;

/// The default RNG: 32-bit LCG, the one the reference comparisons use.
pub fn lcg(seed: u32) -> Rng {
    let mut s = seed;
    Box::new(move || {
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        s as f64 / 4294967296.0
    })
}

#[derive(Clone)]
struct Parms {
    w0: f64,
    l: usize,
    k: usize,
    vl: [i8; NL],
    ml: [f64; NL],
    log2ml: [f64; NL],
    /// The log2 magnitudes as if every harmonic were voiced: the vocal tract's shape, which gives the
    /// harmonics their phases ([`envelope_phase`]).
    envelope: [f64; NL],
    /// How much of a pause it is, 0–1: what's turned down by [`Sound::quiet_db`].
    pause: f64,
    phil: [f64; NL],
    psil: [f64; NL],
    gamma: f64,
    repeat: u32,
}

impl Default for Parms {
    fn default() -> Self {
        Parms { w0: 0.0, l: 0, k: 0, vl: [0; NL], ml: [0.0; NL], log2ml: [0.0; NL], envelope: [0.0; NL], pause: 0.0, phil: [0.0; NL], psil: [0.0; NL], gamma: 0.0, repeat: 0 }
    }
}

fn move_parms(cur: &Parms, prev: &mut Parms) {
    prev.w0 = cur.w0;
    prev.l = cur.l;
    prev.k = cur.k;
    prev.ml[0] = 0.0;
    prev.gamma = cur.gamma;
    prev.repeat = cur.repeat;
    prev.pause = cur.pause;
    for l in 0..=56 {
        prev.ml[l] = cur.ml[l];
        prev.vl[l] = cur.vl[l];
        prev.log2ml[l] = cur.log2ml[l];
        prev.envelope[l] = cur.envelope[l];
        prev.phil[l] = cur.phil[l];
        prev.psil[l] = cur.psil[l];
    }
}

/// The frame before the first.
fn first_parms() -> Parms {
    Parms { w0: 0.09378, l: 30, k: 10, psil: [PI / 2.0; NL], ..Parms::default() }
}

/// What the standard scales an unvoiced harmonic's magnitude by, at a pitch of `w0` radians a sample.
fn unvoiced_factor(w0: f64) -> f64 {
    0.2046 / w0.sqrt()
}

/// TIA spectral enhancement; returns R_M0 (the frame's energy before it).
fn spectral_amp_enhance(cur: &mut Parms) -> f64 {
    let (mut rm0, mut rm1) = (0.0, 0.0);
    for l in 1..=cur.l {
        rm0 += cur.ml[l] * cur.ml[l];
        rm1 += cur.ml[l] * cur.ml[l] * (cur.w0 * l as f64).cos();
    }
    let (r2m0, r2m1) = (rm0 * rm0, rm1 * rm1);
    for l in 1..=cur.l {
        if cur.ml[l] != 0.0 {
            let wl = cur.ml[l].sqrt()
                * ((0.96 * PI * (r2m0 + r2m1 - 2.0 * rm0 * rm1 * (cur.w0 * l as f64).cos())) / (cur.w0 * rm0 * (r2m0 - r2m1))).powf(0.25);
            if 8 * l <= cur.l {
            } else if wl > 1.2 {
                cur.ml[l] *= 1.2;
            } else if wl < 0.5 {
                cur.ml[l] *= 0.5;
            } else {
                cur.ml[l] *= wl;
            }
        }
    }
    let sum: f64 = (1..=cur.l).map(|l| cur.ml[l] * cur.ml[l]).sum();
    let gamma = if sum == 0.0 { 1.0 } else { (rm0 / sum).sqrt() };
    for l in 1..=cur.l {
        cur.ml[l] *= gamma;
    }
    rm0
}

/// TIA-102.BABA-A adaptive smoothing (Trunk Recorder's float decoder): once
/// the channel has errors, harmonics louder than a threshold set by the
/// smoothed energy `se` are forced voiced and the total amplitude is capped,
/// so a corrupted frame that got past the repeat rules can't burst.
fn adaptive_smoothing(cur: &mut Parms, se: f64, er: f64, et: u32) {
    let et = et as f64;
    let vm = if er <= 0.005 && et <= 4.0 {
        f64::INFINITY
    } else if er <= 0.0125 && et == 0.0 {
        45.255 * se.powf(0.375) / (277.6 * er).exp()
    } else {
        1.414 * se.powf(0.375)
    };
    let mut am = 0.0;
    for l in 1..=cur.l {
        if cur.ml[l] > vm {
            cur.vl[l] = 1;
        }
        am += cur.ml[l];
    }
    let tm: f64 = if er <= 0.005 && et <= 6.0 { 20480.0 } else { (6000.0 - 300.0 * et).max(0.0) };
    if tm <= am {
        for l in 1..=cur.l {
            cur.ml[l] *= tm / am;
        }
    }
}

/// Trunk Recorder's synthesis improvements ("enhanced" profile).
#[derive(Clone, Copy)]
struct SynthOpts {
    c_env: f64,
    low_blend: f64,
    w_rand: f64,
    kernel_d: usize,
    kernel_gamma: f64,
    interp_tol: f64,
    hf_lift_db: f64,
    hf_lift_f1: f64,
}
const ENHANCED: SynthOpts =
    SynthOpts { c_env: 0.7, low_blend: 0.4, w_rand: 0.25, kernel_d: 19, kernel_gamma: 0.6, interp_tol: 0.2, hf_lift_db: 3.0, hf_lift_f1: 2200.0 };

/// The enhanced synthesis for a tone: no high-frequency lift, no random phase,
/// so a tone keeps the level its frame names.
const TONE_SYNTH: SynthOpts = SynthOpts { hf_lift_db: 0.0, w_rand: 0.0, ..ENHANCED };

/// Scales Eq. 209's amplitude (16384 at level 127) to this synthesis's units:
/// a steady tone at level 127 comes out of the reference vocoder at about
/// 34,600 in 16-bit units (measured at four IDs and levels), and this
/// synthesis's output is ×7 before the limiter.
const TONE_GAIN: f64 = 34_600.0 / (16384.0 * 7.0);

fn hf_gain(w: f64, o: &SynthOpts) -> f64 {
    if o.hf_lift_db == 0.0 {
        return 1.0;
    }
    let f = w * 8000.0 / (2.0 * PI);
    if f <= o.hf_lift_f1 {
        return 1.0;
    }
    let t = ((f - o.hf_lift_f1) / (3700.0 - o.hf_lift_f1)).min(1.0);
    10f64.powf(o.hf_lift_db * t / 20.0)
}

/// Envelope (minimum) phase per harmonic, after US5701390, of the log2 magnitudes `level[1..=l]`.
fn envelope_phase(level: &[f64; NL], l: usize, maxl: usize, o: &SynthOpts) -> [f64; NL] {
    let d = o.kernel_d.min(19);
    let off = d as isize;
    let blen = 57 + 2 * d + 2;
    let mut b = [0.0f64; 57 + 2 * 19 + 2];
    let mut mean = 0.0;
    for i in 1..=l {
        b[i + d] = level[i];
        mean += level[i];
    }
    if l > 0 {
        mean /= l as f64;
        for i in 1..=l {
            b[i + d] -= mean;
        }
    }
    let mut decay = 1.0;
    let bl = b[l + d];
    let mut i = l + 1;
    while i <= l + d && i + d < blen {
        decay *= o.kernel_gamma;
        b[i + d] = bl * decay;
        i += 1;
    }
    for i in 1..=d {
        b[d - i] = b[i + d];
    }
    let mut env = [0.0f64; NL];
    for ell in 1..=maxl {
        let mut e = 0.0;
        let mut m = 1usize;
        while m <= d {
            let hi = ell + m + d;
            let lo = (ell as isize - m as isize + off) as usize;
            e += (2.0 / PI) * ((if hi < blen { b[hi] } else { 0.0 }) - b[lo]) / m as f64;
            m += 2;
        }
        env[ell] = e;
    }
    env
}

/// Unvoiced synthesis as colored noise (Trunk Recorder's
/// `synth_unvoiced_smooth`). mbelib's multisine noise holds each frame's
/// spectrum between 49-sample cross-fades and redraws its phases every frame,
/// which steps at the boundaries. Here each frame's unvoiced bands are
/// complex Gaussian bins at exactly the band's power (M is a spectral density,
/// as in TIA), inverse-FFT'd to a stationary segment whose first 160 samples
/// cross-fade in over this frame (sin/cos, constant power) and whose next 160
/// continue under the following frame's cross-fade.
struct UvSynth {
    fft: Arc<dyn Fft<f64>>,
    buf: Vec<Complex<f64>>,
    tail: [f64; FRAME_SAMPLES],
}

impl UvSynth {
    const N: usize = 512;
    /// Trunk Recorder's UV_DENSITY (0.85), over its ×4 voiced gain: here a
    /// voiced harmonic's amplitude is M itself.
    const DENSITY: f64 = 0.85 / 4.0;

    fn new() -> Self {
        UvSynth { fft: FftPlanner::new().plan_fft_inverse(Self::N), buf: vec![Complex::default(); Self::N], tail: [0.0; FRAME_SAMPLES] }
    }

    fn synth(&mut self, out: &mut [f32; FRAME_SAMPLES], cur: &Parms, rand: &mut Rng, o: &SynthOpts) {
        let n = Self::N;
        let nf = n as f64;
        self.buf.fill(Complex::default());
        let bin = |x: f64| (x * cur.w0 * nf / (2.0 * PI)).ceil() as usize;
        for l in 1..=cur.l {
            if cur.vl[l] != 0 {
                continue;
            }
            let lf = l as f64;
            let (lo, hi) = (bin(lf - 0.5).max(1), bin(lf + 0.5).min(n / 2));
            if hi <= lo {
                continue;
            }
            let mut pow = 0.0;
            for k in lo..hi {
                // Box-Muller
                let r = (-(1.0 - rand()).ln()).sqrt();
                let a = 2.0 * PI * rand();
                self.buf[k] = Complex::new(r * a.cos(), r * a.sin());
                pow += r * r;
            }
            let g = Self::DENSITY * cur.ml[l] * hf_gain(cur.w0 * lf, o) * ((hi - lo) as f64 / pow).sqrt();
            for k in lo..hi {
                self.buf[k] *= g;
                self.buf[n - k] = self.buf[k].conj();
            }
        }
        self.fft.process(&mut self.buf);
        for (i, v) in out.iter_mut().enumerate() {
            let p = (i as f64 + 0.5) / FRAME_SAMPLES as f64 * (PI / 2.0);
            *v = (*v as f64 + p.cos() * self.tail[i] + p.sin() * self.buf[i].re) as f32;
            self.tail[i] = self.buf[i + FRAME_SAMPLES].re;
        }
    }
}

/// mbe_synthesizeSpeechf; `opts` None = mbelib exactly. With `uv`, unvoiced
/// harmonics are synthesized as colored noise instead of mbelib's multisines.
fn synthesize_speech(
    out: &mut [f32; FRAME_SAMPLES],
    cur: &mut Parms,
    prev: &mut Parms,
    uvq: usize,
    rand: &mut Rng,
    opts: Option<&SynthOpts>,
    uv: Option<&mut UvSynth>,
) {
    const N: usize = 160;
    let uvthreshold = 2700.0 * PI / 4000.0;
    let uvsine = 1.3591409 * E;
    let uvrand = 2.0;
    let uvquality = if (1..=64).contains(&uvq) { uvq } else { 3 };
    let loguvquality = if uvquality == 1 { 1.0 / E } else { (uvquality as f64).ln() / uvquality as f64 };
    let uvstep = 1.0 / uvquality as f64;
    let qfactor = loguvquality;
    let uvoffset = uvstep * (uvquality - 1) as f64 / 2.0;

    let num_uv = (1..=cur.l).filter(|&l| cur.vl[l] == 0).count();
    let (cw0, pw0) = (cur.w0, prev.w0);
    out.fill(0.0);

    let maxl = if cur.l > prev.l {
        for l in prev.l + 1..=cur.l {
            prev.ml[l] = 0.0;
            prev.vl[l] = 1;
        }
        cur.l
    } else {
        for l in cur.l + 1..=prev.l {
            cur.ml[l] = 0.0;
            cur.vl[l] = 1;
        }
        prev.l
    };

    let env = opts.map(|o| envelope_phase(&cur.ml.map(|m| if m > 1e-6 { m.log2() } else { -20.0 }), cur.l, maxl, o));
    let rho = if cur.l > 0 { num_uv as f64 / cur.l as f64 } else { 0.0 };
    for l in 1..=56 {
        cur.psil[l] = prev.psil[l] + (pw0 + cw0) * ((l * N) as f64 / 2.0);
        if let (Some(o), Some(env)) = (opts, env.as_ref()) {
            cur.phil[l] = if l <= cur.l / 4 {
                cur.psil[l] + o.low_blend * o.c_env * env[l]
            } else {
                cur.psil[l] + o.c_env * env[l] + o.w_rand * rho * (rand() * (PI * 2.0) - PI)
            };
        } else if l <= cur.l / 4 {
            cur.phil[l] = cur.psil[l];
        } else {
            cur.phil[l] = cur.psil[l] + (num_uv as f64 * (rand() * (PI * 2.0) - PI)) / cur.l as f64;
        }
    }

    let mut m_new = [0.0f64; NL];
    let mut m_old = [0.0f64; NL];
    for l in 1..=maxl {
        m_new[l] = cur.ml[l] * opts.map_or(1.0, |o| hf_gain(cw0 * l as f64, o));
        m_old[l] = prev.ml[l] * opts.map_or(1.0, |o| hf_gain(pw0 * l as f64, o));
    }
    let uv_noise = |rand: &mut Rng| if opts.is_some() { rand() - 0.5 } else { rand() };
    let multisine = uv.is_none();

    let mut rphase = [0.0f64; 64];
    let mut rphase2 = [0.0f64; 64];
    for l in 1..=maxl {
        let lf = l as f64;
        let (cw0l, pw0l) = (cw0 * lf, pw0 * lf);
        let (cv, pv) = (cur.vl[l], prev.vl[l]);
        if cv == 0 && pv == 1 {
            for r in rphase.iter_mut().take(if multisine { uvquality } else { 0 }) {
                *r = rand() * (PI * 2.0) - PI;
            }
            for n in 0..N {
                let nf = n as f64;
                let c1 = WS[n + N] as f64 * m_old[l] * (pw0l * nf + prev.phil[l]).cos();
                let mut c3 = 0.0;
                for i in 0..if multisine { uvquality } else { 0 } {
                    c3 += (cw0 * nf * (lf + i as f64 * uvstep - uvoffset) + rphase[i]).cos();
                    if cw0l > uvthreshold {
                        c3 += (cw0l - uvthreshold) * uvrand * uv_noise(rand);
                    }
                }
                c3 = c3 * uvsine * WS[n] as f64 * m_new[l] * qfactor;
                out[n] = (out[n] as f64 + (c1 + c3)) as f32;
            }
        } else if cv == 1 && pv == 0 {
            for r in rphase.iter_mut().take(if multisine { uvquality } else { 0 }) {
                *r = rand() * (PI * 2.0) - PI;
            }
            for n in 0..N {
                let nf = n as f64;
                let c1 = WS[n] as f64 * m_new[l] * (cw0l * (nf - N as f64) + cur.phil[l]).cos();
                let mut c3 = 0.0;
                for i in 0..if multisine { uvquality } else { 0 } {
                    c3 += (pw0 * nf * (lf + i as f64 * uvstep - uvoffset) + rphase[i]).cos();
                    if pw0l > uvthreshold {
                        c3 += (pw0l - uvthreshold) * uvrand * uv_noise(rand);
                    }
                }
                c3 = c3 * uvsine * WS[n + N] as f64 * m_old[l] * qfactor;
                out[n] = (out[n] as f64 + (c1 + c3)) as f32;
            }
        } else if cv == 1 || pv == 1 {
            if let Some(o) = opts.filter(|o| (cw0 - pw0).abs() < o.interp_tol * cw0) {
                let _ = o;
                let mut dpl = cur.phil[l] - prev.phil[l] - (pw0 + cw0) * lf * (N as f64 / 2.0);
                dpl -= 2.0 * PI * ((dpl + PI) / (2.0 * PI)).floor();
                let tha = pw0l + dpl / N as f64;
                let thb = (cw0 - pw0) * lf / (2.0 * N as f64);
                let mb = (m_new[l] - m_old[l]) / N as f64;
                for n in 0..N {
                    let nf = n as f64;
                    out[n] = (out[n] as f64 + (m_old[l] + nf * mb) * (prev.phil[l] + (tha + thb * nf) * nf).cos()) as f32;
                }
            } else {
                for n in 0..N {
                    let nf = n as f64;
                    let c1 = WS[n + N] as f64 * m_old[l] * (pw0l * nf + prev.phil[l]).cos();
                    let c2 = WS[n] as f64 * m_new[l] * (cw0l * (nf - N as f64) + cur.phil[l]).cos();
                    out[n] = (out[n] as f64 + (c1 + c2)) as f32;
                }
            }
        } else if multisine {
            for r in rphase.iter_mut().take(uvquality) {
                *r = rand() * (PI * 2.0) - PI;
            }
            for r in rphase2.iter_mut().take(uvquality) {
                *r = rand() * (PI * 2.0) - PI;
            }
            for n in 0..N {
                let nf = n as f64;
                let mut c3 = 0.0;
                for i in 0..uvquality {
                    c3 += (pw0 * nf * (lf + i as f64 * uvstep - uvoffset) + rphase[i]).cos();
                    if pw0l > uvthreshold {
                        c3 += (pw0l - uvthreshold) * uvrand * uv_noise(rand);
                    }
                }
                c3 = c3 * uvsine * WS[n + N] as f64 * m_old[l] * qfactor;
                let mut c4 = 0.0;
                for i in 0..uvquality {
                    c4 += (cw0 * nf * (lf + i as f64 * uvstep - uvoffset) + rphase2[i]).cos();
                    if cw0l > uvthreshold {
                        c4 += (cw0l - uvthreshold) * uvrand * uv_noise(rand);
                    }
                }
                c4 = c4 * uvsine * WS[n] as f64 * m_new[l] * qfactor;
                out[n] = (out[n] as f64 + (c3 + c4)) as f32;
            }
        }
    }
    if let (Some(u), Some(o)) = (uv, opts) {
        u.synth(out, cur, rand, o);
    }
}

/// mbelib's float → short gain (×7, clipped at ±32760), scaled to [−1, 1].
pub fn to_unit(buf: &mut [f32]) {
    for v in buf.iter_mut() {
        *v = ((7.0 * *v as f64).clamp(-32760.0, 32760.0) / 32768.0) as f32;
    }
}

/// Where [`to_limited`] starts to compress: −3 dBFS.
const LIMIT_KNEE: f64 = 0.7;

/// mbelib's ×7 gain to [−1, 1] through a soft limiter instead of a hard
/// clip: unchanged below the knee, then a tanh curve that meets it with the
/// same slope and approaches full scale. mbelib's gain leaves loud talkers'
/// onsets only a few dB of headroom, and each hard-clipped sample clicks.
pub fn to_limited(buf: &mut [f32]) {
    const K: f64 = LIMIT_KNEE;
    for v in buf.iter_mut() {
        let x = 7.0 * *v as f64 / 32768.0;
        let a = x.abs();
        let y = if a <= K { a } else { K + (1.0 - K) * ((a - K) / (1.0 - K)).tanh() };
        *v = y.copysign(x) as f32;
    }
}

/// Where an IMBE frame starts to be a pause, and how far below that it is one throughout: the mean of its
/// log2 magnitudes. The radios' own decoder turns these down, by 12 dB in the end (measured on DVSI's
/// by mbelib-neo's authors: a gain of 2^1.84(x + 1.73), 2^-2 at the least).
const PAUSE_FROM: f64 = -1.73;
const PAUSE_SPAN: f64 = 2.0 / 1.84;

/// mbe_decodeImbe4400Parms: false on an invalid pitch / L (mbelib's `bad`).
fn decode_imbe4400_parms(d: &[u8; 88], cur: &mut Parms, prev: &mut Parms) -> bool {
    let mut bb = [[0u8; 12]; 58];
    let mut cik = [[0.0f64; 11]; 7];
    let (mut gm, mut ri) = ([0.0f64; 7], [0.0f64; 7]);
    let mut tl = [0.0f64; NL];
    let mut flokl = [0.0f64; NL];
    let mut deltal = [0.0f64; NL];
    let mut intkl = [0usize; NL];

    cur.repeat = prev.repeat;
    let b0 = ((d[0] as u32) << 7) | ((d[1] as u32) << 6) | ((d[2] as u32) << 5) | ((d[3] as u32) << 4) | ((d[4] as u32) << 3) | ((d[5] as u32) << 2)
        | ((d[85] as u32) << 1)
        | d[86] as u32;
    if b0 > 207 {
        return false;
    }
    cur.w0 = 4.0 * PI / (b0 as f64 + 39.5);
    let l = (0.9254 * ((PI / cur.w0 + 0.25) as i64) as f64) as usize;
    if !(9..=56).contains(&l) {
        return false;
    }
    cur.l = l;
    let l9 = l - 9;
    let k = if l < 37 { (l + 2) / 3 } else { 12 };
    cur.k = k;

    let bo_base = l9 * 79 * 2;
    for (p, i) in (6..85).enumerate() {
        bb[BO[bo_base + 2 * p] as usize][BO[bo_base + 2 * p + 1] as usize] = d[i];
    }
    let (mut j, mut kk) = (1, k - 1);
    for i in 1..=l {
        cur.vl[i] = bb[1][kk] as i8;
        if j == 3 {
            j = 1;
            kk = kk.saturating_sub(1);
        } else {
            j += 1;
        }
    }
    let b2 = ((bb[2][5] as usize) << 5) | ((bb[2][4] as usize) << 4) | ((bb[2][3] as usize) << 3) | ((bb[2][2] as usize) << 2) | ((bb[2][1] as usize) << 1)
        | bb[2][0] as usize;
    gm[1] = B2[b2] as f64;
    let ba_base = l9 * 5 * 2;
    for i in 2..7 {
        let ba1 = BA[ba_base + (i - 2) * 2] as i32;
        let ba2 = BA[ba_base + (i - 2) * 2 + 1] as f64;
        let mut bm = 0i32;
        for jj in (0..ba1).rev() {
            bm = (bm << 1) | bb[i + 1][jj as usize] as i32;
        }
        gm[i] = ba2 * (bm as f64 - 2f64.powi(ba1 - 1) + 0.5);
    }
    for i in 1..=6 {
        ri[i] = (1..=6).map(|m| (if m == 1 { 1.0 } else { 2.0 }) * gm[m] * (PI * (m - 1) as f64 * (i as f64 - 0.5) / 6.0).cos()).sum();
    }
    let mut m = 8usize;
    for i in 1..=6 {
        cik[i][1] = ri[i];
        let ji = IMBE_JI[l9 * 6 + i - 1] as usize;
        for kk in 2..=ji {
            let bm_bits = HOBA[l9 * 50 + m - 8] as i32;
            cik[i][kk] = if bm_bits == 0 {
                0.0
            } else {
                let mut bm = 0i32;
                for b in 0..bm_bits {
                    bm = (bm << 1) | bb[m][(bm_bits - b - 1) as usize] as i32;
                }
                QUANTSTEP[(bm_bits - 1) as usize] as f64 * STANDDEV[kk - 2] as f64 * (bm as f64 - 2f64.powi(bm_bits - 1) + 0.5)
            };
            m += 1;
        }
    }
    let mut li = 1;
    for i in 1..=6 {
        let ji = IMBE_JI[l9 * 6 + i - 1] as usize;
        for jj in 1..=ji {
            tl[li] = (1..=ji).map(|kk| (if kk == 1 { 1.0 } else { 2.0 }) * cik[i][kk] * (PI * (kk - 1) as f64 * (jj as f64 - 0.5) / ji as f64).cos()).sum();
            li += 1;
        }
    }
    let rho = if cur.l <= 15 { 0.4 } else if cur.l <= 24 { 0.03 * cur.l as f64 - 0.05 } else { 0.7 };
    if cur.l > prev.l {
        for l in prev.l + 1..=cur.l {
            prev.ml[l] = prev.ml[prev.l];
            prev.log2ml[l] = prev.log2ml[prev.l];
        }
    }
    // Below the first harmonic the prediction is from the first's amplitude, as AMBE+2's is. The standard prints 1 for it
    // (eqs. 56, 78), but DVSI's AMBE-3000 does this (mbelib-neo's measurement), and so do P25 radios off the air.
    prev.log2ml[0] = prev.log2ml[1];
    let mut sum77 = 0.0;
    for l in 1..=cur.l {
        flokl[l] = (prev.l as f64 / cur.l as f64) * l as f64;
        intkl[l] = flokl[l] as usize;
        deltal[l] = flokl[l] - intkl[l] as f64;
        sum77 += (1.0 - deltal[l]) * prev.log2ml[intkl[l]] + deltal[l] * prev.log2ml[intkl[l] + 1];
    }
    sum77 *= rho / cur.l as f64;
    for l in 1..=cur.l {
        let c1 = rho * (1.0 - deltal[l]) * prev.log2ml[intkl[l]];
        let c2 = rho * deltal[l] * prev.log2ml[intkl[l] + 1];
        cur.log2ml[l] = tl[l] + c1 + c2 - sum77;
        cur.ml[l] = 2f64.powf(cur.log2ml[l]);
        cur.envelope[l] = cur.log2ml[l] - if cur.vl[l] == 1 { 0.0 } else { unvoiced_factor(cur.w0).log2() };
    }
    let mean = cur.log2ml[1..=l].iter().sum::<f64>() / l as f64;
    cur.pause = ((PAUSE_FROM - mean) / PAUSE_SPAN).clamp(0.0, 1.0);
    true
}

/// What mbe_decodeAmbe2450Parms made of a frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ambe {
    Voice,
    /// The sender heard no speech: background noise, to be played, but not to predict the next frame from.
    Silence,
    Erasure,
    Tone,
}

/// Read a tone frame out of mbelib's ambe_d (û0 12 bits, û1 12, û2 11, û3 14,
/// most significant first). Its signature is û0(11..6) all ones: all that
/// TIA-102.BABA-A §16.1 has a decoder look at, and the Golay code protects
/// it. The sender zeroes û3(3..0) too (§16.2), but û3 has no protection, so
/// those bits aren't checked: one bit error there would lose the frame to
/// the voice path, whose b0 holds the ID's bits in a tone frame. The 8-bit
/// tone ID is sent four times (û1(11..4); û1(3..0) with û2(10..7);
/// û2(6..0) with û3(13); û3(12..5)) and read by bitwise majority, ties to
/// the first copy, which the Golay code protects (it votes twice); the
/// level is û0(5..0) then û3(4). mbelib looks at the same bits as a pitch
/// and takes most tone frames for an erasure.
fn tone_frame(d: &[u8; 49]) -> Option<(u8, u8)> {
    if d[..6].contains(&0) {
        return None;
    }
    let num = |a: usize, n: usize| d[a..a + n].iter().fold(0u32, |v, &b| v << 1 | b as u32);
    let copies = [num(12, 8), num(20, 4) << 4 | num(24, 4), num(28, 7) << 1 | num(35, 1), num(36, 8)];
    let mut id = 0u32;
    for bit in 0..8 {
        let votes: u32 = copies.iter().chain(&copies[..1]).map(|c| c >> bit & 1).sum();
        id |= ((votes > 2) as u32) << bit;
    }
    Some((id as u8, (num(6, 6) << 1 | num(44, 1)) as u8))
}

/// mbe_decodeAmbe2450Parms, but for where the last bits of b3 and b4 are. The standard prints b3's at 40 and b4's
/// at 41–43 (TIA-102.BABA-1's Table 8), and mbelib reads them there; radios send b4's at 40–42 and b3's at
/// 43. DVSI's AMBE-3000 and an MD-380's firmware do (mbelib-neo's and mbevoc's measurements), and so do NXDN
/// and Phase 2 radios off the air (research/vocoder-quality.md; DMR's couldn't be told).
fn decode_ambe2450_parms(d: &[u8; 49], cur: &mut Parms, prev: &mut Parms) -> Ambe {
    let bit = |i: usize| d[i] as usize;
    let mut cik = [[0.0f64; 18]; 5];
    let mut gm = [0.0f64; 9];
    let mut ri = [0.0f64; 9];
    let mut tl = [0.0f64; NL];
    let mut flokl = [0.0f64; NL];
    let mut deltal = [0.0f64; NL];
    let mut intkl = [0usize; NL];
    let mut silence = false;
    let mut f0 = 0.0;
    let mut l_count = 0usize;

    cur.repeat = prev.repeat;
    let b0 = (bit(0) << 6) | (bit(1) << 5) | (bit(2) << 4) | (bit(3) << 3) | (bit(37) << 2) | (bit(38) << 1) | bit(39);
    match b0 {
        120..=123 => return Ambe::Erasure,
        124 | 125 => {
            silence = true;
            cur.w0 = 2.0 * PI / 32.0;
            f0 = 1.0 / 32.0;
            l_count = 14;
            cur.l = 14;
            for l in 1..=l_count {
                cur.vl[l] = 0;
            }
        }
        126 | 127 => return Ambe::Tone,
        _ => {}
    }
    if !silence {
        f0 = AMBE_W0TABLE[b0] as f64;
        cur.w0 = f0 * 2.0 * PI;
    }
    let unvc = unvoiced_factor(cur.w0);
    if !silence {
        l_count = AMBE_LTABLE[b0] as usize;
        cur.l = l_count;
    }

    // V/UV
    let b1 = (bit(4) << 4) | (bit(5) << 3) | (bit(6) << 2) | (bit(7) << 1) | bit(35);
    for l in 1..=l_count {
        let jl = (l as f64 * 16.0 * f0) as usize;
        if !silence {
            cur.vl[l] = AMBE_VUV[b1 * 8 + jl] as i8;
        }
    }
    // gain
    let b2 = (bit(8) << 4) | (bit(9) << 3) | (bit(10) << 2) | (bit(11) << 1) | bit(36);
    cur.gamma = AMBE_DG[b2] as f64 + 0.5 * prev.gamma;

    // PRBA vectors
    let b3 = (bit(12) << 8) | (bit(13) << 7) | (bit(14) << 6) | (bit(15) << 5) | (bit(16) << 4) | (bit(17) << 3) | (bit(18) << 2) | (bit(19) << 1) | bit(43);
    for k in 0..3 {
        gm[2 + k] = AMBE_PRBA24[b3 * 3 + k] as f64;
    }
    let b4 = (bit(20) << 6) | (bit(21) << 5) | (bit(22) << 4) | (bit(23) << 3) | (bit(40) << 2) | (bit(41) << 1) | bit(42);
    for k in 0..4 {
        gm[5 + k] = AMBE_PRBA58[b4 * 4 + k] as f64;
    }
    for i in 1..=8 {
        ri[i] = (1..=8).map(|m| (if m == 1 { 1.0 } else { 2.0 }) * gm[m] * (PI * (m - 1) as f64 * (i as f64 - 0.5) / 8.0).cos()).sum();
    }
    let rconst = 1.0 / (2.0 * std::f64::consts::SQRT_2);
    for i in 1..=4 {
        cik[i][1] = 0.5 * (ri[2 * i - 1] + ri[2 * i]);
        cik[i][2] = rconst * (ri[2 * i - 1] - ri[2 * i]);
    }

    // HOC
    let b5 = (bit(24) << 4) | (bit(25) << 3) | (bit(26) << 2) | (bit(27) << 1) | bit(44);
    let b6 = (bit(28) << 3) | (bit(29) << 2) | (bit(30) << 1) | bit(45);
    let b7 = (bit(31) << 3) | (bit(32) << 2) | (bit(33) << 1) | bit(46);
    let b8 = (bit(34) << 2) | (bit(47) << 1) | bit(48);
    let ji: [usize; 5] = [0, AMBE_LMPRBL[l_count * 4] as usize, AMBE_LMPRBL[l_count * 4 + 1] as usize, AMBE_LMPRBL[l_count * 4 + 2] as usize, AMBE_LMPRBL[l_count * 4 + 3] as usize];
    let hoc: [(&[f32], usize); 4] = [(&AMBE_HOCB5, b5), (&AMBE_HOCB6, b6), (&AMBE_HOCB7, b7), (&AMBE_HOCB8, b8)];
    for i in 1..=4 {
        let (tbl, bi) = hoc[i - 1];
        for k in 3..=ji[i] {
            cik[i][k] = if k > 6 { 0.0 } else { tbl[bi * 4 + k - 3] as f64 };
        }
    }
    // inverse DCT of each C(i,k) → T(l)
    let mut l = 1;
    for i in 1..=4 {
        for j in 1..=ji[i] {
            tl[l] = (1..=ji[i]).map(|k| (if k == 1 { 1.0 } else { 2.0 }) * cik[i][k] * (PI * (k - 1) as f64 * (j as f64 - 0.5) / ji[i] as f64).cos()).sum();
            l += 1;
        }
    }

    if cur.l > prev.l {
        for l in prev.l + 1..=cur.l {
            prev.ml[l] = prev.ml[prev.l];
            prev.log2ml[l] = prev.log2ml[prev.l];
        }
    }
    prev.log2ml[0] = prev.log2ml[1];
    prev.ml[0] = prev.ml[1];

    let mut sum43 = 0.0;
    for l in 1..=cur.l {
        flokl[l] = (prev.l as f64 / cur.l as f64) * l as f64;
        intkl[l] = flokl[l] as usize;
        deltal[l] = flokl[l] - intkl[l] as f64;
        sum43 += (1.0 - deltal[l]) * prev.log2ml[intkl[l]] + deltal[l] * prev.log2ml[intkl[l] + 1];
    }
    sum43 *= 0.65 / cur.l as f64;
    let sum42 = (1..=cur.l).map(|l| tl[l]).sum::<f64>() / cur.l as f64;
    let big_gamma = cur.gamma - 0.5 * ((cur.l as f64).ln() / 2f64.ln()) - sum42;
    for l in 1..=cur.l {
        let c1 = 0.65 * (1.0 - deltal[l]) * prev.log2ml[intkl[l]];
        let c2 = 0.65 * deltal[l] * prev.log2ml[intkl[l] + 1];
        cur.log2ml[l] = tl[l] + c1 + c2 - sum43 + big_gamma;
        cur.ml[l] = if cur.vl[l] == 1 { (0.693 * cur.log2ml[l]).exp() } else { unvc * (0.693 * cur.log2ml[l]).exp() };
        cur.envelope[l] = cur.log2ml[l];
    }
    cur.pause = silence as u8 as f64;
    if silence { Ambe::Silence } else { Ambe::Voice }
}

/// What the vocoder made of a frame (the plugin SDK's: a frame carries it).
pub use trunk_recorder_plugin::FrameKind as Kind;
use trunk_recorder_plugin::Codec;

/// What plays the decoded frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// The standard's synthesis, as Pavel Yazev's fixed-point decoder does it (Trunk
    /// Recorder's `softVocoder: false`) but in full precision ([`synth::Standard`]).
    Standard,
    /// Shaped like the decoder in the radios themselves ([`synth::Radio`]).
    Radio,
    /// Trunk Recorder's: mbelib's synthesis with smoother noise, phases from the
    /// envelope and a treble lift.
    Enhanced,
    /// mbelib's synthesis and concealment.
    Mbelib,
}

impl Profile {
    pub const ALL: [Profile; 4] = [Profile::Standard, Profile::Radio, Profile::Enhanced, Profile::Mbelib];

    /// "standard" ("fixed", as it was called), "radio", "enhanced" or "mbelib".
    pub fn from_name(name: &str) -> Option<Profile> {
        match name.to_ascii_lowercase().as_str() {
            "fixed" | "fixed-point" => Some(Profile::Standard),
            n => Self::ALL.into_iter().find(|p| p.name() == n),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Standard => "standard",
            Profile::Radio => "radio",
            Profile::Enhanced => "enhanced",
            Profile::Mbelib => "mbelib",
        }
    }
}

serde_by_name!(Profile, name, from_name, "vocoder");

/// How decoded voice sounds: a system's choice, for each kind of frame its own.
/// (A tape's `vocoder` was always IMBE's: AMBE+2 had none to choose, and was played by [`Profile::Enhanced`].)
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sound {
    /// What plays IMBE: P25 Phase 1 and ProVoice.
    #[serde(rename = "vocoder")]
    pub imbe: Profile,
    /// What plays AMBE+2: P25 Phase 2, DMR and NXDN.
    #[serde(rename = "ambe_vocoder", default = "Sound::ambes")]
    pub ambe: Profile,
    /// How far pauses are turned down, dB: the background between words, as the sender's vocoder
    /// coded it. (Not by [`Profile::Mbelib`].)
    #[serde(default = "Sound::radios_quiet_db")]
    pub quiet_db: f32,
}

impl Sound {
    /// What radios turn pauses down by (DVSI's decoder 12 dB, an MD-380's 12.8).
    pub const QUIET_DB: f32 = 12.0;

    fn radios_quiet_db() -> f32 {
        Self::QUIET_DB
    }

    fn ambes() -> Profile {
        Self::default().ambe
    }

    /// What plays `codec`'s frames; none: a codec of its own does (TETRA's).
    pub fn of(&self, codec: Codec) -> Option<Profile> {
        match codec {
            Codec::Imbe => Some(self.imbe),
            Codec::Ambe => Some(self.ambe),
            Codec::Acelp => None,
        }
    }
}

/// What listeners pick for each (research/vocoder-quality.md).
impl Default for Sound {
    fn default() -> Self {
        Sound { imbe: Profile::Radio, ambe: Profile::Enhanced, quiet_db: Self::QUIET_DB }
    }
}

/// Every frame played by one.
impl From<Profile> for Sound {
    fn from(profile: Profile) -> Self {
        Sound { imbe: profile, ambe: profile, quiet_db: Self::QUIET_DB }
    }
}

/// A [`Profile`]'s synthesis, with what it carries from frame to frame.
enum Synth {
    Standard(synth::Standard),
    Radio(synth::Radio),
    /// The frame played before, and the noise under it.
    Enhanced(Parms, UvSynth),
    /// The frame played before.
    Mbelib(Parms),
}

impl Synth {
    fn new(profile: Profile, rand: &mut Rng) -> Self {
        match profile {
            Profile::Standard => Synth::Standard(synth::Standard::new(rand)),
            Profile::Radio => Synth::Radio(synth::Radio::new()),
            Profile::Enhanced => Synth::Enhanced(first_parms(), UvSynth::new()),
            Profile::Mbelib => Synth::Mbelib(first_parms()),
        }
    }

    /// Plays `cur`. `opts`: how [`Synth::Enhanced`] does. `scale`: this module's samples to the standard's.
    fn play(&mut self, cur: &mut Parms, opts: &SynthOpts, scale: f64, rand: &mut Rng, out: &mut [f32; FRAME_SAMPLES]) {
        const UVQ: usize = 3;
        let mut wide = [0.0; FRAME_SAMPLES];
        match self {
            Synth::Standard(s) => s.play(cur, rand, &mut wide),
            Synth::Radio(s) => s.play(cur, rand, &mut wide),
            Synth::Enhanced(last, noise) => {
                synthesize_speech(out, cur, last, UVQ, rand, Some(opts), Some(noise));
                return move_parms(cur, last);
            }
            Synth::Mbelib(last) => {
                synthesize_speech(out, cur, last, UVQ, rand, None, None);
                return move_parms(cur, last);
            }
        }
        for (o, w) in out.iter_mut().zip(wide) {
            *o = (w * scale) as f32;
        }
    }
}

/// The standard's samples as this module's, which [`to_unit`] multiplies by 7: IMBE's are 16-bit
/// ones already; AMBE+2's play as loud as mbelib plays them (a harmonic of magnitude M: 2M
/// in the standard, M in mbelib).
const IMBE_SCALE: f64 = 1.0 / 7.0;
const AMBE_SCALE: f64 = 0.5;

/// One vocoder stream (a P25 Phase 1 call, or one Phase 2 timeslot). Frames
/// must arrive in order; a new call wants [`Decoder::reset`].
pub struct Decoder {
    rand: Rng,
    sound: Sound,
    /// What plays the frames it's given: `sound`'s for their codec ([`Decoder::play_by`]).
    profile: Profile,
    /// Its synthesis, once it has played one.
    synth: Option<Box<Synth>>,
    cur: Parms,
    /// The frame before: what a lost one repeats, and (IMBE, and AMBE+2 in mbelib) what the next is predicted from.
    prev: Parms,
    /// AMBE+2: the last voice frame, which the next is predicted from. (Silence frames don't count:
    /// TIA-102.BABA-1 §4.3, §4.4.)
    voice: Parms,
    er: f64,
    /// Smoothed spectral energy S_E (TIA), for adaptive smoothing.
    se: f64,
    /// Phase 1 frame repeat rule.
    repeat: Repeat,
    /// The tone (ID, level) playing: what an invalid AMBE+2 frame repeats
    /// (none: the voice frame before).
    tone: Option<(u8, u8)>,
    /// Invalid AMBE+2 frames in a row (§14.6, §14.7).
    invalid: u32,
}

/// An AMBE+2 frame with more errors than this is invalid (mbelib's rule;
/// Trunk Recorder left Phase 2's thresholds alone).
const AMBE_MAX_ERRS: u32 = 3;
/// Invalid frames in a row repeat the one before up to this many times;
/// the next mutes (TIA-102.BABA-A §14.7).
const MAX_REPEATS: u32 = 3;

/// When a Phase 1 frame is repeated, besides an invalid pitch: E0 ≥ `e0`
/// and (`both`) or (not `both`) ET ≥ ⌊`et` + 40·ER⌋. (Rounded down, as the standard doesn't: of the frames that
/// decides, 72 were wrong for 5 that were right; `tool snr --repeat`.)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repeat {
    pub e0: u32,
    pub et: f64,
    pub both: bool,
}

impl Repeat {
    /// The rule, given the outcome of its two tests.
    pub fn hit(&self, e0: bool, et: bool) -> bool {
        if self.both { e0 && et } else { e0 || et }
    }
}

/// The repeat rule for soft-decision FEC counts (the default): TIA's shape,
/// both tests, with higher thresholds. A soft decoder corrects past the hard
/// codes' limits, and it counts what it corrected: E0 = 3 (the most a hard
/// Golay(23,12) decoder corrects) or ET of 10–15 is usually still a good
/// frame. On DCFD simulcast with noise added (`tool snr --repeat`, 8–14 dB),
/// the audio is closest to the noiseless decode's with this rule: 0.19 dB
/// mean log-spectral distance under E0 ≥ 4 or ET ≥ 16 + 40·ER, 0.3–0.6 dB
/// under TIA's thresholds, and never repeating is worse at 8 dB.
const SOFT_REPEAT: Repeat = Repeat { e0: 4, et: 16.0, both: true };
/// TIA-102.BABA-A §7.7's rule, for hard-decision counts: E0 ≥ 2 and
/// ET ≥ 10 + 40·ER (eqs. 97, 98). op25 and Trunk Recorder repeat on either.
const HARD_REPEAT: Repeat = Repeat { e0: 2, et: 10.0, both: true };

/// Whether Phase 1 frame `u` may be no voice at all: lost, a pitch no encoder sends, or as many
/// errors as TIA's rule repeats a frame for (the soft rule plays some of those). Alone it says
/// nothing for sure: a fade does the same to voice.
pub fn imbe_doubtful(u: &[u32; 8], e0: u32, et: u32, erased: bool) -> bool {
    erased || !crate::p25::crypt::imbe_voice(u) || HARD_REPEAT.hit(e0 >= HARD_REPEAT.e0, et as f64 >= HARD_REPEAT.et)
}

impl Decoder {
    pub fn new(rand: Rng, sound: impl Into<Sound>) -> Self {
        let sound = sound.into();
        Decoder {
            rand,
            sound,
            profile: sound.imbe,
            synth: None,
            cur: first_parms(),
            prev: first_parms(),
            voice: first_parms(),
            er: 0.0,
            se: 10000.0,
            repeat: SOFT_REPEAT,
            tone: None,
            invalid: 0,
        }
    }

    /// The voice as `sound` plays it, from the next frame on.
    pub fn set_sound(&mut self, sound: Sound) {
        (self.sound, self.synth) = (sound, None);
    }

    /// The frames from here on are played by `profile`.
    fn play_by(&mut self, profile: Profile) {
        if self.profile != profile {
            (self.profile, self.synth) = (profile, None);
        }
    }

    /// Plays `cur` ([`Synth::play`]).
    fn play(&mut self, opts: &SynthOpts, scale: f64, out: &mut [f32; FRAME_SAMPLES]) {
        let synth = self.synth.get_or_insert_with(|| Box::new(Synth::new(self.profile, &mut self.rand)));
        synth.play(&mut self.cur, opts, scale, &mut self.rand, out);
    }

    /// Error counts come from hard-decision FEC: TIA's repeat rule.
    pub fn hard_fec(&mut self) {
        self.repeat = HARD_REPEAT;
    }

    /// Another repeat rule, for measuring one.
    pub fn set_repeat(&mut self, r: Repeat) {
        self.repeat = r;
    }

    pub fn reset(&mut self) {
        let rand = std::mem::replace(&mut self.rand, Box::new(|| 0.0));
        *self = Decoder { repeat: self.repeat, ..Decoder::new(rand, self.sound) };
    }

    /// 88 information bits → 160 samples at mbelib's float scale (apply
    /// [`to_limited`] or [`to_unit`] for [−1, 1]). `e0`/`et`: FEC errors in u0 / in total;
    /// `erased`: the frame is known lost.
    pub fn imbe(&mut self, d: &[u8; 88], e0: u32, et: u32, erased: bool, out: &mut [f32; FRAME_SAMPLES]) -> Kind {
        self.play_by(self.sound.imbe);
        if self.profile == Profile::Mbelib {
            let ok = decode_imbe4400_parms(d, &mut self.cur, &mut self.prev);
            return self.mbelib(ok && !erased && et <= 5, out);
        }
        if !erased {
            self.er = 0.95 * self.er + 0.000365 * et as f64;
        }
        if self.er > 0.0875 {
            self.fade_out(out, IMBE_SCALE);
            return Kind::Muted;
        }
        let ok = !erased && decode_imbe4400_parms(d, &mut self.cur, &mut self.prev);
        if !ok || self.repeat.hit(e0 >= self.repeat.e0, et as f64 >= (self.repeat.et + 40.0 * self.er).floor()) {
            if self.prev.repeat >= MAX_REPEATS {
                self.fade_out(out, IMBE_SCALE);
                return Kind::Muted;
            }
            move_parms(&self.prev, &mut self.cur);
            self.cur.repeat = self.prev.repeat + 1;
            self.speak(out, IMBE_SCALE, None);
            return Kind::Repeat;
        }
        self.cur.repeat = 0;
        self.speak(out, IMBE_SCALE, Some(et));
        Kind::Voice
    }

    /// 49 AMBE+2 information bits (mbelib's ambe_d, after FEC) → 160 samples.
    /// A frame with more than [`AMBE_MAX_ERRS`] errors is invalid
    /// ([`Decoder::conceal`]). "Enhanced" fades where mbelib cuts to silence
    /// and resets: past 3 repeats, and on erasure frames. It also plays tone
    /// frames ([`Decoder::play_tone`]); mbelib doesn't, and reads them as a
    /// pitch.
    pub fn ambe(&mut self, d: &[u8; 49], errs: u32, out: &mut [f32; FRAME_SAMPLES]) -> Kind {
        self.play_by(self.sound.ambe);
        if self.profile == Profile::Mbelib {
            return match decode_ambe2450_parms(d, &mut self.cur, &mut self.prev) {
                Ambe::Voice | Ambe::Silence => self.mbelib(errs <= AMBE_MAX_ERRS, out),
                Ambe::Erasure | Ambe::Tone => self.cut(out, Kind::Erasure),
            };
        }
        let damaged = errs > AMBE_MAX_ERRS;
        match tone_frame(d) {
            // Damaged, but its four copies of the ID name the tone playing: it
            // goes on, at its level (the level's bits are in doubt).
            Some((id, _)) if damaged && self.tone.is_some_and(|(i, _)| i == id) => {
                let (id, level) = self.tone.unwrap();
                self.invalid = 0;
                self.play_tone(id, level, out);
                Kind::Tone
            }
            Some(_) if damaged => self.conceal(out),
            Some((id, level)) if id == 255 || tone_table::annex_t(id).is_some() => {
                self.invalid = 0;
                self.tone = Some((id, level));
                self.play_tone(id, level, out);
                Kind::Tone
            }
            // A reserved ID: an erasure (§16.3).
            Some(_) => self.erasure(out),
            // Damaged while a tone plays: most likely a tone frame whose
            // signature was lost, and its b0 is the ID's bits, not a frame type.
            None if damaged && self.tone.is_some() => self.conceal(out),
            None => match decode_ambe2450_parms(d, &mut self.cur, &mut self.voice) {
                Ambe::Erasure | Ambe::Tone => self.erasure(out),
                _ if damaged => self.conceal(out),
                heard => {
                    self.invalid = 0;
                    self.tone = None;
                    if heard == Ambe::Voice {
                        move_parms(&self.cur, &mut self.voice);
                    }
                    self.speak(out, AMBE_SCALE, None);
                    Kind::Voice
                }
            },
        }
    }

    /// An invalid frame (TIA-102.BABA-A §14.6, §14.7): it repeats the frame
    /// before, the voice or the tone playing, up to [`MAX_REPEATS`] in a row;
    /// past that it fades out, and goes on fading until a valid frame.
    fn conceal(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> Kind {
        self.invalid += 1;
        if self.invalid > MAX_REPEATS {
            self.tone = None;
            self.fade_out(out, AMBE_SCALE);
            return Kind::Muted;
        }
        match self.tone {
            Some((id, level)) => self.play_tone(id, level, out),
            None => {
                move_parms(&self.prev, &mut self.cur);
                self.speak(out, AMBE_SCALE, None);
            }
        }
        Kind::Repeat
    }

    /// An erasure frame is invalid, so a frame repeat like any other
    /// (TIA-102.BABA-A §13.1, §14.6): it repeats the voice or tone before it
    /// and counts toward the mute. Still reported as an erasure until muted.
    fn erasure(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> Kind {
        match self.conceal(out) {
            Kind::Repeat => Kind::Erasure,
            kind => kind,
        }
    }

    /// The tone a frame played, `kind` being what [`Decoder::ambe`] made of
    /// it: a tone frame's, or the tone a damaged frame repeated (ID, level).
    pub fn tone_played(&self, kind: Kind) -> Option<(u8, u8)> {
        if matches!(kind, Kind::Tone | Kind::Repeat) { self.tone } else { None }
    }

    /// The mbelib profile, given a frame it decoded or (not `ok`) one it repeats for: its repeat count rides
    /// in the frame parameters, and a mute cuts to silence and resets.
    fn mbelib(&mut self, ok: bool, out: &mut [f32; FRAME_SAMPLES]) -> Kind {
        if !ok {
            move_parms(&self.prev, &mut self.cur);
        }
        self.cur.repeat = if ok { 0 } else { self.cur.repeat + 1 };
        if self.cur.repeat > MAX_REPEATS {
            return self.cut(out, Kind::Muted);
        }
        move_parms(&self.cur, &mut self.prev);
        spectral_amp_enhance(&mut self.cur);
        self.play(&ENHANCED, 1.0, out);
        if ok { Kind::Voice } else { Kind::Repeat }
    }

    /// The mbelib profile's silence.
    fn cut(&mut self, out: &mut [f32; FRAME_SAMPLES], kind: Kind) -> Kind {
        out.fill(0.0);
        self.reset();
        kind
    }

    /// `smooth_et`: a freshly decoded Phase 1 frame's error count, for TIA
    /// adaptive smoothing (a repeat already had it). Phase 2 skips it: Trunk
    /// Recorder runs it there with no error rate, where it only caps totals
    /// far above speech.
    fn speak(&mut self, out: &mut [f32; FRAME_SAMPLES], scale: f64, smooth_et: Option<u32>) {
        move_parms(&self.cur, &mut self.prev);
        let rm0 = spectral_amp_enhance(&mut self.cur);
        if let Some(et) = smooth_et {
            self.se = (0.95 * self.se + 0.05 * rm0).max(10000.0);
            adaptive_smoothing(&mut self.cur, self.se, self.er, et);
        }
        let quiet = 10f64.powf(-self.sound.quiet_db as f64 * self.cur.pause / 20.0);
        self.cur.ml.iter_mut().for_each(|m| *m *= quiet);
        self.play(&ENHANCED, scale, out);
    }

    /// A tone frame (TIA-102.BABA-A §16.2, §16.3): the Annex T row for `id`
    /// names the fundamental and the one or two harmonics that carry the
    /// tone, each voiced at `16384 · 10^(0.03555 · (level − 127))` (Eq. 209)
    /// and everything else silent, through the ordinary voiced synthesis (so
    /// the tone is continuous across frames, and crossfades with the speech
    /// around it). Tone frames don't touch the speech predictor's previous
    /// frame. ID 255 fades to silence.
    fn play_tone(&mut self, id: u8, level: u8, out: &mut [f32; FRAME_SAMPLES]) {
        let Some((f0, h1, h2)) = tone_table::annex_t(id) else {
            return self.fade_out(out, AMBE_SCALE);
        };
        let l = ((3812.5 / f0).floor() as usize).clamp(9, 56);
        let magnitude = TONE_GAIN * 16384.0 * 10f64.powf(0.03555 * (level as f64 - 127.0));
        let cur = &mut self.cur;
        cur.w0 = 2.0 * PI * f0 / 8000.0;
        cur.l = l;
        for k in 0..=56 {
            cur.ml[k] = 0.0;
            cur.log2ml[k] = 0.0;
            cur.envelope[k] = 0.0;
            cur.vl[k] = (1..=l).contains(&k) as i8;
        }
        for h in [h1, h2] {
            cur.ml[h] = magnitude;
        }
        self.play(&TONE_SYNTH, AMBE_SCALE, out);
    }

    /// A zero-amplitude frame holding the last good pitch: the previous
    /// frame fades out through the synthesis window.
    fn fade_out(&mut self, out: &mut [f32; FRAME_SAMPLES], scale: f64) {
        move_parms(&self.prev, &mut self.cur);
        for l in 0..=56 {
            self.cur.ml[l] = 0.0;
            self.cur.vl[l] = 0;
        }
        self.play(&ENHANCED, scale, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ambe_d for a tone frame: û0 = 0x3F signature then level(6..1), û1 = ID
    /// copy 1 and the high nibble of copy 2, û2 = low nibble of copy 2 and the
    /// top 7 bits of copy 3, û3 = ID(0), copy 4, level(0) and four zeros.
    fn tone_bits(id: u8, level: u8) -> [u8; 49] {
        let (i, a) = (id as u16, level as u16);
        let u = [0x3F << 6 | a >> 1, i << 4 | i >> 4, (i & 15) << 7 | i >> 1, (i & 1) << 13 | i << 5 | (a & 1) << 4];
        let mut d = [0u8; 49];
        let mut p = 0;
        for (v, w) in u.iter().zip([12, 12, 11, 14]) {
            for b in (0..w).rev() {
                d[p] = (v >> b & 1) as u8;
                p += 1;
            }
        }
        d
    }

    fn bits(s: &str) -> [u8; 49] {
        let mut d = [0u8; 49];
        for (b, c) in d.iter_mut().zip(s.chars()) {
            *b = (c == '1') as u8;
        }
        d
    }

    /// Amplitude of the sinusoid at `hz` in `x` (16-bit units, after the ×7).
    fn level_at(x: &[f32], hz: f64) -> f64 {
        let w = 2.0 * PI * hz / 8000.0;
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &s) in x.iter().enumerate() {
            re += 7.0 * s as f64 * (w * n as f64).cos();
            im += 7.0 * s as f64 * (w * n as f64).sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    /// `frames` steady frames of one tone through a decoder; the audio of the last 20.
    fn play_tone(dec: &mut Decoder, id: u8, level: u8, frames: usize) -> (Vec<f32>, Kind) {
        let (mut audio, mut kind) = (Vec::new(), Kind::Voice);
        for k in 0..frames {
            let mut out = [0f32; FRAME_SAMPLES];
            kind = dec.ambe(&tone_bits(id, level), 0, &mut out);
            if k + 20 >= frames {
                audio.extend_from_slice(&out);
            }
        }
        (audio, kind)
    }

    /// Frames the reference vocoder's encoder makes for tone IDs and levels
    /// (blip25-vocoder's `encode_tone_frame_info`, TIA-102.BABA-A Table 20).
    #[test]
    fn tone_frames_are_read_by_the_standard_layout() {
        for (s, want) in [
            ("1111111111110010000000100000001000000010000010000", (32, 127)),
            ("1111111100100010000000100000001000000010000000000", (32, 100)),
            ("1111111101110000110100001101000011010000110100000", (13, 110)),
            ("1111111111000100000001000000010000000100000000000", (64, 120)),
            ("1111111110011000000010000000100000001000000010000", (128, 115)),
        ] {
            assert_eq!(tone_frame(&bits(s)), Some(want), "{s}");
            assert_eq!(tone_bits(want.0, want.1), bits(s), "the test's encoder matches the reference's");
        }
        // Not a tone frame: no signature.
        let mut d = tone_bits(32, 100);
        d[3] = 0;
        assert_eq!(tone_frame(&d), None);
        assert_eq!(tone_frame(&[0; 49]), None);
        // An error in the unprotected trailer doesn't lose it.
        let mut d = tone_bits(32, 100);
        d[47] = 1;
        assert_eq!(tone_frame(&d), Some((32, 100)));
    }

    #[test]
    fn a_tone_id_is_the_majority_of_its_four_copies() {
        let d = tone_bits(0b0010_0000, 100);
        let mut one = d;
        one[13] ^= 1; // copy 1, bit 6 wrong
        assert_eq!(tone_frame(&one), Some((32, 100)));
        let mut two = d;
        two[36] ^= 1; // copy 4's top bit...
        two[37] ^= 1; // ...and bit 6
        assert_eq!(tone_frame(&two), Some((32, 100)), "two of four wrong in different bits");
        // Two copies against two: copy 1, the Golay-protected one, decides.
        let mut tie = d;
        tie[12] ^= 1; // copy 1 bit 7 flipped
        tie[36] ^= 1; // copy 4 bit 7 flipped the same way
        let id = tone_frame(&tie).unwrap().0;
        assert_eq!(id >> 7, 1, "copies 1 and 4 outvote 2 and 3 ({id})");
    }

    /// A steady tone has the level, pitch and purity the reference gives it.
    #[test]
    fn tone_frames_play_as_their_tone() {
        // (ID, level, Hz, the reference vocoder's amplitude there)
        for (id, level, hz, want) in [(32u8, 100u8, 1000.0, 3795.7), (32, 60, 1000.0, 143.6), (13, 110, 406.25, 8608.7), (64, 120, 2000.0, 19503.3)] {
            let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
            let (audio, kind) = play_tone(&mut dec, id, level, 40);
            assert_eq!(kind, Kind::Tone);
            let got = level_at(&audio, hz);
            assert!((got / want - 1.0).abs() < 0.04, "ID {id} level {level}: {got:.1} against the reference's {want}");
            // Pure: nearly all the energy is in that one sinusoid.
            let energy: f64 = audio.iter().map(|&s| (7.0 * s as f64).powi(2)).sum::<f64>() / audio.len() as f64;
            assert!(((got * got / 2.0) / energy - 1.0).abs() < 0.03, "ID {id}: {:.3} of the energy is the tone", got * got / 2.0 / energy);
        }
    }

    /// Both components of a dual tone, at the same level.
    #[test]
    fn dual_tone_frames_play_both_tones() {
        let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
        let (audio, _) = play_tone(&mut dec, 128, 115, 40);
        let (a, b) = (level_at(&audio, 942.0), level_at(&audio, 1334.5));
        assert!((a / 12859.9 - 1.0).abs() < 0.04, "{a}");
        assert!((b / a - 1.0).abs() < 0.04, "the second tone is {b:.0} against {a:.0}");
    }

    /// No clicks: a steady tone is smooth across frame boundaries.
    #[test]
    fn a_tone_is_continuous_across_frames() {
        let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
        let (audio, _) = play_tone(&mut dec, 32, 100, 40);
        let a = level_at(&audio, 1000.0);
        let max_step = (0..audio.len() - 1).map(|n| (7.0 * (audio[n + 1] - audio[n]) as f64).abs()).fold(0.0, f64::max);
        let sine_step = a * 2.0 * (PI * 1000.0 / 8000.0).sin();
        assert!(max_step < sine_step * 1.05, "largest step {max_step:.0}, a sinusoid's {sine_step:.0}");
    }

    #[test]
    fn tone_frames_with_trouble() {
        let mut out = [0f32; FRAME_SAMPLES];
        let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
        for _ in 0..10 {
            dec.ambe(&tone_bits(32, 100), 0, &mut out);
        }
        // Damaged by the FEC, naming another tone: the tone repeats, 3 times, then fades.
        for _ in 0..3 {
            assert_eq!(dec.ambe(&tone_bits(40, 100), 6, &mut out), Kind::Repeat);
            assert!(level_at(&out, 1000.0) > 3000.0, "still the 1000 Hz tone");
        }
        assert_eq!(dec.ambe(&tone_bits(40, 100), 6, &mut out), Kind::Muted);
        assert_eq!(dec.ambe(&tone_bits(32, 100), 6, &mut out), Kind::Muted, "nothing left to repeat");
        // Damaged but naming the tone playing: it goes on, at its level, as long as it lasts.
        dec.ambe(&tone_bits(32, 100), 0, &mut out);
        for _ in 0..10 {
            assert_eq!(dec.ambe(&tone_bits(32, 20), 6, &mut out), Kind::Tone);
        }
        assert!(level_at(&out, 1000.0) > 3000.0, "level 100, not the damaged frames' 20");
        // Damaged past reading (its signature lost: a voice frame's bits) while
        // the tone plays: the tone repeats, not the voice from before it.
        let mut garbled = tone_bits(32, 100);
        garbled[2] = 0;
        for _ in 0..3 {
            assert_eq!(dec.ambe(&garbled, 8, &mut out), Kind::Repeat);
            assert!(level_at(&out, 1000.0) > 3000.0, "still the 1000 Hz tone");
        }
        assert_eq!(dec.ambe(&garbled, 8, &mut out), Kind::Muted);
        dec.ambe(&tone_bits(32, 100), 0, &mut out);
        // A reserved ID is not played.
        assert_eq!(dec.ambe(&tone_bits(1, 100), 0, &mut out), Kind::Erasure);
        // Silence.
        let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
        for _ in 0..10 {
            dec.ambe(&tone_bits(32, 100), 0, &mut out);
        }
        for _ in 0..3 {
            assert_eq!(dec.ambe(&tone_bits(255, 100), 0, &mut out), Kind::Tone);
        }
        assert!(level_at(&out, 1000.0) < 1.0, "ID 255 is silence");
        // The mbelib profile reads the frame as mbelib does: ID 32 sits where its erasure code goes.
        let mut mb = Decoder::new(lcg(1), Profile::Mbelib);
        assert_eq!(mb.ambe(&tone_bits(32, 100), 0, &mut out), Kind::Erasure);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn damaged_frames_after_a_tone_never_bring_back_the_speech_before_it() {
        let rms = |o: &[f32]| (o.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / o.len() as f64).sqrt();
        let mut out = [0f32; FRAME_SAMPLES];
        let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
        // Speech: one voice frame over and over (b0 well under 120).
        let mut v = [0u8; 49];
        for (i, b) in v.iter_mut().enumerate() {
            *b = ((i * 7 + 3) % 5 == 0) as u8;
        }
        (v[0], v[1]) = (0, 1);
        for _ in 0..20 {
            assert_eq!(dec.ambe(&v, 0, &mut out), Kind::Voice);
        }
        let speech = rms(&out);
        for _ in 0..10 {
            dec.ambe(&tone_bits(32, 100), 0, &mut out);
        }
        // Its signature lost: 3 repeats of the tone, then muted for as long as it lasts.
        let mut garbled = tone_bits(32, 100);
        garbled[2] = 0;
        for _ in 0..3 {
            assert_eq!(dec.ambe(&garbled, 8, &mut out), Kind::Repeat);
            assert!(level_at(&out, 1000.0) > 3000.0, "the tone");
        }
        for n in 4..=8 {
            assert_eq!(dec.ambe(&garbled, 8, &mut out), Kind::Muted, "frame {n}");
        }
        assert!(rms(&out) < speech / 10.0, "silence, not the speech before the tone ({} against {speech})", rms(&out));
        // A good frame ends it: speech plays again, and a damaged one repeats it.
        assert_eq!(dec.ambe(&v, 0, &mut out), Kind::Voice);
        assert_eq!(dec.ambe(&v, 8, &mut out), Kind::Repeat);
    }

    #[test]
    fn an_erasure_is_a_frame_repeat_and_counts_toward_the_mute() {
        let mut out = [0f32; FRAME_SAMPLES];
        let mut garbled = tone_bits(32, 100);
        garbled[2] = 0;
        // A voice erasure: b0 = 120, without the tone signature.
        let mut erasure = [0u8; 49];
        erasure[..4].fill(1);
        let mut v = [0u8; 49];
        for (i, b) in v.iter_mut().enumerate() {
            *b = ((i * 7 + 3) % 5 == 0) as u8;
        }
        (v[0], v[1]) = (0, 1);
        // Mid-tone, a plain erasure or a reserved ID repeats the tone; two
        // damaged frames after it are the 2nd and 3rd repeats, and the next mutes.
        for e in [tone_bits(0, 100), erasure] {
            let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
            for _ in 0..20 {
                dec.ambe(&v, 0, &mut out);
            }
            for _ in 0..10 {
                dec.ambe(&tone_bits(32, 100), 0, &mut out);
            }
            assert_eq!(dec.ambe(&e, 0, &mut out), Kind::Erasure);
            assert!(level_at(&out, 1000.0) > 3000.0, "the tone");
            for _ in 0..2 {
                assert_eq!(dec.ambe(&garbled, 8, &mut out), Kind::Repeat);
                assert!(level_at(&out, 1000.0) > 3000.0, "the tone");
            }
            assert_eq!(dec.ambe(&garbled, 8, &mut out), Kind::Muted);
            assert_eq!(dec.ambe(&e, 0, &mut out), Kind::Muted);
            assert_eq!(dec.ambe(&v, 0, &mut out), Kind::Voice);
        }
        // In speech: erasures repeat the voice, 3 in a row, then mute.
        let mut dec = Decoder::new(lcg(1), Profile::Enhanced);
        for _ in 0..20 {
            dec.ambe(&v, 0, &mut out);
        }
        for _ in 0..3 {
            assert_eq!(dec.ambe(&erasure, 0, &mut out), Kind::Erasure);
            assert!(out.iter().any(|&s| s != 0.0), "the voice repeated");
        }
        assert_eq!(dec.ambe(&erasure, 0, &mut out), Kind::Muted);
    }

    /// 200 frames of one steady frame (harmonics voiced where
    /// `l % voiced_mod == 0`; 0: all unvoiced) through the enhanced synthesis,
    /// with colored-noise or mbelib multisine unvoiced synthesis.
    fn steady(smooth: bool, w0: f64, voiced_mod: usize) -> Vec<f32> {
        let mut rand = lcg(1);
        let (mut cur, mut enh) = (first_parms(), first_parms());
        let mut uv = UvSynth::new();
        let mut audio = Vec::new();
        for _ in 0..200 {
            cur.w0 = w0;
            cur.l = 24;
            for l in 1..=cur.l {
                cur.ml[l] = 1.0;
                cur.vl[l] = (voiced_mod > 0 && l % voiced_mod == 0) as i8;
            }
            let mut out = [0f32; FRAME_SAMPLES];
            synthesize_speech(&mut out, &mut cur, &mut enh, 3, &mut rand, Some(&ENHANCED), smooth.then_some(&mut uv));
            move_parms(&cur, &mut enh);
            audio.extend_from_slice(&out);
        }
        audio.drain(..2 * FRAME_SAMPLES);
        audio
    }

    /// Mean |step| across frame boundaries over the mean |step| inside frames.
    fn boundary_ratio(a: &[f32]) -> f64 {
        let (mut at, mut na, mut inside, mut ni) = (0.0, 0, 0.0, 0);
        for i in 1..a.len() {
            let d = (a[i] - a[i - 1]).abs() as f64;
            if i % FRAME_SAMPLES == 0 {
                at += d;
                na += 1;
            } else {
                inside += d;
                ni += 1;
            }
        }
        (at / na as f64) / (inside / ni as f64)
    }

    fn rms(a: &[f32]) -> f64 {
        (a.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / a.len() as f64).sqrt()
    }

    #[test]
    fn unvoiced_noise_is_continuous_across_frames() {
        for vm in [0, 2] {
            let multisine = boundary_ratio(&steady(false, 0.05, vm));
            let smooth = boundary_ratio(&steady(true, 0.05, vm));
            assert!(multisine > 1.5, "mbelib's multisine noise should step at the boundary: {multisine}");
            assert!(smooth < 1.15, "boundary step with colored noise: {smooth}");
        }
        for w0 in [0.05, 0.08, 0.12] {
            let db = 20.0 * (rms(&steady(true, w0, 0)) / rms(&steady(false, w0, 0))).log10();
            eprintln!("w0 {w0}: colored noise {db:+.1} dB vs multisine");
        }
    }

    #[test]
    fn limiter_is_transparent_below_the_knee_and_smooth_above() {
        let unit = |v: f64| {
            let mut b = [(v * 32768.0 / 7.0) as f32];
            to_limited(&mut b);
            b[0] as f64
        };
        for x in [0.0, 0.1, -0.5, 0.69] {
            assert!((unit(x) - x).abs() < 1e-6, "{x} → {}", unit(x));
        }
        let mut last = 0.0;
        for i in 1..=4000 {
            let x = i as f64 / 1000.0;
            let y = unit(x);
            assert!(y >= last && y <= 1.0, "monotonic, within full scale: {x} → {y}");
            last = y;
        }
        // slope continuous at the knee
        let (h, k) = (1e-4, LIMIT_KNEE);
        assert!(((unit(k + h) - unit(k)) / h - 1.0).abs() < 1e-3);
        assert!((unit(-2.0) + unit(2.0)).abs() < 1e-7);
    }

    #[test]
    fn adaptive_smoothing_only_engages_under_errors() {
        let mut p = Parms { l: 20, ..Default::default() };
        for l in 1..=p.l {
            p.ml[l] = 500.0;
        }
        let clean = {
            let mut q = p.clone();
            adaptive_smoothing(&mut q, 1e4, 0.0, 0);
            q
        };
        assert_eq!(clean.ml, p.ml);
        let mut q = p.clone();
        adaptive_smoothing(&mut q, 1e4, 0.02, 8);
        let am: f64 = (1..=q.l).map(|l| q.ml[l]).sum();
        assert!((am - 3600.0).abs() < 1e-6, "total amplitude capped at 6000 - 300·ET: {am}");
        assert!((1..=q.l).all(|l| q.vl[l] == 1), "loud harmonics forced voiced");
    }

    /// 16-bit samples of `frames` frames of an IMBE frame repeated as sent, the first 10 left out.
    fn imbe_frames(profile: Profile, quiet_db: f32, hex: &str, frames: usize) -> Vec<f64> {
        let d: [u8; 88] = std::array::from_fn(|i| u8::from_str_radix(&hex[i / 8 * 2..i / 8 * 2 + 2], 16).unwrap() >> (7 - i % 8) & 1);
        let mut dec = Decoder::new(lcg(1), Sound { quiet_db, ..profile.into() });
        let mut audio = Vec::new();
        for _ in 0..frames {
            let mut out = [0f32; FRAME_SAMPLES];
            assert_eq!(dec.imbe(&d, 0, 0, false, &mut out), Kind::Voice);
            audio.extend(out.iter().map(|&v| 7.0 * v as f64));
        }
        audio.split_off(10 * FRAME_SAMPLES)
    }

    /// The background between words, as a dispatch console sent it (WMATA): every band unvoiced, under −80 dBFS.
    const PAUSE: &str = "18406fcfe1ff009ffedff1";

    /// Issue #504: a pause was a few samples of ±8 among zeros, by its decoder's 16-bit arithmetic, and
    /// sounded "pixelated". It's noise: no more peaky than Gaussian noise is (a kurtosis of 3), and never silent.
    #[test]
    fn a_pause_is_noise_not_a_few_samples_among_zeros() {
        for profile in [Profile::Standard, Profile::Radio, Profile::Enhanced] {
            let a = imbe_frames(profile, 0.0, PAUSE, 210);
            let power = a.iter().map(|v| v * v).sum::<f64>() / a.len() as f64;
            let kurtosis = a.iter().map(|v| v.powi(4)).sum::<f64>() / a.len() as f64 / (power * power);
            assert!(kurtosis < 3.6, "{}: kurtosis {kurtosis:.2}", profile.name());
            for (n, f) in a.chunks(FRAME_SAMPLES).enumerate() {
                let p = f.iter().map(|v| v * v).sum::<f64>() / f.len() as f64;
                assert!(p > power / 10.0, "{}: frame {n} is {:.1} dB under the rest", profile.name(), 10.0 * (power / p).log10());
            }
        }
    }

    /// The background between words is turned down by what's asked, and speech isn't.
    #[test]
    fn pauses_are_turned_down_by_the_setting() {
        let level = |a: Vec<f64>| 10.0 * (a.iter().map(|v| v * v).sum::<f64>() / a.len() as f64).log10();
        // An AMBE+2 silence frame (b0 124) and the same bits as a voice frame's.
        let ambe = |b0: u8, sound: Sound| {
            let mut d = [0u8; 49];
            (d[0], d[1], d[2], d[3], d[37], d[38], d[39]) = (b0 >> 6 & 1, b0 >> 5 & 1, b0 >> 4 & 1, b0 >> 3 & 1, b0 >> 2 & 1, b0 >> 1 & 1, b0 & 1);
            (d[8], d[9]) = (1, 1);
            let mut dec = Decoder::new(lcg(1), sound);
            let mut a = Vec::new();
            for _ in 0..100 {
                let mut out = [0f32; FRAME_SAMPLES];
                assert_eq!(dec.ambe(&d, 0, &mut out), Kind::Voice);
                a.extend(out.iter().map(|&v| 7.0 * v as f64));
            }
            level(a.split_off(10 * FRAME_SAMPLES))
        };
        for profile in [Profile::Standard, Profile::Radio, Profile::Enhanced] {
            let name = profile.name();
            for db in [12.0f32, 30.0] {
                let less = |f: &dyn Fn(f32) -> f64| f(0.0) - f(db);
                let imbe = less(&|q| level(imbe_frames(profile, q, PAUSE, 100)));
                assert!((imbe - db as f64).abs() < 0.1, "{name}: IMBE {imbe:.2} dB for {db}");
                let quiet = less(&|q| ambe(124, Sound { quiet_db: q, ..profile.into() }));
                assert!((quiet - db as f64).abs() < 0.1, "{name}: AMBE+2 {quiet:.2} dB for {db}");
                let voice = less(&|q| ambe(60, Sound { quiet_db: q, ..profile.into() }));
                assert!(voice.abs() < 0.1, "{name}: voice {voice:.2} dB for {db}");
            }
        }
    }

    /// A silence frame is played, but the voice after it is decoded as if it hadn't come
    /// (TIA-102.BABA-1 §4.3, §4.4).
    #[test]
    fn silence_frames_dont_predict_the_voice_after_them() {
        let mut v = [0u8; 49];
        for (i, b) in v.iter_mut().enumerate() {
            *b = ((i * 7 + 3) % 5 == 0) as u8;
        }
        (v[0], v[1]) = (0, 1);
        let mut silence = [0u8; 49];
        silence[..4].fill(1);
        silence[37] = 1;
        let after = |n: usize| {
            let mut dec = Decoder::new(lcg(1), Profile::Standard);
            let mut out = [0f32; FRAME_SAMPLES];
            for _ in 0..3 {
                dec.ambe(&v, 0, &mut out);
            }
            for _ in 0..n {
                assert_eq!(dec.ambe(&silence, 0, &mut out), Kind::Voice);
            }
            dec.ambe(&v, 0, &mut out);
            dec.cur.log2ml
        };
        assert_eq!(after(0), after(5));
    }

    /// The bits of an AMBE+2 frame's spectrum indexes, b3 and b4, where radios put them: DVSI's order, not mbelib's.
    #[test]
    fn ambe_spectrum_bits_are_read_in_the_radios_order() {
        let spectrum = |ones: &[usize]| {
            let mut d = [0u8; 49];
            ones.iter().for_each(|&i| d[i] = 1);
            let (mut cur, mut prev) = (first_parms(), first_parms());
            decode_ambe2450_parms(&d, &mut cur, &mut prev);
            cur.log2ml
        };
        // b4's three low bits, 4, 2 and 1, are at 40–42, and b3's lowest at 43: gm[5..9] and gm[2..5] change by the
        // codebooks' rows alone, which the harmonics' transform keeps apart.
        let gains = |x: [f64; NL]| {
            // Back from log2 magnitudes to the 8 PRBA values, up to the frame's level: each block's first two.
            let l = AMBE_LTABLE[0] as usize;
            let ji: Vec<usize> = (0..4).map(|i| AMBE_LMPRBL[l * 4 + i] as usize).collect();
            let mut at = 1;
            let mut r = Vec::new();
            for j in ji {
                let c = |k: usize| (0..j).map(|n| x[at + n] * (PI * k as f64 * (n as f64 + 0.5) / j as f64).cos()).sum::<f64>() / j as f64;
                let (c1, c2) = (c(0), c(1) * std::f64::consts::SQRT_2);
                r.extend([c1 + c2, c1 - c2]);
                at += j;
            }
            (1..8).map(|m| (0..8).map(|i| r[i] * (PI * m as f64 * (i as f64 + 0.5) / 8.0).cos()).sum::<f64>() / 8.0).collect::<Vec<_>>()
        };
        let base = gains(spectrum(&[]));
        for (bit, b3, b4) in [(40, 0, 4), (41, 0, 2), (42, 0, 1), (43, 1, 0)] {
            let got = gains(spectrum(&[bit]));
            let row = |i: usize| (0..3).map(move |k| AMBE_PRBA24[b3 * i * 3 + k] as f64).chain((0..4).map(move |k| AMBE_PRBA58[b4 * i * 4 + k] as f64));
            for (m, ((g, b), (one, none))) in got.iter().zip(&base).zip(row(1).zip(row(0))).enumerate() {
                assert!((g - b - (one - none)).abs() < 1e-3, "bit {bit}, gain {}: {:.4} for {:.4}", m + 2, g - b, one - none);
            }
        }
    }

    /// A higher harmonic count than the frame before's asks for amplitudes below its first harmonic: the first's. So the
    /// level of the frame before, which the prediction leaves out, moves none of them.
    #[test]
    fn a_frame_isnt_predicted_from_the_last_ones_level() {
        let frame = |b0: u8| std::array::from_fn::<u8, 88, _>(|i| if i < 6 { b0 >> (7 - i) & 1 } else if i == 85 { b0 >> 1 & 1 } else if i == 86 { b0 & 1 } else { (i % 3 == 0) as u8 });
        let after = |level: f64| {
            let (mut cur, mut prev) = (first_parms(), Parms { l: 12, log2ml: [level; NL], ..first_parms() });
            assert!(decode_imbe4400_parms(&frame(120), &mut cur, &mut prev) && cur.l > 12);
            cur.log2ml
        };
        for (a, b) in after(0.0).iter().zip(after(9.0)) {
            assert!((a - b).abs() < 1e-9, "{a} against {b}");
        }
    }

    /// A gain's step goes by how many bits it has and which of the five it is, whatever the pitch
    /// (TIA-102.BABA-A's Annex E; mbelib has one of the 240 wrong).
    #[test]
    fn a_gains_step_goes_by_its_bits() {
        for g in 0..5 {
            let mut steps = std::collections::BTreeMap::new();
            for l in 0..48 {
                let (bits, step) = (BA[(l * 5 + g) * 2], BA[(l * 5 + g) * 2 + 1]);
                assert_eq!(*steps.entry(bits as u32).or_insert(step), step, "gain {}, {bits} bits, L = {}", g + 2, l + 9);
            }
        }
    }

    /// The radio-like synthesis has two models a frame, and the one between frames is no weaker for the
    /// harmonics' wavering: that made it flutter 50 times a second.
    #[test]
    fn steady_speech_doesnt_flutter() {
        let mut rand = lcg(3);
        let mut dec = Decoder::new(lcg(1), Profile::Radio);
        let mut half = [0.0; 2];
        for n in 0..400 {
            let cur = &mut dec.cur;
            (cur.w0, cur.l, cur.pause) = (0.09, 32, 0.0);
            for l in 1..=32 {
                cur.vl[l] = 1;
                cur.log2ml[l] = 6.0 + 2.0 * (2.0 * rand() - 1.0);
                cur.envelope[l] = cur.log2ml[l];
                cur.ml[l] = 2f64.powf(cur.log2ml[l]);
            }
            let mut out = [0f32; FRAME_SAMPLES];
            dec.play(&ENHANCED, IMBE_SCALE, &mut out);
            if n > 2 {
                // (A frame's end is its own model; its middle, the one between: each heard for 10 ms around it.)
                for (i, &v) in out.iter().enumerate() {
                    half[((40..120).contains(&i)) as usize] += (v as f64).powi(2);
                }
            }
        }
        let db = 10.0 * (half[1] / half[0]).log10();
        assert!(db.abs() < 1.0, "between frames {db:+.2} dB against at them");
    }

    /// Every way of playing a frame gives a tone its level, on and on, and what it plays fades when nothing's left to play.
    #[test]
    fn every_profile_plays_tones_and_fades() {
        for profile in [Profile::Standard, Profile::Radio, Profile::Enhanced] {
            let name = profile.name();
            let mut dec = Decoder::new(lcg(1), profile);
            let (audio, _) = play_tone(&mut dec, 32, 100, 40);
            let got = level_at(&audio, 1000.0);
            assert!((got / 3795.7 - 1.0).abs() < 0.04, "{name}: {got:.0}");
            let energy: f64 = audio.iter().map(|&s| (7.0 * s as f64).powi(2)).sum::<f64>() / audio.len() as f64;
            assert!(((got * got / 2.0) / energy - 1.0).abs() < 0.03, "{name}: a pure tone");
            let (dual, _) = play_tone(&mut dec, 128, 115, 40);
            let (a, b) = (level_at(&dual, 942.0), level_at(&dual, 1334.5));
            assert!((a / 12859.9 - 1.0).abs() < 0.04 && (b / a - 1.0).abs() < 0.04, "{name}: {a:.0} and {b:.0}");
            let mut out = [0f32; FRAME_SAMPLES];
            for _ in 0..3 {
                dec.ambe(&tone_bits(255, 100), 0, &mut out);
            }
            assert!(out.iter().all(|s| (7.0 * s).abs() < 1.0), "{name}: faded");
        }
    }

    /// IMBE has no tone frames: a page or a digit is a harmonic or two of a voice, at a pitch near enough, its level
    /// wavering and noise in the other bands. It's found in the audio, so what plays it by default has to leave it a
    /// tone. (Standard splits a quarter of these pages: research/vocoder-quality.md.)
    #[test]
    fn a_page_is_still_one_once_played() {
        use crate::dsp::inband::pattern::PatternKind;
        use crate::trunk::{inband::InBandSpec, recorded::Recorded};
        /// The pitch IMBE can send (b0) with harmonics nearest `hz`, and which they are.
        fn pitch(hz: &[f64]) -> (f64, Vec<usize>) {
            let of = |w0: f64| hz.iter().map(|f| ((2.0 * PI * f / 8000.0 / w0).round() as usize).max(1)).collect::<Vec<_>>();
            let off = |w0: f64| hz.iter().zip(of(w0)).map(|(f, k)| (k as f64 * w0 * 8000.0 / (2.0 * PI) / f - 1.0).abs()).fold(0.0, f64::max);
            let w0 = (0..208).map(|b0| 4.0 * PI / (b0 as f64 + 39.5)).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap();
            (w0, of(w0))
        }
        // What's found of `parts` (the tones of each, and its frames) in a call that starts and ends with a pause.
        let heard = |profile: Profile, level: f64, parts: &[(&[f64], usize)]| {
            let (mut dec, mut rand, mut rec) = (Decoder::new(lcg(1), profile), lcg(9), Recorded::new(InBandSpec::default()));
            let pause: (&[f64], usize) = (&[], 25);
            for &(hz, frames) in std::iter::once(&pause).chain(parts).chain([&pause]) {
                let (w0, tones) = if hz.is_empty() { (0.09, vec![]) } else { pitch(hz) };
                for _ in 0..frames {
                    let cur = &mut dec.cur;
                    (cur.w0, cur.l, cur.pause) = (w0, (0.9254 * (PI / w0 + 0.25).floor()) as usize, 0.0);
                    for l in 1..=cur.l {
                        let tone = tones.contains(&l);
                        cur.vl[l] = tone as i8;
                        cur.ml[l] = level * 10f64.powf((1.5 * (2.0 * rand() - 1.0) - if tone { 0.0 } else { 30.0 }) / 20.0);
                        cur.log2ml[l] = cur.ml[l].log2();
                        cur.envelope[l] = cur.log2ml[l];
                    }
                    let mut out = [0f32; FRAME_SAMPLES];
                    dec.play(&ENHANCED, IMBE_SCALE, &mut out);
                    to_limited(&mut out);
                    rec.push(&out, &[], 0.0);
                }
            }
            rec.finish();
            rec.inband.patterns().to_vec()
        };
        let plan: [f64; 12] = [349.0, 410.8, 489.8, 569.1, 651.9, 757.5, 879.0, 1006.9, 1153.4, 1251.4, 1433.4, 1687.2];
        let digits: [&[f64]; 4] = [&[770.0, 1336.0], &[941.0, 1336.0], &[852.0, 1477.0], &[697.0, 1209.0]];
        for profile in [Profile::Radio, Profile::Enhanced] {
            for level in [300.0, 1000.0, 3000.0] {
                for (i, &a) in plan.iter().enumerate() {
                    let b = plan[(5 * i + 3) % plan.len()];
                    let got = heard(profile, level, &[(&[a], 50), (&[b], 150)]);
                    let near = |got: f32, hz: f64| (got as f64 / hz - 1.0).abs() < 0.015;
                    assert!(matches!(&got[..], [p] if p.kind == PatternKind::TwoTone && near(p.hz[0], a) && near(p.hz[1], b)), "{}: {a} then {b} at {level}: {got:?}", profile.name());
                }
                let parts: Vec<(&[f64], usize)> = digits.iter().flat_map(|&d| [(d, 6), (&[][..], 6)]).collect();
                let got = heard(profile, level, &parts);
                assert!(matches!(&got[..], [p] if p.digits == "5091"), "{}: digits at {level}: {got:?}", profile.name());
            }
        }
    }

    /// Each kind of frame is played by its own choice, whatever the other's is.
    #[test]
    fn each_codec_is_played_by_its_own_profile() {
        let imbe: [u8; 88] = std::array::from_fn(|i| u8::from_str_radix(&PAUSE[i / 8 * 2..i / 8 * 2 + 2], 16).unwrap() >> (7 - i % 8) & 1);
        let play = |sound: Sound, half_rate: bool| {
            let mut dec = Decoder::new(lcg(1), sound);
            let mut a = Vec::new();
            for _ in 0..10 {
                let mut out = [0f32; FRAME_SAMPLES];
                if half_rate { dec.ambe(&[0; 49], 0, &mut out) } else { dec.imbe(&imbe, 0, 0, false, &mut out) };
                a.extend(out);
            }
            a
        };
        for half_rate in [false, true] {
            let alone = Profile::ALL.map(|p| play(p.into(), half_rate));
            for (i, imbe) in Profile::ALL.into_iter().enumerate() {
                for (k, ambe) in Profile::ALL.into_iter().enumerate() {
                    assert_eq!(play(Sound { imbe, ambe, ..Default::default() }, half_rate), alone[if half_rate { k } else { i }], "{} and {}", imbe.name(), ambe.name());
                }
                assert!((0..i).all(|k| alone[i] != alone[k]), "{}: a sound of its own", imbe.name());
            }
        }
        let s = Sound::default();
        assert_eq!([Codec::Imbe, Codec::Ambe, Codec::Acelp].map(|c| s.of(c)), [Some(Profile::Radio), Some(Profile::Enhanced), None]);
    }

    #[test]
    fn profiles_are_named_and_a_reset_keeps_the_sound() {
        for p in Profile::ALL {
            assert_eq!(Profile::from_name(p.name()), Some(p));
        }
        assert_eq!(Profile::from_name("Fixed-Point"), Some(Profile::Standard), "as it was called");
        assert_eq!(Profile::from_name("op25"), None);
        let sound = Sound { quiet_db: 3.0, ..Profile::Radio.into() };
        let mut d = Decoder::new(lcg(1), sound);
        d.hard_fec();
        d.reset();
        assert_eq!((d.sound, d.repeat), (sound, HARD_REPEAT));
    }
}

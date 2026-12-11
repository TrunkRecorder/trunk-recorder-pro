//! Shared fast-convolution channelizer (overlap-save), after CyberEther's
//! multi-head `filter_engine`. One forward N-point FFT of each wideband block
//! serves every channel ("head"); a head costs an M-bin window × filter
//! multiply, an M-point inverse FFT (which also decimates by D = N/M) and a
//! phase rotation. 32 channels at 2.4 MSPS cost ~1 % of one core.
//!
//! Timing is absolute: block b holds input samples [b·L, (b+1)·L), and output
//! sample k of every head corresponds to input sample k·D — so a head's output
//! is the same whether it was added live or replayed from history.
//!
//! Pre-roll: the last `history_s` of spectra are kept. A head added with
//! pre-roll replays them first (only M-point work per block), so a voice
//! channel opened by a grant starts before the grant arrived.
//!
//! Use: [`Channelizer::feed_u8`] / [`Channelizer::feed`] until they report a
//! block ran, then read each head's [`Channelizer::output`]; heads may be added
//! or removed between blocks.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::Arc;

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::filters::blackman_sinc;
#[cfg(target_arch = "x86_64")]
use super::simd;

pub type HeadId = u32;

struct Head {
    bin: usize,
    /// Output-rate NCO for the sub-bin residual, rad/sample.
    residual: f64,
    /// Its bins M, and its decimation N / M ([`Channelizer::add_wide_head`]).
    m: usize,
    decim: usize,
    inv: Arc<dyn Fft<f32>>,
    filter: usize,
    buf: Vec<Complex32>,
    out: Vec<Complex32>,
}

pub struct Channelizer {
    /// The wideband (input) sample rate; each head puts out `output_rate`.
    fs: f64,
    n: usize,
    p: usize,
    m: usize,
    l: usize,
    decim: usize,
    output_rate: f64,
    fwd: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    /// Wide heads' inverse FFTs, by size ([`Channelizer::add_wide_head`]): planned once each.
    wide_inv: Vec<Arc<dyn Fft<f32>>>,
    scratch_fwd: Vec<Complex32>,
    scratch_inv: Vec<Complex32>,
    x: Vec<Complex32>,
    fft_out: Vec<Complex32>,
    hist: Vec<Complex32>,
    spectra: Vec<Complex32>,
    hist_cap: usize,
    history_count: usize,
    fill: usize,
    block: u64,
    heads: BTreeMap<HeadId, Head>,
    /// By cutoff (Hz, rounded) and M.
    filters: Vec<((i64, usize), Vec<Complex32>)>,
    next_id: HeadId,
}

/// Narrowest noise-floor slice ([`floor_slices`]), Hz: a 12.5 kHz channel
/// fills under half of one, so a slice's median stays on the noise.
const MIN_FLOOR_SLICE_HZ: f64 = 30_000.0;

/// What a channel's head is made to: its filter's one-sided cutoff, Hz, and the lowest rate it
/// may put out (0: the channelizer's own, which is enough for every 12.5 kHz channel's receiver).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelWidth {
    pub cutoff_hz: f64,
    pub min_rate: f64,
}

impl ChannelWidth {
    /// A channel the channelizer's own rate carries.
    pub const fn narrow(cutoff_hz: f64) -> Self {
        ChannelWidth { cutoff_hz, min_rate: 0.0 }
    }

    /// Half its width, when that may fill a noise-floor slice: more than half the narrowest
    /// ([`MIN_FLOOR_SLICE_HZ`]), so the slice would read it as the floor (a 25 kHz channel; no
    /// 12.5 kHz one). None: the slice under it is its floor.
    pub fn wide(self) -> Option<f64> {
        (2.0 * self.cutoff_hz > MIN_FLOOR_SLICE_HZ / 2.0).then_some(self.cutoff_hz)
    }
}

/// How many slices to measure the noise floor of a band `fs` wide in
/// ([`Channelizer::noise_profile`]): 64, or fewer (a power of two) where 64
/// would make them narrower than [`MIN_FLOOR_SLICE_HZ`]. A slice filled by a
/// signal reads the signal as the floor (64 slices at 480 kS/s are 7.5 kHz:
/// no conventional channel ever opened).
pub fn floor_slices(fs: f64) -> usize {
    let mut n = 64;
    while n > 1 && fs / (n as f64) < MIN_FLOOR_SLICE_HZ {
        n /= 2;
    }
    n
}

/// Which of an `n`-slice noise profile's slices ([`Channelizer::noise_profile`],
/// the first at −fs/2) a frequency `off_hz` from the centre falls in: the
/// noise floor under it.
pub fn floor_slice(n: usize, fs: f64, off_hz: f64) -> usize {
    ((off_hz + fs / 2.0) / fs * n as f64).floor().clamp(0.0, n as f64 - 1.0) as usize
}

/// The most wideband rate per tap of the channel filter, Hz ([`filter_taps`]).
const MAX_HZ_PER_TAP: f64 = 625.0;

/// The channel filter's length for a band `fs` wide: 4097 taps up to 2.56 MS/s, and twice as many for
/// each doubling above, so its transition band (a Blackman window's, about 5.5 fs / taps) stays under
/// 3.5 kHz at any rate. At 4097 taps it was 13 kHz wide at 10 MS/s, and a carrier 22–28 dB stronger on
/// the next 12.5 kHz channel came through only 17 dB down, stronger than the channel itself (#355). The
/// FFT is four times the filter, as at 4097: its bins are 90–160 Hz wide at any rate above 2.56 MS/s.
pub fn filter_taps(fs: f64) -> usize {
    let mut p = 4096usize;
    while fs / p as f64 > MAX_HZ_PER_TAP {
        p *= 2;
    }
    p + 1
}

/// The largest power-of-two decimation of `fs` that still delivers at least
/// `min_output_rate`, capped at N/64 (M ≥ 64 bins per head).
pub fn output_rate(fs: f64, min_output_rate: f64, fft_size: usize) -> f64 {
    let mut d = 1usize;
    while d * 2 <= fft_size / 64 && fs / (d * 2) as f64 >= min_output_rate {
        d *= 2;
    }
    fs / d as f64
}

impl Channelizer {
    /// `fs`: wideband rate. `min_output_rate`: the lowest per-channel rate any
    /// decoder needs. `history_s`: seconds of spectra kept for pre-roll.
    /// The filter and FFT are [`filter_taps`]' for `fs`.
    pub fn new(fs: f64, min_output_rate: f64, history_s: f64) -> Self {
        let p = filter_taps(fs);
        Self::with_size(fs, min_output_rate, history_s, 4 * (p - 1), p)
    }

    pub fn with_size(fs: f64, min_output_rate: f64, history_s: f64, n: usize, p: usize) -> Self {
        let decim = (fs / output_rate(fs, min_output_rate, n)).round() as usize;
        let m = n / decim;
        let l = n - p + 1;
        assert!((p - 1) % decim == 0 && l % decim == 0, "channelizer: taps/FFT size incompatible with decimation");
        let mut planner = FftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(n);
        let inv = planner.plan_fft_inverse(m);
        let hist_cap = ((history_s * fs / l as f64).ceil() as usize).max(1);
        Channelizer {
            fs,
            n,
            p,
            m,
            l,
            decim,
            output_rate: fs / decim as f64,
            scratch_fwd: vec![Complex32::default(); fwd.get_outofplace_scratch_len()],
            scratch_inv: vec![Complex32::default(); inv.get_inplace_scratch_len()],
            fwd,
            inv,
            wide_inv: Vec::new(),
            x: vec![Complex32::default(); n],
            fft_out: vec![Complex32::default(); n],
            hist: vec![Complex32::default(); p - 1],
            spectra: vec![Complex32::default(); hist_cap * n],
            hist_cap,
            history_count: 0,
            fill: 0,
            block: 0,
            heads: BTreeMap::new(),
            filters: Vec::new(),
            next_id: 1,
        }
    }

    /// Each head's sample rate.
    pub fn output_rate(&self) -> f64 {
        self.output_rate
    }
    /// The wideband sample rate.
    pub fn fs(&self) -> f64 {
        self.fs
    }
    pub fn decim(&self) -> usize {
        self.decim
    }
    /// Seconds of air one block represents.
    pub fn block_seconds(&self) -> f64 {
        self.l as f64 / self.fs
    }
    /// Absolute input sample index at which the next block begins.
    pub fn sample_position(&self) -> u64 {
        self.block * self.l as u64 + self.fill as u64
    }
    pub fn fft_size(&self) -> usize {
        self.n
    }
    /// A head's output for the block that just ran (empty before the first).
    pub fn output(&self, id: HeadId) -> Option<&[Complex32]> {
        self.heads.get(&id).map(|h| h.out.as_slice())
    }

    /// Start a channel at `offset_hz` from the tuned centre. Replays up to
    /// `preroll_s` of stored air, returned here for the caller to process
    /// before the head's live output. Also returns the absolute input sample
    /// the head's first output sample (replayed or live) corresponds to.
    pub fn add_head(&mut self, offset_hz: f64, cutoff_hz: f64, preroll_s: f64) -> (HeadId, Vec<Complex32>, u64) {
        self.add_wide_head(offset_hz, cutoff_hz, preroll_s, 0.0)
    }

    /// The rate a head that needs at least `min_rate` puts out: the others', or that doubled as often as it takes.
    pub fn rate_for(&self, min_rate: f64) -> f64 {
        self.fs / self.decim_for(min_rate) as f64
    }

    fn decim_for(&self, min_rate: f64) -> usize {
        let mut d = self.decim;
        while d > 1 && self.fs / (d as f64) < min_rate {
            d /= 2;
        }
        d
    }

    /// An `m`-point inverse FFT for a wide head: the one planned before, or a new one, kept.
    fn wide_inv(&mut self, m: usize) -> Arc<dyn Fft<f32>> {
        if let Some(f) = self.wide_inv.iter().find(|f| f.len() == m) {
            return f.clone();
        }
        let f = FftPlanner::<f32>::new().plan_fft_inverse(m);
        self.wide_inv.push(f.clone());
        f
    }

    /// A head's sample rate.
    pub fn head_rate(&self, id: HeadId) -> Option<f64> {
        self.heads.get(&id).map(|h| self.fs / h.decim as f64)
    }

    /// [`Channelizer::add_head`], for a channel too wide for the others' rate: it puts out
    /// [`Channelizer::rate_for`] `min_rate`.
    pub fn add_wide_head(&mut self, offset_hz: f64, cutoff_hz: f64, preroll_s: f64, min_rate: f64) -> (HeadId, Vec<Complex32>, u64) {
        let decim = self.decim_for(min_rate);
        let m = self.n / decim;
        let inv = if m == self.m { self.inv.clone() } else { self.wide_inv(m) };
        self.scratch_inv.resize(self.scratch_inv.len().max(inv.get_inplace_scratch_len()), Complex32::default());
        let rate = self.fs / decim as f64;
        let n = self.n as i64;
        let bin = (offset_hz / self.fs * self.n as f64).round() as i64;
        let residual_hz = offset_hz - bin as f64 * self.fs / self.n as f64;
        let filter = self.filter_for(cutoff_hz, m);
        let mut head = Head {
            bin: bin.rem_euclid(n) as usize,
            residual: -2.0 * PI * residual_hz / rate,
            m,
            decim,
            inv,
            filter,
            buf: vec![Complex32::default(); m],
            out: vec![Complex32::default(); self.l / decim],
        };
        // Blocks [block − replay, block − 1] are stored; the next block is live.
        let replay = self.history_count.min((preroll_s * self.fs / self.l as f64).ceil() as usize);
        let start_block = self.block - replay as u64;
        let mut pre = Vec::with_capacity(replay * head.out.len());
        for b in start_block..self.block {
            self.run_head(&mut head, b);
            pre.extend_from_slice(&head.out);
        }
        head.out.clear();
        let id = self.next_id;
        self.next_id += 1;
        self.heads.insert(id, head);
        (id, pre, start_block * self.l as u64)
    }

    pub fn remove_head(&mut self, id: HeadId) {
        self.heads.remove(&id);
    }

    /// RTL-SDR native unsigned 8-bit interleaved IQ. Consumes until a block
    /// completes (and runs it) or the input runs out; returns (bytes consumed,
    /// whether a block ran).
    pub fn feed_u8(&mut self, u8: &[u8]) -> (usize, bool) {
        let total = u8.len() / 2;
        let take = (self.l - self.fill).min(total);
        let base = self.p - 1 + self.fill;
        u8_to_iq(&u8[..2 * take], &mut self.x[base..base + take]);
        self.fill += take;
        let ran = self.fill == self.l;
        if ran {
            self.run_block();
        }
        (2 * take, ran)
    }

    /// 16-bit interleaved IQ holding `bits`-bit values (full scale 2^(bits−1)); as
    /// [`Channelizer::feed_u8`], counting values.
    pub fn feed_i16(&mut self, v: &[i16], bits: u32) -> (usize, bool) {
        let take = (self.l - self.fill).min(v.len() / 2);
        let base = self.p - 1 + self.fill;
        i16_to_iq(&v[..2 * take], bits, &mut self.x[base..base + take]);
        self.fill += take;
        let ran = self.fill == self.l;
        if ran {
            self.run_block();
        }
        (2 * take, ran)
    }

    /// Float IQ; as [`Channelizer::feed_u8`] but counting complex samples.
    pub fn feed(&mut self, iq: &[Complex32]) -> (usize, bool) {
        let take = (self.l - self.fill).min(iq.len());
        let base = self.p - 1 + self.fill;
        self.x[base..base + take].copy_from_slice(&iq[..take]);
        self.fill += take;
        let ran = self.fill == self.l;
        if ran {
            self.run_block();
        }
        (take, ran)
    }

    /// Power spectrum of the latest block, fft-shifted (first bin = −fs/2),
    /// averaged down to `bins`, in dBFS — free for a waterfall.
    pub fn power_spectrum(&self, bins: usize) -> Vec<f32> {
        let mut out = vec![-120.0f32; bins];
        // (No more cells than bins.)
        if self.history_count == 0 || bins == 0 || bins > self.n {
            return out;
        }
        let n = self.n;
        let slot = ((self.block - 1) as usize % self.hist_cap) * n;
        let per = n / bins;
        let norm = 1.0 / (n as f64 * n as f64);
        for (b, o) in out.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for k in 0..per {
                let i = (b * per + k + n / 2) % n;
                acc += self.spectra[slot + i].norm_sqr() as f64;
            }
            *o = (10.0 * ((acc / per as f64) * norm + 1e-14).log10()) as f32;
        }
        out
    }

    /// Mean |X|² per bin of the latest block in `out.len()` equal cells
    /// (a divisor of the FFT size), fft-shifted (first cell starts at −fs/2);
    /// zeros before the first block. The survey's raw spectrum.
    pub fn cell_powers(&self, out: &mut [f32]) {
        if self.history_count == 0 || out.is_empty() || out.len() > self.n {
            out.fill(0.0);
            return;
        }
        let n = self.n;
        let slot = ((self.block - 1) as usize % self.hist_cap) * n;
        let per = n / out.len();
        for (c, o) in out.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for k in 0..per {
                acc += self.spectra[slot + (c * per + k + n / 2) % n].norm_sqr();
            }
            *o = acc / per as f32;
        }
    }

    /// Mean |X|² per bin over the bins within ±`half_width_hz` of `offset_hz`
    /// in the latest block (0 before the first). Same units as
    /// [`Channelizer::noise_profile`]: the energy detector for a channel,
    /// with no head running.
    pub fn band_power(&self, offset_hz: f64, half_width_hz: f64) -> f64 {
        if self.history_count == 0 {
            return 0.0;
        }
        let n = self.n as i64;
        let slot = ((self.block - 1) as usize % self.hist_cap) * self.n;
        let c = (offset_hz / self.fs * self.n as f64).round() as i64;
        let hw = ((half_width_hz / self.fs * self.n as f64).round() as i64).max(0);
        let mut acc = 0.0f64;
        for k in c - hw..=c + hw {
            acc += self.spectra[slot + k.rem_euclid(n) as usize].norm_sqr() as f64;
        }
        acc / (2 * hw + 1) as f64
    }

    /// Each bin's |X|² within ±`half_width_hz` of `offset_hz` in the latest
    /// block, lowest frequency first, into `out` (same units as
    /// [`Channelizer::band_power`]); returns the first one's offset from
    /// `offset_hz`, Hz. Empty before the first block.
    pub fn band_bins(&self, offset_hz: f64, half_width_hz: f64, out: &mut Vec<f64>) -> f64 {
        out.clear();
        if self.history_count == 0 {
            return 0.0;
        }
        let n = self.n as i64;
        let slot = ((self.block - 1) as usize % self.hist_cap) * self.n;
        let c = (offset_hz / self.fs * self.n as f64).round() as i64;
        let hw = ((half_width_hz / self.fs * self.n as f64).round() as i64).max(1);
        out.extend((c - hw..=c + hw).map(|k| self.spectra[slot + k.rem_euclid(n) as usize].norm_sqr() as f64));
        (c - hw) as f64 * self.fs / self.n as f64 - offset_hz
    }

    /// The width of a bin, Hz.
    pub fn bin_hz(&self) -> f64 {
        self.fs / self.n as f64
    }

    /// The latest block's noise floor, as mean noise |X|² per bin in each of
    /// `out.len()` equal slices of the band (first slice at −fs/2). Each is
    /// the slice's median / ln 2 — noise bins are exponential, whose median is
    /// ln 2 × the mean — so signals filling under half a slice don't lift it,
    /// and the profile follows the SDR's passband shape.
    pub fn noise_profile(&self, out: &mut [f64]) {
        if self.history_count == 0 || out.is_empty() || out.len() > self.n {
            out.fill(0.0);
            return;
        }
        let n = self.n;
        let slot = ((self.block - 1) as usize % self.hist_cap) * n;
        let per = n / out.len();
        let mut seg = vec![0.0f32; per];
        for (s, o) in out.iter_mut().enumerate() {
            for (k, v) in seg.iter_mut().enumerate() {
                *v = self.spectra[slot + (s * per + k + n / 2) % n].norm_sqr();
            }
            let (_, m, _) = seg.select_nth_unstable_by(per / 2, |a, b| a.total_cmp(b));
            *o = *m as f64 / std::f64::consts::LN_2;
        }
    }

    /// The noise power a filter of noise bandwidth `bandwidth_hz` passes
    /// (on a head's output, in |x|² units), given the per-bin noise from
    /// [`Channelizer::noise_profile`]: white noise of variance σ² gives
    /// E|X|² = N·σ² per bin, of which a band B keeps B/fs.
    pub fn noise_in_band(&self, bin_noise: f64, bandwidth_hz: f64) -> f64 {
        bin_noise / self.n as f64 * bandwidth_hz / self.fs
    }

    /// A carrier threshold: `db` above the noise in a band (as
    /// [`Channelizer::noise_in_band`]), the level a head's squelch or
    /// carrier meter compares against.
    pub fn threshold(&self, bin_noise: f64, bandwidth_hz: f64, db: f64) -> f32 {
        (self.noise_in_band(bin_noise, bandwidth_hz) * 10f64.powf(db / 10.0)) as f32
    }

    fn filter_for(&mut self, cutoff_hz: f64, m: usize) -> usize {
        let key = (cutoff_hz.round() as i64, m);
        if let Some(i) = self.filters.iter().position(|(k, _)| *k == key) {
            return i;
        }
        // Blackman windowed sinc → its N-point spectrum, keeping the M bins
        // around DC, with the overlap-save 1/N folded in. A direct f64 DFT of
        // just those bins keeps the stopband exact.
        let (n, p) = (self.n, self.p);
        let fc = cutoff_hz / self.fs;
        let h = blackman_sinc(p, fc);
        let sum: f64 = h.iter().sum();
        let f: Vec<Complex32> = (0..m)
            .map(|k| {
                let src = if k < m / 2 { k } else { n - m + k };
                let (mut ar, mut ai) = (0.0f64, 0.0f64);
                for (i, v) in h.iter().enumerate() {
                    let ph = -2.0 * PI * ((src * i) % n) as f64 / n as f64;
                    ar += v / sum * ph.cos();
                    ai += v / sum * ph.sin();
                }
                Complex32::new((ar / n as f64) as f32, (ai / n as f64) as f32)
            })
            .collect();
        self.filters.push((key, f));
        self.filters.len() - 1
    }

    fn run_block(&mut self) {
        let (n, p1) = (self.n, self.p - 1);
        // Overlap-save: the first P−1 samples are the previous block's tail.
        self.x[..p1].copy_from_slice(&self.hist);
        self.hist.copy_from_slice(&self.x[n - p1..]);
        // Out of place (x is refilled before the next block), then one
        // sequential copy into the history ring: the FFT's scattered writes
        // stay in cache, the ring (megabytes) is only streamed to.
        self.fwd.process_outofplace_with_scratch(&mut self.x, &mut self.fft_out, &mut self.scratch_fwd);
        let slot = (self.block as usize % self.hist_cap) * n;
        self.spectra[slot..slot + n].copy_from_slice(&self.fft_out);
        if self.history_count < self.hist_cap {
            self.history_count += 1;
        }
        let b = self.block;
        let mut heads = std::mem::take(&mut self.heads);
        for h in heads.values_mut() {
            self.run_head(h, b);
        }
        self.heads = heads;
        self.block += 1;
        self.fill = 0;
    }

    fn run_head(&mut self, h: &mut Head, b: u64) {
        let (n, m, l, decim) = (self.n, h.m, self.l, h.decim);
        let slot = (b as usize % self.hist_cap) * n;
        let s = &self.spectra[slot..slot + n];
        let f = &self.filters[h.filter].1;
        let half = m / 2;
        for k in 0..m {
            let src = if k < half { (h.bin + k) % n } else { (h.bin + n + k - m) % n };
            h.buf[k] = s[src] * f[k];
        }
        h.inv.process_with_scratch(&mut h.buf, &mut self.scratch_inv);
        // Overlap-save shift e^{−j2π·bin·L·b/N} (integer mod N: exact forever)
        // plus the residual NCO from the absolute output index.
        let shift_turns = (((h.bin as u64 * l as u64) % n as u64) * (b % n as u64) % n as u64) as f64 / n as f64;
        let n_out = l / decim;
        let first_out = b as f64 * n_out as f64;
        let keep_from = (self.p - 1) / decim;
        let ph = -2.0 * PI * shift_turns + (h.residual * first_out) % (2.0 * PI);
        let rot = Complex32::new(h.residual.cos() as f32, h.residual.sin() as f32);
        let mut c = Complex32::new(ph.cos() as f32, ph.sin() as f32);
        h.out.resize(n_out, Complex32::default());
        for j in 0..n_out {
            h.out[j] = h.buf[keep_from + j] * c;
            c *= rot;
        }
    }
}

/// RTL-SDR bytes (I, Q, I, Q…) into `x`, one sample per pair, centred and scaled
/// to ±1.
fn u8_to_iq(u8: &[u8], x: &mut [Complex32]) {
    #[cfg(target_arch = "x86_64")]
    if simd::avx2() {
        // SAFETY: the CPU has AVX2 and FMA.
        return unsafe { u8_to_iq_avx2(u8, x) };
    }
    u8_to_iq_portable(u8, x)
}

/// [`u8_to_iq`] compiled for AVX2 and FMA ([`simd`]).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn u8_to_iq_avx2(u8: &[u8], x: &mut [Complex32]) {
    u8_to_iq_portable(u8, x)
}

#[inline(always)]
fn u8_to_iq_portable(u8: &[u8], x: &mut [Complex32]) {
    for (k, pair) in u8.chunks_exact(2).enumerate() {
        x[k] = Complex32::new((pair[0] as f32 - 127.5) * (1.0 / 127.5), (pair[1] as f32 - 127.5) * (1.0 / 127.5));
    }
}

/// 16-bit I/Q holding `bits`-bit values → complex samples in about [−1, 1].
pub fn i16_to_iq(v: &[i16], bits: u32, x: &mut [Complex32]) {
    #[cfg(target_arch = "x86_64")]
    if simd::avx2() {
        // SAFETY: the CPU has AVX2 and FMA.
        return unsafe { i16_to_iq_avx2(v, bits, x) };
    }
    i16_to_iq_portable(v, bits, x)
}

/// [`i16_to_iq`] compiled for AVX2 and FMA ([`simd`]).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn i16_to_iq_avx2(v: &[i16], bits: u32, x: &mut [Complex32]) {
    i16_to_iq_portable(v, bits, x)
}

#[inline(always)]
fn i16_to_iq_portable(v: &[i16], bits: u32, x: &mut [Complex32]) {
    let k = 1.0 / (1u32 << (bits - 1)) as f32;
    for (o, pair) in x.iter_mut().zip(v.chunks_exact(2)) {
        *o = Complex32::new(pair[0] as f32 * k, pair[1] as f32 * k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The AVX2 copy gives the portable conversion's samples, bit for bit, for every byte value.
    #[test]
    fn same_on_both_paths() {
        let u8: Vec<u8> = (0..70_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let run = || {
            let mut x = vec![Complex32::default(); u8.len() / 2];
            u8_to_iq(&u8, &mut x);
            x
        };
        let Some((p, a)) = crate::dsp::simd::both(run) else { return };
        assert!(p.iter().zip(&a).all(|(p, a)| p.re.to_bits() == a.re.to_bits() && p.im.to_bits() == a.im.to_bits()));
    }

    /// As for bytes: the same samples on both paths, at 12 and 16 bits, the full scale 1.
    #[test]
    fn i16_same_on_both_paths() {
        let v: Vec<i16> = (0..70_002u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as i16).collect();
        for bits in [12, 16] {
            let run = || {
                let mut x = vec![Complex32::default(); v.len() / 2];
                i16_to_iq(&v, bits, &mut x);
                x
            };
            let Some((p, a)) = crate::dsp::simd::both(run) else { continue };
            assert!(p.iter().zip(&a).all(|(p, a)| p.re.to_bits() == a.re.to_bits() && p.im.to_bits() == a.im.to_bits()));
        }
        let mut x = [Complex32::default(); 2];
        i16_to_iq(&[-2048, 2047, i16::MIN, 16384], 12, &mut x[..1]);
        i16_to_iq(&[i16::MIN, 16384], 16, &mut x[1..]);
        assert_eq!(x, [Complex32::new(-1.0, 2047.0 / 2048.0), Complex32::new(-1.0, 0.5)]);
    }

    #[test]
    fn floor_slices_stay_wide_enough() {
        for (fs, n) in [(3_200_000.0, 64), (2_400_000.0, 64), (2_048_000.0, 64), (1_024_000.0, 32), (960_000.0, 32), (480_000.0, 16), (240_000.0, 8), (20_000.0, 1)] {
            assert_eq!(floor_slices(fs), n, "{fs}");
        }
    }

    /// The filter is as sharp at any rate as at 2.4 MS/s: its taps double with the rate above 2.56 MS/s
    /// (RTL-SDR rates keep 4,097), and each rate keeps the head rate it had.
    #[test]
    fn the_filter_keeps_its_sharpness_at_any_rate() {
        for (fs, taps, head) in [(1_024_000.0, 4097, 32_000.0), (2_400_000.0, 4097, 37_500.0), (2_560_000.0, 4097, 40_000.0), (3_000_000.0, 8193, 46_875.0), (6_000_000.0, 16385, 46_875.0), (10_000_000.0, 16385, 39_062.5)] {
            let p = filter_taps(fs);
            assert_eq!(p, taps, "{fs}");
            assert!(5.5 * fs / p as f64 <= 3500.0, "{fs}: transition {} Hz", 5.5 * fs / p as f64);
            assert_eq!(Channelizer::new(fs, 24_000.0, 0.0).output_rate(), head, "{fs}");
        }
    }

    fn tone(fs: f64, hz: f64, n: usize) -> Vec<Complex32> {
        (0..n).map(|i| {
            let ph = 2.0 * PI * hz * i as f64 / fs;
            Complex32::new(ph.cos() as f32, ph.sin() as f32)
        }).collect()
    }

    /// A wide head beside narrow ones: the same tone at the same phase and level, at twice the
    /// rate (every other sample of it is the narrow head's), from pre-roll too.
    #[test]
    fn a_wide_head_is_the_narrow_one_at_a_higher_rate() {
        let fs = 2_400_000.0;
        let mut c = Channelizer::new(fs, 24_000.0, 0.1);
        let x = tone(fs, 312_550.0, 12288 * 6);
        let mut i = 0;
        while i < x.len() {
            i += c.feed(&x[i..]).0;
        }
        let (a, pa, sa) = c.add_head(312_500.0, 7000.0, 0.02);
        let (b, pb, sb) = c.add_wide_head(312_500.0, 7000.0, 0.02, 54_000.0);
        assert_eq!((c.head_rate(a), c.head_rate(b), c.rate_for(54_000.0), c.output_rate()), (Some(37_500.0), Some(75_000.0), 75_000.0, 37_500.0));
        assert!(sa == sb && pb.len() == 2 * pa.len() && !pa.is_empty());
        let check = |p: &[Complex32], q: &[Complex32]| p.iter().zip(q.iter().step_by(2)).for_each(|(u, v)| assert!((u - v).norm() < 1e-3, "{u} {v}"));
        check(&pa, &pb);
        let more = tone(fs, 312_550.0, 12288 * 8);
        let mut i = 12288 * 6;
        while i < more.len() {
            let (used, ran) = c.feed(&more[i..]);
            i += used;
            if ran {
                check(c.output(a).unwrap(), c.output(b).unwrap());
            }
        }
    }

    #[test]
    fn tone_lands_on_its_head_and_not_the_neighbour() {
        let fs = 2_400_000.0;
        let mut c = Channelizer::new(fs, 24_000.0, 0.1);
        let (on, _, _) = c.add_head(312_500.0, 7000.0, 0.0);
        let (off, _, _) = c.add_head(-600_000.0, 7000.0, 0.0);
        let x = tone(fs, 312_550.0, 12288 * 20);
        let (mut p_on, mut p_off, mut cnt) = (0.0f64, 0.0f64, 0);
        let mut i = 0;
        while i < x.len() {
            let (used, ran) = c.feed(&x[i..]);
            i += used;
            if ran && c.block > 4 {
                p_on += c.output(on).unwrap().iter().map(|v| v.norm_sqr() as f64).sum::<f64>();
                p_off += c.output(off).unwrap().iter().map(|v| v.norm_sqr() as f64).sum::<f64>();
                cnt += c.output(on).unwrap().len();
            }
        }
        let on_db = 10.0 * (p_on / cnt as f64).log10();
        let off_db = 10.0 * (p_off / cnt as f64 + 1e-30).log10();
        assert!(on_db.abs() < 0.5, "passband {on_db} dB");
        assert!(off_db < -100.0, "neighbour {off_db} dB");
    }

    fn gauss_noise(n: usize, sigma: f32) -> Vec<Complex32> {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut u = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                // Box–Muller: complex Gaussian with E|x|² = σ².
                let (a, b) = (u(), u());
                let r = (-a.ln()).sqrt() as f32 * sigma;
                Complex32::from_polar(r, (2.0 * PI * b) as f32)
            })
            .collect()
    }

    #[test]
    fn noise_floor_band_power_and_head_noise_agree() {
        let fs = 2_400_000.0;
        let mut c = Channelizer::new(fs, 24_000.0, 0.1);
        let (h, _, _) = c.add_head(100_000.0, 7000.0, 0.0);
        let mut x = gauss_noise(12288 * 40, 0.1);
        // An on-bin tone at −300 kHz adds N²·P to one bin; over the ±5 kHz
        // band's 69 bins that reads 1 + N·P/(69·σ²) above the floor: 20 dB.
        let bin_noise = 0.01 * 16384.0;
        let tone_pwr = 99.0 * 69.0 * 0.01 / 16384.0;
        for (i, v) in x.iter_mut().enumerate() {
            let ph = -2.0 * PI * 300_000.0 * i as f64 / fs;
            *v += Complex32::from_polar((tone_pwr as f32).sqrt(), ph as f32);
        }
        let (mut floor, mut head_p, mut quiet, mut loud, mut blocks) = (0.0, 0.0, 0.0, 0.0, 0);
        let mut prof = vec![0.0; 64];
        let mut i = 0;
        while i < x.len() {
            let (used, ran) = c.feed(&x[i..]);
            i += used;
            if ran && c.block > 2 {
                c.noise_profile(&mut prof);
                floor += prof.iter().sum::<f64>() / prof.len() as f64;
                quiet += c.band_power(500_000.0, 5000.0);
                loud += c.band_power(-300_000.0, 5000.0);
                let o = c.output(h).unwrap();
                head_p += o.iter().map(|v| v.norm_sqr() as f64).sum::<f64>() / o.len() as f64;
                blocks += 1;
            }
        }
        let b = blocks as f64;
        let (floor, quiet, loud, head_p) = (floor / b, quiet / b, loud / b, head_p / b);
        let db = |r: f64| 10.0 * r.log10();
        assert!(db(floor / bin_noise).abs() < 0.3, "floor vs N·σ²: {:.2} dB", db(floor / bin_noise));
        assert!(db(quiet / floor).abs() < 0.3, "quiet band vs floor: {:.2} dB", db(quiet / floor));
        let snr = db(loud / floor);
        assert!((snr - 20.0).abs() < 0.5, "tone band {snr:.2} dB above floor");
        // A 7 kHz-cutoff head passes about 14 kHz of noise.
        let expect = c.noise_in_band(floor, 14_000.0);
        assert!(db(head_p / expect).abs() < 0.7, "head noise vs expected: {:.2} dB", db(head_p / expect));
    }
}

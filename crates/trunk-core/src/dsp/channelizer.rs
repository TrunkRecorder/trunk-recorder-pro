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
//! Use: [`Channelizer::feed`] until it reports a
//! block ran, then read each head's [`Channelizer::output`]; heads may be added
//! or removed between blocks.
//!
//! Gaps: samples that never came are filled with a fixed faint noise
//! ([`Channelizer::feed_gap`]) whose blocks' spectra are worked out once, so a whole
//! block of gap runs neither the forward FFT nor the heads: it is skipped
//! ([`Channelizer::skipped`]), its heads' output empty, and what reads the heads moves its
//! time on instead. Filling for lost samples must cost far less than the samples did, or a
//! source whose decoding fell behind loses more for each loss it fills. What measures the air
//! (the spectrum, band power, noise floor) reads the latest block that had air in it, not the
//! gap's noise.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::Arc;

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::filters::blackman_sinc;
use super::iq_slice::IqSlice;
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
    /// Fed real samples ([`Channelizer::feed`]): `x` holds them in pairs, and a block's
    /// N-point FFT is half of a 2N-point real FFT. Its twiddles, e^{−jπk/N} for k < N/2.
    real: Option<Vec<Complex32>>,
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
    /// The gap noise and its blocks' spectra ([`Channelizer::feed_gap`]), from the first gap on.
    gap: Option<Box<GapFill>>,
    /// Where in the block being filled its gap samples began: none since the last real ones.
    gap_from: Option<usize>,
    /// `hist` is the gap noise just before this block (the last P−1 samples were gap), whether
    /// or not it has been written out: whole gap blocks don't need it.
    hist_gap: bool,
    /// Each ring slot's spectrum: 0, in `spectra`; j + 1, the gap noise's block j.
    slot_gap: Vec<u32>,
    /// The latest block was a whole block of gap: no FFT, and its heads didn't run.
    skipped: bool,
    /// Real samples went into the block being filled.
    aired: bool,
    /// The latest block real samples went into, whose spectrum is still in its ring slot:
    /// what the meters read ([`Channelizer::latest`]).
    air_block: Option<u64>,
    /// Forward FFTs run, for the tests.
    #[cfg(test)]
    ffts: u64,
}

/// The noise that fills a gap: sample s of any gap is `w[s mod W]`, W = k·L, so a gap block
/// starting at block b holds the same samples as any other with the same b mod k, and its
/// spectrum is one of k, worked out once.
struct GapFill {
    k: usize,
    w: Vec<Complex32>,
    spectra: Vec<Complex32>,
}

/// The shortest period of the gap noise, samples ([`GapFill`]): its blocks repeat no sooner
/// than this, as a gap's noise always has.
const GAP_PERIOD_MIN: usize = 32768;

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
            real: None,
            hist: vec![Complex32::default(); p - 1],
            spectra: vec![Complex32::default(); hist_cap * n],
            hist_cap,
            history_count: 0,
            fill: 0,
            block: 0,
            heads: BTreeMap::new(),
            filters: Vec::new(),
            next_id: 1,
            gap: None,
            gap_from: None,
            hist_gap: false,
            slot_gap: vec![0; hist_cap],
            skipped: false,
            aired: false,
            air_block: None,
            #[cfg(test)]
            ffts: 0,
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
    /// A head's output for the block that just ran (empty before the first, and for a block
    /// [`Channelizer::skipped`]).
    pub fn output(&self, id: HeadId) -> Option<&[Complex32]> {
        self.heads.get(&id).map(|h| if self.skipped { &[][..] } else { h.out.as_slice() })
    }

    /// The block that just ran was a whole block of gap ([`Channelizer::feed_gap`]): its heads
    /// didn't run, and their output is empty. Each head's reader moves its time on by the
    /// samples it would have had ([`Channelizer::head_block`]) instead.
    pub fn skipped(&self) -> bool {
        self.skipped
    }

    /// Input samples a block takes (L).
    pub fn block_len(&self) -> usize {
        self.l
    }

    /// The samples a head puts out each block.
    pub fn head_block(&self, id: HeadId) -> Option<usize> {
        self.heads.get(&id).map(|h| self.l / h.decim)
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

    /// A radio's samples in any format ([`IqSlice`]). Consumes until a block completes (and runs
    /// it) or the input runs out; returns (values consumed, as [`IqSlice::values`] counts them,
    /// and whether a block ran).
    ///
    /// Real samples (an Airspy's or HydraSDR's `Int16Real`: a real IF at twice the IQ rate,
    /// centered at a quarter of it, inverted) are turned into I/Q by this block's FFT, an even
    /// number of them at a time; a channelizer is fed real samples or I/Q, not both. Each pair
    /// fills one I/Q slot, the second negated: z[n] = x[2n] − j·x[2n+1]. Negating every other
    /// sample moves the spectrum by half the real rate, which puts the inverted IF into upright,
    /// centered order; the block's FFT, with a split step, is then the 2N-point real FFT of the
    /// real samples, its bin N/2 at the IF's center. The spectrum is kept as the I/Q one would be
    /// (bin 0 at the center), so heads, pre-roll and the spectrum read it the same.
    pub fn feed<'a>(&mut self, s: impl Into<IqSlice<'a>>) -> (usize, bool) {
        let s = s.into();
        if let IqSlice::Real16(x) = s {
            assert!(x.len() % 2 == 0, "channelizer: an odd number of real samples");
            self.take_real();
        }
        let take = (self.l - self.fill).min(s.len());
        let base = self.p - 1 + self.fill;
        let x = &mut self.x[base..base + take];
        match s {
            IqSlice::Real16(v) => {
                for (z, r) in x.iter_mut().zip(v.chunks_exact(2)) {
                    *z = Complex32::new(r[0] as f32 * REAL_SCALE, -(r[1] as f32) * REAL_SCALE);
                }
            }
            IqSlice::U8(b) => u8_to_iq(&b[..2 * take], x),
            IqSlice::I16(v, scale) => super::iq16::to_iq(&v[..2 * take], scale, x),
            IqSlice::Iq(v) => x.copy_from_slice(&v[..take]),
        }
        self.fill += take;
        self.gap_from = None;
        self.aired |= take > 0;
        let ran = self.fill == self.l;
        if ran {
            self.run_block();
        }
        (if matches!(s, IqSlice::Iq(_)) { take } else { 2 * take }, ran)
    }

    /// Up to `n` I/Q samples that never came, filled with the gap noise ([`GapFill`]): a faint
    /// noise, about −80 dBFS, as receivers' gain control and equalisers idle on. As
    /// [`Channelizer::feed`] would (the same blocks, positions and spectra as feeding that noise,
    /// so pre-roll replays it), but a whole block of it after one already in the gap is
    /// [`Channelizer::skipped`]: no FFT (its spectrum is the noise's, worked out once), and no
    /// head runs. The blocks where a gap starts or ends run as any block. Returns (samples
    /// consumed, whether a block ran). Real samples' gaps ([`Channelizer::take_real`]) are their
    /// noise too.
    pub fn feed_gap(&mut self, n: usize) -> (usize, bool) {
        if n == 0 {
            return (0, false);
        }
        if self.gap.is_none() {
            self.gap = Some(Box::new(self.gap_fill()));
        }
        let l = self.l;
        let gap = self.gap.as_ref().expect("built above");
        let j = (self.block % gap.k as u64) as usize;
        if self.fill == 0 && n >= l && self.hist_gap {
            let slot = self.block as usize % self.hist_cap;
            self.slot_gap[slot] = j as u32 + 1;
            if self.history_count < self.hist_cap {
                self.history_count += 1;
            }
            self.skipped = true;
            self.block += 1;
            return (l, true);
        }
        let take = (l - self.fill).min(n);
        let base = self.p - 1 + self.fill;
        self.x[base..base + take].copy_from_slice(&gap.w[j * l + self.fill..j * l + self.fill + take]);
        self.gap_from.get_or_insert(self.fill);
        self.fill += take;
        let ran = self.fill == l;
        if ran {
            self.run_block();
        }
        (take, ran)
    }

    /// The gap noise and its k blocks' spectra ([`GapFill`]), as this channelizer's FFT gives them
    /// (real samples': their split one).
    fn gap_fill(&mut self) -> GapFill {
        let (n, l, p1) = (self.n, self.l, self.p - 1);
        let k = GAP_PERIOD_MIN.div_ceil(l).max(1);
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        };
        let w: Vec<Complex32> = (0..k * l)
            .map(|_| match self.real {
                None => Complex32::new(rnd(), rnd()) * 2e-4,
                // (As feed puts a pair of the radio's real samples: the same faint noise in the heads.)
                Some(_) => {
                    let mut r = || (rnd() * 2e-4 * 2.0 * 32768.0).round() as i16;
                    let (a, b) = (r(), r());
                    Complex32::new(a as f32 * REAL_SCALE, -(b as f32) * REAL_SCALE)
                }
            })
            .collect();
        let mut spectra = vec![Complex32::default(); k * n];
        let mut input = vec![Complex32::default(); n];
        for j in 0..k {
            for (i, v) in input.iter_mut().enumerate() {
                *v = w[(j * l + k * l - p1 + i) % (k * l)];
            }
            // (Out of place may write over its input: a copy of the block each time.)
            self.fwd.process_outofplace_with_scratch(&mut input, &mut self.fft_out, &mut self.scratch_fwd);
            let out = &mut spectra[j * n..(j + 1) * n];
            match &self.real {
                None => out.copy_from_slice(&self.fft_out),
                Some(t) => real_split(&self.fft_out, t, out),
            }
        }
        GapFill { k, w, spectra }
    }

    /// Block `b`'s spectrum, from the ring or, for a gap block, the gap noise's.
    fn spectrum(&self, b: u64) -> &[Complex32] {
        let slot = b as usize % self.hist_cap;
        match (self.slot_gap[slot], &self.gap) {
            (0, _) | (_, None) => &self.spectra[slot * self.n..(slot + 1) * self.n],
            (j, Some(g)) => &g.spectra[(j as usize - 1) * self.n..j as usize * self.n],
        }
    }

    /// The spectrum the meters read: the latest block real samples went into, still in its ring
    /// slot through any gap after it (whole gap blocks only tag their slots). A gap with no air
    /// before it, or one whose blocks' FFTs wrote over that slot: the latest block's.
    fn latest(&self) -> &[Complex32] {
        match self.air_block {
            Some(b) => {
                let slot = b as usize % self.hist_cap;
                &self.spectra[slot * self.n..(slot + 1) * self.n]
            }
            None => self.spectrum(self.block - 1),
        }
    }

    /// It is fed real samples ([`Channelizer::feed`]) from now on, before anything is fed:
    /// what fills a gap is then real samples too. Said again, nothing changes.
    pub fn take_real(&mut self) {
        if self.real.is_some() {
            return;
        }
        assert!(self.block == 0 && self.fill == 0, "channelizer: fed real samples after I/Q");
        // (Block b starts at real sample 2·b·L: an even L keeps the heads' phase.)
        assert!(self.l % 2 == 0, "channelizer: real samples need an even L");
        let n = self.n;
        self.real = Some((0..n / 2).map(|k| Complex32::from_polar(1.0, (-PI * k as f64 / n as f64) as f32)).collect());
        // (No block has run: the gap noise is made again as real samples.)
        self.gap = None;
    }

    /// Fed real samples ([`Channelizer::take_real`]).
    pub fn is_real(&self) -> bool {
        self.real.is_some()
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
        let s = self.latest();
        let per = n / bins;
        let norm = 1.0 / (n as f64 * n as f64);
        for (b, o) in out.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for k in 0..per {
                let i = (b * per + k + n / 2) % n;
                acc += s[i].norm_sqr() as f64;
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
        let s = self.latest();
        let per = n / out.len();
        for (c, o) in out.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for k in 0..per {
                acc += s[(c * per + k + n / 2) % n].norm_sqr();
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
        let s = self.latest();
        let c = (offset_hz / self.fs * self.n as f64).round() as i64;
        let hw = ((half_width_hz / self.fs * self.n as f64).round() as i64).max(0);
        let mut acc = 0.0f64;
        for k in c - hw..=c + hw {
            acc += s[k.rem_euclid(n) as usize].norm_sqr() as f64;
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
        let s = self.latest();
        let c = (offset_hz / self.fs * self.n as f64).round() as i64;
        let hw = ((half_width_hz / self.fs * self.n as f64).round() as i64).max(1);
        out.extend((c - hw..=c + hw).map(|k| s[k.rem_euclid(n) as usize].norm_sqr() as f64));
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
        let spec = self.latest();
        let per = n / out.len();
        let mut seg = vec![0.0f32; per];
        for (s, o) in out.iter_mut().enumerate() {
            for (k, v) in seg.iter_mut().enumerate() {
                *v = spec[(s * per + k + n / 2) % n].norm_sqr();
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
        if self.hist_gap {
            // (Whole gap blocks left `hist` as it was: the gap noise before this block, written out now.)
            let g = self.gap.as_ref().expect("a gap block ran");
            let w = g.w.len();
            let from = (self.block as usize % g.k) * self.l + w - p1;
            for (i, v) in self.hist.iter_mut().enumerate() {
                *v = g.w[(from + i) % w];
            }
        }
        // Overlap-save: the first P−1 samples are the previous block's tail.
        self.x[..p1].copy_from_slice(&self.hist);
        self.hist.copy_from_slice(&self.x[n - p1..]);
        self.hist_gap = self.gap_from.take().is_some_and(|f| f + p1 <= self.l);
        #[cfg(test)]
        {
            self.ffts += 1;
        }
        // Out of place (x is refilled before the next block), then one
        // sequential copy into the history ring: the FFT's scattered writes
        // stay in cache, the ring (megabytes) is only streamed to.
        self.fwd.process_outofplace_with_scratch(&mut self.x, &mut self.fft_out, &mut self.scratch_fwd);
        let slot = self.block as usize % self.hist_cap;
        self.slot_gap[slot] = 0;
        if std::mem::take(&mut self.aired) {
            self.air_block = Some(self.block);
        } else if self.air_block.is_some_and(|b| b as usize % self.hist_cap == slot) {
            self.air_block = None;
        }
        self.skipped = false;
        let slot = slot * n;
        match &self.real {
            None => self.spectra[slot..slot + n].copy_from_slice(&self.fft_out),
            Some(w) => real_split(&self.fft_out, w, &mut self.spectra[slot..slot + n]),
        }
        if self.history_count < self.hist_cap {
            self.history_count += 1;
        }
        self.run_heads();
        self.block += 1;
        self.fill = 0;
    }

    /// Every head's output for the block whose spectrum was just stored.
    fn run_heads(&mut self) {
        let b = self.block;
        let mut heads = std::mem::take(&mut self.heads);
        for h in heads.values_mut() {
            self.run_head(h, b);
        }
        self.heads = heads;
    }

    fn run_head(&mut self, h: &mut Head, b: u64) {
        let (n, m, l, decim) = (self.n, h.m, self.l, h.decim);
        let s = self.spectrum(b);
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

/// [`Channelizer::feed`]'s scale: a real tone of amplitude A (16-bit full scale) is
/// A/2 in the heads, as in [`super::real_iq::RealToIq`]'s I/Q (and libairspy's).
const REAL_SCALE: f32 = 0.5 / 32768.0;

/// The 2N-point real FFT X of the real samples from the N-point FFT `z` of their pairs, into
/// `out` as an I/Q spectrum: out[(k + N/2) mod N] = X[k]. X[0] and X[N] (the real samples' DC,
/// where the ADC's offset is, and half their rate) are both the band edge, out[N/2]: zeroed.
/// With Z[N] = Z[0], E = (Z[k] + Z*[N−k])/2 and O = −j(Z[k] − Z*[N−k])/2, X[k] = E + W^k·O and
/// X[N−k] = (E − W^k·O)*, W = e^{−jπ/N}.
fn real_split(z: &[Complex32], w: &[Complex32], out: &mut [Complex32]) {
    let n = z.len();
    let h = n / 2;
    out[h] = Complex32::default();
    for k in 1..h {
        let a = z[k];
        let b = z[n - k].conj();
        let e = (a + b) * 0.5;
        let d = (a - b) * 0.5;
        let t = w[k] * Complex32::new(d.im, -d.re);
        out[k + h] = e + t;
        out[h - k] = (e - t).conj();
    }
    // k = N/2: W^k = −j, and Z[N−k] is Z[k].
    let a = z[h];
    out[0] = Complex32::new(a.re, -a.im);
}

/// RTL-SDR bytes (I, Q, I, Q…) into `x`, one sample per pair, centred and scaled
/// to ±1: the one 8-bit conversion ([`IqSlice::to_iq`]).
pub(crate) fn u8_to_iq(u8: &[u8], x: &mut [Complex32]) {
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

    /// The split step gives the 2N-point real FFT, in I/Q order with the band edge zeroed.
    #[test]
    fn real_split_is_the_real_fft() {
        let n = 32;
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut r = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f64 / (1u64 << 24) as f64 - 0.5
        };
        let x: Vec<f64> = (0..2 * n).map(|_| r()).collect();
        let mut z: Vec<Complex32> = x.chunks_exact(2).map(|p| Complex32::new(p[0] as f32, p[1] as f32)).collect();
        FftPlanner::<f32>::new().plan_fft_forward(n).process(&mut z);
        let w: Vec<Complex32> = (0..n / 2).map(|k| Complex32::from_polar(1.0, (-PI * k as f64 / n as f64) as f32)).collect();
        let mut out = vec![Complex32::default(); n];
        real_split(&z, &w, &mut out);
        for k in 0..n {
            let (mut re, mut im) = (0.0, 0.0);
            for (t, v) in x.iter().enumerate() {
                let a = -2.0 * PI * (k * t) as f64 / (2 * n) as f64;
                re += v * a.cos();
                im += v * a.sin();
            }
            let want = if k == 0 { Complex32::default() } else { Complex32::new(re as f32, im as f32) };
            let got = out[(k + n / 2) % n];
            assert!((got - want).norm() < 1e-4, "bin {k}: {got} vs {want}");
        }
    }

    /// Real samples as an Airspy's: a tone `f` above the IF's center at the real rate `fs_real`,
    /// with a DC offset (to 16 bits: an image test needs the floor below a 12-bit ADC's).
    fn real_tone(fs_real: f64, f: f64, amp: f64, dc: f64, n: usize) -> Vec<i16> {
        (0..n).map(|k| (amp * (2.0 * PI * (fs_real / 4.0 + f) * k as f64 / fs_real).cos() + dc).round() as i16).collect()
    }

    /// Real samples fed straight in give the heads [`super::super::real_iq::RealToIq`]'s I/Q gives:
    /// the same level, the same frequency and a continuous phase across blocks; and no image.
    #[test]
    fn real_samples_give_the_heads_iq_gives() {
        use super::super::real_iq::RealToIq;
        let fs = 2_500_000.0;
        // (Inverted: a tone above the IF's center is below the I/Q's.)
        let x = real_tone(2.0 * fs, -312_550.0, 30000.0, 300.0, 2 * 12288 * 24);
        let mut iq = Vec::new();
        RealToIq::new().push(&x, &mut iq);
        let mut a = Channelizer::new(fs, 24_000.0, 0.0);
        let mut b = Channelizer::new(fs, 24_000.0, 0.0);
        let (ha, _, _) = a.add_head(312_500.0, 7000.0, 0.0);
        let (hb, _, _) = b.add_head(312_500.0, 7000.0, 0.0);
        let (image, _, _) = b.add_head(-312_500.0, 7000.0, 0.0);
        let rate = b.output_rate();
        let power = |v: &[Complex32]| v.iter().map(|s| s.norm_sqr() as f64).sum::<f64>();
        let (mut pa, mut na) = (0.0, 0usize);
        let mut i = 0;
        while i < iq.len() {
            let (used, ran) = a.feed(&iq[i..]);
            i += used;
            if ran && a.block > 4 {
                pa += power(a.output(ha).unwrap());
                na += a.output(ha).unwrap().len();
            }
        }
        let (mut pb, mut nb, mut pi, mut last) = (0.0, 0usize, 0.0, None::<Complex32>);
        let want = 2.0 * PI * 50.0 / rate;
        let mut i = 0;
        while i < x.len() {
            let (used, ran) = b.feed(IqSlice::Real16(&x[i..]));
            i += used;
            if ran && b.block > 4 {
                let y = b.output(hb).unwrap();
                pb += power(y);
                nb += y.len();
                pi += power(b.output(image).unwrap());
                // Each step, the block's first included, turns by the 50 Hz offset.
                for s in y {
                    if let Some(p) = last {
                        let step = (s * p.conj()).arg() as f64;
                        assert!((step - want).abs() < 1e-3, "block {}: phase step {step}, want {want}", b.block);
                    }
                    last = Some(*s);
                }
            }
        }
        assert!(b.is_real() && !a.is_real());
        // (RealToIq's I/Q is its filter's look-ahead behind: a block fewer.)
        let level = 10.0 * ((pb / nb as f64) / (pa / na as f64)).log10();
        assert!(level.abs() < 0.02, "real input {level:.3} dB from I/Q");
        let amp = (pb / nb as f64).sqrt();
        assert!((amp - 15000.0 / 32768.0).abs() < 0.002, "level {amp}");
        let image_db = 10.0 * (pi / pb).log10();
        assert!(image_db < -100.0, "image {image_db:.1} dB");
    }

    /// The ADC's DC offset is at the band edge, which is zeroed: no head near it hears it.
    #[test]
    fn real_samples_dc_offset_is_gone() {
        let fs = 2_500_000.0;
        let x = vec![1000i16; 2 * 12288 * 8];
        let mut c = Channelizer::new(fs, 24_000.0, 0.0);
        let (edge, _, _) = c.add_head(fs / 2.0 - 12_500.0, 7000.0, 0.0);
        let mut i = 0;
        let mut p = 0.0f64;
        while i < x.len() {
            let (used, ran) = c.feed(IqSlice::Real16(&x[i..]));
            i += used;
            // (The first block starts from zeros: the samples are a constant from the second on.)
            if ran && c.block > 2 {
                p += c.output(edge).unwrap().iter().map(|s| s.norm_sqr() as f64).sum::<f64>();
            }
        }
        assert!(p < 1e-12, "power {p} at the band edge");
    }

    /// The gap noise from sample `from` on, `n` of it ([`GapFill`]): what `feed_gap` stands for.
    fn gap_noise(c: &Channelizer, from: u64, n: usize) -> Vec<Complex32> {
        let w = &c.gap.as_ref().expect("a gap was fed").w;
        (0..n).map(|i| w[(from as usize + i) % w.len()]).collect()
    }

    fn same(a: &[Complex32], b: &[Complex32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.re.to_bits() == y.re.to_bits() && x.im.to_bits() == y.im.to_bits())
    }

    /// A gap fed as such ([`Channelizer::feed_gap`]) gives, bit for bit, what feeding its noise
    /// does: the same blocks, positions, spectra and pre-roll, and the same heads' output on each
    /// block that runs, wherever the gap starts and ends (mid-block, inside one block, on block
    /// boundaries, shorter than the overlap at a block's end before whole gap blocks, in pieces), for
    /// I/Q and real samples. A whole gap block is skipped instead: no FFT, its heads' output empty,
    /// each head's samples counted ([`Channelizer::head_block`]); and the meters (spectrum, noise
    /// floor, band power) read the latest block real samples went into, not the gap's noise.
    #[test]
    fn a_gap_is_its_noise_fed() {
        for real in [false, true] {
            let fs = 2_400_000.0;
            let mut a = Channelizer::new(fs, 24_000.0, 1.0);
            let mut b = Channelizer::new(fs, 24_000.0, 1.0);
            if real {
                a.take_real();
                b.take_real();
            }
            let (l, p1) = (a.l, a.p - 1);
            let mut heads = Vec::new();
            for (off, cut, rate) in [(150_000.0, 6000.0, 0.0), (-400_000.0, 40_000.0, 100_000.0)] {
                let (ha, _, _) = a.add_wide_head(off, cut, 0.0, rate);
                let (hb, _, _) = b.add_wide_head(off, cut, 0.0, rate);
                heads.push((ha, hb));
            }
            let air = gauss_noise(40 * l, 0.05);
            let mut used_air = 0;
            // (real samples, or a gap in pieces): mid-block to mid-block across blocks, inside one
            // block, block-aligned, shorter than the overlap at a block's end then whole blocks.
            let plan: Vec<(bool, Vec<usize>)> = vec![
                (false, vec![5000]),
                (true, vec![3 * l + 777]),
                (false, vec![2 * l - 777 - 5000]),
                (true, vec![100]),
                (false, vec![l - 100]),
                (true, vec![2 * l]),
                (false, vec![l - p1 / 2]),
                (true, vec![p1 / 2 + 3 * l]),
                (true, vec![1000, 2000, l, 5 * l + 3]),
                (false, vec![2 * l + 11]),
                (true, vec![7 * l]),
            ];
            // What the meters read: (spectrum, noise floor, band power).
            let meters = |c: &Channelizer| {
                let mut f = vec![0.0; 16];
                c.noise_profile(&mut f);
                (c.power_spectrum(64), f, c.band_power(150_000.0, 6000.0).to_bits())
            };
            let (mut skipped, mut aired, mut last_air) = (0u64, false, None);
            for (gap, pieces) in plan {
                for n in pieces {
                    let mut done = 0;
                    while done < n {
                        let (ua, ran_a) = if gap {
                            a.feed_gap(n - done)
                        } else {
                            a.feed(&air[used_air + done..used_air + n])
                        };
                        let from = b.sample_position();
                        let feed: Vec<Complex32> = if gap { gap_noise(&a, from, ua) } else { air[used_air + done..used_air + done + ua].to_vec() };
                        let (ub, ran_b) = b.feed(&feed[..]);
                        aired |= !gap && ua > 0;
                        assert_eq!((ua, ran_a), (ub, ran_b), "real {real}: consumed differently");
                        assert_eq!(a.sample_position(), b.sample_position());
                        if ran_a {
                            assert!(!a.skipped() || gap, "real {real}: a block with samples in it skipped");
                            for (ha, hb) in &heads {
                                let (oa, ob) = (a.output(*ha).unwrap(), b.output(*hb).unwrap());
                                if a.skipped() {
                                    assert!(oa.is_empty() && a.head_block(*ha) == Some(ob.len()), "real {real}: a skipped block's head");
                                } else {
                                    assert!(same(oa, ob), "real {real}: a head's output differs at block {}", a.block);
                                }
                            }
                            skipped += a.skipped() as u64;
                            if std::mem::take(&mut aired) {
                                last_air = Some(meters(&b));
                            }
                            let want = last_air.clone().unwrap_or_else(|| meters(&b));
                            assert_eq!(meters(&a), want, "real {real}: the meters at block {}", a.block);
                        }
                        done += ua;
                    }
                    if !gap {
                        used_air += n;
                    }
                }
            }
            // (Each of the five runs of gap computes its first block or two, where real samples or
            // the overlap meet it; the others are skipped.)
            let saved = b.ffts - a.ffts;
            assert!(saved == skipped && skipped > 10, "real {real}: {saved} FFTs saved, {skipped} blocks skipped");
            let (_, pre_a, start_a) = a.add_head(-150_000.0, 6000.0, 1.0);
            let (_, pre_b, start_b) = b.add_head(-150_000.0, 6000.0, 1.0);
            assert_eq!(start_a, start_b);
            assert!(same(&pre_a, &pre_b), "real {real}: pre-roll differs");
        }
    }

    /// Ten seconds of gap at 2.4 MS/s run an FFT and the heads for its first block alone (the last
    /// before it ended mid-way), not for each of its 1,950 blocks.
    #[test]
    fn a_long_gap_runs_no_ffts() {
        let mut c = Channelizer::new(2_400_000.0, 24_000.0, 1.0);
        c.add_head(100_000.0, 6000.0, 0.0);
        let air = gauss_noise(5000, 0.05);
        c.feed(&air[..]);
        let before = c.ffts;
        let mut left = 24_000_000usize;
        let mut ran = 0;
        while left > 0 {
            let (used, block) = c.feed_gap(left);
            left -= used;
            ran += (block && !c.skipped()) as u64;
        }
        assert!(c.ffts - before <= 2 && ran <= 2, "{} FFTs, heads run {ran} times for a 10 s gap", c.ffts - before);
        assert_eq!(c.sample_position(), 5000 + 24_000_000);
    }
}

#[cfg(test)]
mod speed {
    use super::*;

    /// ns per I/Q sample, from an Airspy's real samples to `heads` channels at 10 MS/s: through
    /// [`super::super::real_iq::RealToIq`] and [`Channelizer::feed`], and straight in through
    /// [`Channelizer::feed`]
    /// (`cargo test --release -p trunk-core channelizer::speed -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn real_input_cost() {
        let fs = 10_000_000.0;
        let x: Vec<i16> = (0..131072).map(|i| ((i * 7919) % 4096 - 2048) as i16 * 16).collect();
        for heads in [1usize, 3, 32] {
            let setup = || {
                let mut c = Channelizer::new(fs, 24_000.0, 0.0);
                for h in 0..heads {
                    c.add_head(-4_000_000.0 + h as f64 * 8_000_000.0 / heads as f64, 7000.0, 0.0);
                }
                c
            };
            let passes = 300;
            let mut c = setup();
            let mut conv = super::super::real_iq::RealToIq::new();
            let mut iq = Vec::new();
            let t = std::time::Instant::now();
            for _ in 0..passes {
                iq.clear();
                conv.push(&x, &mut iq);
                let mut i = 0;
                while i < iq.len() {
                    i += c.feed(&iq[i..]).0;
                }
            }
            let via_iq = t.elapsed().as_nanos() as f64 / (passes * x.len() / 2) as f64;
            let mut c = setup();
            let t = std::time::Instant::now();
            for _ in 0..passes {
                let mut i = 0;
                while i < x.len() {
                    i += c.feed(IqSlice::Real16(&x[i..])).0;
                }
            }
            let real = t.elapsed().as_nanos() as f64 / (passes * x.len() / 2) as f64;
            println!("{heads:>3} heads: RealToIq + feed {via_iq:.2} ns, feed (real) {real:.2} ns per I/Q sample; saved {:.1} % of a core at 10 MS/s", (via_iq - real) * 1.0);
        }
    }
    /// ns per I/Q sample at 61.44 MS/s with 4 channels: a radio's 16-bit samples
    /// ([`Channelizer::feed`]) against a gap ([`Channelizer::feed_gap`])
    /// (`cargo test --release -p trunk-core channelizer::speed -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn gap_cost() {
        let fs = 61_440_000.0;
        let setup = || {
            let mut c = Channelizer::new(fs, 24_000.0, 0.1);
            for h in 0..4 {
                c.add_head(-20_000_000.0 + h as f64 * 10_000_000.0, 7000.0, 0.0);
            }
            c
        };
        let v: Vec<i16> = (0..2 * 1_000_000).map(|i| ((i * 7919) % 4096 - 2048) as i16).collect();
        let secs = 2.0;
        let total = (secs * fs) as usize;
        let mut c = setup();
        let t = std::time::Instant::now();
        let mut done = 0;
        while done < total {
            let k = (total - done).min(v.len() / 2);
            let mut i = 0;
            while i < 2 * k {
                i += c.feed(IqSlice::I16(&v[i..2 * k], crate::dsp::iq16::I16Scale::BITS12)).0;
            }
            done += k;
        }
        let samples = t.elapsed().as_nanos() as f64 / total as f64;
        let mut c = setup();
        c.feed_gap(1);
        let t = std::time::Instant::now();
        let mut left = total;
        while left > 0 {
            left -= c.feed_gap(left).0;
        }
        let gap = t.elapsed().as_nanos() as f64 / total as f64;
        println!("61.44 MS/s, 4 heads: samples {samples:.3} ns, gap {gap:.3} ns per sample: a second of gap costs {:.1} % of a second of samples", 100.0 * gap / samples);
    }
}

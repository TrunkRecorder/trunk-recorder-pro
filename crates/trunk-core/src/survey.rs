//! Finding a P25, SmartNet, trunked DMR or NXDN system with nothing
//! configured: sweep the land-mobile bands for carriers that never key down
//! (a control channel transmits all the time), check each with the P25,
//! SmartNet, DMR and NXDN receivers (a DMR control or rest channel says
//! which kind of trunking its blocks are, an NXDN control channel its RAN,
//! system and site; DMR and NXDN sites aren't monitored further),
//! then sit on the best one and
//! learn the system from its broadcasts — band plan, identity, alternate
//! control channels, neighbouring sites, the voice channels it grants — and
//! the radio's frequency error, from where the control channel is heard
//! versus the frequency it announces for itself.
//!
//! A SmartNet control channel doesn't broadcast its band plan (OBT systems
//! least of all), so the monitor learns it from the air: which carrier comes
//! up when a channel number is granted ([`crate::smartnet::plan`]).
//!
//! ```text
//! scan, per hop:  settle → spectrum: each ~1 kHz cell's 20th-percentile power
//!                 over 0.35 s (a carrier that stays on keeps it high)
//!                 → peaks ≥ 4 dB over the local floor, 3.5–30 kHz wide
//!                 → an [`Identifier`] per peak for 0.9 s
//!                 (frames, CRC-valid TSBKs, NAC, identity) → next hop
//! monitor:        control channel head → receivers → TSBKs → SystemInfo;
//!                 mean phase step of the channel → carrier offset → ppm;
//!                 [gain steps: SNR, TSBK rate, clipping → best gain]
//! ```
//!
//! Kept going ([`Survey::repeating`]) it does neither: a control channel is on the air on any pass, but a
//! conventional channel only when somebody talks, so it goes round the hops till it is stopped, a
//! [`Finder`] at each: what is new is listened to, what is known only counted.
//!
//! The frequency error: a reference off by ε puts every frequency the radio
//! reports at f/(1+ε), so ε = announced / heard − 1 (plus the correction
//! already applied). Base stations are GPS- or rubidium-disciplined, far
//! better than any SDR's crystal.
//!
//! No I/O: the platform tunes the radio when [`Survey::command`] asks,
//! reports the centre it got (and each applied gain) with [`Survey::tuned`],
//! and feeds samples. Samples before that report are the old frequency and
//! are dropped.

use std::collections::{BTreeMap, BTreeSet};

use num_complex::Complex32;

use crate::dsp::c4fm::SYMBOL_RATE;
use crate::dsp::iq_slice::IqSlice;
use crate::dsp::{ChannelWidth, Channelizer, HeadId, NoiseFloor, MIN_CHANNEL_RATE};
use crate::finder::{Finder, Heard, Wants};
use crate::identify::{same_signal, Decode, FreqEst, Hearing, Identifier, Kind, Receivers, Signal, SnIdentity, SnRx, CUTOFF_HZ};
use crate::p25::diversity::{Bank, BankConfig, Group};
use crate::trunk::engine::{SourceConfig, Tuning};
use crate::trunk::identity::Identity;
use trunk_recorder_plugin::SystemKind;
use crate::smartnet::plan::{self, PlanConfig, PlanFinder};
use crate::smartnet::{self as sn, Word};
use crate::trunk::{AdjacentSite, Message, MessageType, Neighbours};

/// Fraction of a hop's bandwidth searched (the edges are anti-alias roll-off).
pub const USABLE: f64 = 0.85;
const SPECTRUM_S: f64 = 0.35;
const DECODE_S: f64 = 0.9;
const MAX_PROBES: usize = 16;
const DETECT_DB: f64 = 4.0;
const MIN_WIDTH_HZ: f64 = 3500.0;
const MAX_WIDTH_HZ: f64 = 30_000.0;
/// Seconds of carrier averaging before the offset counts.
const PPM_MIN_S: f64 = 1.0;

/// A land-mobile band where P25 systems live (base-station transmit side).
#[derive(Clone, Copy, Debug)]
pub struct Band {
    pub id: &'static str,
    pub label: &'static str,
    pub lo_hz: f64,
    pub hi_hz: f64,
    /// Scanned unless the user chooses otherwise.
    pub default_on: bool,
}

/// In the order they are scanned (where most P25 systems are, first).
pub const BANDS: &[Band] = &[
    Band { id: "800", label: "800 MHz", lo_hz: 851.0e6, hi_hz: 869.0e6, default_on: true },
    Band { id: "700", label: "700 MHz", lo_hz: 769.0e6, hi_hz: 775.0e6, default_on: true },
    Band { id: "900", label: "900 MHz", lo_hz: 935.0e6, hi_hz: 941.0e6, default_on: true },
    Band { id: "uhf", label: "UHF", lo_hz: 450.0e6, hi_hz: 470.0e6, default_on: true },
    Band { id: "vhf", label: "VHF", lo_hz: 136.0e6, hi_hz: 174.0e6, default_on: true },
    Band { id: "uhf-fed", label: "UHF federal", lo_hz: 380.0e6, hi_hz: 420.0e6, default_on: false },
    // Between UHF federal and UHF: amateur in the US, but trunked DMR and
    // others elsewhere (Russia, much of Europe and Asia).
    Band { id: "uhf-420", label: "UHF 420–450", lo_hz: 420.0e6, hi_hz: 450.0e6, default_on: false },
    // Business / industrial (where DMR systems mostly are): inside UHF and VHF,
    // listed on their own for a scan of just them. Overlaps are scanned once.
    Band { id: "biz-uhf", label: "Business UHF", lo_hz: 451.0e6, hi_hz: 470.0e6, default_on: false },
    Band { id: "biz-vhf", label: "Business VHF", lo_hz: 150.8e6, hi_hz: 174.0e6, default_on: false },
    Band { id: "t-band", label: "T-band", lo_hz: 470.0e6, hi_hz: 512.0e6, default_on: false },
];

/// A range of frequencies, Hz, as one is asked for: `{ loHz, hiHz }`.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HzRange {
    pub lo_hz: f64,
    pub hi_hz: f64,
}

impl HzRange {
    /// It, if it is one: both ends above 0, the low end below the high.
    pub fn checked(self) -> Option<HzRange> {
        (self.lo_hz.is_finite() && self.hi_hz.is_finite() && self.lo_hz > 0.0 && self.hi_hz > self.lo_hz).then_some(self)
    }
}

/// A stretch of spectrum to scan, Hz: one of [`BANDS`] (`band` its id), or a
/// range of one's own (`band` None). As the interface has it: `{ id, loHz, hiHz }`.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRange {
    #[serde(rename = "id")]
    pub band: Option<&'static str>,
    pub lo_hz: f64,
    pub hi_hz: f64,
}

impl ScanRange {
    /// Band `id` of [`BANDS`]; None if there's no such band.
    pub fn band(id: &str) -> Option<ScanRange> {
        BANDS.iter().find(|b| b.id == id).map(ScanRange::from)
    }
    /// A range of one's own; None unless it is one ([`HzRange::checked`]).
    pub fn own(r: HzRange) -> Option<ScanRange> {
        r.checked().map(|r| ScanRange { band: None, lo_hz: r.lo_hz, hi_hz: r.hi_hz })
    }
}

impl From<&Band> for ScanRange {
    fn from(b: &Band) -> ScanRange {
        ScanRange { band: Some(b.id), lo_hz: b.lo_hz, hi_hz: b.hi_hz }
    }
}

/// The band `hz` is in (or within 1 MHz of), if any.
fn band_of(hz: f64) -> Option<ScanRange> {
    BANDS.iter().find(|b| hz >= b.lo_hz - 1e6 && hz <= b.hi_hz + 1e6).map(ScanRange::from)
}

#[derive(Clone, Debug)]
pub struct SurveyConfig {
    pub rate_hz: f64,
    /// What to scan, in order: where two overlap, the later one scans only
    /// what the earlier ones leave.
    pub ranges: Vec<ScanRange>,
    /// A source that can't be tuned (a capture file): one look at this centre.
    pub fixed_center_hz: Option<f64>,
    /// What the radio can tune.
    pub tune_range_hz: (f64, f64),
    /// The correction the radio already applies, ppm.
    pub ppm: f64,
    /// Gains (dB) to step through while monitoring; empty = leave the gain alone.
    pub gains: Vec<f32>,
    /// Air discarded after each retune (PLL settling, queued samples).
    pub settle_s: f64,
    /// The receivers the monitored control channel runs.
    pub bank: BankConfig,
    /// Frequencies to look for (Hz, as licensed or listed): the scan covers
    /// these instead of the bands, and probes each, whether or not a carrier
    /// stands out there.
    pub targets: Vec<f64>,
    /// How long each hop's signals are probed, s.
    pub probe_s: f64,
    /// A hop is over after this long, s, once a control channel (of any kind of system) decodes on one of the
    /// frequencies looked for: what was looked for is found. The other carriers near them are listened to for no longer
    /// than this either way. None: every one is listened to for all of `probe_s`.
    pub found_s: Option<f64>,
    /// The receivers a probe runs (a system of a known kind: its own).
    pub receivers: Receivers,
    /// CPU cores a hop's probes may be shared out over (1: this thread
    /// only). A wide radio's hop holds dozens of them.
    pub threads: usize,
}

impl Default for SurveyConfig {
    fn default() -> Self {
        SurveyConfig {
            rate_hz: 2_400_000.0,
            ranges: BANDS.iter().filter(|b| b.default_on).map(ScanRange::from).collect(),
            fixed_center_hz: None,
            tune_range_hz: (24e6, 1766e6),
            ppm: 0.0,
            gains: vec![],
            settle_s: 0.05,
            bank: BankConfig::default(),
            targets: Vec::new(),
            probe_s: DECODE_S,
            found_s: None,
            receivers: Receivers::ALL,
            threads: 1,
        }
    }
}

/// What the survey asks of the radio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// Tune the centre (Hz), then call [`Survey::tuned`].
    Tune(f64),
    /// Set the gain (dB), then call [`Survey::tuned`].
    Gain(f32),
}

/// A signal the scan found.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// What it is, and where.
    pub signal: Signal,
    /// The band or range of the hop it was heard in (none: a frequency looked for outside every band).
    pub band: Option<ScanRange>,
    /// Its power over the noise, the noise taken off ([`NoiseFloor::snr`]).
    pub snr_db: f64,
    pub width_hz: f64,
    /// The frequency looked for it was probed for ([`SurveyConfig::targets`]), if one.
    pub target: Option<f64>,
    /// A target's carrier: the share of the time it was up.
    pub up: Option<f64>,
}

impl Candidate {
    fn hearing(&self) -> Hearing {
        self.signal.hearing(self.snr_db)
    }

    /// A control channel, of any kind of system, on a frequency looked for.
    fn sought(&self) -> bool {
        self.target.is_some() && self.signal.kind.control()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceChannel {
    pub freq_hz: u64,
    pub grants: u32,
    pub tdma: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GainState {
    /// Not asked for (no gains configured).
    #[default]
    Off,
    /// Waiting for the control channel to be decoding well.
    Waiting,
    Running,
    Done,
}

#[derive(Clone, Copy, Debug)]
pub struct GainStep {
    pub gain_db: f32,
    pub snr_db: f64,
    /// CRC-valid share of the TSBKs in the window.
    pub ok_ratio: f64,
    /// Share of samples at the ADC's rails.
    pub clipped: f64,
}

#[derive(Clone, Debug, Default)]
pub struct GainReport {
    pub state: GainState,
    pub steps: Vec<GainStep>,
    pub best_db: Option<f32>,
}

/// What the monitored control channel has told us.
#[derive(Clone, Debug, Default)]
pub struct SystemInfo {
    /// Where the channel is heard (head centre + measured residual), radio's frame.
    pub heard_hz: f64,
    pub identity: Identity,
    /// The frequency the channel announces for itself (RFSS / network status).
    pub advertised_hz: Option<u64>,
    /// Secondary (alternate) control channels of this site.
    pub secondary: Vec<u64>,
    pub adjacent: Vec<AdjacentSite>,
    /// Voice channels seen in grants, by frequency.
    pub voice: Vec<VoiceChannel>,
    /// Band plan entries (IDEN_UP*) heard, and the plan as text.
    pub idens: usize,
    pub bandplan: String,
    pub good: u64,
    pub bad: u64,
    /// Seconds of air the decoded messages account for (P25; of `elapsed_s`).
    pub air_s: f64,
    pub modulation: &'static str,
    pub snr_db: Option<f64>,
    /// Heard − advertised, Hz.
    pub offset_hz: Option<f64>,
    /// The total correction to set (already applied + measured), ppm.
    pub ppm: Option<f64>,
    pub gain: GainReport,
    pub elapsed_s: f64,
    /// SmartNet (when its decoder is the one getting through): what the OSWs
    /// named and the band plan learned from them.
    pub smartnet: Option<SmartnetSurvey>,
}

impl SystemInfo {
    /// The kind of system the monitored control channel is: what its neighbours' addresses and the sites
    /// added from it are.
    pub fn kind(&self) -> SystemKind {
        if self.smartnet.is_some() { SystemKind::Smartnet } else { SystemKind::P25 }
    }
}

/// What a SmartNet control channel has shown the monitor.
#[derive(Clone, Debug, Default)]
pub struct SmartnetSurvey {
    /// The number this control channel broadcasts for itself.
    pub cc_chan: Option<u16>,
    /// Alternate control channels it names.
    pub alt_chans: Vec<u16>,
    /// Channel numbers granted.
    pub channels: Vec<u16>,
    /// Channels whose carrier was found (radio frame).
    pub points: Vec<plan::Point>,
    pub fit: Option<plan::Fit>,
    /// The band plan, once two channels (the control channel counts) agree.
    pub plan: Option<PlanConfig>,
}

impl SystemInfo {
    /// Enough to record: band plan, where the channel really is, the correction.
    pub fn ready(&self) -> bool {
        (self.idens > 0 || self.smartnet.as_ref().is_some_and(|s| s.plan.is_some())) && self.advertised_hz.is_some() && self.ppm.is_some() && !matches!(self.gain.state, GainState::Running | GainState::Waiting)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Scanning,
    Monitoring,
    Done,
}

/// The cells [`find_peaks`] takes a spectrum of `chz` in: ~1 kHz or wider (a power of two dividing the FFT).
pub fn spectrum_cells(chz: &Channelizer) -> usize {
    let mut cells = chz.fft_size();
    while cells > 16 && chz.fs() / (cells as f64) < 900.0 {
        cells /= 2;
    }
    cells
}

/// A narrowband signal in a hop's spectrum.
#[derive(Clone, Copy, Debug)]
pub struct Peak {
    /// Power-weighted centre, Hz from the hop centre.
    pub offset_hz: f64,
    pub snr_db: f64,
    pub width_hz: f64,
    /// Continuity: mean 20th-percentile power over the local floor (linear).
    pub score: f64,
}

/// The lower quartile of the `w` values either side of each of `v` and itself (at least 1e-30). The window is kept
/// sorted as it slides: one value goes and one comes.
fn lower_quartiles(v: &[f64], w: usize) -> Vec<f64> {
    let mut win: Vec<f64> = v[..w.min(v.len())].to_vec();
    win.sort_unstable_by(f64::total_cmp);
    let at = |win: &[f64], x: f64| win.partition_point(|y| y.total_cmp(&x).is_lt());
    (0..v.len())
        .map(|c| {
            if c > w {
                win.remove(at(&win, v[c - w - 1]));
            }
            if let Some(&x) = v.get(c + w) {
                win.insert(at(&win, x), x);
            }
            win[win.len() / 4].max(1e-30)
        })
        .collect()
}

/// The narrowband carriers that stayed on through `rows` (spectra from
/// [`Channelizer::cell_powers`], `cells` each, oldest first), strongest first,
/// within ±`max_offset_hz` of the centre, `most` of them.
pub fn find_peaks(rows: &[f32], cells: usize, fs: f64, fft_n: usize, max_offset_hz: f64, most: usize) -> Vec<Peak> {
    let kept = rows.len() / cells.max(1);
    if kept == 0 || cells < 16 {
        return vec![];
    }
    let cell_hz = fs / cells as f64;
    let bin_hz = fs / fft_n as f64;
    let off = |c: usize| (c as f64 + 0.5) * cell_hz - fs / 2.0 - bin_hz / 2.0;
    let (mut p20, mut mean) = (vec![0f64; cells], vec![0f64; cells]);
    let mut col = vec![0f32; kept];
    for c in 0..cells {
        for (k, v) in col.iter_mut().enumerate() {
            *v = rows[k * cells + c];
        }
        mean[c] = col.iter().map(|&v| v as f64).sum::<f64>() / kept as f64;
        p20[c] = *col.select_nth_unstable_by(kept / 5, f32::total_cmp).1 as f64;
    }
    // The radio's DC offset sits in the cells either side of 0 Hz.
    let d = cells / 2;
    for v in [&mut p20, &mut mean] {
        let fill = (v[d - 2] + v[d + 1]) / 2.0;
        v[d - 1] = fill;
        v[d] = fill;
    }
    // Local floor: the lower quartile of ±80 kHz (follows the passband shape).
    let w = ((80_000.0 / cell_hz).round() as usize).max(8);
    let (f20, fmean) = (lower_quartiles(&p20, w), lower_quartiles(&mean, w));
    let r: Vec<f64> = (0..cells).map(|c| p20[c] / f20[c]).collect();
    let k = ((3500.0 / cell_hz).round() as usize).max(1);
    let s: Vec<f64> = (0..cells)
        .map(|c| {
            let (a, b) = (c.saturating_sub(k), (c + k + 1).min(cells));
            r[a..b].iter().sum::<f64>() / (b - a) as f64
        })
        .collect();
    let thr = 10f64.powf(DETECT_DB / 10.0);
    let sup = (9000.0 / cell_hz).ceil() as usize;
    let h = ((6000.0 / cell_hz).round() as usize).max(1);
    let mut taken = vec![false; cells];
    let mut peaks = Vec::new();
    while peaks.len() < most {
        let Some(c) = (0..cells).filter(|&c| !taken[c] && off(c).abs() <= max_offset_hz).max_by(|&a, &b| s[a].total_cmp(&s[b])) else { break };
        if s[c] < thr {
            break;
        }
        // The strongest cell near the smoothed maximum, and the run of cells
        // around it within 20 dB of it and ≥ 2 dB over the floor (a strong
        // signal's skirts and a spur's leakage don't count as width).
        let m = (c.saturating_sub(k)..(c + k + 1).min(cells)).max_by(|&a, &b| r[a].total_cmp(&r[b])).unwrap_or(c);
        let edge = (r[m] / 100.0).max(10f64.powf(0.2));
        let (mut lo, mut hi) = (m, m);
        while lo > 0 && r[lo - 1] >= edge {
            lo -= 1;
        }
        while hi + 1 < cells && r[hi + 1] >= edge {
            hi += 1;
        }
        for t in taken.iter_mut().take((hi.max(c + sup) + 1).min(cells)).skip(lo.min(c.saturating_sub(sup))) {
            *t = true;
        }
        let width = (hi - lo + 1) as f64 * cell_hz;
        if !(MIN_WIDTH_HZ..=MAX_WIDTH_HZ).contains(&width) {
            continue;
        }
        let (mut sw, mut swf, mut noise) = (0.0, 0.0, 0.0);
        for i in m.saturating_sub(h)..(m + h + 1).min(cells) {
            let e = (mean[i] - fmean[i]).max(0.0);
            sw += e;
            swf += e * off(i);
            noise += fmean[i];
        }
        let offset_hz = if sw > 0.0 { swf / sw } else { off(m) };
        let snr_db = 10.0 * (sw / noise.max(1e-30)).max(1e-3).log10();
        peaks.push(Peak { offset_hz, snr_db, width_hz: width, score: s[c] });
    }
    peaks
}

/// A carrier being identified: one that stood out in the hop's spectrum, or a frequency looked for.
struct Probe {
    peak: Peak,
    rx: Identifier,
    /// The frequency looked for that it probes ([`SurveyConfig::targets`]), if one.
    target: Option<f64>,
    /// A target's carrier meter: half its width, where that may fill a slice of the noise floor; the looks it was
    /// up; and its strongest over the noise (dB).
    wide: Option<f64>,
    up: u64,
    looks: u64,
    peak_db: f64,
}

impl Probe {
    /// What it found, on `chz`.
    fn candidate(&self, band: Option<ScanRange>) -> Candidate {
        // A target's level: where a peak stood out, the peak's; else what the meter saw.
        let snr_db = if self.peak.width_hz > 0.0 || self.looks == 0 { self.peak.snr_db } else { self.peak_db.max(0.0) };
        Candidate { signal: self.rx.signal(), band, snr_db, width_hz: self.peak.width_hz, target: self.target, up: (self.looks > 0).then(|| self.up as f64 / self.looks as f64) }
    }
}

/// One hop of the scan: the spectrum, then a probe on each carrier that
/// stands out and each frequency looked for. The probes may be shared out
/// over several cores ([`SurveyConfig::threads`]), each share on its own
/// channelizer fed the same samples.
struct HopScan {
    center: f64,
    band: Option<ScanRange>,
    /// The first share's channelizer makes the spectrum.
    parts: Vec<ProbePart>,
    row: Vec<f32>,
    rows: Vec<f32>,
    blocks: u64,
    stride: u64,
    spectrum_blocks: u64,
    decode_blocks: u64,
    /// Blocks after which it's over once a control channel looked for decodes ([`SurveyConfig::found_s`]).
    found_blocks: Option<u64>,
    decoding: bool,
    targets: Vec<f64>,
    runs: Receivers,
    threads: usize,
    /// Samples waiting to be handed to the shares together (with more than one).
    held: Vec<Complex32>,
    batch: usize,
}

/// Some of a hop's probes, on a channelizer of their own.
struct ProbePart {
    chz: Channelizer,
    probes: Vec<Probe>,
    blocks: u64,
    /// Blocks between looks at the targets' carriers (~20 ms).
    meter_stride: u64,
    noise: NoiseFloor,
}

/// A target's carrier is up at this over the noise, dB, within ± this, Hz ([`NoiseFloor::snr`]). More of both than the
/// finder asks of one it follows ([`crate::finder`]): each look is one block, not an average, and nobody has seen where
/// the carrier is, only where it should be, which a radio's error moves it from.
const UP_DB: f64 = 4.8;
const METER_HALF_HZ: f64 = 5_000.0;

impl ProbePart {
    fn new(chz: Channelizer) -> Self {
        let meter_stride = ((0.02 / chz.block_seconds()).round() as u64).max(1);
        let noise = NoiseFloor::new(false, chz.fs());
        ProbePart { chz, probes: Vec::new(), blocks: 0, meter_stride, noise }
    }

    /// Samples through the probes, until `until` blocks have run (the rest dropped).
    /// The carriers not looked for: until `others` have.
    fn push(&mut self, mut iq: &[Complex32], until: u64, others: u64) {
        while !iq.is_empty() && self.blocks < until {
            let (used, ran) = self.chz.feed(iq);
            iq = &iq[used..];
            if ran {
                self.blocks += 1;
                self.on_block(until, others);
            }
        }
    }

    fn add(&mut self, center: f64, peak: Peak, runs: Receivers, target: Option<f64>) {
        // (A frequency looked for with no peak on it has no width.)
        let width = (peak.width_hz > 0.0).then_some(peak.width_hz);
        let rx = Identifier::new(&mut self.chz, center, peak.offset_hz, width, runs, 0.0);
        // (Nothing seen there yet: as wide as what it is probed for.)
        let shape = width.map_or(if runs.tetra { crate::tetra::WIDTH } else { ChannelWidth::narrow(CUTOFF_HZ) }, |w| ChannelWidth::narrow(w / 2.0));
        self.probes.push(Probe { peak, rx, target, wide: shape.wide(), up: 0, looks: 0, peak_db: f64::NEG_INFINITY });
    }

    fn on_block(&mut self, until: u64, others: u64) {
        for p in &mut self.probes {
            let end = if p.target.is_some() { until } else { others.min(until) };
            if self.blocks > end {
                continue;
            }
            p.rx.feed(&self.chz, self.blocks == end);
            if self.blocks == end && end < until {
                for h in p.rx.heads() {
                    self.chz.remove_head(h);
                }
            }
        }
        if !self.blocks.is_multiple_of(self.meter_stride) || !self.probes.iter().any(|p| p.target.is_some()) {
            return;
        }
        self.noise.take(&self.chz);
        for p in self.probes.iter_mut().filter(|p| p.target.is_some()) {
            let db = self.noise.snr(&self.chz, p.peak.offset_hz, METER_HALF_HZ, p.wide).map_or(f64::NEG_INFINITY, |r| 10.0 * r.log10());
            p.looks += 1;
            p.up += (db >= UP_DB) as u64;
            p.peak_db = p.peak_db.max(db);
        }
    }
}

impl HopScan {
    fn new(center: f64, band: Option<ScanRange>, cfg: &SurveyConfig, targets: Vec<f64>) -> Self {
        let rate = cfg.rate_hz;
        let chz = Channelizer::new(rate, MIN_CHANNEL_RATE, 0.01);
        let cells = spectrum_cells(&chz);
        let bs = chz.block_seconds();
        HopScan {
            center,
            band,
            row: vec![0.0; cells],
            rows: Vec::new(),
            blocks: 0,
            // At most ~100 spectra: one per ≥ 3.5 ms of air.
            stride: ((0.0035 / bs).ceil() as u64).max(1),
            spectrum_blocks: (SPECTRUM_S / bs).ceil() as u64,
            decode_blocks: (cfg.probe_s / bs).ceil().max(1.0) as u64,
            found_blocks: cfg.found_s.map(|s| (s / bs).ceil().max(1.0) as u64),
            decoding: false,
            targets,
            runs: cfg.receivers,
            threads: cfg.threads.max(1),
            held: Vec::new(),
            // Handed over every 50 ms of samples: starting the threads is nothing beside that.
            batch: ((rate * 0.05) as usize).max(4096),
            parts: vec![ProbePart::new(chz)],
        }
    }

    /// Samples of the hop; its findings once it is over (the rest of `iq` dropped).
    fn push(&mut self, mut iq: &[Complex32]) -> Option<Vec<Candidate>> {
        if !self.decoding {
            while !iq.is_empty() {
                let chz = &mut self.parts[0].chz;
                let (used, ran) = chz.feed(iq);
                iq = &iq[used..];
                if !ran {
                    continue;
                }
                self.blocks += 1;
                if self.blocks.is_multiple_of(self.stride) {
                    chz.cell_powers(&mut self.row);
                    self.rows.extend_from_slice(&self.row);
                }
                if self.blocks >= self.spectrum_blocks {
                    if !self.start_probes() {
                        return Some(vec![]);
                    }
                    break;
                }
            }
            if !self.decoding {
                return None;
            }
        }
        let until = self.decode_blocks;
        let others = self.found_blocks.unwrap_or(until);
        if self.parts.len() == 1 {
            self.parts[0].push(iq, until, others);
        } else {
            self.held.extend_from_slice(iq);
            if self.held.len() >= self.batch {
                let held = std::mem::take(&mut self.held);
                std::thread::scope(|s| {
                    for p in self.parts.iter_mut() {
                        let h = &held;
                        s.spawn(move || p.push(h, until, others));
                    }
                });
                self.held = held;
                self.held.clear();
            }
        }
        if self.parts.iter().any(|p| p.blocks < until) && !self.found_early() {
            return None;
        }
        let mut found: Vec<Candidate> = self.parts.iter().flat_map(|p| p.probes.iter().map(|x| x.candidate(self.band))).collect();
        found.sort_by(|a, b| a.signal.freq_hz.total_cmp(&b.signal.freq_hz));
        Some(found)
    }

    /// Whether what was looked for is found already, so the hop needn't be listened to any longer.
    fn found_early(&self) -> bool {
        self.found_blocks.is_some_and(|n| self.parts.iter().all(|p| p.blocks >= n) && self.parts.iter().flat_map(|p| &p.probes).any(|p| p.target.is_some() && p.rx.signal().kind.control()))
    }

    /// After the spectrum: a probe on each carrier and each target, shared
    /// out; false when there is nothing to probe.
    fn start_probes(&mut self) -> bool {
        let fs = self.parts[0].chz.fs();
        let mut peaks: Vec<(Peak, Option<f64>)> = find_peaks(&self.rows, self.row.len(), fs, self.parts[0].chz.fft_size(), fs / 2.0 * USABLE, MAX_PROBES).into_iter().map(|p| (p, None)).collect();
        // Each target is the carrier standing out there, else gets a probe of its own.
        for &t in &self.targets {
            let off = t - self.center;
            match peaks.iter_mut().filter(|(p, x)| x.is_none() && same_signal(p.offset_hz, off)).min_by(|a, b| (a.0.offset_hz - off).abs().total_cmp(&(b.0.offset_hz - off).abs())) {
                Some(x) => x.1 = Some(t),
                None => peaks.push((Peak { offset_hz: off, snr_db: 0.0, width_hz: 0.0, score: 0.0 }, Some(t))),
            }
        }
        if peaks.is_empty() {
            return false;
        }
        let n = self.threads.clamp(1, peaks.len());
        let per = peaks.len().div_ceil(n);
        let rate = self.parts[0].chz.fs();
        for (k, share) in peaks.chunks(per).enumerate() {
            if k > 0 {
                self.parts.push(ProbePart::new(Channelizer::new(rate, MIN_CHANNEL_RATE, 0.01)));
            }
            let part = &mut self.parts[k];
            for &(p, target) in share {
                part.add(self.center, p, self.runs, target);
            }
        }
        self.decoding = true;
        true
    }

    fn spectrum(&self, bins: usize) -> Vec<f32> {
        self.parts[0].chz.power_spectrum(bins)
    }
}

/// Signals a hop of a repeating scan listens to at once: the radio has nothing else to do.
const LISTENS: usize = 6;
/// A repeating scan stays this long at a hop at most, s, whatever is still to be listened to: the next pass's.
const STAY_S: f64 = 10.0;

/// One hop of a scan kept going.
struct HopFind {
    chz: Channelizer,
    finder: Finder,
    /// The radio, as it is tuned: the finder's to know what it reaches.
    radio: SourceConfig,
    left: u64,
}

impl HopFind {
    fn new(center_hz: f64, rate_hz: f64, wants: Wants) -> Self {
        let chz = Channelizer::new(rate_hz, MIN_CHANNEL_RATE, 1.0);
        let finder = Finder::new(&chz, wants, LISTENS);
        let left = (STAY_S / chz.block_seconds()).ceil() as u64;
        HopFind { chz, finder, radio: SourceConfig { center_hz, rate_hz, guard_hz: rate_hz * (1.0 - USABLE) / 2.0, ..Default::default() }, left }
    }

    fn tuning(&self) -> Tuning {
        Tuning { center_hz: self.radio.center_hz, ppm: 0.0 }
    }

    /// Samples of the hop: how many were taken, and whether there is no more to be had there.
    fn push(&mut self, iq: &[Complex32]) -> (usize, bool) {
        let (used, ran) = self.chz.feed(iq);
        if ran {
            let tuning = self.tuning();
            self.finder.on_block(&mut self.chz, tuning, std::slice::from_ref(&self.radio));
            self.left = self.left.saturating_sub(1);
        }
        (used, ran && (self.left == 0 || self.finder.settled()))
    }
}

enum GainPhase {
    Waiting,
    /// Asked for step `i`; waiting for the radio to confirm.
    Applying { i: usize, since: u64 },
    Settling { i: usize, until: u64 },
    Measuring { i: usize, until: u64, snr: f64, n: u32, good: u64, bad: u64, clip: (u64, u64) },
    Final,
}

/// The monitor's SmartNet side: OSWs decoded with the plan unknown
/// (channel numbers for frequencies), and the plan being learned.
struct SnMonitor {
    rx: SnRx,
    id: SnIdentity,
    finder: PlanFinder,
    row: Vec<f32>,
    cc_votes: BTreeMap<u16, u32>,
    alt: BTreeSet<u16>,
    grants: BTreeMap<u16, u32>,
    info: SmartnetSurvey,
    next_fit: u64,
}

impl SnMonitor {
    fn new(chz: &Channelizer, center: f64) -> Self {
        let cells = spectrum_cells(chz);
        SnMonitor {
            rx: SnRx::new(chz.output_rate()),
            id: SnIdentity::default(),
            finder: PlanFinder::new(center, chz.fs(), cells, chz.fs() / 2.0 * USABLE),
            row: vec![0.0; cells],
            cc_votes: BTreeMap::new(),
            alt: BTreeSet::new(),
            grants: BTreeMap::new(),
            info: SmartnetSurvey::default(),
            next_fit: 0,
        }
    }

    fn osw(&mut self, o: sn::Osw, bit: u64, t: f64) {
        // This channel's own number, and its alternates.
        if let Some(chan) = o.this_channel() {
            *self.cc_votes.entry(chan).or_default() += 1;
        } else if !o.grp && o.addr & 0xff00 == 0x1f00 && o.cmd < 0x2f8 {
            *self.cc_votes.entry(o.cmd).or_default() += 1;
        } else if o.cmd == 0x30b && !o.grp && o.addr & 0xfc00 == 0x6000 {
            self.alt.insert(o.addr & 0x3ff);
        }
        for m in self.id.osw(o, bit, t) {
            if matches!(m.kind, MessageType::Grant | MessageType::Update) {
                let c = m.freq_hz as u16;
                self.finder.heard(c, m.time_s);
                *self.grants.entry(c).or_default() += 1;
            }
        }
    }

    /// One spectrum, scaled to the band's `noise` in the same block, so gain steps don't count as carriers.
    fn spectrum(&mut self, chz: &Channelizer, noise: &NoiseFloor, t: f64) {
        chz.cell_powers(&mut self.row);
        let floor = noise.typical().max(1e-20) as f32;
        self.row.iter_mut().for_each(|v| *v /= floor);
        self.finder.spectrum(&self.row, t);
    }

    /// Fit the plan through what's been seen, the control channel heard at `heard_hz`.
    fn fit(&mut self, heard_hz: f64) {
        let cc = self.cc_votes.iter().max_by_key(|&(_, &n)| n).map(|(&c, _)| c);
        let i = &mut self.info;
        i.cc_chan = cc;
        i.alt_chans = self.alt.iter().copied().filter(|&c| Some(c) != cc).collect();
        i.channels = self.finder.channels();
        i.points = self.finder.points();
        i.fit = plan::fit(&i.points, cc.map(|c| (c, heard_hz)));
        // Only the points on the line: an OBT inbound channel is granted with
        // its outbound one, so it "finds" the outbound carrier, off the line.
        let mut chans: Vec<u16> = match i.fit {
            Some(f) => i.points.iter().filter(|p| (p.hz - f.hz(p.chan)).abs() <= (f.spacing_hz / 4.0).min(3000.0) + 1.0).map(|p| p.chan).collect(),
            None => vec![],
        };
        chans.extend(cc);
        i.plan = i.fit.map(|f| plan::plan_for(&f, cc, &chans));
    }
}

/// The monitored control channel.
struct Monitor {
    chz: Channelizer,
    center: f64,
    head: HeadId,
    head_hz: f64,
    bank: Bank,
    dec: Decode,
    est: FreqEst,
    est_from: u64,
    blocks: u64,
    recenters: u32,
    noise: NoiseFloor,
    snr: Option<f64>,
    secondary: BTreeSet<u64>,
    adjacent: Neighbours,
    voice: BTreeMap<u64, VoiceChannel>,
    info: SystemInfo,
    gains: Vec<f32>,
    gain: GainPhase,
    pending: Option<Command>,
    groups: Vec<Group>,
    msgs: Vec<Message>,
    ppm_applied: f64,
    sn: SnMonitor,
    /// Its P25 receivers' settings (a re-centre starts them afresh).
    bank_cfg: BankConfig,
}

impl Monitor {
    fn new(center: f64, freq: f64, cfg: &SurveyConfig) -> Self {
        let mut chz = Channelizer::new(cfg.rate_hz, MIN_CHANNEL_RATE, 0.01);
        let (head, _, _) = chz.add_head(freq - center, CUTOFF_HZ, 0.0);
        let rate = chz.output_rate();
        let sn = SnMonitor::new(&chz, center);
        let mut info = SystemInfo { heard_hz: freq, ..Default::default() };
        info.gain.state = if cfg.gains.is_empty() { GainState::Off } else { GainState::Waiting };
        Monitor {
            chz,
            center,
            head,
            head_hz: freq,
            bank: Bank::new(rate, cfg.bank),
            bank_cfg: cfg.bank,
            dec: Decode::default(),
            est: FreqEst::default(),
            est_from: 2,
            blocks: 0,
            recenters: 0,
            noise: NoiseFloor::new(false, cfg.rate_hz),
            snr: None,
            secondary: BTreeSet::new(),
            adjacent: Neighbours::default(),
            voice: BTreeMap::new(),
            info,
            gains: cfg.gains.clone(),
            gain: GainPhase::Waiting,
            pending: None,
            groups: Vec::new(),
            msgs: Vec::new(),
            ppm_applied: cfg.ppm,
            sn,
        }
    }

    /// SmartNet is what this channel is (its OSWs outnumber P25 TSBKs).
    fn is_smartnet(&self) -> bool {
        self.sn.rx.framer.good > self.dec.good
    }

    /// Good / bad control messages of whichever protocol it is.
    fn counts(&self) -> (u64, u64) {
        if self.is_smartnet() {
            (self.sn.rx.framer.good, self.sn.rx.framer.bad)
        } else {
            (self.dec.good, self.dec.bad)
        }
    }

    fn seconds(&self, blocks: u64) -> f64 {
        blocks as f64 * self.chz.block_seconds()
    }
    fn blocks_for(&self, s: f64) -> u64 {
        (s / self.chz.block_seconds()).ceil() as u64
    }

    /// The radio applied a gain step.
    fn gain_applied(&mut self) {
        if let GainPhase::Applying { i, .. } = self.gain {
            self.gain = GainPhase::Settling { i, until: self.blocks + self.blocks_for(0.3) };
        }
    }

    fn on_block(&mut self, clip: (u64, u64), flush: bool) {
        self.blocks += 1;
        let rate = self.chz.output_rate();
        let iq = self.chz.output(self.head).unwrap_or(&[]);
        if self.blocks >= self.est_from {
            self.est.push(iq);
        }
        let t = self.seconds(self.blocks);
        let mut outs = Vec::new();
        self.sn.rx.push(iq, |o, _| outs.push(o));
        for o in outs {
            match o {
                Word::Osw(o, bit) => self.sn.osw(o, bit, t),
                Word::Bad(_) => self.sn.id.bad(t),
            }
        }
        self.groups.clear();
        self.bank.push(iq, &mut self.groups);
        if flush {
            self.bank.flush(&mut self.groups);
        }
        for g in std::mem::take(&mut self.groups) {
            self.msgs.clear();
            self.dec.group(&g, t, &mut self.msgs);
            for m in std::mem::take(&mut self.msgs) {
                self.message(&m);
            }
        }
        // (The band plan's spectra: only once it's known to be SmartNet.)
        let learning = self.sn.rx.framer.good > 0;
        if self.blocks % if learning { 2 } else { 4 } == 0 {
            self.noise.take(&self.chz);
        }
        if self.blocks % 4 == 0 {
            if let Some(r) = self.noise.snr(&self.chz, self.head_hz - self.center, METER_HALF_HZ, None) {
                self.snr = Some(self.snr.map_or(r, |v| v + 0.05 * (r - v)));
                if let GainPhase::Measuring { snr, n, .. } = &mut self.gain {
                    *snr += r;
                    *n += 1;
                }
            }
        }
        if learning {
            if self.blocks % 2 == 0 {
                self.sn.spectrum(&self.chz, &self.noise, t);
            }
            if self.blocks >= self.sn.next_fit || flush {
                self.sn.next_fit = self.blocks + self.blocks_for(1.0);
                self.sn.fit(self.info.heard_hz);
            }
        }
        self.frequency(rate);
        self.gain_step(clip);
        if self.is_smartnet() {
            self.smartnet_info(t);
            return;
        }
        let i = &mut self.info;
        i.identity = self.dec.id.clone();
        i.good = self.dec.good;
        i.bad = self.dec.bad;
        i.air_s = self.dec.air as f64 / SYMBOL_RATE;
        i.modulation = self.bank.modulation();
        i.snr_db = self.snr.map(|r| 10.0 * r.log10());
        i.elapsed_s = t;
        i.idens = self.dec.parser.plan.identifiers().len();
        i.bandplan = self.dec.parser.bandplan_to_string();
        i.secondary = self.secondary.iter().copied().collect();
        i.adjacent = self.adjacent.list();
        i.voice = self.voice.values().copied().collect();
    }

    /// Fill the findings from the SmartNet side.
    fn smartnet_info(&mut self, t: f64) {
        let s = &self.sn;
        let i = &mut self.info;
        i.identity = s.id.identity();
        i.good = s.rx.framer.good;
        i.bad = s.rx.framer.bad;
        i.modulation = "2FSK";
        i.snr_db = self.snr.map(|r| 10.0 * r.log10());
        i.elapsed_s = t;
        i.idens = 0;
        let info = &s.info;
        match &info.plan {
            Some(p) => {
                let cc = info.cc_chan;
                i.advertised_hz = cc.and_then(|c| p.plan.rx_hz(c));
                i.secondary = info.alt_chans.iter().filter_map(|&c| p.plan.rx_hz(c)).collect();
                i.voice = s
                    .grants
                    .iter()
                    .filter(|&(&c, _)| Some(c) != cc && !info.alt_chans.contains(&c))
                    .filter_map(|(&c, &n)| p.plan.rx_hz(c).map(|f| VoiceChannel { freq_hz: f, grants: n, tdma: false }))
                    .collect();
                i.bandplan = if p.name == "400_custom" {
                    format!("{} base {}, {} kHz steps from channel {}", p.name, crate::mhz(p.base_hz), p.spacing_hz / 1e3, p.offset)
                } else {
                    p.name.to_string()
                };
            }
            None => {
                i.advertised_hz = None;
                i.bandplan.clear();
            }
        }
        i.smartnet = Some(info.clone());
    }

    fn message(&mut self, m: &Message) {
        match m.kind {
            // This site's control channel (RFSS and network status name it).
            MessageType::SysId | MessageType::Status if m.freq_hz != 0 => self.info.advertised_hz = Some(m.freq_hz),
            MessageType::Adjacent => self.adjacent.hear(m),
            MessageType::ControlChannel if m.freq_hz != 0 => {
                self.secondary.insert(m.freq_hz);
            }
            MessageType::Grant | MessageType::Update | MessageType::UuVGrant | MessageType::UuVUpdate | MessageType::PhoneGrant | MessageType::PhoneUpdate if m.freq_hz != 0 => {
                let v = self.voice.entry(m.freq_hz).or_insert(VoiceChannel { freq_hz: m.freq_hz, grants: 0, tdma: false });
                v.grants += 1;
                v.tdma |= m.voice.tdma();
            }
            _ => {}
        }
        if let Some(own) = self.info.advertised_hz {
            self.secondary.remove(&own);
        }
    }

    /// Carrier offset → where the channel really is → ppm; re-centre the
    /// head on it once the estimate settles.
    fn frequency(&mut self, rate: f64) {
        let Some(mut res) = self.est.hz(rate) else { return };
        if self.is_smartnet() {
            // The two tones' midpoint: exact for FSK whatever the data.
            res = self.sn.rx.rx.offset_hz() as f64;
        }
        let avg_s = self.est.n as f64 / rate;
        let heard = self.head_hz + res;
        self.info.heard_hz = heard;
        if avg_s >= 1.5 && res.abs() > 250.0 && self.recenters < 3 {
            self.chz.remove_head(self.head);
            let (head, _, _) = self.chz.add_head(heard - self.center, CUTOFF_HZ, 0.0);
            self.head = head;
            self.head_hz = heard;
            // Fresh receivers on the new head: the old ones' carrier tracking,
            // levels and timing were for the old offset. (What was learned stays.)
            self.bank = Bank::new(rate, self.bank_cfg);
            self.sn.rx = SnRx::new(rate);
            self.est = FreqEst::default();
            self.est_from = self.blocks + 2;
            self.recenters += 1;
            return;
        }
        if let (Some(adv), true) = (self.info.advertised_hz, avg_s >= PPM_MIN_S) {
            let adv = adv as f64;
            self.info.offset_hz = Some(heard - adv);
            self.info.ppm = Some(self.ppm_applied + (adv / heard - 1.0) * 1e6);
        }
    }

    fn gain_step(&mut self, clip: (u64, u64)) {
        if self.gains.is_empty() {
            return;
        }
        let now = self.blocks;
        match self.gain {
            GainPhase::Waiting => {
                if self.counts().0 >= 20 && self.seconds(now) >= 4.0 {
                    self.info.gain.state = GainState::Running;
                    self.pending = Some(Command::Gain(self.gains[0]));
                    self.gain = GainPhase::Applying { i: 0, since: now };
                }
            }
            GainPhase::Applying { i, since } => {
                // A radio that never confirms: carry on after 2 s.
                if now - since > self.blocks_for(2.0) {
                    self.gain = GainPhase::Settling { i, until: now + self.blocks_for(0.3) };
                }
            }
            GainPhase::Settling { i, until } => {
                if now >= until {
                    let (good, bad) = self.counts();
                    self.gain = GainPhase::Measuring { i, until: now + self.blocks_for(1.5), snr: 0.0, n: 0, good, bad, clip };
                }
            }
            GainPhase::Measuring { i, until, snr, n, good, bad, clip: c0 } => {
                if now < until {
                    return;
                }
                let (g, b) = (self.counts().0.saturating_sub(good), self.counts().1.saturating_sub(bad));
                let total = clip.1.saturating_sub(c0.1);
                self.info.gain.steps.push(GainStep {
                    gain_db: self.gains[i],
                    snr_db: if n > 0 { 10.0 * (snr / n as f64).max(1e-3).log10() } else { -30.0 },
                    ok_ratio: g as f64 / (g + b).max(1) as f64,
                    clipped: if total > 0 { clip.0.saturating_sub(c0.0) as f64 / total as f64 } else { 0.0 },
                });
                if i + 1 < self.gains.len() {
                    self.pending = Some(Command::Gain(self.gains[i + 1]));
                    self.gain = GainPhase::Applying { i: i + 1, since: now };
                } else {
                    let best = best_gain(&self.info.gain.steps);
                    self.info.gain.best_db = best;
                    self.info.gain.state = GainState::Done;
                    if let Some(g) = best {
                        self.pending = Some(Command::Gain(g));
                    }
                    self.gain = GainPhase::Final;
                }
            }
            GainPhase::Final => {}
        }
    }
}

/// The lowest gain within 1 dB of the best SNR (and decoding as well as the
/// best), not clipping — less gain leaves more headroom for strong neighbours.
pub fn best_gain(steps: &[GainStep]) -> Option<f32> {
    let score = |s: &GainStep| s.snr_db - if s.clipped > 1e-3 { 10.0 } else { 0.0 };
    let top = steps.iter().map(score).fold(f64::NEG_INFINITY, f64::max);
    let top_ok = steps.iter().map(|s| s.ok_ratio).fold(0.0, f64::max);
    let mut ok: Vec<&GainStep> = steps.iter().filter(|s| score(s) >= top - 1.0 && s.ok_ratio >= top_ok - 0.02).collect();
    ok.sort_by(|a, b| a.gain_db.total_cmp(&b.gain_db));
    ok.first().map(|s| s.gain_db)
}

#[derive(Clone, Debug)]
struct Hop {
    center: f64,
    band: Option<ScanRange>,
    /// The targets it covers.
    targets: Vec<f64>,
}

/// Hop centres covering `ranges` in their order, each hop's searched width
/// overlapping the next by 25 kHz.
fn plan(ranges: &[ScanRange], rate: f64, range: (f64, f64)) -> Vec<Hop> {
    let span = rate * USABLE;
    let step = span - 25_000.0;
    let round = |f: f64| (f / 1000.0).round() * 1000.0;
    let mut hops = Vec::new();
    // Overlapping ones (business UHF inside UHF, …) are scanned once: each
    // one's range less what the ones before it cover.
    let mut done: Vec<(f64, f64)> = Vec::new();
    let mut parts: Vec<(f64, f64, ScanRange)> = Vec::new();
    for r in ranges {
        let mut left = vec![(r.lo_hz.max(range.0), r.hi_hz.min(range.1))];
        for &(dl, dh) in &done {
            left = left.into_iter().flat_map(|(l, h)| [(l, h.min(dl)), (l.max(dh), h)]).filter(|&(l, h)| h > l).collect();
        }
        done.push((r.lo_hz, r.hi_hz));
        parts.extend(left.into_iter().map(|(l, h)| (l, h, *r)));
    }
    for (lo, hi, r) in parts {
        if hi <= lo {
            continue;
        }
        let band = Some(r);
        if hi - lo <= span - 25_000.0 {
            hops.push(Hop { center: round((lo + hi) / 2.0), band, targets: vec![] });
            continue;
        }
        let mut c = lo + span / 2.0 - 12_500.0;
        loop {
            hops.push(Hop { center: round(c), band, targets: vec![] });
            if c + span / 2.0 >= hi {
                break;
            }
            c += step;
        }
    }
    hops
}

/// Kept clear of the radio's DC offset, Hz.
const DC_CLEAR_HZ: f64 = 20_000.0;

/// Hops covering `targets` (each in one, none on the radio's DC, the ones
/// out of `range` left out), as few as fit.
fn target_plan(targets: &[f64], rate: f64, range: (f64, f64)) -> Vec<Hop> {
    let mut f: Vec<f64> = targets.iter().copied().filter(|&t| t >= range.0 && t <= range.1).collect();
    f.sort_by(f64::total_cmp);
    f.dedup();
    let half = rate * USABLE / 2.0 - METER_HALF_HZ - DC_CLEAR_HZ;
    let mut hops = Vec::new();
    let mut i = 0;
    while i < f.len() {
        let mut j = i;
        while j + 1 < f.len() && f[j + 1] - f[i] <= 2.0 * half {
            j += 1;
        }
        let span = &f[i..=j];
        let mid = (span[0] + span[span.len() - 1]) / 2.0;
        // A centre clear of every frequency, still covering them all.
        let center = [0.0, DC_CLEAR_HZ, -DC_CLEAR_HZ, 2.0 * DC_CLEAR_HZ, -2.0 * DC_CLEAR_HZ]
            .into_iter()
            .map(|d| mid + d)
            .find(|c| span.iter().all(|x| (x - c).abs() >= DC_CLEAR_HZ && (x - c).abs() <= half + DC_CLEAR_HZ))
            .unwrap_or(mid);
        hops.push(Hop { center: (center / 1000.0).round() * 1000.0, band: band_of(center), targets: span.to_vec() });
        i = j + 1;
    }
    hops
}

enum Work {
    None,
    Hop(Box<HopScan>),
    Find(Box<HopFind>),
    Monitor(Box<Monitor>),
}

enum AfterTune {
    Hop(usize),
    Monitor(f64),
}

pub struct Survey {
    cfg: SurveyConfig,
    hops: Vec<Hop>,
    hop: usize,
    stage: Stage,
    pending: Option<Command>,
    /// Waiting for the radio to confirm a tune; samples until then are dropped.
    awaiting: Option<AfterTune>,
    center_hz: f64,
    skip: u64,
    work: Work,
    candidates: Vec<Candidate>,
    message: String,
    iq: Vec<Complex32>,
    /// Samples at the ADC rails, and all samples (u8 input).
    clip: (u64, u64),
    /// The ppm the monitor measured, kept for correcting the scan's findings.
    ppm: Option<f64>,
    /// The targets the scan has probed so far.
    probed: Vec<f64>,
    /// Kept going: what is wanted of a signal; which pass this is, from 1; and what was heard since last asked.
    wants: Option<Wants>,
    pass: u32,
    heard: Vec<Heard>,
}

impl Survey {
    pub fn new(cfg: SurveyConfig) -> Self {
        Survey::with(cfg, None)
    }

    /// One that goes on scanning till it is stopped, telling of each signal once a pass ([`Survey::take_heard`]):
    /// no candidates, and it listens to no control channel of its own accord. With one hop (a capture, a range the
    /// radio takes in whole) it stays there.
    pub fn repeating(cfg: SurveyConfig, wants: Wants) -> Self {
        Survey::with(cfg, Some(wants))
    }

    fn with(cfg: SurveyConfig, wants: Option<Wants>) -> Self {
        let mut s = Survey {
            hops: Vec::new(),
            hop: 0,
            stage: Stage::Scanning,
            pending: None,
            awaiting: None,
            center_hz: cfg.fixed_center_hz.unwrap_or(0.0),
            skip: 0,
            work: Work::None,
            candidates: Vec::new(),
            message: String::new(),
            iq: Vec::new(),
            clip: (0, 0),
            ppm: None,
            probed: Vec::new(),
            wants,
            pass: 1,
            heard: Vec::new(),
            cfg,
        };
        s.rescan();
        s
    }

    /// Start (again) from the first hop, forgetting what was found.
    pub fn rescan(&mut self) {
        self.candidates.clear();
        self.probed.clear();
        self.message.clear();
        self.pass = 1;
        self.stage = Stage::Scanning;
        let looking = !self.cfg.targets.is_empty();
        let half = self.cfg.rate_hz / 2.0 * USABLE;
        self.hops = match (self.cfg.fixed_center_hz, looking) {
            (Some(c), true) => target_plan(&self.cfg.targets, self.cfg.rate_hz, (c - half, c + half)).into_iter().take(1).map(|h| Hop { center: c, band: band_of(c), targets: h.targets }).collect(),
            (Some(c), false) => vec![Hop { center: c, band: band_of(c), targets: vec![] }],
            (None, true) => target_plan(&self.cfg.targets, self.cfg.rate_hz, self.cfg.tune_range_hz),
            (None, false) => plan(&self.cfg.ranges, self.cfg.rate_hz, self.cfg.tune_range_hz),
        };
        if self.hops.is_empty() {
            self.stage = Stage::Done;
            self.message = if looking { "None of the frequencies looked for is in this radio's tuning range (or the capture)." } else { "None of the chosen bands is in this radio's tuning range." }.into();
            self.work = Work::None;
            return;
        }
        self.go_hop(0);
    }

    fn go_hop(&mut self, i: usize) {
        self.hop = i;
        if self.cfg.fixed_center_hz.is_some() {
            self.work = self.at_hop(i);
        } else {
            self.work = Work::None;
            self.pending = Some(Command::Tune(self.hops[i].center));
            self.awaiting = Some(AfterTune::Hop(i));
        }
    }

    /// What is done at hop `i`, the radio there.
    fn at_hop(&self, i: usize) -> Work {
        let h = &self.hops[i];
        match &self.wants {
            Some(w) => Work::Find(Box::new(HopFind::new(self.center_hz, self.cfg.rate_hz, w.clone()))),
            None => Work::Hop(Box::new(HopScan::new(self.center_hz, h.band, &self.cfg, h.targets.clone()))),
        }
    }

    /// Stop scanning and monitor the signal at `freq_hz` (as heard).
    pub fn listen(&mut self, freq_hz: f64) {
        self.stage = Stage::Monitoring;
        self.message.clear();
        if self.cfg.fixed_center_hz.is_some() {
            if (freq_hz - self.center_hz).abs() > self.cfg.rate_hz / 2.0 * USABLE {
                self.stage = Stage::Done;
                self.message = format!("{} is outside the capture.", crate::mhz(freq_hz));
                self.work = Work::None;
                return;
            }
            self.work = Work::Monitor(Box::new(Monitor::new(self.center_hz, freq_hz, &self.cfg)));
            return;
        }
        // Off the radio's DC offset, with room either side.
        let off = (self.cfg.rate_hz * 0.2).min(500_000.0);
        let center = if freq_hz - off >= self.cfg.tune_range_hz.0 { freq_hz - off } else { freq_hz + off };
        self.work = Work::None;
        self.pending = Some(Command::Tune((center / 1000.0).round() * 1000.0));
        self.awaiting = Some(AfterTune::Monitor(freq_hz));
    }

    /// What the radio should do next (taken once).
    pub fn command(&mut self) -> Option<Command> {
        self.pending.take()
    }

    /// The radio applied the last command; it is now centred on `center_hz`.
    pub fn tuned(&mut self, center_hz: f64) {
        let Some(after) = self.awaiting.take() else {
            if let Work::Monitor(m) = &mut self.work {
                m.gain_applied();
            }
            return;
        };
        self.center_hz = center_hz;
        self.skip = (self.cfg.settle_s * self.cfg.rate_hz) as u64;
        self.work = match after {
            AfterTune::Hop(i) => self.at_hop(i),
            AfterTune::Monitor(f) => Work::Monitor(Box::new(Monitor::new(center_hz, f, &self.cfg))),
        };
    }

    /// A radio's samples in any format ([`IqSlice`]; real samples are made I/Q before they come
    /// here). Clipping is counted where its rails say it ([`IqSlice::clipped`]): of 8- and 16-bit
    /// samples, not float ones.
    pub fn push_iq<'a>(&mut self, s: impl Into<IqSlice<'a>>) {
        let s = s.into();
        match s {
            IqSlice::Iq(iq) => return self.take(iq),
            IqSlice::Real16(_) => return,
            _ => {}
        }
        self.clip.0 += (0..s.len()).filter(|&k| s.clipped(k)).count() as u64;
        self.clip.1 += s.len() as u64;
        let mut iq = std::mem::take(&mut self.iq);
        iq.clear();
        iq.resize(s.len(), Complex32::default());
        if s.to_iq(&mut iq) {
            self.take(&iq);
        }
        self.iq = iq;
    }

    fn take(&mut self, mut iq: &[Complex32]) {
        while !iq.is_empty() {
            if self.awaiting.is_some() {
                return;
            }
            if self.skip > 0 {
                let k = (self.skip as usize).min(iq.len());
                self.skip -= k as u64;
                iq = &iq[k..];
                continue;
            }
            let ran = match &mut self.work {
                Work::Hop(h) => {
                    if let Some(found) = h.push(iq) {
                        let targets = std::mem::take(&mut h.targets);
                        self.probed.extend(targets);
                        self.merge(found);
                        self.next_hop();
                    }
                    return;
                }
                Work::Find(f) => {
                    let (used, over) = f.push(iq);
                    iq = &iq[used..];
                    self.heard.extend(f.finder.take());
                    if over && self.hops.len() > 1 {
                        self.next_hop();
                        return;
                    }
                    continue;
                }
                Work::Monitor(m) => {
                    let (used, ran) = m.chz.feed(iq);
                    iq = &iq[used..];
                    ran
                }
                Work::None => return,
            };
            if ran {
                self.on_block(false);
            }
        }
    }

    /// The input ended (a capture file): finish what is in hand.
    pub fn finish(&mut self) {
        match &mut self.work {
            Work::Monitor(m) => {
                m.on_block(self.clip, true);
                self.stage = Stage::Done;
            }
            Work::Hop(_) => {
                self.stage = Stage::Done;
                if self.message.is_empty() {
                    self.message = "The capture ended before the scan finished.".into();
                }
            }
            Work::Find(f) => {
                let tuning = f.tuning();
                f.finder.finish(&mut f.chz, tuning);
                self.heard.extend(f.finder.take());
                self.stage = Stage::Done;
            }
            Work::None => {}
        }
    }

    fn on_block(&mut self, flush: bool) {
        match &mut self.work {
            Work::Monitor(m) => {
                m.on_block(self.clip, flush);
                if let Some(c) = m.pending.take() {
                    self.pending = Some(c);
                }
                if m.info.ppm.is_some() {
                    self.ppm = m.info.ppm;
                }
            }
            Work::Hop(_) | Work::Find(_) | Work::None => {}
        }
    }

    fn merge(&mut self, found: Vec<Candidate>) {
        for c in found {
            // (Two targets close together are kept apart.)
            match self.candidates.iter_mut().find(|x| same_signal(x.signal.freq_hz, c.signal.freq_hz) && (x.target.is_none() || c.target.is_none() || x.target == c.target)) {
                Some(x) => {
                    let (target, up) = (x.target.or(c.target), match (x.up, c.up) { (Some(a), Some(b)) => Some(a.max(b)), (a, b) => a.or(b) });
                    if c.hearing().better(&x.hearing()) {
                        *x = c;
                    }
                    (x.target, x.up) = (target, up);
                }
                None => self.candidates.push(c),
            }
        }
        self.candidates.sort_by(|a, b| a.signal.freq_hz.total_cmp(&b.signal.freq_hz));
    }

    fn next_hop(&mut self) {
        if self.wants.is_some() {
            let next = (self.hop + 1) % self.hops.len();
            self.pass += u32::from(next == 0);
            self.go_hop(next);
            return;
        }
        if self.hop + 1 < self.hops.len() && self.cfg.fixed_center_hz.is_none() {
            self.go_hop(self.hop + 1);
            return;
        }
        match self.best() {
            Some(f) => self.listen(f),
            None => {
                self.stage = Stage::Done;
                self.work = Work::None;
                self.message = self.nothing_to_listen_to();
            }
        }
    }

    /// What to say of a scan that found no control channel to monitor: the other kinds of system's it did find
    /// (set up from the list as they are), else what to try.
    fn nothing_to_listen_to(&self) -> String {
        let looked = self.cfg.targets.len();
        // (Looking for frequencies: what is on them, not what else the hops held.)
        let any_sought = self.candidates.iter().any(Candidate::sought);
        let heard = || self.candidates.iter().filter(|c| !any_sought || c.target.is_some()).map(|c| c.signal.kind);
        let found: Vec<String> = Kind::ALL
            .iter()
            .filter(|k| k.control() && !k.monitored())
            .map(|&k| (heard().filter(|&x| x == k).count(), k.label()))
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
            .collect();
        if !found.is_empty() {
            let place = if any_sought { " on the frequencies looked for" } else { "" };
            return format!("Found {}{place}. Set up a system from Discovered, below.", found.join(" and "));
        }
        let signals = heard().any(|k| !matches!(k, Kind::Other | Kind::Fm | Kind::Am));
        match (looked > 0, signals) {
            (true, true) => format!("Digital signals, but no control channel, on the {looked} frequencies looked for. Listen longer: a quiet DMR site's shows only when it's used."),
            (true, false) => format!("No control channel on the {looked} frequencies looked for."),
            (false, true) => "Digital signals were found, but no control channel. Scan again, or add more bands.".into(),
            (false, false) => "No control channel found. Check the antenna and gain, and add more bands.".into(),
        }
    }

    /// The control channel worth monitoring: one looked for first, then the
    /// best SNR among those decoding. None when what was looked for is a kind
    /// that isn't monitored: another system's isn't listened to in its place.
    pub fn best(&self) -> Option<f64> {
        let monitored = |c: &Candidate| c.signal.kind.monitored();
        if self.candidates.iter().any(Candidate::sought) && !self.candidates.iter().any(|c| c.sought() && monitored(c)) {
            return None;
        }
        let rank = |c: &Candidate| (c.target.is_some(), c.hearing().score());
        self.candidates.iter().filter(|c| monitored(c)).max_by(|a, b| rank(a).0.cmp(&rank(b).0).then(rank(a).1.total_cmp(&rank(b).1))).map(|c| c.signal.freq_hz)
    }

    /// The targets probed so far ([`SurveyConfig::targets`]; one out of the radio's range never is).
    pub fn probed(&self) -> &[f64] {
        &self.probed
    }
    /// The targets looked for.
    pub fn targets(&self) -> &[f64] {
        &self.cfg.targets
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }
    /// (hop, hops, its band or range, centre) while scanning: hop counts from 1.
    pub fn progress(&self) -> Option<(usize, usize, Option<ScanRange>, f64)> {
        (self.stage == Stage::Scanning && !self.hops.is_empty()).then(|| {
            let h = &self.hops[self.hop];
            (self.hop + 1, self.hops.len(), h.band, h.center)
        })
    }
    /// Which pass a scan kept going is on, from 1; None: it goes over its hops once.
    pub fn pass(&self) -> Option<u32> {
        (self.wants.is_some() && self.stage == Stage::Scanning).then_some(self.pass)
    }
    /// The signals a scan kept going has heard since last asked.
    pub fn take_heard(&mut self) -> Vec<Heard> {
        std::mem::take(&mut self.heard)
    }
    /// The monitored channel's findings.
    pub fn system(&self) -> Option<&SystemInfo> {
        match &self.work {
            Work::Monitor(m) => Some(&m.info),
            _ => None,
        }
    }
    /// The frequency being monitored (as heard).
    pub fn monitoring_hz(&self) -> Option<f64> {
        match &self.work {
            Work::Monitor(m) => Some(m.head_hz),
            _ => None,
        }
    }
    /// A frequency as heard, corrected by the measured ppm (once known).
    pub fn corrected(&self, heard_hz: f64) -> Option<f64> {
        self.ppm.map(|p| heard_hz * (1.0 + (p - self.cfg.ppm) * 1e-6))
    }
    /// The current centre and power spectrum (dBFS, `bins`), if tuned.
    pub fn spectrum(&self, bins: usize) -> Option<(f64, Vec<f32>)> {
        let bins = match &self.work {
            Work::Hop(h) => h.spectrum(bins),
            Work::Find(f) => f.chz.power_spectrum(bins),
            Work::Monitor(m) => m.chz.power_spectrum(bins),
            Work::None => return None,
        };
        Some((self.center_hz, bins))
    }
    pub fn rate_hz(&self) -> f64 {
        self.cfg.rate_hz
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identify::TetraFound;
    use crate::trunk::identity::IdField;
    use std::f64::consts::PI;

    fn rng(seed: u64) -> impl FnMut() -> f64 {
        let mut s = seed;
        move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }
    }

    /// White noise plus: a continuous 8 kHz-wide noise-like signal at +300 kHz
    /// (a control channel), one at −500 kHz keyed only 30 % of the time (voice),
    /// and a CW spur at +100 kHz.
    fn air(fs: f64, secs: f64) -> Vec<Complex32> {
        let n = (fs * secs) as usize;
        let mut u = rng(7);
        let mut gauss = move || {
            let (a, b) = (u(), u());
            Complex32::from_polar((-a.ln()).sqrt() as f32, (2.0 * PI * b) as f32)
        };
        // Band-limited noise: four one-pole low-passes at 3 kHz on white noise.
        let lp = |x: &mut Complex32, st: &mut [Complex32; 4], a: f32| {
            let mut v = *x;
            for s in st.iter_mut() {
                *s += (v - *s) * a;
                v = *s;
            }
            *x = v;
        };
        let a = (2.0 * PI * 3000.0 / fs) as f32;
        let (mut s1, mut s2) = ([Complex32::default(); 4], [Complex32::default(); 4]);
        (0..n)
            .map(|i| {
                let t = i as f64 / fs;
                let mut cc = gauss() * 60.0;
                lp(&mut cc, &mut s1, a);
                let mut vo = gauss() * 60.0;
                lp(&mut vo, &mut s2, a);
                let rot = |hz: f64| Complex32::from_polar(1.0, (2.0 * PI * hz * t) as f32);
                let keyed = (t % 0.2) < 0.06;
                gauss() * 0.05 + cc * 0.05 * rot(300_000.0) + if keyed { vo * 0.05 * rot(-500_000.0) } else { Complex32::default() } + rot(100_000.0) * 0.2
            })
            .collect()
    }

    #[test]
    fn peaks_find_the_continuous_carrier_only() {
        let fs = 2_400_000.0;
        let x = air(fs, SPECTRUM_S + 0.05);
        let mut chz = Channelizer::new(fs, MIN_CHANNEL_RATE, 0.01);
        let mut cells = chz.fft_size();
        while rate_ok(fs, cells) {
            cells /= 2;
        }
        fn rate_ok(fs: f64, cells: usize) -> bool {
            cells > 16 && fs / (cells as f64) < 900.0
        }
        let mut row = vec![0.0; cells];
        let mut rows = Vec::new();
        let mut i = 0;
        while i < x.len() {
            let (used, ran) = chz.feed(&x[i..]);
            i += used;
            if ran {
                chz.cell_powers(&mut row);
                rows.extend_from_slice(&row);
            }
        }
        let peaks = find_peaks(&rows, cells, fs, chz.fft_size(), fs / 2.0 * USABLE, MAX_PROBES);
        assert!(!peaks.is_empty(), "nothing found");
        let p = peaks[0];
        assert!((p.offset_hz - 300_000.0).abs() < 800.0, "centre {:.0}", p.offset_hz);
        assert!(p.snr_db > 10.0, "snr {:.1}", p.snr_db);
        assert!((4000.0..20000.0).contains(&p.width_hz), "width {:.0}", p.width_hz);
        // The intermittent one is below the continuity threshold; the spur too narrow.
        assert!(peaks.iter().all(|p| (p.offset_hz + 500_000.0).abs() > 20_000.0), "voice counted: {peaks:?}");
        assert!(peaks.iter().all(|p| (p.offset_hz - 100_000.0).abs() > 20_000.0), "spur counted: {peaks:?}");
    }

    #[test]
    fn the_sliding_quartile_is_the_windows() {
        let mut u = rng(7);
        let v: Vec<f64> = (0..300).map(|i| if i % 7 == 0 { 0.5 } else { u() }).collect();
        for w in [1, 8, 40, 299, 400] {
            let each: Vec<f64> = (0..v.len())
                .map(|c| {
                    let mut x = v[c.saturating_sub(w)..(c + w + 1).min(v.len())].to_vec();
                    x.sort_by(f64::total_cmp);
                    x[x.len() / 4]
                })
                .collect();
            assert_eq!(lower_quartiles(&v, w), each, "{w}");
        }
    }

    /// A capture of a DMR repeater 150 kHz above the centre, with a little noise.
    fn dmr_air(fs: f64) -> Vec<Complex32> {
        use crate::dmr::synth::{dibits, modulate, Tx};
        let tx = Tx { cc: 3, slot: 1, talkgroup: 101, source: 2001, superframes: 8, idle_before: 4, idle_after: 4, csbks: vec![], mobile: false };
        let mut ph = 0.0;
        let mut iq = modulate(&dibits(&tx), fs, 150_000.0, 0.3, &mut ph);
        let mut u = rng(0x1234_5678);
        for x in iq.iter_mut() {
            let n = (u() as f32 - 0.5) * 0.02;
            *x += Complex32::new(n, -n);
        }
        iq
    }

    /// Looking for frequencies: each is probed, the repeater's heard and the
    /// quiet ones beside it not, whether on one core or shared out over three.
    #[test]
    fn targets_are_probed_on_one_core_or_several() {
        let fs = 1_200_000.0;
        let iq = dmr_air(fs);
        let secs = iq.len() as f64 / fs;
        let targets = vec![850_800_000.0, 851_150_000.0, 851_300_000.0];
        for threads in [1, 3] {
            let cfg = SurveyConfig {
                rate_hz: fs,
                fixed_center_hz: Some(851_000_000.0),
                targets: targets.clone(),
                probe_s: secs - SPECTRUM_S - 0.15,
                receivers: Receivers::of(trunk_recorder_plugin::SystemKind::Dmr),
                threads,
                ..Default::default()
            };
            let mut s = Survey::new(cfg);
            for chunk in iq.chunks(10_000) {
                s.push_iq(chunk);
            }
            assert_eq!(s.stage(), Stage::Done, "{threads} threads: {}", s.message());
            assert_eq!(s.probed(), &targets[..]);
            let on = |t: f64| s.candidates().iter().find(|c| c.target == Some(t)).unwrap_or_else(|| panic!("{t} not probed"));
            assert!(matches!(on(851_150_000.0).signal.kind, Kind::Dmr | Kind::DmrControl), "{threads} threads: {:?}", on(851_150_000.0).signal.kind);
            assert!(on(851_150_000.0).up.unwrap() > 0.5);
            // (The synthetic repeater is unfiltered: its splatter reaches 851.3.)
            assert_eq!(on(851_300_000.0).signal.kind, Kind::Other);
            assert_eq!(on(850_800_000.0).signal.kind, Kind::Other);
            assert!(on(850_800_000.0).up.unwrap() < 0.02, "up {:?}", on(850_800_000.0).up);
        }
    }

    /// An EDACS control channel at 850.8 MHz in noise, `messages` long, about 851 MHz.
    fn edacs_air(fs: f64, messages: usize) -> Vec<Complex32> {
        use crate::edacs::{framer, parser};
        let mut bits = Vec::new();
        for _ in 0..messages {
            let (m1, m2) = parser::site_id(5, 1);
            bits.extend(framer::encode(m1, m2));
        }
        let mut iq = crate::edacs::tests::modulate(&bits, fs, 2600.0, -200_000.0);
        crate::edacs::tests::noise(&mut iq, 0.1, 9);
        iq
    }

    /// Found on a frequency looked for, a hop is over before its full listen, and the scan says what it is; not
    /// found, all of the listen is had.
    #[test]
    fn a_hop_is_over_once_what_it_looks_for_is_found() {
        let fs = 1_200_000.0;
        let iq = edacs_air(fs, 60);
        let survey = |target: f64, found_s| {
            let mut s = Survey::new(SurveyConfig { rate_hz: fs, fixed_center_hz: Some(851_000_000.0), targets: vec![target], probe_s: 60.0, found_s, ..Default::default() });
            s.push_iq(&iq[..]);
            s
        };
        let found = survey(850_800_000.0, Some(0.5));
        assert_eq!(found.stage(), Stage::Done);
        assert!(found.message().contains("1 EDACS control channel on the frequencies looked for"), "{}", found.message());
        assert_eq!(survey(850_800_000.0, None).stage(), Stage::Scanning, "asked to listen for all of it");
        assert_eq!(survey(851_300_000.0, Some(0.5)).stage(), Stage::Scanning, "nothing there yet");
    }

    /// What was looked for is another kind than the survey listens to: a P25 system beside it isn't listened to instead.
    #[test]
    fn another_systems_control_channel_isnt_listened_to_in_place_of_the_one_found() {
        let mut s = Survey::new(SurveyConfig { targets: vec![452.1e6], ..Default::default() });
        let heard = |freq_hz: f64, kind: Kind, target: Option<f64>| Candidate { signal: Signal { kind, ..Signal::unknown(freq_hz) }, band: None, snr_db: 20.0, width_hz: 0.0, target, up: None };
        s.candidates = vec![heard(452.5e6, Kind::Control, None)];
        assert_eq!(s.best(), Some(452.5e6), "nothing looked for heard: it gives the radio's error");
        s.candidates.push(heard(452.1e6, Kind::DmrControl, Some(452.1e6)));
        assert_eq!(s.best(), None);
        assert_eq!(s.nothing_to_listen_to(), "Found 1 DMR control / rest channel on the frequencies looked for. Set up a system from Discovered, below.");
        s.candidates.push(heard(452.2e6, Kind::Control, Some(452.2e6)));
        assert_eq!(s.best(), Some(452.2e6));
    }

    #[test]
    fn an_edacs_control_channel_is_recognised() {
        let fs = 1_200_000.0;
        let iq = edacs_air(fs, 60);
        let secs = iq.len() as f64 / fs;
        let cfg = SurveyConfig { rate_hz: fs, fixed_center_hz: Some(851_000_000.0), targets: vec![850_800_000.0], probe_s: secs - SPECTRUM_S - 0.1, receivers: Receivers::of(trunk_recorder_plugin::SystemKind::Edacs), ..Default::default() };
        let mut s = Survey::new(cfg);
        s.push_iq(&iq);
        let c = s.candidates().iter().find(|c| c.target.is_some()).expect("probed");
        assert_eq!(c.signal.kind, Kind::Edacs);
        assert_eq!(c.signal.identity.site(), Some(5));
    }

    /// 16-bit samples count clipping as 8-bit ones do: a value at either rail, at the bits they hold.
    #[test]
    fn sixteen_bit_clipping_is_counted() {
        let mut s = Survey::new(SurveyConfig { rate_hz: 1e6, fixed_center_hz: Some(851_000_000.0), ..Default::default() });
        s.push_iq(IqSlice::I16(&[2047, 0, 0, -2048, 100, -100, 2046, -2047], crate::dsp::iq16::I16Scale::BITS12));
        assert_eq!(s.clip, (2, 4));
        s.push_iq(IqSlice::I16(&[i16::MAX, 0, i16::MIN + 1, 5], crate::dsp::iq16::I16Scale::BITS16));
        assert_eq!(s.clip, (3, 6));
    }

    #[test]
    fn a_tetra_carrier_is_recognised() {
        use crate::tetra::synth;
        let fs = 576_000.0;
        let mut iq = synth::modulate(&synth::site_downlink(200), fs, 100_000.0, 0.0);
        crate::edacs::tests::noise(&mut iq, 0.1, 9);
        let secs = iq.len() as f64 / fs;
        for (targets, runs) in [(vec![851_100_000.0], Receivers::of(trunk_recorder_plugin::SystemKind::Tetra)), (vec![], Receivers::ALL)] {
            let cfg = SurveyConfig { rate_hz: fs, fixed_center_hz: Some(851_000_000.0), targets, probe_s: secs - SPECTRUM_S - 0.1, receivers: runs, ..Default::default() };
            let mut s = Survey::new(cfg);
            s.push_iq(&iq);
            let c = s.candidates().iter().find(|c| c.signal.kind == Kind::Tetra).unwrap_or_else(|| panic!("{:?}", s.candidates()));
            assert!((c.signal.freq_hz - 851_100_000.0).abs() < 500.0, "{}", c.signal.freq_hz);
            // (It fills a slice of the noise floor: not to be taken for the noise under itself.)
            assert!(c.up.is_none_or(|up| up > 0.9) && c.snr_db > 10.0, "up {:?}, {:.1} dB", c.up, c.snr_db);
            assert_eq!((c.signal.identity.site(), c.signal.identity.get(IdField::ColorCode), c.signal.tetra), (Some(401), Some(17), Some(TetraFound { main_hz: Some(858_562_500.0) })));
        }
    }

    #[test]
    fn hops_cover_the_targets_clear_of_dc() {
        let rate = 2_400_000.0;
        let f = [769_406_250.0, 769_931_250.0, 770_156_250.0, 773_293_750.0, 851_000_000.0, 2_000_000_000.0];
        let hops = target_plan(&f, rate, (24e6, 1766e6));
        let half = rate * USABLE / 2.0 - METER_HALF_HZ;
        for &x in &f[..5] {
            let h: Vec<&Hop> = hops.iter().filter(|h| h.targets.contains(&x)).collect();
            assert_eq!(h.len(), 1, "{x} in {} hops", h.len());
            let d = (x - h[0].center).abs();
            assert!(d <= half && d >= DC_CLEAR_HZ - 500.0, "{x} at {d:.0} from the centre");
        }
        // (Out of the radio's range: not probed.)
        assert!(!hops.iter().any(|h| h.targets.contains(&2e9)));
        assert_eq!(hops.len(), 3);
    }

    /// Bands by id.
    fn bands(ids: &[&str]) -> Vec<ScanRange> {
        ids.iter().map(|id| ScanRange::band(id).unwrap()).collect()
    }
    fn in_band(h: &Hop, id: &str) -> bool {
        h.band.and_then(|b| b.band) == Some(id)
    }

    #[test]
    fn hops_cover_the_bands() {
        let rate = 2_400_000.0;
        let hops = plan(&bands(&["800", "700"]), rate, (24e6, 1766e6));
        let half = rate * USABLE / 2.0;
        for b in &BANDS[..2] {
            let mut f = b.lo_hz;
            while f <= b.hi_hz {
                assert!(hops.iter().any(|h| (f - h.center).abs() <= half), "{f} uncovered");
                f += 5000.0;
            }
        }
        assert_eq!(hops.iter().filter(|h| in_band(h, "700")).count(), 3);
        assert!(hops.iter().filter(|h| in_band(h, "800")).count() <= 10);
        // A radio that can't reach a band skips it.
        assert!(plan(&bands(&["800"]), rate, (24e6, 500e6)).is_empty());
    }

    #[test]
    fn overlapping_bands_are_scanned_once() {
        let rate = 2_400_000.0;
        let uhf = plan(&bands(&["uhf"]), rate, (24e6, 1766e6));
        let both = plan(&bands(&["uhf", "biz-uhf"]), rate, (24e6, 1766e6));
        assert_eq!(both.len(), uhf.len());
        // Business alone covers its own range.
        let biz = plan(&bands(&["biz-uhf"]), rate, (24e6, 1766e6));
        assert!(!biz.is_empty() && biz.iter().all(|h| in_band(h, "biz-uhf")));
        assert!(biz.len() <= uhf.len());
    }

    #[test]
    fn uhf_420_fills_the_gap_below_uhf() {
        let rate = 2_400_000.0;
        let half = rate * USABLE / 2.0;
        let hops = plan(&bands(&["uhf-420"]), rate, (24e6, 1766e6));
        assert!(!hops.is_empty() && hops.iter().all(|h| in_band(h, "uhf-420")));
        let mut f = 420.0e6;
        while f <= 450.0e6 {
            assert!(hops.iter().any(|h| (f - h.center).abs() <= half), "{f} uncovered");
            f += 5000.0;
        }
        // Off by default, and named for what it holds.
        assert!(!BANDS.iter().find(|b| b.id == "uhf-420").unwrap().default_on);
        assert_eq!(band_of(440.0e6).and_then(|b| b.band), Some("uhf-420"));
    }

    #[test]
    fn neighbouring_bands_join_without_a_gap_or_a_second_look() {
        // UHF federal, UHF 420–450 and UHF meet end to end: 380–470 MHz, each part once.
        let rate = 2_400_000.0;
        let half = rate * USABLE / 2.0;
        let all = plan(&bands(&["uhf-fed", "uhf-420", "uhf"]), rate, (24e6, 1766e6));
        let each: usize = ["uhf-fed", "uhf-420", "uhf"].iter().map(|b| plan(&bands(&[b]), rate, (24e6, 1766e6)).len()).sum();
        assert_eq!(all.len(), each);
        let mut f = 380.0e6;
        while f <= 470.0e6 {
            assert!(all.iter().any(|h| (f - h.center).abs() <= half), "{f} uncovered");
            f += 5000.0;
        }
    }

    /// Kept going, it goes round the hops: a signal is told of once a pass, listened to while that is wanted, and a
    /// hop with nothing to listen to is soon left.
    #[test]
    fn a_scan_kept_going_goes_round() {
        use crate::finder::Want;
        use std::sync::{Arc, Mutex};
        let fs = 960_000.0;
        // A repeater 150 kHz up, longer on than any stay.
        let tx = crate::dmr::synth::Tx { cc: 3, slot: 1, talkgroup: 101, source: 2001, superframes: 24, idle_before: 4, idle_after: 4, csbks: vec![], mobile: false };
        let air = crate::dmr::synth::modulate(&crate::dmr::synth::dibits(&tx), fs, 150_000.0, 0.05, &mut 0.0);
        let known = Arc::new(Mutex::new(false));
        let k = known.clone();
        let own = |lo: f64, hi: f64| ScanRange::own(HzRange { lo_hz: lo, hi_hz: hi }).unwrap();
        let cfg = SurveyConfig { rate_hz: fs, ranges: vec![own(451.9e6, 452.1e6), own(460.0e6, 460.2e6)], ..Default::default() };
        let mut s = Survey::repeating(cfg, Arc::new(move |_| if *k.lock().unwrap() { Want::Count } else { Want::Listen(Receivers::ALL) }));
        let (mut heard, mut stays) = (Vec::new(), Vec::new());
        let (mut center, mut at, mut seed) = (0.0, 0, 11);
        while s.pass().unwrap() < 4 {
            if let Some(Command::Tune(f)) = s.command() {
                stays.push((f, 0));
                (center, at) = (f, 0);
                s.tuned(f);
            }
            // It is on the first hop; the other is quiet.
            let n = (fs * 0.05) as usize;
            let mut iq = vec![Complex32::default(); n];
            crate::nxdn::synth::add_noise(&mut iq, 0.05, &mut seed);
            if center == 452.0e6 {
                iq.iter_mut().zip(&air[at..]).for_each(|(x, y)| *x += y);
            }
            at += n;
            stays.last_mut().unwrap().1 += 1;
            s.push_iq(&iq[..]);
            heard.extend(s.take_heard());
            *known.lock().unwrap() = !heard.is_empty();
        }
        assert_eq!(heard.len(), 3, "{heard:?}");
        assert!(heard.iter().all(|h| h.began && (h.freq_hz - 452.15e6).abs() < 2_500.0));
        assert!(heard[0].signal.as_ref().is_some_and(|x| x.dmr.is_some()) && heard[1..].iter().all(|h| h.signal.is_none()), "{heard:?}");
        assert!(s.candidates().is_empty() && s.stage() == Stage::Scanning);
        // (Of 50 ms each: the first listens; the rest look, and go on.)
        assert!(stays[0].1 > 40 && stays[1..6].iter().all(|x| x.1 <= 20), "{stays:?}");
        // Stopped to listen to one, it is no longer going round; scanned again, it is from the start.
        s.listen(452.15e6);
        assert_eq!(s.pass(), None);
        s.rescan();
        assert_eq!(s.pass(), Some(1));
    }

    #[test]
    fn a_range_of_ones_own_must_be_one() {
        assert_eq!(ScanRange::band("uhf"), Some(ScanRange { band: Some("uhf"), lo_hz: 450.0e6, hi_hz: 470.0e6 }));
        assert_eq!(ScanRange::band("uhf2"), None);
        let r = |lo_hz: f64, hi_hz: f64| HzRange { lo_hz, hi_hz };
        assert_eq!(ScanRange::own(r(420.0e6, 450.0e6)), Some(ScanRange { band: None, lo_hz: 420.0e6, hi_hz: 450.0e6 }));
        for (lo, hi) in [(450.0e6, 420.0e6), (440.0e6, 440.0e6), (0.0, 10.0e6), (-5.0e6, 10.0e6), (f64::NAN, 1.0e6), (1.0e6, f64::INFINITY)] {
            assert_eq!(ScanRange::own(r(lo, hi)), None, "{lo}-{hi}");
        }
    }

    #[test]
    fn a_range_of_ones_own_is_scanned() {
        let rate = 2_400_000.0;
        let half = rate * USABLE / 2.0;
        let own = |lo: f64, hi: f64| ScanRange::own(HzRange { lo_hz: lo * 1e6, hi_hz: hi * 1e6 }).unwrap();
        let r = own(430.0, 436.5);
        let hops = plan(&[r], rate, (24e6, 1766e6));
        assert!(!hops.is_empty() && hops.iter().all(|h| h.band == Some(r)));
        let mut f = 430.0e6;
        while f <= 436.5e6 {
            assert!(hops.iter().any(|h| (f - h.center).abs() <= half), "{f} uncovered");
            f += 5000.0;
        }
        // One that overlaps a named band adds only what that band leaves.
        let uhf = plan(&bands(&["uhf"]), rate, (24e6, 1766e6));
        let wide = own(455.0, 475.0);
        let mut both_in = bands(&["uhf"]);
        both_in.push(wide);
        let both = plan(&both_in, rate, (24e6, 1766e6));
        let rest = plan(&[own(470.0, 475.0)], rate, (24e6, 1766e6));
        assert_eq!(both.len(), uhf.len() + rest.len());
        assert!(both.iter().filter(|h| h.band == Some(wide)).all(|h| h.center > 470.0e6));
    }

    #[test]
    fn gain_choice_prefers_headroom() {
        let st = |g: f32, snr: f64, ok: f64, clip: f64| GainStep { gain_db: g, snr_db: snr, ok_ratio: ok, clipped: clip };
        let steps = [st(20.0, 14.0, 0.97, 0.0), st(30.0, 21.0, 1.0, 0.0), st(38.0, 21.6, 1.0, 0.0), st(44.0, 22.0, 1.0, 0.01)];
        // 44 clips; 38 is best; 30 is within 1 dB of it and decodes as well.
        assert_eq!(best_gain(&steps), Some(30.0));
    }
}

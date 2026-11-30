//! The radio runtime: what every radio's driver ([`crate::radio`]) streams
//! through, and what the threads that take its samples receive.
//!
//! A source runs on a thread of its own ([`run_with`]): opened (with a
//! deadline, [`crate::radio::open`]), streamed into a [`Sink`] until an error,
//! then reopened after its back-off at the centre and gain last set. The
//! sink never holds a live radio up: a full queue costs that block, counted,
//! not the driver's own buffer (which an RTL-SDR would overflow unseen).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use num_complex::Complex32;
use trunk_app::gain::{ElementName, SOAPY_MAX_ELEMENTS};
use trunk_app::session::OpenedRadio;

use crate::radio::priority;

/// What a source thread sends.
pub enum SourceMsg {
    /// Samples, the samples lost just before them (the driver's count, and
    /// blocks the queue had no room for), and when the driver handed them
    /// over (the source's clock is measured by it). `shed`: of `dropped`, those
    /// the queue had no room for (its decoding fell behind), not the driver's.
    /// `queued`: the blocks in the queue as this one went in, itself included;
    /// `slot` counts it out of the queue when it's taken (dropped).
    Samples { source: usize, block: Block, dropped: u64, shed: u64, queued: usize, slot: Slot, at: Instant },
    /// A [`Control`] request was applied: the samples after this are at
    /// `center_hz`, and the radio made `gap` samples' worth of quiet on purpose
    /// for it (an RTL-SDR's halt), not lost.
    Tuned { center_hz: f64, gap: u64 },
    Error { source: usize, error: String },
    /// The gain source `source`'s radio is set to (`set`: read back where it
    /// can say, else as its driver set it), as it opened or as it changed,
    /// and the gain it was asked for.
    Gain { source: usize, asked: Gain, set: Gain },
    /// Source `source` opened this radio (each time it opens one: a reopen after an error may
    /// find another, when it names none).
    Opened { source: usize, radio: OpenedRadio },
    /// A finite source (a capture file) has no more data.
    End { source: usize },
    /// Source `source`'s radio was let go of ([`Control::hold`]: closed, nothing opens it) or,
    /// `released` false, taken back (opened again as after an error).
    Released { source: usize, released: bool },
}

/// One block of samples, in a buffer its driver's thread reuses.
pub enum Block {
    /// 8-bit offset I/Q (RTL-SDR; a HackRF's signed bytes, offset as sent).
    U8(Pooled<u8>),
    /// Float I/Q.
    Iq(Pooled<Complex32>),
    /// Real samples at twice the I/Q rate (an Airspy's or RFOne's ADC, libairspy's
    /// INT16_REAL): turned into I/Q by the [`Inbox`], on the thread that takes
    /// them, not the driver's.
    Real16(Pooled<i16>),
    /// A stream's audio ([`crate::radio::stream`]): 8 kHz, `channels` interleaved.
    Audio { samples: Pooled<f32>, channels: usize },
}

/// A block's place in its source's queue ([`SourceMsg::Samples`]): the [`Sink`] counts it in as
/// it sends the block, and dropping this (the block taken, or never sent) counts it out. So the
/// [`Sink`]'s count is the blocks in the queue, and each block says how many there were as it
/// went in.
pub struct Slot(Option<Arc<AtomicUsize>>);

impl Slot {
    /// Taken from the queue: counted out now (once), not when dropped.
    pub fn taken(&mut self) {
        if let Some(n) = self.0.take() {
            n.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.taken();
    }
}

impl Block {
    /// Its samples (I/Q, or frames of audio).
    pub fn len(&self) -> usize {
        match self {
            Block::U8(b) => b.len() / 2,
            Block::Iq(b) => b.len(),
            Block::Real16(b) => b.len() / 2,
            Block::Audio { samples, channels } => samples.len() / channels.max(&1),
        }
    }
}

/// A buffer that goes back to its pool when dropped: a driver's thread
/// (which must keep up with its device) reuses buffers instead of
/// allocating one per transfer.
pub struct Pooled<T> {
    v: Vec<T>,
    pool: Arc<Mutex<Vec<Vec<T>>>>,
}

/// Buffers a pool keeps (more are freed): a few in flight plus a queue's worth beyond the first.
const POOL_KEEP: usize = 64;

/// Buffers for a driver to fill ([`Pooled`]).
#[derive(Clone, Default)]
pub struct Pool<T> {
    free: Arc<Mutex<Vec<Vec<T>>>>,
}

impl<T> Pool<T> {
    /// An empty buffer (one returned earlier when there is one) for at least `n`.
    pub fn take(&self, n: usize) -> Pooled<T> {
        let mut v = self.free.lock().unwrap().pop().unwrap_or_default();
        v.clear();
        v.reserve(n);
        Pooled { v, pool: self.free.clone() }
    }
}

impl<T: Copy> Pool<T> {
    /// A buffer holding a copy of `from`.
    pub fn copy(&self, from: &[T]) -> Pooled<T> {
        let mut p = self.take(from.len());
        p.v.extend_from_slice(from);
        p
    }
}

impl<T> Pooled<T> {
    /// To fill.
    pub fn vec(&mut self) -> &mut Vec<T> {
        &mut self.v
    }
}

impl<T> std::ops::Deref for Pooled<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.v
    }
}

impl<T> Drop for Pooled<T> {
    fn drop(&mut self) {
        let mut free = self.pool.lock().unwrap();
        if free.len() < POOL_KEEP {
            free.push(std::mem::take(&mut self.v));
        }
    }
}

/// How a radio sends its 8-bit samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wire {
    /// Offset (0–255, centred on 127.5): RTL-SDR.
    Offset,
    /// Two's complement: HackRF (made offset as they're copied).
    Signed,
}

/// About this long of samples per 8-bit message: a radio's USB transfers
/// (an RTL-SDR's 16 KiB) are gathered so the queue's 256 messages still hold
/// seconds.
const GATHER: Duration = Duration::from_millis(25);

/// Where a source's driver sends what it receives.
pub struct Sink {
    source: usize,
    tx: SyncSender<SourceMsg>,
    /// A radio: never waits for room (a capture file played as fast as it can be does).
    live: bool,
    /// Samples to tell with the next block: the driver's count that came with a block the queue
    /// had no room for, and the samples of such blocks ([`SourceMsg::Samples`]'s `shed`).
    lost: u64,
    shed: u64,
    /// The blocks of samples in the queue now ([`Slot`]).
    queued: Arc<AtomicUsize>,
    closed: bool,
    bytes: Pool<u8>,
    iq: Pool<Complex32>,
    real: Pool<i16>,
    audio: Pool<f32>,
    /// Bytes per 8-bit message, and the one being gathered (its dropped, when the last part came).
    gather: usize,
    pending: Option<(Pooled<u8>, u64, Instant)>,
    /// The threads before the radio opened: its driver's are raised on the first samples.
    raise: Option<priority::Before>,
}

impl Sink {
    /// For source `source` at `rate_hz`; `live`: a radio (see [`Sink::live`]).
    pub fn new(source: usize, tx: SyncSender<SourceMsg>, rate_hz: f64, live: bool) -> Sink {
        let gather = ((rate_hz * 2.0 * GATHER.as_secs_f64()) as usize).clamp(16 << 10, 1 << 20);
        Sink { source, tx, live, lost: 0, shed: 0, queued: Arc::default(), closed: false, bytes: Pool::default(), iq: Pool::default(), real: Pool::default(), audio: Pool::default(), gather, pending: None, raise: None }
    }

    /// An empty buffer for `n` I/Q samples, to fill and [`Sink::send`].
    pub fn iq_buffer(&self, n: usize) -> Pooled<Complex32> {
        self.iq.take(n)
    }

    /// Real samples, copied ([`Block::Real16`]).
    pub fn real16(&mut self, s: &[i16], dropped: u64, at: Instant) -> bool {
        let b = Block::Real16(self.real.copy(s));
        self.send(b, dropped, at)
    }

    /// A stream's audio, `channels` interleaved, copied ([`Block::Audio`]).
    pub fn audio(&mut self, s: &[f32], channels: usize, at: Instant) -> bool {
        let b = Block::Audio { samples: self.audio.copy(s), channels };
        self.send(b, 0, at)
    }

    /// Float I/Q, copied.
    pub fn iq(&mut self, s: &[Complex32], dropped: u64, at: Instant) -> bool {
        let b = Block::Iq(self.iq.copy(s));
        self.send(b, dropped, at)
    }

    /// 8-bit I/Q straight from the radio, gathered into messages of about
    /// [`GATHER`]; `dropped` samples were lost just before `raw`.
    pub fn bytes(&mut self, wire: Wire, raw: &[u8], dropped: u64, at: Instant) -> bool {
        if dropped > 0 {
            // (The gap starts a message: it comes before these samples.)
            self.flush();
        }
        let (buf, _, last) = self.pending.get_or_insert_with(|| (self.bytes.take(self.gather), dropped, at));
        match wire {
            Wire::Offset => buf.vec().extend_from_slice(raw),
            Wire::Signed => buf.vec().extend(raw.iter().map(|b| b ^ 0x80)),
        }
        *last = at;
        if buf.len() >= self.gather {
            self.flush();
        }
        !self.closed
    }

    /// The 8-bit samples gathered so far, sent.
    pub fn flush(&mut self) {
        if let Some((buf, dropped, at)) = self.pending.take() {
            self.put(Block::U8(buf), dropped, at);
        }
    }

    /// A block; false once nobody takes them.
    pub fn send(&mut self, block: Block, dropped: u64, at: Instant) -> bool {
        self.flush();
        self.put(block, dropped, at)
    }

    fn put(&mut self, block: Block, dropped: u64, at: Instant) -> bool {
        if let Some(b) = self.raise.take() {
            // The driver's threads are all running by now.
            priority::raise_new(&b);
        }
        let shed = std::mem::take(&mut self.shed);
        let dropped = dropped + std::mem::take(&mut self.lost) + shed;
        // (Counted in now; its slot counts it out again if there's no room for it.)
        let queued = self.queued.fetch_add(1, Ordering::Relaxed) + 1;
        let msg = SourceMsg::Samples { source: self.source, block, dropped, shed, queued, slot: Slot(Some(self.queued.clone())), at };
        let sent = if self.live {
            match self.tx.try_send(msg) {
                Err(TrySendError::Full(SourceMsg::Samples { block, dropped, shed, .. })) => {
                    // Dropped here, where it's counted, not in the driver's buffer, where it isn't.
                    self.lost = dropped - shed;
                    self.shed = shed + block.len() as u64;
                    Ok(())
                }
                Err(TrySendError::Full(_)) => Ok(()),
                Err(TrySendError::Disconnected(_)) => Err(()),
                Ok(()) => Ok(()),
            }
        } else {
            self.tx.send(msg).map_err(drop)
        };
        if sent.is_err() {
            self.closed = true;
        }
        !self.closed
    }

    /// The gain the radio is set to, and was asked for ([`SourceMsg::Gain`]),
    /// when it can say. (Never waits for room: the next change says it again.)
    pub fn gained(&mut self, asked: Option<Gain>, set: Option<Gain>) {
        if let (Some(asked), Some(set)) = (asked, set) {
            let _ = self.tx.try_send(SourceMsg::Gain { source: self.source, asked, set });
        }
    }

    /// The radio it opened ([`SourceMsg::Opened`]): its serial and model, either "" when it
    /// doesn't say. (Never waits: it's said once an open, before any samples.)
    pub fn opened(&mut self, serial: impl Into<String>, model: impl Into<String>) {
        let radio = OpenedRadio { serial: serial.into().trim().to_string(), model: model.into().trim().to_string() };
        let _ = self.tx.try_send(SourceMsg::Opened { source: self.source, radio });
    }

    /// A change the radio made ([`SourceMsg::Tuned`]): after the samples before it.
    pub fn tuned(&mut self, center_hz: f64, gap: u64) -> bool {
        self.flush();
        // (Waits for room if it must: the survey can't miss one.)
        if self.tx.send(SourceMsg::Tuned { center_hz, gap }).is_err() {
            self.closed = true;
        }
        !self.closed
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.flush();
    }
}

/// A source's samples as its consumer takes them: an Airspy's real samples
/// already turned into I/Q ([`Block::Iq`]), on this (the consumer's) thread.
pub struct Inbox {
    rx: Receiver<SourceMsg>,
    real: Option<trunk_core::dsp::real_iq::RealToIq>,
    iq: Pool<Complex32>,
    /// Its thread's time spent decoding, when it's counted ([`Inbox::timed`]).
    busy: Option<Arc<trunk_app::session::Busy>>,
}

impl Inbox {
    /// One source's queue.
    pub fn new(rx: Receiver<SourceMsg>) -> Inbox {
        Inbox { rx, real: None, iq: Pool::default(), busy: None }
    }

    /// Turning real samples into I/Q counts in `busy`, its thread's time spent decoding
    /// ([`trunk_app::Feeder::busy`]).
    pub fn timed(&mut self, busy: Arc<trunk_app::session::Busy>) {
        self.busy = Some(busy);
    }

    pub fn recv_timeout(&mut self, d: Duration) -> Result<SourceMsg, RecvTimeoutError> {
        self.rx.recv_timeout(d).map(|m| self.iq_of(m))
    }

    pub fn try_recv(&mut self) -> Result<SourceMsg, TryRecvError> {
        self.rx.try_recv().map(|m| self.iq_of(m))
    }

    fn iq_of(&mut self, m: SourceMsg) -> SourceMsg {
        let SourceMsg::Samples { source, block: Block::Real16(s), dropped, shed, queued, mut slot, at } = m else { return m };
        // (Out of the queue before it's made I/Q: taken.)
        slot.taken();
        if let Some(b) = &self.busy {
            b.begin();
        }
        let mut iq = self.iq.take(s.len() / 2 + 64);
        self.real.get_or_insert_with(trunk_core::dsp::real_iq::RealToIq::new).push(&s, iq.vec());
        if let Some(b) = &self.busy {
            b.end();
        }
        SourceMsg::Samples { source, block: Block::Iq(iq), dropped, shed, queued, slot, at }
    }
}

/// Retune / gain requests for a running source: the survey's, and a gain
/// changed in Setup while recording. The source applies them between blocks
/// and answers each with [`SourceMsg::Tuned`] (only the survey listens).
#[derive(Default)]
pub struct Control {
    pub freq_hz: Mutex<Option<f64>>,
    pub gain: Mutex<Option<Gain>>,
    /// The centre and gain last applied, so a reopened device comes back so.
    pub current_hz: Mutex<Option<f64>>,
    pub current_gain: Mutex<Option<Gain>>,
    /// Released while recording ([`Control::hold`]): the radio is closed and [`run_with`] doesn't
    /// open it until this clears. Not saved: the next Start's controls are new.
    held: AtomicBool,
}

pub use sdr_core::gain::Stage;

/// A gain for a running radio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gain {
    /// Its AGC (an RTL-SDR's tuner AGC; an Airspy's runs its LNA and mixer, see [`Stages::agc`]).
    Agc,
    /// One overall gain, dB: the radio spreads it over its stages.
    Db(f32),
    /// Stage by stage (an Airspy's, a HackRF's).
    Stages(Stages),
    /// A step of one of the radio's own gain tables (libairspy's).
    Preset(Preset, u8),
    /// A step of a server's own gain index (a SpyServer's), 0 up.
    Step(u32),
    /// A SoapySDR device's gain, whole: its overall gain and every gain element it sets.
    Soapy(SoapyGain),
}

/// A SoapySDR device's gain as a source has it: the overall gain, dB (None: left as the device
/// has it), then each element it sets by the name its driver gave it (MIXER, TIA …), which the
/// overall gain alone would undo. Whole, so setting it puts the device back exactly as the source
/// has it: elements a trial set and the source doesn't are filled by the overall gain again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoapyGain {
    pub overall: Option<f64>,
    elements: [(ElementName, f64); SOAPY_MAX_ELEMENTS],
    n: u8,
}

impl SoapyGain {
    /// None: more than [`SOAPY_MAX_ELEMENTS`] elements, or a name that doesn't fit ([`ElementName`]).
    pub fn new(overall: Option<f64>, elements: &BTreeMap<String, f64>) -> Option<SoapyGain> {
        let mut g = SoapyGain { overall, ..Default::default() };
        for (k, v) in elements {
            *g.elements.get_mut(usize::from(g.n))? = (ElementName::new(k)?, *v);
            g.n += 1;
        }
        Some(g)
    }
    /// Each element it sets, by name, in name order.
    pub fn elements(&self) -> impl Iterator<Item = (&str, f64)> {
        self.elements[..usize::from(self.n)].iter().map(|(k, v)| (k.as_str(), *v))
    }
}

impl std::fmt::Display for SoapyGain {
    /// "31 dB · LNA 9 · MIX 6 · VGA 10".
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let overall = self.overall.map(|db| format!("{} dB", (db * 10.0).round() / 10.0));
        let parts: Vec<String> = overall.into_iter().chain(self.elements().map(|(k, v)| format!("{k} {v}"))).collect();
        f.write_str(&parts.join(" · "))
    }
}

/// A radio's own table of gains, one step setting every stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preset {
    Linearity,
    Sensitivity,
}

/// Gain stage by stage ([`Stage`]: sdr-core's names), each in the radio's
/// own count — an Airspy's steps (LNA 0–14, mixer and VGA 0–15), a HackRF's
/// dB (its amp 0 or 14) — and whether its AGC runs the stages left out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stages {
    levels: [Option<f32>; 5],
    pub agc: bool,
}

impl Stages {
    /// These, with `stage` at `level`.
    pub fn with(mut self, stage: Stage, level: f32) -> Stages {
        self.levels[stage.index()] = Some(level);
        self
    }
    /// These, the radio's AGC running the stages left out.
    pub fn agc(mut self) -> Stages {
        self.agc = true;
        self
    }
    /// The level set for `stage`, if any.
    pub fn get(&self, stage: Stage) -> Option<f32> {
        self.levels[stage.index()]
    }
}

impl std::fmt::Display for Stages {
    /// "AGC · VGA 10", "LNA 16 · VGA 20 · AMP on".
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let mut parts: Vec<String> = self.agc.then(|| "AGC".to_string()).into_iter().collect();
        for s in Stage::ALL {
            if let Some(v) = self.get(s) {
                parts.push(match s {
                    Stage::Amp => format!("AMP {}", if v > 0.0 { "on" } else { "off" }),
                    _ => format!("{} {v}", s.label()),
                });
            }
        }
        write!(f, "{}", parts.join(" · "))
    }
}

impl std::fmt::Display for Gain {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Gain::Agc => write!(f, "AGC"),
            Gain::Db(db) => write!(f, "{} dB", (db * 10.0).round() / 10.0),
            Gain::Stages(s) => write!(f, "{s}"),
            Gain::Preset(Preset::Linearity, step) => write!(f, "linearity {step}"),
            Gain::Preset(Preset::Sensitivity, step) => write!(f, "sensitivity {step}"),
            Gain::Step(step) => write!(f, "step {step}"),
            Gain::Soapy(g) => write!(f, "{g}"),
        }
    }
}

impl Gain {
    /// The same gain, but for float rounding (an RTL-SDR's step is an f32: 33.799999…).
    pub fn same(&self, o: &Gain) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() < 0.05;
        match (self, o) {
            (Gain::Db(a), Gain::Db(b)) => near(*a, *b),
            (Gain::Stages(a), Gain::Stages(b)) => {
                a.agc == b.agc
                    && Stage::ALL.iter().all(|&s| match (a.get(s), b.get(s)) {
                        (Some(x), Some(y)) => near(x, y),
                        (x, y) => x.is_none() && y.is_none(),
                    })
            }
            _ => self == o,
        }
    }
}

impl Control {
    /// Let go of the radio (`on`: closed at its next block, then left closed) or take it back
    /// (opened again, as after an error, at the centre and gain last set). Nothing else changes:
    /// to the engine a released radio is one that went quiet, as an unplugged one does.
    pub fn hold(&self, on: bool) {
        self.held.store(on, Ordering::Relaxed);
    }

    /// Released ([`Control::hold`]).
    pub fn held(&self) -> bool {
        self.held.load(Ordering::Relaxed)
    }

    /// Pending requests (taken).
    pub fn take(&self) -> (Option<f64>, Option<Gain>) {
        (self.freq_hz.lock().unwrap().take(), self.gain.lock().unwrap().take())
    }

    /// Between blocks: the pending requests applied to `radio` (opened at
    /// `center_hz`) and answered with [`SourceMsg::Tuned`].
    /// Released ([`Control::hold`]): [`Applied::Closed`], so the driver closes the radio (the
    /// requests wait for it to open again).
    pub fn apply(&self, radio: &mut impl Tunable, center_hz: f64, sink: &mut Sink) -> Result<Applied, String> {
        if self.held() {
            return Ok(Applied::Closed);
        }
        let (freq, gain) = self.take();
        if freq.is_none() && gain.is_none() {
            return Ok(Applied::Nothing);
        }
        let mut gap = 0;
        if let Some(f) = freq {
            let r = radio.tune(f)?;
            *self.current_hz.lock().unwrap() = Some(r.hz);
            gap += r.gap;
        }
        if let Some(g) = gain {
            let r = radio.set_gain(g)?;
            gap += r.gap;
            *self.current_gain.lock().unwrap() = Some(g);
            sink.gained(Some(g), r.gain);
        }
        let hz = self.current_hz.lock().unwrap().unwrap_or(center_hz);
        Ok(if sink.tuned(hz, gap) { Applied::Tuned } else { Applied::Closed })
    }
}

/// What [`Control::apply`] did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Applied {
    Nothing,
    /// Retuned or regained: samples queued before it are from before.
    Tuned,
    /// The receiver is gone, or the radio was released ([`Control::hold`]): stop streaming.
    Closed,
}

/// A retune done: the centre now, and the samples' worth of quiet the radio
/// made for it on purpose (0 for radios that keep sampling through a change).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Retuned {
    pub hz: f64,
    pub gap: u64,
}

/// A gain set: the samples' worth of quiet made for it (as [`Retuned::gap`]),
/// and what the radio is set to now — read back where it can say, else as its
/// driver set it, on the radio's steps and within its range. None: a kind of
/// gain it doesn't take, left alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Regained {
    pub gap: u64,
    pub gain: Option<Gain>,
}

impl Regained {
    /// A kind of gain the radio doesn't take: nothing changed.
    pub const LEFT_ALONE: Regained = Regained { gap: 0, gain: None };
}

/// An open radio, as [`Control`]'s requests change it ([`Control::apply`]).
pub trait Tunable {
    /// Retune to `hz`.
    fn tune(&mut self, hz: f64) -> Result<Retuned, String>;
    /// Set `g` (a kind of gain the radio doesn't take is left alone), and say
    /// what it's set to.
    fn set_gain(&mut self, g: Gain) -> Result<Regained, String>;
}

/// A radio's driver: [`run_with`] keeps it streaming.
pub trait Radio: Send + 'static {
    /// How long to wait before opening it again after an error.
    const BACKOFF: Duration;
    /// Its sample rate (I/Q samples per second).
    fn rate_hz(&self) -> f64;
    /// It opens at `hz` from now on (where the survey last tuned it).
    fn retune_to(&mut self, hz: f64);
    /// It opens with `g` from now on (the gain last set while running).
    fn gain_to(&mut self, g: Gain);
    /// The gain it opens with (None: none it sets, or none a [`Gain`] says).
    /// Its driver says what that set it to ([`Sink::gained`]), as [`Tunable::set_gain`] does for a change.
    fn gain(&self) -> Option<Gain>;
    /// Open it and stream into `sink` until `stop` or an error, retuning on
    /// `ctl`'s requests (each answered with [`SourceMsg::Tuned`]).
    fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String>;
}

/// Stream `radio` as source `source` until `stop` is set; blocks go to
/// `tx`. Reopens it after errors (a USB stall, a sleep/wake, an unplug, a
/// stuck stream) after its back-off, at the centre and gain `ctl` last set.
/// This thread, and the threads the radio's driver starts, run real time
/// ([`priority`]).
///
/// Released ([`Control::hold`]), it's closed and isn't opened again until taken back: each is said
/// once ([`SourceMsg::Released`]).
pub fn run_with<R: Radio>(source: usize, mut radio: R, tx: SyncSender<SourceMsg>, stop: Arc<AtomicBool>, ctl: Option<Arc<Control>>) {
    priority::raise_self();
    let held = || ctl.as_ref().is_some_and(|c| c.held());
    let mut released = false;
    while !stop.load(Ordering::Relaxed) {
        if held() {
            if !released {
                released = true;
                let _ = tx.send(SourceMsg::Released { source, released });
            }
            std::thread::sleep(HELD_POLL);
            continue;
        }
        if released {
            released = false;
            let _ = tx.send(SourceMsg::Released { source, released });
        }
        if let Some(c) = ctl.as_ref().and_then(|c| *c.current_hz.lock().unwrap()) {
            radio.retune_to(c);
        }
        if let Some(g) = ctl.as_ref().and_then(|c| *c.current_gain.lock().unwrap()) {
            radio.gain_to(g);
        }
        let mut sink = Sink::new(source, tx.clone(), radio.rate_hz(), true);
        sink.raise = Some(priority::before());
        let r = radio.stream_once(&mut sink, &stop, ctl.as_deref());
        drop(sink);
        // (Closing a radio being released can fail on the way out: not news.)
        if let Err(e) = r
            && !held()
        {
            let _ = tx.send(SourceMsg::Error { source, error: crate::radio::usb_memory_hint(&e) });
            std::thread::sleep(R::BACKOFF);
        }
    }
}

/// How often a released radio's thread looks for Resume (or Stop).
const HELD_POLL: Duration = Duration::from_millis(100);

/// How long a radio's stream has gone without samples. Each driver's read loop notes every read that
/// brought some ([`Silence::heard`]) and, after one that didn't (timed out, empty, …), asks
/// [`Silence::check`]: an error once there have been none for its limit, and so a reopen. Counting
/// timeouts instead missed reads that come back at once with nothing (SoapyRemote's first packets, a
/// USRP's), and taking an empty read as success reopened the radio without a word.
#[derive(Clone, Copy, Debug)]
pub struct Silence {
    limit: Duration,
    last: Instant,
}

impl Silence {
    /// For a stream started at `at` that may go `limit` without a sample.
    pub fn since(limit: Duration, at: Instant) -> Silence {
        Silence { limit, last: at }
    }
    /// For a stream started now.
    pub fn new(limit: Duration) -> Silence {
        Silence::since(limit, Instant::now())
    }
    /// A read at `at` brought samples.
    pub fn heard(&mut self, at: Instant) {
        self.last = at;
    }
    /// When samples last came (or the stream started).
    pub fn last(&self) -> Instant {
        self.last
    }
    /// Whether, at `at`, there have been none for the limit.
    pub fn over(&self, at: Instant) -> bool {
        at.saturating_duration_since(self.last) >= self.limit
    }
    /// After a read without samples, at `at`: "{name}: no samples for N s" once there have been none for the limit.
    pub fn check(&self, name: &str, at: Instant) -> Result<(), String> {
        if self.over(at) {
            return Err(format!("{name}: no samples for {} s", self.limit.as_secs()));
        }
        Ok(())
    }
}

/// Watches a radio's raw 8-bit stream for the ways a stuck one fails while
/// still "streaming" — a frozen waterfall at the full rate, nothing dropped.
/// Live RF never repeats itself (the noise alone sees to that), so a block
/// that does — the one before it again, or one run of bytes over and over
/// (whole USB packets; the RTL2832U's 3,760-byte FIFO replay, sdr-rtl
/// findings 9) — is a radio replaying a buffer; and one that sends far
/// faster than its rate is replaying its FIFO. Either for [`STUCK_FOR`]
/// is an error (and so a reopen). A stuck radio replays every block, so
/// one block a second is looked at for replay, with the block after it to
/// compare, not all of them: searching each for a period, and keeping each
/// to compare with the next, cost most of a source thread.
pub struct StreamCheck {
    /// Bytes per second as set.
    rate: f64,
    /// The block last looked at, kept for the one after it; whether it
    /// repeated itself.
    looked: Vec<u8>,
    held: Option<bool>,
    replay_since: Option<Instant>,
    /// When the next block is looked at for replay.
    next_look: Option<Instant>,
    /// The rate window: when it began, the bytes since.
    window: Option<(Instant, u64)>,
    fast_windows: u32,
}

/// How long a stream may replay itself before it counts as stuck.
const STUCK_FOR: Duration = Duration::from_secs(2);

/// How often a block is looked at for replay.
const LOOK_EVERY: Duration = Duration::from_secs(1);

impl StreamCheck {
    /// For a radio sending `rate_hz` I/Q samples a second, 2 bytes each.
    pub fn new(rate_hz: f64) -> StreamCheck {
        StreamCheck { rate: rate_hz * 2.0, looked: Vec::new(), held: None, replay_since: None, next_look: None, window: None, fast_windows: 0 }
    }

    /// Each block as it comes: Err once the stream is stuck.
    pub fn block(&mut self, b: &[u8], at: Instant) -> Result<(), String> {
        if let Some(periodic) = self.held.take() {
            // The block after a look: the looked-at one again, or that one a run of bytes over and over.
            if !(periodic || b == self.looked.as_slice()) {
                self.replay_since = None;
            } else if at.saturating_duration_since(*self.replay_since.get_or_insert(at)) >= STUCK_FOR {
                return Err("keeps sending the same samples over and over (its USB stream is stuck, so the waterfall stands still)".into());
            }
        } else if self.next_look.is_none_or(|t| at >= t) {
            self.next_look = Some(at + LOOK_EVERY);
            self.held = Some(periodic(b));
            self.looked.clear();
            self.looked.extend_from_slice(b);
        }
        // Seconds-long windows, two in a row past 1.5×: a backlog the
        // transfers held while this thread waited empties faster than that.
        let (start, n) = self.window.get_or_insert((at, 0));
        *n += b.len() as u64;
        let secs = at.duration_since(*start).as_secs_f64();
        if secs >= 1.0 {
            let ratio = *n as f64 / secs / self.rate;
            self.window = Some((at, 0));
            self.fast_windows = if ratio > 1.5 { self.fast_windows + 1 } else { 0 };
            if self.fast_windows >= 2 {
                return Err(format!("sends samples at {ratio:.1}× its sample rate (it's replaying its buffer, not receiving)"));
            }
        }
        Ok(())
    }
}

/// Whether `b` is one run of bytes over and over (any period up to half of it).
fn periodic(b: &[u8]) -> bool {
    const HEAD: usize = 64;
    let n = b.len();
    n >= 2 * HEAD && (1..=n / 2).filter(|&p| b[p] == b[0]).any(|p| b[p..p + HEAD] == b[..HEAD] && b[p..] == b[..n - p])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, mut x: u32) -> Vec<u8> {
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect()
    }

    /// Fresh samples never count; a block sent again, or a run of bytes
    /// repeated within one (the chip's 3,760-byte replay too), count once
    /// they've gone on for STUCK_FOR (found within a look of that); so does
    /// a stream at 10× its rate.
    #[test]
    fn stuck_streams_are_found() {
        assert!(!periodic(&noise(1 << 18, 1)));
        assert!(periodic(&noise(1536, 2).repeat(64)), "whole packets over and over");
        assert!(periodic(&noise(3760, 3).repeat(8)[..16384]), "the FIFO replay");
        assert!(periodic(&[127; 4096]), "nothing at all");
        let t0 = Instant::now();
        let mut c = StreamCheck::new(2.4e6);
        // 16 KiB at 2.4 MS/s: one every 3.4 ms.
        let at = |k: u32| t0 + Duration::from_micros(3413) * k;
        for k in 0..2000 {
            assert!(c.block(&noise(16384, k + 1), at(k)).is_ok());
        }
        // Stuck: found at the first look STUCK_FOR after the first (each look a block and the one after it).
        for (stuck, what) in [(noise(16384, 99), "the same block"), (noise(3760, 3).repeat(5)[..16384].to_vec(), "the FIFO replay")] {
            let mut c = StreamCheck::new(2.4e6);
            let (k, r) = (0..2000).map(|k| (k, c.block(&stuck, at(k)))).find(|(_, r)| r.is_err()).unwrap();
            assert!(r.unwrap_err().contains("same samples"), "{what}");
            let after = at(k) - t0;
            assert!(after >= STUCK_FOR && after <= STUCK_FOR + LOOK_EVERY + Duration::from_millis(10), "{what}: {after:?}");
        }
        let mut c = StreamCheck::new(2.4e6);
        let fast = |k: u32| t0 + Duration::from_micros(341) * k;
        let r = (0..20_000).map(|k| c.block(&noise(16384, k + 1), fast(k))).find(Result::is_err);
        assert!(r.unwrap().unwrap_err().contains("10.0×"));
    }

    /// A buffer goes back to its pool when dropped, and the next copy reuses it.
    #[test]
    fn buffers_are_reused() {
        let pool = Pool::<u8>::default();
        let a = pool.copy(&[1, 2, 3]);
        let ptr = a.as_ptr();
        drop(a);
        let b = pool.copy(&[4, 5]);
        assert_eq!(b.as_ptr(), ptr);
        assert_eq!(&*b, &[4, 5]);
    }

    /// A full queue never holds a live radio up: the block is dropped and its
    /// samples told with the next one, as the queue's (`shed`), apart from the
    /// driver's own count; small transfers are gathered; signed bytes arrive offset.
    #[test]
    fn a_live_sink_never_waits_and_counts_what_it_drops() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut s = Sink::new(0, tx, 2.4e6, true);
        let t = Instant::now();
        let a = s.iq_buffer(4);
        s.send(Block::Iq(a), 3, t);
        let mut b = s.iq_buffer(10);
        b.vec().resize(10, Complex32::default());
        assert!(s.send(Block::Iq(b), 0, t), "full: dropped, not waited for");
        let take = |rx: &Receiver<SourceMsg>| match rx.try_recv() {
            Ok(SourceMsg::Samples { block, dropped, shed, .. }) => (block.len(), dropped, shed),
            _ => panic!("samples"),
        };
        assert_eq!(take(&rx), (0, 3, 0), "the driver's 3: not the queue's");
        s.iq(&[Complex32::default(); 2], 1, t);
        assert_eq!(take(&rx), (2, 1 + 10, 10), "the dropped block's 10 told with the next, as the queue's");
        // A block dropped with the driver's count on it: the count is still the driver's, the block the queue's.
        s.iq(&[Complex32::default(); 3], 0, t);
        s.iq(&[Complex32::default(); 5], 7, t);
        assert_eq!(take(&rx), (3, 0, 0));
        s.iq(&[Complex32::default(); 4], 2, t);
        assert_eq!(take(&rx), (4, 2 + 7 + 5, 5), "the driver's 7 and 2, the queue's 5");
        // 2.4 MS/s: gathered into ~120 KB messages.
        s.bytes(Wire::Signed, &[0, 1, 0x80, 0xff], 0, t);
        s.bytes(Wire::Signed, &[5; 16384], 0, t);
        assert!(rx.try_recv().is_err(), "still gathering");
        s.flush();
        match rx.try_recv() {
            Ok(SourceMsg::Samples { block: Block::U8(b), .. }) => assert_eq!((&b[..4], b.len()), (&[0x80, 0x81, 0, 0x7f][..], 16388)),
            _ => panic!("bytes"),
        }
        drop(rx);
        assert!(!s.iq(&[], 0, t), "nobody takes them: stop");
    }

    /// How full the queue is: each block says how many were in it as it went in, itself
    /// included; a block taken, or one there was no room for, is counted out.
    #[test]
    fn each_block_says_how_full_the_queue_was() {
        let (tx, rx) = std::sync::mpsc::sync_channel(3);
        let mut s = Sink::new(0, tx, 10e6, true);
        let t = Instant::now();
        for _ in 0..4 {
            s.iq(&[Complex32::default(); 2], 0, t);
        }
        assert_eq!(s.queued.load(Ordering::Relaxed), 3, "the 4th had no room: counted out");
        let mut inbox = Inbox::new(rx);
        let queued = |m: SourceMsg| match m {
            SourceMsg::Samples { queued, .. } => queued,
            _ => panic!("samples"),
        };
        assert_eq!(queued(inbox.try_recv().unwrap()), 1);
        s.iq(&[Complex32::default(); 2], 0, t);
        let got: Vec<usize> = (0..3).map(|_| queued(inbox.try_recv().unwrap())).collect();
        assert_eq!(got, [2, 3, 3], "one taken, one more in");
        assert_eq!(s.queued.load(Ordering::Relaxed), 0);
        // An Airspy's block is out of the queue once taken, before it's made I/Q.
        s.real16(&[1000i16; 4096], 0, t);
        let m = inbox.try_recv().unwrap();
        assert_eq!(s.queued.load(Ordering::Relaxed), 0, "taken, though still held");
        assert_eq!(queued(m), 1);
    }

    #[test]
    fn real_samples_become_iq() {
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let mut s = Sink::new(0, tx, 10e6, true);
        s.real16(&[1000i16; 4096], 0, Instant::now());
        let mut inbox = Inbox::new(rx);
        match inbox.try_recv() {
            Ok(SourceMsg::Samples { block: Block::Iq(iq), .. }) => assert!(!iq.is_empty()),
            _ => panic!("I/Q"),
        }
    }

    /// A radio's gain set is weighed against what was asked once, in one place: but for float rounding.
    #[test]
    fn a_gain_is_the_same_but_for_rounding() {
        assert!(Gain::Db(33.8).same(&Gain::Db(33.799_999)) && !Gain::Db(34.0).same(&Gain::Db(33.8)));
        assert_eq!(Gain::Db(33.799_999).to_string(), "33.8 dB");
        let s = Stages::default().with(Stage::Lna, 24.0).with(Stage::Vga, 30.0);
        assert!(Gain::Stages(s).same(&Gain::Stages(s)) && !Gain::Stages(s).same(&Gain::Stages(s.with(Stage::Vga, 28.0))));
        assert!(!Gain::Stages(s).same(&Gain::Stages(s.with(Stage::Amp, 0.0))), "a stage one has, the other hasn't");
        assert!(!Gain::Agc.same(&Gain::Db(30.0)));
    }

    /// Only the time since the last samples counts, however the reads without any came back.
    #[test]
    fn silence_is_the_time_since_the_last_samples() {
        let t0 = Instant::now();
        let mut s = Silence::since(Duration::from_secs(3), t0);
        assert_eq!(s.check("USRP", t0 + Duration::from_millis(2900)), Ok(()));
        s.heard(t0 + Duration::from_secs(2));
        assert_eq!(s.check("USRP", t0 + Duration::from_millis(4900)), Ok(()), "samples start it again");
        assert_eq!(s.check("USRP", t0 + Duration::from_secs(5)), Err("USRP: no samples for 3 s".into()));
        assert_eq!(s.last(), t0 + Duration::from_secs(2));
    }

    /// A gain changed while running: the radio says what it set, and the sink tells it with what was asked.
    #[test]
    fn a_gain_change_says_what_the_radio_set() {
        struct Stepped;
        impl Tunable for Stepped {
            fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
                Ok(Retuned { hz, gap: 0 })
            }
            fn set_gain(&mut self, g: Gain) -> Result<Regained, String> {
                Ok(match g {
                    Gain::Db(db) => Regained { gap: 5, gain: Some(Gain::Db((db * 10.0 / 13.0).round() * 1.3)) },
                    _ => Regained::LEFT_ALONE,
                })
            }
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let mut sink = Sink::new(3, tx, 1e6, true);
        let ctl = Control::default();
        *ctl.gain.lock().unwrap() = Some(Gain::Db(34.0));
        assert_eq!(ctl.apply(&mut Stepped, 851e6, &mut sink), Ok(Applied::Tuned));
        assert!(matches!(rx.try_recv(), Ok(SourceMsg::Gain { source: 3, asked: Gain::Db(a), set: Gain::Db(s) }) if a == 34.0 && (s - 33.8).abs() < 1e-4));
        assert!(matches!(rx.try_recv(), Ok(SourceMsg::Tuned { gap: 5, .. })));
        *ctl.gain.lock().unwrap() = Some(Gain::Agc);
        ctl.apply(&mut Stepped, 851e6, &mut sink).unwrap();
        assert!(matches!(rx.try_recv(), Ok(SourceMsg::Tuned { .. })), "a gain it doesn't take: nothing said of it");
    }

    /// Released while recording: the radio closes at its next block and isn't opened again (said
    /// once) until resumed, when it opens as after an error, at the centre last set.
    #[test]
    fn a_released_radio_stays_closed_until_resumed() {
        struct Fake;
        impl Tunable for Fake {
            fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
                Ok(Retuned { hz, gap: 0 })
            }
            fn set_gain(&mut self, _: Gain) -> Result<Regained, String> {
                Ok(Regained::LEFT_ALONE)
            }
        }
        /// Each open: the centre it opened at.
        struct Counted(Arc<Mutex<Vec<f64>>>, f64);
        impl Radio for Counted {
            const BACKOFF: Duration = Duration::from_millis(1);
            fn rate_hz(&self) -> f64 {
                1e6
            }
            fn retune_to(&mut self, hz: f64) {
                self.1 = hz;
            }
            fn gain_to(&mut self, _: Gain) {}
            fn gain(&self) -> Option<Gain> {
                None
            }
            fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String> {
                self.0.lock().unwrap().push(self.1);
                while !stop.load(Ordering::Relaxed) {
                    if ctl.unwrap().apply(&mut Fake, self.1, sink)? == Applied::Closed {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(())
            }
        }
        let wait_for = |what: &str, f: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(5);
            while !f() {
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let (opens, ctl, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Control::default()), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let t = {
            let (opens, ctl, stop) = (opens.clone(), ctl.clone(), stop.clone());
            std::thread::spawn(move || run_with(2, Counted(opens, 851e6), tx, stop, Some(ctl)))
        };
        let released = |rx: &Receiver<SourceMsg>| loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(SourceMsg::Released { source: 2, released }) => return released,
                Ok(SourceMsg::Error { error, .. }) => panic!("{error}"),
                Ok(_) => {}
                Err(e) => panic!("nothing said: {e}"),
            }
        };
        wait_for("opened", &|| opens.lock().unwrap().len() == 1);
        *ctl.current_hz.lock().unwrap() = Some(852e6);
        ctl.hold(true);
        assert!(released(&rx), "released, once closed");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(opens.lock().unwrap().len(), 1, "not opened again while released");
        ctl.hold(false);
        assert!(!released(&rx), "resumed");
        wait_for("opened again", &|| opens.lock().unwrap().len() == 2);
        assert_eq!(opens.lock().unwrap()[1], 852e6, "at the centre last set");
        ctl.hold(true);
        assert!(released(&rx));
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        assert_eq!(opens.lock().unwrap().len(), 2, "Stop while released: the thread ends, nothing opened");
    }
}

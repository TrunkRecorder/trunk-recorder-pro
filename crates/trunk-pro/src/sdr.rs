//! The radio runtime: what every radio's driver ([`crate::radio`]) streams
//! through, and what the threads that take its samples receive.
//!
//! A source runs on a thread of its own ([`run_with`]): opened (with a
//! deadline, [`crate::radio::open`]), streamed into a [`Sink`] until an error,
//! then reopened after its back-off at the centre and gain last set. The
//! sink never holds a live radio up: a full queue costs that block, counted,
//! not the driver's own buffer (which an RTL-SDR would overflow unseen).

use trunk_core::dsp::iq16::I16Scale;
use trunk_core::dsp::iq_slice::IqSlice;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use num_complex::Complex32;
use trunk_app::backoff::Backoff;
use trunk_app::session::OpenedRadio;

use crate::pause::pause;
use crate::radio::priority;

/// What a source thread sends.
pub enum SourceMsg {
    /// Samples, the samples lost just before them (the driver's count, and
    /// blocks the queue had no room for), and when the driver handed them
    /// over (the source's clock is measured by it). `queue_lost`: of `dropped`, those
    /// the queue had no room for (its decoding fell behind), not the driver's.
    /// `queued`: the blocks in the queue as this one went in, itself included;
    /// `slot` counts it out of the queue when it's taken (dropped).
    Samples { source: usize, block: Block, dropped: u64, queue_lost: u64, queued: usize, slot: Slot, at: Instant },
    /// A [`Control`] request was applied: the samples after this are at
    /// `center_hz`, and the radio made `gap` samples' worth of quiet on purpose
    /// for it (an RTL-SDR's halt), not lost.
    Tuned { center_hz: f64, gap: u64 },
    /// It failed; `retry`: it's tried again this long after (none: it isn't).
    Error { source: usize, error: String, retry: Option<Duration> },
    /// The gain source `source`'s radio is set to (`set`: read back where it
    /// can say, else as its driver set it), as it opened or as it changed,
    /// and the gain it was asked for.
    Gain { source: usize, asked: Gain, set: Gain },
    /// Source `source` opened this radio (each time it opens one: a reopen after an error may
    /// find another, when it names none).
    Opened { source: usize, radio: OpenedRadio },
    /// A finite source (a capture file) has no more data.
    End { source: usize },
    /// The source's radio is being opened again ([`run_with`]: after an error, a server reconnected
    /// to, a release): after the samples before it, so its decoding thread fills in what it missed
    /// before the next ([`trunk_app::Feeder::reopened`]).
    Reopened,
    /// Source `source`'s radio was let go of ([`Control::hold`]: closed, nothing opens it) or,
    /// `released` false, taken back (opened again as after an error).
    Released { source: usize, released: bool },
}

/// One block of samples, in a buffer its driver's thread reuses.
pub enum Block {
    /// 8-bit offset I/Q (RTL-SDR; a HackRF's signed bytes, offset as sent).
    U8(Pooled<u8>),
    /// 16-bit I/Q, read as `scale` says (the bits its values hold, a gain to divide out:
    /// [`trunk_core::dsp::iq16::I16Scale`]), made float as the channelizer takes them, as 8-bit
    /// samples are: a quarter of the bytes of float I/Q through the queue and the decoding thread.
    I16 { iq: Pooled<i16>, scale: I16Scale },
    /// Float I/Q.
    Iq(Pooled<Complex32>),
    /// Real samples at twice the I/Q rate (an Airspy's or RFOne's ADC, libairspy's
    /// INT16_REAL), on the thread that takes them, not the driver's: the channelizer's FFT
    /// makes them I/Q while recording ([`Inbox::keep_real`]); elsewhere the [`Inbox`] does.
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
            Block::Audio { samples, channels } => samples.len() / channels.max(&1),
            b => b.iq().map_or(0, |s| s.len()),
        }
    }

    /// Its I/Q samples as they came, for whatever takes them ([`IqSlice`]: the engine, the survey,
    /// the profiler); none for a stream's audio.
    pub fn iq(&self) -> Option<IqSlice<'_>> {
        Some(match self {
            Block::U8(b) => IqSlice::U8(&b[..]),
            Block::I16 { iq, scale } => IqSlice::I16(&iq[..], *scale),
            Block::Iq(b) => IqSlice::Iq(&b[..]),
            Block::Real16(b) => IqSlice::Real16(&b[..]),
            Block::Audio { .. } => return None,
        })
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
    /// had no room for, and the samples of such blocks ([`SourceMsg::Samples`]'s `queue_lost`).
    lost: u64,
    queue_lost: u64,
    /// The blocks of samples in the queue now ([`Slot`]).
    queued: Arc<AtomicUsize>,
    closed: bool,
    /// The gain the radio is asked for now: what it opens with ([`Source::gain`], or the last it was changed
    /// to, [`Control::apply`]). Its driver says what that set it to ([`Sink::gained`]).
    pub asked: Option<Gain>,
    bytes: Pool<u8>,
    iq: Pool<Complex32>,
    shorts: Pool<i16>,
    audio: Pool<f32>,
    /// Bytes per 8-bit message, and the one being gathered (its dropped, when the last part came).
    gather: usize,
    pending: Option<(Pooled<u8>, u64, Instant)>,
    /// The threads before the radio opened: its driver's are raised on the first samples.
    raise: Option<priority::Before>,
    /// When the first samples came this time it was open.
    heard: Option<Instant>,
    /// Whether a reset of the radio's USB device was allowed when it opened ([`run_with`]), and
    /// what the driver reset ([`Sink::reset`]).
    may_reset: bool,
    reset: Option<String>,
    /// The source's id ([`Source::id`](trunk_app::config::Source::id)): which source has the radio open ([`Sink::holds`]).
    pub id: trunk_app::config::SourceId,
    /// The radio it has open, let go of with the sink ([`crate::radio::hold`]).
    held: Option<crate::radio::Held>,
}

impl Sink {
    /// For source `source` at `rate_hz`; `live`: a radio (see [`Sink::live`]).
    pub fn new(source: usize, tx: SyncSender<SourceMsg>, rate_hz: f64, live: bool) -> Sink {
        let gather = ((rate_hz * 2.0 * GATHER.as_secs_f64()) as usize).clamp(16 << 10, 1 << 20);
        Sink { source, tx, live, lost: 0, queue_lost: 0, queued: Arc::default(), closed: false, asked: None, bytes: Pool::default(), iq: Pool::default(), shorts: Pool::default(), audio: Pool::default(), gather, pending: None, raise: None, heard: None, may_reset: true, reset: None, id: Default::default(), held: None }
    }

    /// Whether the driver may reset the radio's USB device now that its stream has stalled: a
    /// wedged radio often comes back from a reset as from being unplugged. Once per stall: not
    /// again until a stream has brought samples since the last reset ([`run_with`]).
    pub fn may_reset(&self) -> bool {
        self.may_reset || self.heard.is_some()
    }

    /// How long it has streamed since it opened: from its first samples (opening it isn't streaming).
    pub fn streamed(&self) -> Duration {
        self.heard.map_or(Duration::ZERO, |t| t.elapsed())
    }

    /// The radio `id` of `kind` its driver opened, as a list of radios names it ([`crate::radio::hold`]):
    /// said to be this source's until the stream ends (the sink is dropped after the driver returns).
    pub fn holds(&mut self, kind: &str, id: &str) {
        self.held = Some(crate::radio::hold(kind, id, self.id));
    }

    /// The driver reset the radio's USB device (`what`, for the log).
    pub fn reset(&mut self, what: impl Into<String>) {
        self.reset = Some(what.into());
    }

    /// An empty buffer for `n` I/Q samples, to fill and [`Sink::send`].
    pub fn iq_buffer(&self, n: usize) -> Pooled<Complex32> {
        self.iq.take(n)
    }

    /// An empty buffer for `n` 16-bit values, to fill and [`Sink::send`] ([`Block::I16`]).
    pub fn i16_buffer(&self, n: usize) -> Pooled<i16> {
        self.shorts.take(n)
    }

    /// Real samples, copied ([`Block::Real16`]).
    pub fn real16(&mut self, s: &[i16], dropped: u64, at: Instant) -> bool {
        let b = Block::Real16(self.shorts.copy(s));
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
        if !raw.is_empty() {
            self.heard.get_or_insert_with(Instant::now);
        }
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
        self.heard.get_or_insert_with(Instant::now);
        if let Some(b) = self.raise.take() {
            // The driver's threads are all running by now.
            priority::raise_new(&b);
        }
        let queue_lost = std::mem::take(&mut self.queue_lost);
        let dropped = dropped + std::mem::take(&mut self.lost) + queue_lost;
        // (Counted in now; its slot counts it out again if there's no room for it.)
        let queued = self.queued.fetch_add(1, Ordering::Relaxed) + 1;
        let msg = SourceMsg::Samples { source: self.source, block, dropped, queue_lost, queued, slot: Slot(Some(self.queued.clone())), at };
        let sent = if self.live {
            match self.tx.try_send(msg) {
                Err(TrySendError::Full(SourceMsg::Samples { block, dropped, queue_lost, .. })) => {
                    // Dropped here, where it's counted, not in the driver's buffer, where it isn't.
                    self.lost = dropped - queue_lost;
                    self.queue_lost = queue_lost + block.len() as u64;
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

    /// The gain the radio is set to, and was asked for ([`Sink::asked`]; [`SourceMsg::Gain`]),
    /// when it can say. (Never waits for room: the next change says it again.)
    pub fn gained(&mut self, set: Option<Gain>) {
        if let (Some(asked), Some(set)) = (self.asked, set) {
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
    /// Real samples handed on as they came ([`Inbox::keep_real`]).
    keep_real: bool,
    iq: Pool<Complex32>,
    /// Its thread's time spent decoding, when it's counted ([`Inbox::timed`]).
    busy: Option<Arc<trunk_app::session::Busy>>,
}

impl Inbox {
    /// One source's queue.
    pub fn new(rx: Receiver<SourceMsg>) -> Inbox {
        Inbox { rx, real: None, keep_real: false, iq: Pool::default(), busy: None }
    }

    /// Turning real samples into I/Q counts in `busy`, its thread's time spent decoding
    /// ([`trunk_app::Feeder::busy`]).
    pub fn timed(&mut self, busy: Arc<trunk_app::session::Busy>) {
        self.busy = Some(busy);
    }

    /// Real samples handed on as [`Block::Real16`], for a consumer that takes them (the
    /// channelizer does the real-to-I/Q in its FFT: [`trunk_app::Feeder::push_iq`]).
    pub fn keep_real(&mut self) {
        self.keep_real = true;
    }

    pub fn recv_timeout(&mut self, d: Duration) -> Result<SourceMsg, RecvTimeoutError> {
        self.rx.recv_timeout(d).map(|m| self.iq_of(m))
    }

    pub fn try_recv(&mut self) -> Result<SourceMsg, TryRecvError> {
        self.rx.try_recv().map(|m| self.iq_of(m))
    }

    fn iq_of(&mut self, m: SourceMsg) -> SourceMsg {
        if self.keep_real {
            return m;
        }
        let SourceMsg::Samples { source, block: Block::Real16(s), dropped, queue_lost, queued, mut slot, at } = m else { return m };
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
        SourceMsg::Samples { source, block: Block::Iq(iq), dropped, queue_lost, queued, slot, at }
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
pub use trunk_app::gain::{Gain, Preset, SoapyGain, Stages};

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
            sink.asked = Some(g);
            sink.gained(r.gain);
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
    /// How long to wait before opening it again after an error, on this computer (one on the network
    /// waits longer the longer it fails: [`Backoff::reopening`]).
    const BACKOFF: Duration;
    /// Its sample rate (I/Q samples per second).
    fn rate_hz(&self) -> f64;
    /// It opens at `hz` from now on (where the survey last tuned it).
    fn retune_to(&mut self, hz: f64);
    /// It opens with `g` from now on (the gain last set while running).
    fn gain_to(&mut self, g: Gain);
    /// Open it and stream into `sink` until `stop` or an error, retuning on
    /// `ctl`'s requests (each answered with [`SourceMsg::Tuned`]).
    fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String>;
}

/// Stream `radio` as source `source`, which asks `asked` of it ([`Source::gain`]), until `stop` is
/// set; blocks go to `tx`. Reopens it after errors (a USB stall, a sleep/wake, an unplug, a
/// stuck stream, a server gone) after its back-off ([`Backoff::reopening`]: longer each time for one
/// `on_network`), at the centre and gain `ctl` last set. A Stop or a Release ends the wait.
/// This thread, and the threads the radio's driver starts, run real time
/// ([`priority`]).
///
/// Released ([`Control::hold`]), it's closed and isn't opened again until taken back: each is said
/// once ([`SourceMsg::Released`]).
pub fn run_with<R: Radio>(source: usize, id: trunk_app::config::SourceId, on_network: bool, mut radio: R, asked: Option<Gain>, tx: SyncSender<SourceMsg>, stop: Arc<AtomicBool>, ctl: Option<Arc<Control>>) {
    priority::raise_self();
    let held = || ctl.as_ref().is_some_and(|c| c.held());
    let mut released = false;
    let mut may_reset = true;
    let mut opened = false;
    let mut retry = Backoff::reopening(R::BACKOFF, on_network);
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
            retry.reset();
            let _ = tx.send(SourceMsg::Released { source, released });
        }
        if let Some(c) = ctl.as_ref().and_then(|c| *c.current_hz.lock().unwrap()) {
            radio.retune_to(c);
        }
        // (What it opens with: the gain last set while running, else the source's.)
        let now = ctl.as_ref().and_then(|c| *c.current_gain.lock().unwrap());
        if let Some(g) = now {
            radio.gain_to(g);
        }
        // (Waits for room if it must: it marks where the gap is, as a retune's does.)
        if std::mem::replace(&mut opened, true) && tx.send(SourceMsg::Reopened).is_err() {
            return;
        }
        let mut sink = Sink::new(source, tx.clone(), radio.rate_hz(), true);
        sink.id = id;
        sink.asked = now.or(asked);
        sink.raise = Some(priority::before());
        sink.may_reset = may_reset;
        let r = radio.stream_once(&mut sink, &stop, ctl.as_deref());
        // A reset that brought no samples isn't tried again; one is allowed again once samples come.
        may_reset = sink.reset.is_none() && sink.may_reset();
        if let Some(what) = sink.reset.take() {
            log::warn!("{what}");
        }
        // Nobody takes its samples any more (its decoding thread is gone): opened again, it would
        // close at its first block, again and again (#358: an Airspy reopened every 50 ms).
        if sink.closed {
            return;
        }
        let streamed = sink.streamed();
        drop(sink);
        // (Closing a radio being released can fail on the way out: not news.)
        if let Err(e) = r
            && !held()
        {
            let wait = retry.failed(streamed);
            let _ = tx.send(SourceMsg::Error { source, error: crate::radio::usb_memory_hint(&e), retry: Some(wait) });
            // (A stop waits for this thread to end.)
            pause(wait, || stop.load(Ordering::Relaxed) || held());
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
    /// How long a radio may send no samples before it is taken for stuck, by how it hands them over: a USB
    /// radio's blocks come every few ms (a dongle's, an Airspy's, a HackRF's) ...
    pub const BLOCKS: Duration = Duration::from_secs(2);
    /// ... a link may pause (a socket to `rtl_tcp` or a SpyServer, a USRP's second-long reads) ...
    pub const LINK: Duration = Duration::from_secs(3);
    /// ... and a read that itself waits seconds (a bladeRF's 3.5 s, SoapySDR's, an internet stream's) allows several.
    pub const SLOW: Duration = Duration::from_secs(10);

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

/// A radio's read loop, the shape its drivers share: until `stop`, each time round the controls are applied
/// (`apply`: a retune or gain change the survey or Setup asked for, [`Control::apply`] on the radio; a radio
/// released, [`Applied::Closed`], ends it) and then `read` reads once: it sends what it got on to `sink`, notes
/// samples heard ([`Silence::heard`]) or, after a read without any, asks [`Silence::check`], and says whether
/// anyone is still taking them (false ends it, as an error does). `apply`'s answer is `read`'s too (a retune
/// restarts a timestamp's count). The driver keeps what the radio is open in `radio`, and what a read keeps
/// from one to the next in `read`; what to do on the way out, with the result, is its own.
pub fn pump<R>(
    sink: &mut Sink,
    stop: &AtomicBool,
    ctl: Option<&Control>,
    mut silence: Silence,
    radio: &mut R,
    mut apply: impl FnMut(&mut R, &Control, &mut Sink) -> Result<Applied, String>,
    mut read: impl FnMut(&mut R, &mut Sink, &mut Silence, Applied) -> Result<bool, String>,
) -> Result<(), String> {
    while !stop.load(Ordering::Relaxed) {
        let applied = match ctl {
            Some(c) => match apply(radio, c, sink)? {
                Applied::Closed => return Ok(()),
                a => a,
            },
            None => Applied::Nothing,
        };
        if !read(radio, sink, &mut silence, applied)? {
            return Ok(());
        }
    }
    Ok(())
}

/// A stream's timestamps, as what they say of samples lost: a buffer that
/// starts later than the samples before it end lost the difference.
///
/// A read without a time continues the one before: SoapyRemote stamps only
/// the first read of a network buffer split over several (the rest of it
/// comes back with no time), so those samples count too, or the next
/// buffer's time looks ahead by them (#209). And timestamps that don't keep
/// to the sample count are noticed over the first second, said once, and
/// ignored: samples lost are then counted by overflows, as with none.
///
/// That's judged over windows of samples, not step by step: SoapyRTLSDR
/// before 0.3.4 counts its buffers' times in bytes but the reads within one
/// in samples, so over SoapyRemote's small reads most steps keep to the
/// count and each buffer's first jumps by a buffer (#209: ~2.4 M "lost" a
/// second). Over a window its times run at twice real time. The median
/// window is taken, so a loss (the stream's first buffer, say) doesn't
/// decide it.
pub struct Stamps {
    rate: f64,
    /// Where the next sample's time should be, ns.
    next_ns: Option<f64>,
    /// Whether any read was stamped.
    stamped: bool,
    trust: Trust,
    /// While learning: the window's first time and its samples since, each
    /// window's time against its samples', and the samples the times say
    /// were lost (counted once they're trusted).
    window: Option<(f64, u64)>,
    ratios: Vec<f64>,
    held: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Trust {
    Learning,
    Yes,
    /// They run at this many times real time.
    No(f64),
}

impl Stamps {
    /// A window's samples, s, and the windows looked at before deciding.
    const WINDOW_S: f64 = 0.1;
    const WINDOWS: usize = 9;

    pub fn new(rate: f64) -> Stamps {
        Stamps { rate, next_ns: None, stamped: false, trust: Trust::Learning, window: None, ratios: Vec::new(), held: 0 }
    }

    /// Whether lost samples are going by the timestamps.
    pub fn timed(&self) -> bool {
        self.stamped && !matches!(self.trust, Trust::No(_))
    }

    /// `n` samples read, stamped `time_ns` (none: continuing the read
    /// before); the samples lost before them.
    pub fn read(&mut self, n: usize, time_ns: Option<i64>) -> u64 {
        let rate = self.rate;
        let ns = |k: u64| k as f64 * 1e9 / rate;
        let Some(t) = time_ns.map(|t| t as f64) else {
            if let Some((_, k)) = self.window.as_mut() {
                *k += n as u64;
            }
            self.next_ns = self.next_ns.map(|x| x + ns(n as u64));
            return 0;
        };
        let gap = self.next_ns.map_or(0, |want| ((t - want) * rate / 1e9).round().max(0.0) as u64);
        if self.trust == Trust::Learning {
            match self.window {
                Some((t0, k)) if k as f64 >= rate * Self::WINDOW_S => {
                    self.ratios.push((t - t0) / ns(k));
                    self.window = Some((t, 0));
                }
                None => self.window = Some((t, 0)),
                Some(_) => {}
            }
            if let Some((_, k)) = self.window.as_mut() {
                *k += n as u64;
            }
            self.held += gap;
            if self.ratios.len() >= Self::WINDOWS {
                self.decide();
            }
        }
        self.stamped = true;
        self.next_ns = Some(t + ns(n as u64));
        match self.trust {
            Trust::Yes => gap + std::mem::take(&mut self.held),
            Trust::No(_) | Trust::Learning => 0,
        }
    }

    /// Times that keep to the samples over the median window, or a rate other than real time.
    fn decide(&mut self) {
        let mut r = std::mem::take(&mut self.ratios);
        self.window = None;
        r.sort_by(f64::total_cmp);
        let median = r[r.len() / 2];
        self.trust = if (median - 1.0).abs() < 0.05 { Trust::Yes } else { Trust::No(median) };
        if let Trust::No(k) = self.trust {
            self.held = 0;
            let hint = if (k - 2.0).abs() < 0.1 { " (SoapyRTLSDR before 0.3.4 does: it counts bytes, not samples; update it)" } else { "" };
            log::warn!("SoapySDR: this driver's timestamps run at {k:.2}× real time{hint}; going by the sample count instead");
        }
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

    const RATE: f64 = 2_400_000.0;

    /// Reads of `sizes`, as SoapyRemote gives them: a network buffer of `buf`
    /// samples split over the reads asked for, only each buffer's first read
    /// stamped; `scale`: the time's rate against real time; `lost`: buffers
    /// (by number) the network lost. The samples lost, in all.
    fn remote(stamps: &mut Stamps, reads: usize, ask: usize, buf: usize, scale: f64, lost: &[usize]) -> u64 {
        let (mut total, mut b, mut left) = (0, 0usize, 0usize);
        for _ in 0..reads {
            let mut time = None;
            if left == 0 {
                while lost.contains(&b) {
                    b += 1;
                }
                time = Some((b as f64 * buf as f64 * 1e9 / RATE * scale) as i64);
                left = buf;
                b += 1;
            }
            let n = ask.min(left);
            left -= n;
            total += stamps.read(n, time);
        }
        total
    }

    /// #209: SoapyRemote's buffers of 2012 split by reads of a 10 ms block:
    /// the unstamped rest of each continues it, so nothing is lost.
    #[test]
    fn a_split_buffers_unstamped_rest_continues_it() {
        let mut s = Stamps::new(RATE);
        assert_eq!(remote(&mut s, 5000, 1500, 2012, 1.0, &[]), 0);
        assert_eq!(s.trust, Trust::Yes);
    }

    /// A buffer the network lost: its samples, once.
    #[test]
    fn a_buffer_lost_is_counted() {
        let mut s = Stamps::new(RATE);
        assert_eq!(remote(&mut s, 5000, 1500, 2012, 1.0, &[500]), 2012);
        // (While learning too: held until the times are trusted.)
        let mut s = Stamps::new(RATE);
        assert_eq!(remote(&mut s, 5000, 1500, 2012, 1.0, &[3]), 2012);
    }

    /// SoapyRTLSDR before 0.3.4: times at twice real time aren't believed, and nothing's counted lost.
    #[test]
    fn timestamps_at_twice_real_time_are_ignored() {
        let mut s = Stamps::new(RATE);
        assert_eq!(remote(&mut s, 5000, 16384, 16384, 2.0, &[]), 0);
        assert!(matches!(s.trust, Trust::No(k) if (k - 2.0).abs() < 0.01), "{:?}", s.trust);
        assert!(!s.timed(), "overflows count instead");
    }

    /// #209: SoapyRTLSDR 0.3.3 behind SoapyRemote. Its buffers' times count
    /// bytes (each starts two buffers' worth of time after the last) while
    /// the reads within one count samples, and the remote splits them into
    /// network buffers of 2012, each stamped at its first sample: most steps
    /// keep to the count, but over time the times run at twice real time.
    #[test]
    fn an_old_rtlsdr_behind_soapyremote_is_noticed() {
        const DRIVER: usize = 16_384;
        const NET: usize = 2012;
        let mut s = Stamps::new(RATE);
        let (mut lost, mut sample) = (0u64, 0usize);
        // The network buffers, as (time, samples): within a driver buffer, never across one.
        let net = (0..2_000).flat_map(|b| {
            let base = b * 2 * DRIVER;
            (0..DRIVER).step_by(NET).map(move |o| (((base + o) as f64 * 1e9 / RATE) as i64, NET.min(DRIVER - o)))
        });
        // Read 10 ms at a time, as the source does: a network buffer's rest comes unstamped.
        let ask = (RATE / 100.0) as usize;
        let mut left = 0usize;
        let mut pending = net.peekable();
        while sample < 2_000 * DRIVER - ask {
            let mut got = 0;
            while got < ask {
                let time = if left == 0 {
                    let (t, n) = pending.next().unwrap();
                    left = n;
                    Some(t)
                } else {
                    None
                };
                let n = (ask - got).min(left);
                left -= n;
                got += n;
                lost += s.read(n, time);
            }
            sample += got;
        }
        assert!(matches!(s.trust, Trust::No(k) if (k - 2.0).abs() < 0.1), "{:?}", s.trust);
        assert_eq!(lost, 0, "nothing counted lost: the times aren't believed");
    }

    /// SoapyRemote's first buffer comes late (#209: 54.6 ms): one window off,
    /// the median keeps to the count, and the times are trusted.
    #[test]
    fn a_late_first_buffer_doesnt_decide_it() {
        let late = (0.0546 * RATE) as usize;
        let mut s = Stamps::new(RATE);
        let (mut total, mut t) = (s.read(2012, Some(0)), 2012 + late);
        for _ in 0..3000 {
            total += s.read(2012, Some((t as f64 * 1e9 / RATE) as i64));
            t += 2012;
        }
        assert_eq!(s.trust, Trust::Yes);
        assert_eq!(total, late as u64, "the late start, once");
    }

    /// No timestamps at all: nothing from them.
    #[test]
    fn no_timestamps_counts_nothing() {
        let mut s = Stamps::new(RATE);
        assert_eq!((0..100).map(|_| s.read(2012, None)).sum::<u64>(), 0);
        assert!(!s.timed());
    }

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
    /// samples told with the next one, as the queue's (`queue_lost`), apart from the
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
            Ok(SourceMsg::Samples { block, dropped, queue_lost, .. }) => (block.len(), dropped, queue_lost),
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

    /// The one read loop: it ends on stop, on the radio being released (the controls applied first, each time round),
    /// on a read saying nobody is taking samples, and on a quiet spell; a retune is told to the read after it.
    #[test]
    fn the_read_loop_applies_the_controls_and_ends_as_a_driver_would() {
        struct Fake;
        impl Tunable for Fake {
            fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
                Ok(Retuned { hz, gap: 0 })
            }
            fn set_gain(&mut self, _: Gain) -> Result<Regained, String> {
                Ok(Regained::LEFT_ALONE)
            }
        }
        let (tx, _rx) = std::sync::mpsc::sync_channel(64);
        let mut sink = Sink::new(0, tx, 1e6, true);
        let (stop, ctl) = (AtomicBool::new(false), Control::default());
        let apply = |r: &mut Fake, c: &Control, sink: &mut Sink| c.apply(r, 851e6, sink);
        // Controls first, then a read; what the retune did goes with the read after it.
        *ctl.freq_hz.lock().unwrap() = Some(852e6);
        let mut seen = Vec::new();
        let r = pump(&mut sink, &stop, Some(&ctl), Silence::new(Silence::LINK), &mut Fake, apply, |_, _, _, applied| {
            seen.push(applied);
            Ok(seen.len() < 3)
        });
        assert_eq!((r, seen), (Ok(()), vec![Applied::Tuned, Applied::Nothing, Applied::Nothing]), "a read saying no one takes samples ends it");
        // Released: it ends before any read.
        ctl.hold(true);
        let r = pump(&mut sink, &stop, Some(&ctl), Silence::new(Silence::LINK), &mut Fake, apply, |_, _, _, _| panic!("read a released radio"));
        assert_eq!(r, Ok(()));
        // No controls: reads only; stopped: not even one.
        let mut reads = 0;
        let r = pump(&mut sink, &stop, None, Silence::new(Silence::LINK), &mut Fake, apply, |_, _, _, applied| {
            reads += 1;
            assert_eq!(applied, Applied::Nothing);
            Ok(reads < 5)
        });
        assert_eq!((r, reads), (Ok(()), 5));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(pump(&mut sink, &stop, None, Silence::new(Silence::LINK), &mut Fake, apply, |_, _, _, _| panic!("read after stop")), Ok(()));
        // A quiet spell: reads without samples are errors once there have been none for the limit; samples start it again.
        stop.store(false, Ordering::Relaxed);
        let long_ago = Instant::now() - Duration::from_secs(60);
        let r = pump(&mut sink, &stop, None, Silence::since(Silence::SLOW, long_ago), &mut Fake, apply, |_, _, silence, _| silence.check("X", Instant::now()).map(|()| true));
        assert_eq!(r, Err("X: no samples for 10 s".into()));
        let mut n = 0;
        let r = pump(&mut sink, &stop, None, Silence::since(Silence::SLOW, long_ago), &mut Fake, apply, |_, _, silence, _| {
            n += 1;
            silence.heard(Instant::now());
            silence.check("X", Instant::now()).map(|()| n < 4)
        });
        assert_eq!((r, n), (Ok(()), 4));
    }

    /// A radio is asked the gain its source asks ([`Source::gain`]) when it opens, and, reopened after an error,
    /// the last it was set to while running: what its driver says it set it to goes with it.
    #[test]
    fn a_radio_opens_asked_its_sources_gain_or_the_last_it_was_set_to() {
        struct Says(Arc<AtomicBool>);
        impl Radio for Says {
            const BACKOFF: Duration = Duration::from_millis(1);
            fn rate_hz(&self) -> f64 {
                1e6
            }
            fn retune_to(&mut self, _: f64) {}
            fn gain_to(&mut self, _: Gain) {}
            fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, _: Option<&Control>) -> Result<(), String> {
                // (It sets what it's asked, to the nearest step.)
                sink.gained(sink.asked.map(|g| if let Gain::Db(db) = g { Gain::Db((db / 3.0).round() * 3.0) } else { g }));
                while !stop.load(Ordering::Relaxed) {
                    if self.0.swap(false, Ordering::Relaxed) {
                        return Err("failed".into());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(())
            }
        }
        let (fail, ctl, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(Control::default()), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let t = {
            let (fail, ctl, stop) = (fail.clone(), ctl.clone(), stop.clone());
            std::thread::spawn(move || run_with(0, Default::default(), false, Says(fail), Some(Gain::Db(33.8)), tx, stop, Some(ctl)))
        };
        // The gain it opened at, and whether it was said to be opened again first (its decoding fills in the gap).
        let gain = |rx: &Receiver<SourceMsg>| {
            let mut reopened = false;
            loop {
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(SourceMsg::Gain { asked, set, .. }) => return (asked, set, reopened),
                    Ok(SourceMsg::Reopened) => reopened = true,
                    Ok(_) => {}
                    Err(e) => panic!("nothing said: {e}"),
                }
            }
        };
        assert_eq!(gain(&rx), (Gain::Db(33.8), Gain::Db(33.0), false), "the source's, as the radio set it; opened the first time");
        *ctl.current_gain.lock().unwrap() = Some(Gain::Db(20.0));
        fail.store(true, Ordering::Relaxed);
        assert_eq!(gain(&rx), (Gain::Db(20.0), Gain::Db(21.0), true), "reopened, and said so: the last it was set to");
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    }

    /// Its samples' taker gone (the decoding thread ended): the radio closes and its thread ends,
    /// not opened again and again.
    #[test]
    fn a_radio_nobody_takes_from_is_not_opened_again() {
        struct Opens(Arc<AtomicUsize>);
        impl Radio for Opens {
            const BACKOFF: Duration = Duration::from_millis(1);
            fn rate_hz(&self) -> f64 {
                1e6
            }
            fn retune_to(&mut self, _: f64) {}
            fn gain_to(&mut self, _: Gain) {}
            fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, _: Option<&Control>) -> Result<(), String> {
                self.0.fetch_add(1, Ordering::Relaxed);
                while !stop.load(Ordering::Relaxed) && sink.iq(&[Complex32::default(); 16], 0, Instant::now()) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(())
            }
        }
        let (opens, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        drop(rx);
        let t = {
            let (opens, stop) = (opens.clone(), stop.clone());
            std::thread::spawn(move || run_with(0, Default::default(), false, Opens(opens), None, tx, stop, None))
        };
        let until = Instant::now() + Duration::from_secs(5);
        while !t.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(t.is_finished(), "still opening it: {} times", opens.load(Ordering::Relaxed));
        assert_eq!(opens.load(Ordering::Relaxed), 1);
    }

    /// A radio that stalls is reset at its first stall, and again only after a stream that
    /// brought samples: a reset that didn't bring it back isn't tried at every reopen.
    #[test]
    fn a_stalled_radio_is_reset_once_until_samples_come_again() {
        /// Each open: whether samples come before it stalls; and whether it was reset then.
        struct Stalls(Mutex<Vec<bool>>, Mutex<Vec<bool>>);
        impl Radio for Arc<Stalls> {
            const BACKOFF: Duration = Duration::from_millis(1);
            fn rate_hz(&self) -> f64 {
                1e6
            }
            fn retune_to(&mut self, _: f64) {}
            fn gain_to(&mut self, _: Gain) {}
            fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, _: Option<&Control>) -> Result<(), String> {
                let mut script = self.0.lock().unwrap();
                if script.is_empty() {
                    stop.store(true, Ordering::Relaxed);
                    return Ok(());
                }
                if script.remove(0) {
                    sink.bytes(Wire::Offset, &[0x80; 512], 0, Instant::now());
                }
                let reset = sink.may_reset();
                if reset {
                    sink.reset("reset");
                }
                self.1.lock().unwrap().push(reset);
                Err("stalled".into())
            }
        }
        let resets = |script: &[bool]| {
            let radio = Arc::new(Stalls(Mutex::new(script.to_vec()), Mutex::new(Vec::new())));
            let (tx, _rx) = std::sync::mpsc::sync_channel(64);
            run_with(0, Default::default(), false, radio.clone(), None, tx, Arc::new(AtomicBool::new(false)), None);
            let r = radio.1.lock().unwrap().clone();
            r
        };
        assert_eq!(resets(&[true, false, false, true, true]), [true, false, false, true, true], "samples, then a stall: reset each time");
        assert_eq!(resets(&[false, false, false, true, false]), [true, false, false, true, false], "silent from the start: reset once, then not until samples came");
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
            std::thread::spawn(move || run_with(2, Default::default(), false, Counted(opens, 851e6), None, tx, stop, Some(ctl)))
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

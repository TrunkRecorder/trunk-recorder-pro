//! Live audio as Opus, for connections that ask for it (`listen`'s `codec: "opus"`): about a tenth of
//! the PCM's bytes (8 kbit/s of speech against 128), for a browser on a cellular link.
//!
//! One encoder a call, made when the first chunk of it arrives while a connection that asked for
//! Opus wants that call (its `listen`'s filters), and gone when the call has been quiet a while.
//! A call no such connection wants isn't encoded, so a recorder nobody listens to as Opus pays nothing,
//! and one with a phone on one talkgroup encodes that talkgroup's calls alone.
//!
//! The frame a connection gets is binary type 3 ([`Frame::Opus`]):
//! `[3][u16 system][u32 call][u32 talkgroup][u16 n]` then `n` of `[u16 length][Opus packet]`, little-endian,
//! each packet 20 ms of the call (8 kHz, mono, one Opus frame). The PCM frame (type 2,
//! [`trunk_app::session::audio_frame`]) carries the same ids, so a client keeps its per-call state
//! whichever it is sent.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusty_opus::{Application, OpusEncoder};
use trunk_app::protocol::{Frame, ListenFilter};

use crate::runtime::Ctx;

/// The sample rate of the live audio (and of the Opus made of it).
const RATE: i32 = 8000;
/// One Opus packet's samples: 20 ms.
const FRAME: usize = 160;
/// What the encoder aims for, bit/s: speech at 8 kHz is clear at this, and it's what keeps a listener within a cellular plan.
const BITRATE: i32 = 12_000;
/// A call's encoder goes after it's been quiet this long (calls on a channel don't resume: each has its own id).
const IDLE: Duration = Duration::from_secs(10);
/// The most calls encoded at once. Past it a call is sent as PCM ([`Opus::frame`]): a recorder with
/// this many calls playing at once has a different problem.
const MAX_CALLS: usize = 64;
/// The most an Opus packet can be (RFC 6716's longest), and so what an output buffer takes.
const MAX_PACKET: usize = 1275;

/// What the recorder knows of Opus audio: who wants it, and its encoders.
#[derive(Default)]
pub struct Opus {
    /// How many connections want Opus (`listeners`' length): looked at for every chunk, without a lock.
    count: AtomicUsize,
    /// Each connection that wants Opus: what its `listen` wants, by an id of its own.
    listeners: Mutex<HashMap<u64, Vec<ListenFilter>>>,
    next: AtomicU64,
    calls: Mutex<HashMap<u32, CallEncoder>>,
}

/// One call's encoder, and the samples not yet a whole packet (chunks aren't a multiple of 20 ms).
struct CallEncoder {
    enc: OpusEncoder,
    pending: Vec<f32>,
    at: Instant,
}

impl CallEncoder {
    fn new() -> Option<CallEncoder> {
        let mut enc = OpusEncoder::new(RATE, 1, Application::Voip).ok()?;
        enc.bitrate_bps = BITRATE;
        Some(CallEncoder { enc, pending: Vec::new(), at: Instant::now() })
    }

    /// The packets `samples` completes (maybe none), or None when the encoder failed (the call goes to PCM).
    fn push(&mut self, samples: &[f32]) -> Option<Vec<Vec<u8>>> {
        self.at = Instant::now();
        // The PCM frame clips to i16; the encoder is given only what it can take.
        self.pending.extend(samples.iter().map(|s| s.clamp(-1.0, 1.0)));
        let mut packets = Vec::with_capacity(self.pending.len() / FRAME);
        let mut buf = [0u8; MAX_PACKET];
        let mut used = 0;
        while self.pending.len() - used >= FRAME {
            let n = self.enc.encode(&self.pending[used..used + FRAME], FRAME, &mut buf).ok()?;
            packets.push(buf[..n].to_vec());
            used += FRAME;
        }
        self.pending.drain(..used);
        Some(packets)
    }
}

/// The frame of `packets` (none: an empty one, which is to say nothing to send yet).
fn pack(system: u16, call_id: u32, talkgroup: u32, packets: &[Vec<u8>]) -> Vec<u8> {
    if packets.is_empty() {
        return Vec::new();
    }
    let mut frame = Vec::with_capacity(13 + packets.iter().map(|p| 2 + p.len()).sum::<usize>());
    frame.push(Frame::Opus as u8);
    frame.extend_from_slice(&system.to_le_bytes());
    frame.extend_from_slice(&call_id.to_le_bytes());
    frame.extend_from_slice(&talkgroup.to_le_bytes());
    frame.extend_from_slice(&(packets.len().min(u16::MAX as usize) as u16).to_le_bytes());
    for p in packets.iter().take(u16::MAX as usize) {
        frame.extend_from_slice(&(p.len() as u16).to_le_bytes());
        frame.extend_from_slice(p);
    }
    frame
}

impl Opus {
    /// Whether any connection wants Opus now.
    pub fn wanted(&self) -> bool {
        self.count.load(Ordering::Relaxed) > 0
    }

    /// A connection wants Opus of the calls `filters` wants: its id, for [`Opus::remove`].
    fn add(&self, filters: Vec<ListenFilter>) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut l = self.listeners.lock().unwrap();
        l.insert(id, filters);
        self.count.store(l.len(), Ordering::Relaxed);
        id
    }

    /// The connection `id` no longer wants Opus; the last one gone, the encoders go with it.
    fn remove(&self, id: u64) {
        let mut l = self.listeners.lock().unwrap();
        l.remove(&id);
        self.count.store(l.len(), Ordering::Relaxed);
        if l.is_empty() {
            self.calls.lock().unwrap().clear();
        }
    }

    /// Chunk `samples` (8 kHz) of call `call_id` (talkgroup `talkgroup` of the system `short_name`, number
    /// `system`), as a type 3 frame to send those who asked for Opus. None: not now (no one who wants Opus
    /// wants this call, there are too many calls, or the encoder failed): whoever wants it is sent the PCM
    /// frame instead. Some(empty): the chunk didn't finish a packet; there's nothing to send yet.
    pub fn frame(&self, system: u16, short_name: &str, call_id: u32, talkgroup: u32, samples: &[f32]) -> Option<Vec<u8>> {
        if !self.wanted() || !self.listeners.lock().unwrap().values().any(|f| ListenFilter::wanted(f, short_name, talkgroup)) {
            return None;
        }
        let mut calls = self.calls.lock().unwrap();
        let now = Instant::now();
        calls.retain(|_, c| now.duration_since(c.at) < IDLE);
        if !calls.contains_key(&call_id) {
            if calls.len() >= MAX_CALLS {
                return None;
            }
            calls.insert(call_id, CallEncoder::new()?);
        }
        let packets = calls.get_mut(&call_id).and_then(|c| c.push(samples));
        match packets {
            Some(p) => Some(pack(system, call_id, talkgroup, &p)),
            None => {
                calls.remove(&call_id);
                None
            }
        }
    }
}

/// A connection that wants Opus of the calls its filters want, known while it lasts.
pub struct Listener(Arc<Ctx>, u64);

impl Listener {
    pub fn new(ctx: &Arc<Ctx>, filters: Vec<ListenFilter>) -> Listener {
        Listener(ctx.clone(), ctx.opus.add(filters))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.opus.remove(self.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_opus::OpusDecoder;

    /// 20 ms steps of a voice-like tone (a 200 Hz buzz with a 700 Hz formant, in syllables).
    fn speech(samples: usize, from: usize) -> Vec<f32> {
        (from..from + samples)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let env = (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 3.0 * t).sin()).powi(2);
                env * 0.4 * ((2.0 * std::f32::consts::PI * 200.0 * t).sin() + 0.5 * (2.0 * std::f32::consts::PI * 700.0 * t).sin())
            })
            .collect()
    }

    /// A type 3 frame read back: its ids and packets.
    fn unpack(frame: &[u8]) -> (u16, u32, u32, Vec<Vec<u8>>) {
        assert_eq!(frame[0], Frame::Opus as u8);
        let system = u16::from_le_bytes(frame[1..3].try_into().unwrap());
        let call = u32::from_le_bytes(frame[3..7].try_into().unwrap());
        let tg = u32::from_le_bytes(frame[7..11].try_into().unwrap());
        let n = u16::from_le_bytes(frame[11..13].try_into().unwrap()) as usize;
        let (mut at, mut packets) = (13, Vec::new());
        for _ in 0..n {
            let len = u16::from_le_bytes(frame[at..at + 2].try_into().unwrap()) as usize;
            packets.push(frame[at + 2..at + 2 + len].to_vec());
            at += 2 + len;
        }
        assert_eq!(at, frame.len(), "no bytes left over");
        (system, call, tg, packets)
    }

    /// Wanted by one connection, of every call.
    fn wanting() -> Opus {
        let o = Opus::default();
        o.add(Vec::new());
        o
    }

    #[test]
    fn nothing_is_encoded_while_no_one_wants_it() {
        let o = Opus::default();
        assert!(o.frame(1, "dcfd", 7, 101, &speech(800, 0)).is_none());
        assert!(o.calls.lock().unwrap().is_empty());
    }

    /// Only the calls a connection that asked for Opus wants are encoded; the last one gone, the encoders go.
    #[test]
    fn only_the_calls_wanted_as_opus_are_encoded() {
        let o = Opus::default();
        let f = |system: &str, talkgroup| ListenFilter { system: Some(system.into()), talkgroup };
        let a = o.add(vec![f("dcfd", Some(101))]);
        let b = o.add(vec![f("wmata", None)]);
        assert!(o.frame(1, "dcfd", 7, 101, &speech(160, 0)).is_some());
        assert!(o.frame(1, "dcfd", 8, 205, &speech(160, 0)).is_none(), "no one wants talkgroup 205 as Opus");
        assert!(o.frame(2, "wmata", 9, 5, &speech(160, 0)).is_some());
        assert_eq!(o.calls.lock().unwrap().len(), 2);
        o.remove(b);
        assert!(o.wanted() && o.frame(2, "wmata", 9, 5, &speech(160, 160)).is_none(), "b is gone");
        o.remove(a);
        assert!(!o.wanted() && o.calls.lock().unwrap().is_empty());
    }

    /// Chunks of odd lengths make whole 20 ms packets, the rest waiting for the next chunk; the packets decode to the audio.
    #[test]
    fn chunks_become_packets_that_decode() {
        let o = wanting();
        let all = speech(8000, 0);
        let (mut got, mut at) = (Vec::new(), 0);
        for len in [1, 159, 161, 480, 333, 7000 - 1134].iter().cycle() {
            if at >= all.len() {
                break;
            }
            let end = (at + len).min(all.len());
            let f = o.frame(2, "dcfd", 9, 4321, &all[at..end]).expect("encoded");
            at = end;
            if f.is_empty() {
                continue;
            }
            let (system, call, tg, packets) = unpack(&f);
            assert_eq!((system, call, tg), (2, 9, 4321));
            got.extend(packets);
        }
        // 8000 samples: 50 whole packets.
        assert_eq!(got.len(), 50);
        let mut dec = OpusDecoder::new(RATE, 1).unwrap();
        let (mut out, mut buf) = (Vec::new(), vec![0f32; FRAME]);
        for p in &got {
            let n = dec.decode(p, FRAME, &mut buf).unwrap();
            assert_eq!(n, FRAME);
            out.extend_from_slice(&buf[..n]);
        }
        assert_eq!(out.len(), 8000);
        // Opus delays its output a few ms; the decoded audio follows the original at some lag.
        let best = (0..80)
            .map(|lag| {
                let (mut ab, mut aa, mut bb) = (0f32, 0f32, 0f32);
                for i in 800..7000 {
                    ab += all[i - lag.min(i)] * out[i];
                    aa += all[i - lag.min(i)].powi(2);
                    bb += out[i].powi(2);
                }
                ab / (aa * bb).sqrt()
            })
            .fold(0f32, f32::max);
        assert!(best > 0.6, "the decoded audio follows the original: {best}");
        // Well under what the PCM takes (16 bits a sample).
        let bytes: usize = got.iter().map(Vec::len).sum();
        assert!(bytes < 8000 * 2 / 5, "{bytes} bytes of packets for 16000 of PCM");
    }

    #[test]
    fn each_call_has_its_encoder_and_a_quiet_one_goes() {
        let o = wanting();
        o.frame(1, "dcfd", 1, 1, &speech(160, 0)).unwrap();
        o.frame(1, "dcfd", 2, 1, &speech(160, 0)).unwrap();
        assert_eq!(o.calls.lock().unwrap().len(), 2);
        o.calls.lock().unwrap().get_mut(&1).unwrap().at = Instant::now() - IDLE - Duration::from_secs(1);
        o.frame(1, "dcfd", 2, 1, &speech(160, 160)).unwrap();
        assert_eq!(o.calls.lock().unwrap().keys().copied().collect::<Vec<_>>(), vec![2], "call 1 was quiet too long");
    }

    #[test]
    fn past_the_most_calls_a_call_is_left_to_pcm() {
        let o = wanting();
        for id in 0..MAX_CALLS as u32 {
            assert!(o.frame(1, "dcfd", id, 1, &speech(160, 0)).is_some());
        }
        assert!(o.frame(1, "dcfd", 1000, 1, &speech(160, 0)).is_none(), "one too many");
        assert!(o.frame(1, "dcfd", 3, 1, &speech(160, 160)).is_some(), "a call already encoded goes on");
    }

    #[test]
    fn a_frame_with_no_whole_packet_is_empty_and_loud_audio_is_clipped_not_refused() {
        let o = wanting();
        assert_eq!(o.frame(1, "dcfd", 5, 1, &speech(100, 0)), Some(Vec::new()));
        let loud: Vec<f32> = (0..160).map(|i| if i % 2 == 0 { 40.0 } else { -40.0 }).collect();
        assert!(!o.frame(1, "dcfd", 5, 1, &loud).unwrap().is_empty());
    }
}

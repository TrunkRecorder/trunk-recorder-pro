//! Encodes ten seconds of speech-like audio the way the recorder would stream it (8 kHz mono, 20 ms
//! frames, Voip, 12 kbit/s), then decodes the packets with the same crate and, when built with
//! `reference`, with libopus (C), which is what a browser's WebCodecs decoder is. It prints what it
//! finds and exits non-zero if the packets are not what a browser could play.

#[cfg(all(feature = "rusty", feature = "pure"))]
compile_error!("build with one of the features `rusty` and `pure`");
#[cfg(not(any(feature = "rusty", feature = "pure")))]
compile_error!("build with one of the features `rusty` and `pure`");

#[cfg(feature = "rusty")]
use rusty_opus as codec;
#[cfg(feature = "rusty")]
const NAME: &str = "rusty-opus";
#[cfg(feature = "pure")]
use opus_pure as codec;
#[cfg(feature = "pure")]
const NAME: &str = "opus-pure";

use codec::{Application, OpusDecoder, OpusEncoder};
use std::f32::consts::PI;
use std::time::Instant;

const RATE: i32 = 8000;
const FRAME: usize = 160;
const BITRATE: i32 = 12_000;
const SECONDS: usize = 10;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

/// A voiced, syllabic signal with three formants: not speech, but it exercises the encoder as speech does.
fn speech_like() -> Vec<f32> {
    let n = RATE as usize * SECONDS;
    let mut rng = Rng(0x1234_5678_9abc_def0);
    let mut out = vec![0f32; n];
    let mut phase = 0f32;
    let formants = [(700.0f32, 90.0f32, 1.0f32), (1200.0, 110.0, 0.7), (2600.0, 160.0, 0.4)];
    let mut z = [[0f32; 2]; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let t = i as f32 / RATE as f32;
        let syl = (t * 4.0).fract();
        let env = if syl < 0.7 { (PI * syl / 0.7).sin().sqrt() } else { 0.0 };
        let f0 = 110.0 + 40.0 * (2.0 * PI * 0.7 * t).sin();
        phase += f0 / RATE as f32;
        if phase >= 1.0 {
            phase -= 1.0;
        }
        let src = (1.0 - 2.0 * phase) + 0.05 * rng.next();
        let mut y = 0.0f32;
        for (k, (f, bw, gain)) in formants.iter().enumerate() {
            let r = (-PI * bw / RATE as f32).exp();
            let a1 = -2.0 * r * (2.0 * PI * f / RATE as f32).cos();
            let a2 = r * r;
            let v = src * (1.0 - r) - a1 * z[k][0] - a2 * z[k][1];
            z[k][1] = z[k][0];
            z[k][0] = v;
            y += v * gain;
        }
        *o = (y * env * 0.35).clamp(-1.0, 1.0);
    }
    out
}

fn rms(a: &[f32]) -> f64 {
    (a.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / a.len().max(1) as f64).sqrt()
}

/// The best normalized correlation of `a` with `b` delayed by up to `max_lag` samples (a codec delays its output).
fn best_correlation(a: &[f32], b: &[f32], max_lag: usize) -> (f64, usize) {
    let n = a.len().min(b.len()).saturating_sub(max_lag).min(RATE as usize * 4);
    let mut best = (-1.0f64, 0usize);
    for lag in 0..=max_lag {
        let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
        for i in 0..n {
            let (x, y) = (a[i] as f64, b[i + lag] as f64);
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        let c = ab / (aa.sqrt() * bb.sqrt()).max(1e-12);
        if c > best.0 {
            best = (c, lag);
        }
    }
    best
}

fn diff_rms(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    let d: Vec<f32> = (0..n).map(|i| a[i] - b[i]).collect();
    rms(&d)
}

fn encode_all(pcm: &[f32]) -> (Vec<Vec<u8>>, f64) {
    let mut enc = OpusEncoder::new(RATE, 1, Application::Voip).expect("the encoder");
    enc.bitrate_bps = BITRATE;
    let mut packets = Vec::new();
    let mut buf = vec![0u8; 1500];
    let t0 = Instant::now();
    for frame in pcm.chunks_exact(FRAME) {
        let n = enc.encode(frame, FRAME, &mut buf).expect("encode");
        packets.push(buf[..n].to_vec());
    }
    (packets, t0.elapsed().as_secs_f64())
}

fn decode_all(packets: &[Vec<u8>]) -> Vec<f32> {
    let mut dec = OpusDecoder::new(RATE, 1).expect("the decoder");
    let mut out = Vec::new();
    let mut buf = vec![0f32; FRAME];
    for p in packets {
        let n = dec.decode(p, FRAME, &mut buf).expect("decode");
        out.extend_from_slice(&buf[..n]);
    }
    out
}

#[cfg(feature = "reference")]
fn reference_decode(packets: &[Vec<u8>]) -> Vec<f32> {
    let mut dec = opus::Decoder::new(RATE as u32, opus::Channels::Mono).expect("libopus decoder");
    let mut out = Vec::new();
    let mut buf = vec![0f32; FRAME];
    for p in packets {
        let n = dec.decode_float(p, &mut buf, false).expect("libopus decode of our packet");
        out.extend_from_slice(&buf[..n]);
    }
    out
}

#[cfg(feature = "reference")]
fn reference_encode(pcm: &[f32]) -> Vec<Vec<u8>> {
    let mut enc = opus::Encoder::new(RATE as u32, opus::Channels::Mono, opus::Application::Voip).expect("libopus encoder");
    enc.set_bitrate(opus::Bitrate::Bits(BITRATE)).expect("bitrate");
    let mut buf = vec![0u8; 1500];
    pcm.chunks_exact(FRAME)
        .map(|f| {
            let n = enc.encode_float(f, &mut buf).expect("libopus encode");
            buf[..n].to_vec()
        })
        .collect()
}

fn main() {
    let pcm = speech_like();
    let (packets, enc_s) = encode_all(&pcm);
    let bytes: usize = packets.iter().map(|p| p.len()).sum();
    let secs = pcm.len() as f64 / RATE as f64;
    let kbps = bytes as f64 * 8.0 / secs / 1000.0;
    let (min, max) = (packets.iter().map(|p| p.len()).min().unwrap(), packets.iter().map(|p| p.len()).max().unwrap());
    println!("{NAME}: {} packets, {bytes} bytes for {secs:.1} s = {kbps:.2} kbit/s (packet {min}..{max} bytes, first byte of the first: {:#04x})", packets.len(), packets[0][0]);
    println!("{NAME}: encoding took {:.1} ms ({:.0}x real time)", enc_s * 1000.0, secs / enc_s);

    let own = decode_all(&packets);
    let (corr, lag) = best_correlation(&pcm, &own, 400);
    println!("{NAME}: decoded with itself: rms {:.4} (input {:.4}), best correlation with the input {corr:.3} at a delay of {lag} samples", rms(&own), rms(&pcm));

    let mut failed = false;
    if kbps > 20.0 {
        println!("FAIL: {kbps:.2} kbit/s is far over the {} asked for", BITRATE / 1000);
        failed = true;
    }
    if corr < 0.5 || rms(&own) < 0.2 * rms(&pcm) {
        println!("FAIL: what was decoded is not the audio that went in");
        failed = true;
    }

    #[cfg(feature = "reference")]
    {
        let theirs = reference_decode(&packets);
        let rel = diff_rms(&own, &theirs) / rms(&theirs).max(1e-12);
        let (c2, lag2) = best_correlation(&pcm, &theirs, 400);
        println!("libopus decodes our packets: correlation with the input {c2:.3} at {lag2}; its output differs from ours by {rel:.5} of its rms");
        if c2 < 0.5 {
            println!("FAIL: libopus does not make the same audio of our packets");
            failed = true;
        }
        if rel > 0.05 {
            println!("FAIL: the two decoders disagree about our packets");
            failed = true;
        }
        let lib_packets = reference_encode(&pcm);
        let lib_bytes: usize = lib_packets.iter().map(|p| p.len()).sum();
        let ours_of_theirs = decode_all(&lib_packets);
        let (c3, lag3) = best_correlation(&pcm, &ours_of_theirs, 400);
        println!("libopus's own encoding: {:.2} kbit/s; we decode it with correlation {c3:.3} at {lag3}", lib_bytes as f64 * 8.0 / secs / 1000.0);
        if c3 < 0.5 {
            println!("FAIL: we cannot decode what libopus encodes");
            failed = true;
        }
    }

    if failed {
        std::process::exit(1);
    }
    println!("{NAME}: ok");
}

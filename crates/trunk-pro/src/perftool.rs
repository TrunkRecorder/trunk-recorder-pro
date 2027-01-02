//! `trunk-pro tool perf <rtl|hackrf|airspy> <capture.cu8> [--rate Hz]
//! [--passes N]` — one radio's read path, on this thread, over a capture:
//! the bytes in blocks as its driver hands them over, through the driver's
//! own per-block code (the radio module's `take`) and the [`Sink`], and out
//! of the [`Inbox`] its decoding thread reads. Nothing else runs, so an
//! instruction count of the whole process is this path's cost (perf/gate.sh).
//!
//! `--passes N` goes over the capture N times; the difference between two
//! pass counts is one pass's cost alone, without the start-up and the
//! capture's loading.
//!
//! `trunk-pro tool perf gap [--rate Hz] [--gap-s S] [--passes N] [--conv N] [--as-samples]` —
//! filling a gap of S seconds (2) in one radio's samples ([`Engine::push_gap`]),
//! on an engine with that source and a control channel on it, N times: what a
//! loss costs its decoding thread. `--as-samples` pushes as many real samples
//! instead ([`Engine::push_iq`], 12-bit I/Q as a bladeRF's sc16 arrives): what
//! the samples cost, for comparison. `--conv N`: N analog conventional channels
//! across the band.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use trunk_core::dsp::iq16::I16Scale;
use trunk_core::dsp::iq_slice::IqSlice;
use trunk_core::trunk::{ConvChannel, ConvMode, Engine, EngineConfig, SiteConfig, SourceConfig, SystemConfig, DEFAULT_GUARD_HZ};

use crate::radio::{hackrf, rtl};
use crate::sdr::{Inbox, Sink, StreamCheck};
use crate::{die, Args};

pub fn run(a: &Args) {
    let stage = a.positional.get(1).map(String::as_str).unwrap_or_else(|| die("tool perf rtl|hackrf|airspy <capture.cu8>, or tool perf gap"));
    if stage == "gap" {
        return gap(a);
    }
    let path = a.positional.get(2).unwrap_or_else(|| die("tool perf: no capture"));
    let data = std::fs::read(path).unwrap_or_else(|e| die(&format!("{path}: {e}")));
    let rate = a.num("rate", 2_400_000.0);
    let passes = a.num("passes", 1.0) as usize;
    // (A queue as deep as a radio's: drained after every block, so it never fills.)
    let (tx, rx) = mpsc::sync_channel(256);
    let mut inbox = Inbox::new(rx);
    // (Recording hands an Airspy's real samples on as they are: the channelizer makes them I/Q.)
    if stage == "airspy" {
        inbox.keep_real();
    }
    let mut drain = || while inbox.try_recv().is_ok() {};
    let t0 = Instant::now();
    // When block k came, at the radio's own rate.
    let at = |k: usize, len: usize| t0 + Duration::from_secs_f64((k * len) as f64 / 2.0 / rate);
    match stage {
        "rtl" => {
            // The dongle's 16 KiB transfers.
            for _ in 0..passes {
                let (mut check, mut sink) = (StreamCheck::new(rate), Sink::new(0, tx.clone(), rate, true));
                for (k, b) in data.chunks_exact(16_384).enumerate() {
                    rtl::take(&mut check, &mut sink, b, 0, at(k, b.len())).unwrap_or_else(|e| die(&e));
                    drain();
                }
                drop(sink);
                drain();
            }
        }
        "hackrf" => {
            // As sdr-hackrf hands them over: signed bytes widened (`<< 8`), 16 Ki samples at a time.
            let iq: Vec<sdr_core::Iq> = data.chunks_exact(2).map(|p| sdr_core::Iq { i: ((p[0] ^ 0x80) as i8 as i16) << 8, q: ((p[1] ^ 0x80) as i8 as i16) << 8 }).collect();
            let mut bytes = Vec::new();
            for _ in 0..passes {
                let (mut check, mut sink) = (StreamCheck::new(rate), Sink::new(0, tx.clone(), rate, true));
                for (k, b) in iq.chunks_exact(16_384).enumerate() {
                    hackrf::take(&mut check, &mut sink, &mut bytes, b, 0, at(k, 2 * b.len())).unwrap_or_else(|e| die(&e));
                    drain();
                }
                drop(sink);
                drain();
            }
        }
        "airspy" => {
            // libairspy's INT16_REAL transfers (65,536 12-bit samples), handed on as recording takes them.
            let real: Vec<i16> = data.iter().map(|&b| (b as i16 - 128) << 4).collect();
            for _ in 0..passes {
                let mut sink = Sink::new(0, tx.clone(), rate, true);
                for (k, b) in real.chunks_exact(65_536).enumerate() {
                    sink.real16(b, 0, at(k, b.len()));
                    drain();
                }
                drop(sink);
                drain();
            }
        }
        _ => die(&format!("tool perf {stage}: rtl, hackrf or airspy")),
    }
}

/// `tool perf gap`: [`Engine::push_gap`] alone, on a source at `--rate` (20 MS/s) with a control
/// channel on it.
fn gap(a: &Args) {
    let rate = a.num("rate", 20_000_000.0);
    let center = 851_000_000.0;
    let sys = SystemConfig::trunked("s", vec![SiteConfig { control_channels: vec![center + 100_000.0], ..Default::default() }]);
    let source = SourceConfig { center_hz: center, rate_hz: rate, guard_hz: DEFAULT_GUARD_HZ, ..Default::default() };
    let conv = a.num("conv", 0.0) as usize;
    let span = rate * 0.8;
    let conventional: Vec<_> = (0..conv).map(|i| ConvChannel { system: 1, ..ConvChannel::new(center - span / 2.0 + span * (i as f64 + 0.5) / conv as f64, ConvMode::Fm) }).collect();
    let mut systems = vec![sys];
    if conv > 0 {
        systems.push(SystemConfig::conventional("c"));
    }
    let e = Engine::new(EngineConfig { systems, sources: vec![source], conventional, ..Default::default() }).unwrap_or_else(|e| die(&format!("tool perf gap: {e}")));
    let n = (a.num("gap-s", 2.0) * rate) as u64;
    // As a bladeRF's sc16 arrives: 12-bit pairs, a driver's block at a time.
    let noise: Vec<i16> = if a.flag("as-samples") {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        (0..2 * 32_768)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                ((x >> 52) as i16) - 2048
            })
            .collect()
    } else {
        Vec::new()
    };
    for _ in 0..a.num("passes", 1.0) as usize {
        if noise.is_empty() {
            e.push_gap(0, n);
            continue;
        }
        let mut left = n as usize;
        while left > 0 {
            let k = left.min(noise.len() / 2);
            e.push_iq(0, IqSlice::I16(&noise[..2 * k], I16Scale::BITS12));
            left -= k;
        }
    }
}

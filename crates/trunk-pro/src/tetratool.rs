//! `trunk-pro tool tetrascan <capture> --center Hz [--fs Hz] [--seconds N] [--step 12500]` —
//! every channel of a capture through the TETRA receiver: the carriers with a cell's
//! identity on them, and what they carry.
//!
//! `trunk-pro tool tetra <capture> --center Hz --freq Hz [--messages] [--speech prefix]` — one
//! TETRA carrier: its cell, its calls (`--messages`: every MAC-RESOURCE), then counts.
//! `--speech`: each call's speech frames to `<prefix>-<n>.chd`, the standard's layout (EN 300
//! 395-2 clause 8: a word that is 1 for a bad frame, then 137 of one bit each, little-endian),
//! which `tool revoice` plays (and ETSI's reference decoder reads).

use std::collections::{BTreeMap, BTreeSet};

use trunk_core::dsp::{Channelizer, HeadId};
use trunk_core::mbe::Kind as FrameKind;
use trunk_core::tetra::cell::{Carrier, Event};
use trunk_core::tetra::cmce::Pdu;
use trunk_core::tetra::speech::{Frame, FRAME_BITS};
use trunk_core::tetra::{CUTOFF_HZ, MIN_RATE};
use trunk_core::trunk::frames::{Codec, VoiceFrame};

use crate::toolkit::Capture;
use crate::{die, Args};

struct Ch {
    hz: f64,
    head: HeadId,
    rx: Carrier,
    events: Vec<Event>,
}

/// Decode channels at `freqs` through a whole capture.
fn decode(cap: &Capture, freqs: impl Iterator<Item = f64>, speech: bool) -> Vec<Ch> {
    let mut chz = Channelizer::new(cap.fs, MIN_RATE, 0.1);
    let rate = chz.output_rate();
    let mut chans: Vec<Ch> = freqs.map(|hz| Ch { hz, head: chz.add_head(hz - cap.center, CUTOFF_HZ, 0.0).0, rx: Carrier::new(rate), events: Vec::new() }).collect();
    chans.iter_mut().for_each(|c| c.rx.cell.speech = speech);
    cap.channelize(&mut chz, |chz| {
        for c in &mut chans {
            c.rx.push(chz.output(c.head).unwrap(), &mut c.events);
        }
    });
    chans
}

/// A carrier's counts, as a line.
fn summary(c: &Ch) -> String {
    let n = c.rx.cell.counts;
    format!(
        "slots {}/{} locks {} bsch {}/{} blocks {}/{} aach {}/{} traffic {} air {:.1} s sync lost {:.1} s offset {} Hz phase error {}°",
        c.rx.downlink.framer.good, c.rx.downlink.framer.good + c.rx.downlink.framer.bad, c.rx.downlink.framer.locks, n.bsch, n.bsch + n.bsch_bad, n.blocks, n.blocks + n.blocks_bad, n.aach, n.aach + n.aach_bad, n.traffic,
        // (What a node health report's cc.airSym and cc.syncLossSym count.)
        n.air_sym as f64 / trunk_core::tetra::BAUD, c.rx.sync_loss_symbols() as f64 / trunk_core::tetra::BAUD,
        c.rx.offset_hz().map_or("?".into(), |v| format!("{v:.0}")), c.rx.phase_error_deg().map_or("?".into(), |v| format!("{v:.1}")),
    )
}

fn cell(c: &Ch) -> String {
    let id = c.rx.cell.identity().map_or("no cell".into(), |s| format!("MCC {} MNC {} colour {}", s.mcc, s.mnc, s.colour));
    let info = c.rx.cell.sysinfo().map_or(String::new(), |s| {
        format!(" LA {} main carrier {} SCCHs {} air encryption {}", s.location_area, s.main_hz().map_or("?".into(), |h| format!("{:.4}", h / 1e6)), s.secondary, if s.encryption() { "offered" } else { "no" })
    });
    id + &info
}

pub fn run_scan(a: &Args) {
    let cap = Capture::from_args_seconds(a, "tetrascan");
    let span = trunk_core::trunk::usable_half_width(cap.fs, a.num("guard", trunk_core::trunk::DEFAULT_GUARD_HZ));
    let step = a.num("step", 12_500.0);
    let (first, last) = (((cap.center - span) / step).ceil() as i64, ((cap.center + span) / step).floor() as i64);
    let chans = decode(&cap, (first..=last).map(|k| k as f64 * step), false);
    println!("{} channels, {:.1} s of air", chans.len(), cap.air());
    for c in chans.iter().filter(|c| c.rx.cell.identity().is_some() || c.rx.downlink.framer.good > 50) {
        println!("{:.4} MHz  {}\n    {}", c.hz / 1e6, cell(c), summary(c));
    }
}

pub fn run(a: &Args) {
    let cap = Capture::from_args_seconds(a, "tetra");
    let hz = a.num("freq", 0.0);
    if hz == 0.0 {
        die("tool tetra: --freq Hz (--center Hz)");
    }
    let chans = decode(&cap, std::iter::once(hz), a.get("speech").is_some());
    let c = &chans[0];
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut to: BTreeSet<u32> = BTreeSet::new();
    let (mut clear, mut encrypted) = (0u64, 0u64);
    // (A slot's usage marker names a call while it lasts.)
    let mut speech: BTreeMap<(u8, u8), Vec<Option<Frame>>> = BTreeMap::new();
    let info = c.rx.cell.sysinfo();
    for e in &c.events {
        match e {
            Event::Cell(s) => println!("cell {s:?}"),
            Event::Sysinfo(s) => println!("sysinfo {s:?}"),
            Event::Traffic { .. } => {}
            Event::Speech { time, marker, frames } => speech.entry((time.slot, *marker)).or_default().extend(frames),
            Event::Signalling { time, sdu, pdu } => {
                if sdu.encryption != 0 { encrypted += 1 } else { clear += 1 }
                to.extend(sdu.to.ssi.filter(|_| sdu.encryption == 0));
                let kind = match pdu {
                    Some(Pdu::Call(call)) => format!("call {:?}", call.kind),
                    Some(Pdu::Mobility(m)) => format!("Mobility({})", m.kind),
                    Some(p) => format!("{p:?}"),
                    None if sdu.encryption != 0 => "encrypted".into(),
                    None => "other".into(),
                };
                *kinds.entry(kind).or_default() += 1;
                if a.flag("messages") || matches!(pdu, Some(Pdu::Call(_))) || sdu.allocation.is_some() {
                    let channel = sdu.allocation.map_or(String::new(), |al| {
                        let hz = info.and_then(|i| al.hz(&i)).map_or("?".into(), |h| format!("{:.4}", h / 1e6));
                        format!(" → {hz} slots {:?}", al.timeslots().collect::<Vec<_>>())
                    });
                    println!("{:02}/{:02}/{} {:?}{channel} {pdu:?}", time.multiframe, time.frame, time.slot, sdu.to);
                }
            }
        }
    }
    println!("{:.4} MHz  {}\n    {}", hz / 1e6, cell(c), summary(c));
    println!("    {clear} clear, {encrypted} encrypted; {} addresses; {kinds:?}", to.len());
    for (n, ((slot, marker), frames)) in speech.iter().enumerate() {
        println!("    speech {n}: slot {slot} marker {marker}: {} of {} frames good, {:.1} s", frames.iter().flatten().count(), frames.len(), frames.len() as f64 * 0.03);
        let path = format!("{}-{n}.chd", a.get("speech").unwrap_or_default());
        std::fs::write(&path, chd(frames)).unwrap_or_else(|e| die(&format!("{path}: {e}")));
    }
}

/// The standard's layout of speech frames (EN 300 395-2 clause 8), as `--speech` writes them: a
/// 16-bit word a frame that is 1 for a bad one, then its 137 bits a word each, little-endian.
fn chd(frames: &[Option<Frame>]) -> Vec<u8> {
    let words = frames.iter().flat_map(|f| std::iter::once(f.is_none() as u16).chain(f.unwrap_or([0; FRAME_BITS]).map(u16::from)));
    words.flat_map(u16::to_le_bytes).collect()
}

/// Frames in that layout, as vocoder frames (a bad one erased): what `tool revoice` plays.
pub fn chd_frames(data: &[u8]) -> Vec<VoiceFrame> {
    data.as_chunks::<{ 2 * (1 + FRAME_BITS) }>()
        .0
        .iter()
        .map(|r| {
            let erased = r[0] != 0 || r[1] != 0;
            let bits = (0..FRAME_BITS).map(|i| r[2 + 2 * i] & 1).collect();
            VoiceFrame { codec: Codec::Acelp, bits, e0: 0, errs: 0, erased, kind: if erased { FrameKind::Repeat } else { FrameKind::Voice }, tone: None }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `--speech` writes, `tool revoice` reads back: the same frames, a bad one erased.
    #[test]
    fn speech_files_read_back() {
        let good: Frame = std::array::from_fn(|i| (i % 3 == 1) as u8);
        let back = chd_frames(&chd(&[Some(good), None]));
        assert_eq!(back.iter().map(|f| (f.erased, f.bits.len())).collect::<Vec<_>>(), [(false, FRAME_BITS), (true, FRAME_BITS)]);
        assert_eq!(back[0].bits, good);
    }
}

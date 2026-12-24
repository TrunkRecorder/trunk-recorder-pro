//! A TETRA carrier's voice: its traffic slots' speech, decoded to audio.

use std::sync::Arc;

use super::acelp::{Decoder, Tables};
use super::burst::{Burst, Kind};
use super::cell::Downlink;
use super::fec::{self, BSCH};
use super::mac::{CellTime, Sync, Usage};
use super::speech::{self, FRAME_BITS};
use crate::mbe::Kind as FrameKind;
use crate::trunk::frames::{Codec, VoiceFrame};
use crate::Complex32;

/// Lost frames in a row played (as the last good ones, fading); past it, silence isn't made up.
const MAX_LOST: u32 = 10;

/// One slot's talk: the usage marker it is under.
#[derive(Default)]
struct Slot {
    marker: Option<u8>,
    /// From its first good frame.
    decoder: Option<Decoder>,
    lost: u32,
    /// Talking, its AACH said once that the slot carries something else: what. Said again next time,
    /// it's so (one misread isn't the end); else it was a misread.
    doubt: Option<Usage>,
}

/// What a carrier's voice gives.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// Slot `.0`'s (0–3) audio: a frame of it, and the vocoder frame it came from.
    Audio(u8, Vec<f32>, VoiceFrame),
    /// Slot `.0`'s talk, after its audio, is over: its AACH no longer carries its usage marker.
    Ended(u8),
}

pub struct Voice {
    pub downlink: Downlink,
    /// The cell, and its slots' time, as its control channel says.
    pub cell: Option<CellTime>,
    /// The same as this carrier's own BSCH says, once it has.
    own: Option<CellTime>,
    tables: Option<Arc<Tables>>,
    slots: [Slot; 4],
    /// Air time of the first sample, and the channel's rate.
    t0: f64,
    rate: f64,
}

impl Voice {
    pub fn new(rate: f64, t0: f64, tables: Option<Arc<Tables>>) -> Self {
        Voice { downlink: Downlink::new(rate), cell: None, own: None, tables, slots: Default::default(), t0, rate }
    }

    /// `n` samples that never came ([`crate::trunk::voice::VoiceDecoder::skipped`]): what's
    /// heard after is timed that much later.
    pub fn skipped(&mut self, n: usize) {
        self.t0 += n as f64 / self.rate;
    }

    /// Each slot's audio, and the end of its talk.
    pub fn push(&mut self, iq: &[Complex32], out: &mut Vec<Heard>) {
        let Voice { downlink, cell, own, tables, slots, t0, rate } = self;
        let (Some(tables), bursts) = (tables.as_ref(), downlink.push(iq)) else { return };
        for b in bursts {
            let t = *t0 + b.sample / *rate;
            if let Some(told) = heard(b, t) {
                // (Another cell's is a neighbour's, on the same frequency.)
                if cell.is_none_or(|c| c.seed() == told.seed()) {
                    *own = Some(told);
                }
            }
            let Some(c) = own.or(*cell) else { continue };
            let (seed, time) = (c.seed(), c.slot_at(t));
            if time.frame == 18 {
                continue;
            }
            let k = time.slot - 1;
            let s = &mut slots[k as usize];
            let traffic = |u: Usage| if let Usage::Traffic(m) = u { Some(m) } else { None };
            match fec::aach(&b.aach(), seed).map(Usage::of) {
                // Unread: as it was.
                None => {}
                Some(u) if s.marker.is_some() && traffic(u) == s.marker => s.doubt = None,
                Some(u) if s.marker.is_none() => *s = Slot { marker: traffic(u), ..Default::default() },
                // Once: as it was, its speech left out (it is likely the next talk's, or none).
                Some(u) if s.doubt != Some(u) => {
                    s.doubt = Some(u);
                    continue;
                }
                Some(u) => {
                    if s.decoder.is_some() {
                        out.push(Heard::Ended(k));
                    }
                    *s = Slot { marker: traffic(u), ..Default::default() };
                }
            }
            if s.marker.is_none() {
                continue;
            }
            for f in speech::frames(b, seed) {
                s.lost = if f.is_some() { 0 } else { s.lost + 1 };
                let d = match (&f, &mut s.decoder) {
                    (Some(_), d) => d.get_or_insert_with(|| Decoder::new(tables.clone())),
                    (None, Some(d)) if s.lost <= MAX_LOST => d,
                    _ => continue,
                };
                let frame = match f {
                    Some((bits, errs)) => VoiceFrame { codec: Codec::Acelp, bits: bits.to_vec(), e0: 0, errs, erased: false, kind: FrameKind::Voice, tone: None },
                    None => VoiceFrame { codec: Codec::Acelp, bits: vec![0; FRAME_BITS], e0: 0, errs: 0, erased: true, kind: FrameKind::Repeat, tone: None },
                };
                let audio = d.voice(&frame).iter().map(|&v| v as f32 / 32768.0).collect();
                out.push(Heard::Audio(k, audio, frame));
            }
        }
    }
}

/// What a burst's BSCH says of the cell and its time.
fn heard(b: &Burst, t: f64) -> Option<CellTime> {
    if b.kind != Kind::Sync {
        return None;
    }
    let s = Sync::parse(&fec::decode(&BSCH, b.bsch(), fec::BSCH_SEED)?)?;
    Some(CellTime { mcc: s.mcc, mnc: s.mnc, colour: s.colour, at_s: t, time: s.time })
}

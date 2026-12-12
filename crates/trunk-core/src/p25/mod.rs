//! P25: Phase 1 frames, NID, TSBKs, voice framing, FEC, encryption and receiver
//! diversity; Phase 2 TDMA framing, scrambling, bursts and MAC PDUs.

pub mod alias;
pub mod crypt;
#[cfg(test)]
mod crypt_vectors;
pub mod diversity;
pub mod fec;
pub mod frame;
pub mod gps;
pub mod lc;
pub mod mac;
pub mod mbt;
pub mod osp;
pub mod phase2;
pub mod synth;
pub mod tsbk;
pub mod voice;

pub use frame::{Frame, Framer, FramerOptions, Nid};
pub use tsbk::Tsbk;

/// A NAC a receiver is set to that names one: not $F7E or $F7F, which TIA-102.BAAD-B §2.5 keeps
/// for receivers (one set to $F7E opens on any NAC, a repeater set to $F7F repeats any) and no
/// radio sends. The one rule, for a conventional channel's access and a trunked site's lock.
pub fn nac_named(nac: u16) -> Option<u16> {
    (!matches!(nac, 0xf7e | 0xf7f)).then_some(nac)
}

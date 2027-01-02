//! A synthetic DMR repeater, for tests and `tool dmrsynth`: idle bursts on both slots, then a
//! voice transmission on one (LC headers, voice superframes with embedded
//! LC, terminators), 4FSK-modulated.

use num_complex::Complex32;

use super::burst::{cach_dibits, sync_dibits};
use super::burst::{SyncKind, BURST_DIBITS};
use super::fec::{bptc196_encode, embedded_lc_encode, golay20_encode, qr16_encode, rs129_parity, unpack, MASK_CSBK, MASK_TERMINATOR_LC, MASK_VOICE_LC_HEADER};
use super::slot::{DT_CSBK, DT_IDLE, DT_TERMINATOR_LC, DT_VOICE_LC_HEADER};
use crate::bits::crc_ccitt;
use crate::dsp::c4fm::SYMBOL_RATE;

pub struct Tx {
    pub cc: u8,
    pub slot: u8,
    pub talkgroup: u32,
    pub source: u32,
    /// Voice superframes (360 ms each).
    pub superframes: usize,
    /// Idle units (30 ms) before and after.
    pub idle_before: usize,
    pub idle_after: usize,
    /// CSBKs (10 bytes, before CRC) sent in place of the other slot's idle bursts.
    pub csbks: Vec<[u8; 10]>,
    /// A mobile (simplex / talkaround): MS syncs, no CACH, nothing on the air
    /// between its bursts and before / after the transmission.
    pub mobile: bool,
}

fn lc_bytes(tg: u32, src: u32) -> [u8; 9] {
    let (t, s) = (tg.to_be_bytes(), src.to_be_bytes());
    [0, 0, 0, t[1], t[2], t[3], s[1], s[2], s[3]]
}

fn bits_to_dibits(bits: &[u8]) -> Vec<u8> {
    bits.chunks(2).map(|c| c[0] << 1 | c[1]).collect()
}

/// A data burst: 196 info bits, slot type, data sync (BS, or MS for a mobile).
fn data_burst(cc: u8, dt: u8, info: &[u8; 196]) -> [u8; BURST_DIBITS] {
    data_burst_sync(cc, dt, info, SyncKind::BsData)
}

fn data_burst_sync(cc: u8, dt: u8, info: &[u8; 196], sync: SyncKind) -> [u8; BURST_DIBITS] {
    let st = golay20_encode((cc as u32) << 4 | dt as u32);
    let mut bits = [0u8; 264];
    bits[..98].copy_from_slice(&info[..98]);
    for i in 0..10 {
        bits[98 + i] = (st >> (19 - i) & 1) as u8;
        bits[156 + i] = (st >> (9 - i) & 1) as u8;
    }
    bits[166..].copy_from_slice(&info[98..]);
    let mut d: [u8; BURST_DIBITS] = bits_to_dibits(&bits).try_into().unwrap();
    d[54..78].copy_from_slice(&sync_dibits(sync));
    d
}

fn lc_burst(cc: u8, dt: u8, lc: &[u8; 9], sync: SyncKind) -> [u8; BURST_DIBITS] {
    let mask = if dt == DT_VOICE_LC_HEADER { MASK_VOICE_LC_HEADER } else { MASK_TERMINATOR_LC };
    let p = rs129_parity(lc);
    let mut bytes = lc.to_vec();
    bytes.extend([p[0] ^ (mask >> 16) as u8, p[1] ^ (mask >> 8) as u8, p[2] ^ mask as u8]);
    let bits: [u8; 96] = unpack(&bytes).try_into().unwrap();
    data_burst_sync(cc, dt, &bptc196_encode(&bits), sync)
}

pub fn csbk_burst(cc: u8, csbk: &[u8; 10]) -> [u8; BURST_DIBITS] {
    let mut bits = unpack(csbk);
    let crc = crc_ccitt(&bits) ^ MASK_CSBK;
    bits.extend((0..16).rev().map(|i| (crc >> i & 1) as u8));
    data_burst(cc, DT_CSBK, &bptc196_encode(&bits.try_into().unwrap()))
}

use crate::ambe::encode_vcw as ambe_dibits;

/// Voice burst `pos` (0 = A … 5 = F) of a superframe, carrying `frames`.
fn voice_burst(cc: u8, pos: usize, frames: &[[u8; 36]; 3], emb_lc: &[u8; 128], vsync: SyncKind) -> [u8; BURST_DIBITS] {
    let mut d = [0u8; BURST_DIBITS];
    d[..36].copy_from_slice(&frames[0]);
    d[36..54].copy_from_slice(&frames[1][..18]);
    d[78..96].copy_from_slice(&frames[1][18..]);
    d[96..].copy_from_slice(&frames[2]);
    if pos == 0 {
        d[54..78].copy_from_slice(&sync_dibits(vsync));
        return d;
    }
    let lcss = [0, 1, 3, 3, 2, 0][pos];
    let emb = qr16_encode((cc as u32) << 3 | lcss);
    let mut mid = [0u8; 48];
    for i in 0..8 {
        mid[i] = (emb >> (15 - i) & 1) as u8;
        mid[40 + i] = (emb >> (7 - i) & 1) as u8;
    }
    if (1..=4).contains(&pos) {
        mid[8..40].copy_from_slice(&emb_lc[(pos - 1) * 32..pos * 32]);
    }
    d[54..78].copy_from_slice(&bits_to_dibits(&mid));
    d
}

/// The transmission's dibits, both slots interleaved, CACH before each burst.
pub fn dibits(tx: &Tx) -> Vec<u8> {
    dibits_on(tx).0
}

/// … and, per dibit, whether anything is on the air (a mobile is off between
/// its bursts and before / after the transmission).
pub fn dibits_on(tx: &Tx) -> (Vec<u8>, Vec<bool>) {
    dibits_on_lc(tx, lc_bytes(tx.talkgroup, tx.source))
}

fn dibits_on_lc(tx: &Tx, lc: [u8; 9]) -> (Vec<u8>, Vec<bool>) {
    let (vsync, dsync) = if tx.mobile { (SyncKind::MsVoice, SyncKind::MsData) } else { (SyncKind::BsVoice, SyncKind::BsData) };
    let emb_lc = embedded_lc_encode(&unpack(&lc).try_into().unwrap());
    let idle = data_burst(tx.cc, DT_IDLE, &[0; 196]);
    // The voice slot's bursts, in order.
    // (None: nothing sent — a mobile has no idle bursts.)
    let gap = if tx.mobile { None } else { Some(idle) };
    let mut ours: Vec<Option<[u8; BURST_DIBITS]>> = vec![gap; tx.idle_before];
    ours.extend([Some(lc_burst(tx.cc, DT_VOICE_LC_HEADER, &lc, dsync)); 3]);
    let mut x = 0x1234_5678u32;
    for _ in 0..tx.superframes {
        for pos in 0..6 {
            let frames: [[u8; 36]; 3] = std::array::from_fn(|_| {
                let u: [u8; 49] = std::array::from_fn(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 31) as u8
                });
                ambe_dibits(&u)
            });
            ours.push(Some(voice_burst(tx.cc, pos, &frames, &emb_lc, vsync)));
        }
    }
    ours.extend([Some(lc_burst(tx.cc, DT_TERMINATOR_LC, &lc, dsync)); 3]);
    ours.extend(vec![gap; tx.idle_after]);
    let (mut out, mut on) = (Vec::new(), Vec::new());
    let mut csbks = tx.csbks.iter().cycle();
    let mut x = 0x2468_ace1u32;
    let mut junk = |n: usize| -> Vec<u8> {
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x >> 30) as u8
            })
            .collect()
    };
    for b in &ours {
        for s in 0..2u8 {
            if tx.mobile {
                // Guard time, then our burst or nothing.
                out.extend(junk(12));
                on.extend([false; 12]);
                match (s == tx.slot, b) {
                    (true, Some(b)) => {
                        out.extend(b);
                        on.extend([true; BURST_DIBITS]);
                    }
                    _ => {
                        out.extend(junk(BURST_DIBITS));
                        on.extend([false; BURST_DIBITS]);
                    }
                }
                continue;
            }
            out.extend(cach_dibits(s));
            if s == tx.slot {
                out.extend(b.unwrap());
            } else {
                let other = csbks.next().map_or(idle, |c| csbk_burst(tx.cc, c));
                out.extend(other);
            }
            on.extend([true; 144]);
        }
    }
    (out, on)
}

/// 4FSK at `rate`, `offset_hz` from the centre: ±648 / ±1944 Hz, 4800 baud.
pub fn modulate(dibits: &[u8], rate: f64, offset_hz: f64, amp: f32, phase: &mut f64) -> Vec<Complex32> {
    modulate_on(dibits, None, rate, offset_hz, amp, phase)
}

/// … with the carrier off where `on` says so.
pub fn modulate_on(dibits: &[u8], on: Option<&[bool]>, rate: f64, offset_hz: f64, amp: f32, phase: &mut f64) -> Vec<Complex32> {
    let n = (dibits.len() as f64 / SYMBOL_RATE * rate) as usize;
    (0..n)
        .map(|i| {
            let d = dibits[((i as f64 / rate * SYMBOL_RATE) as usize).min(dibits.len() - 1)];
            let dev = match d {
                0b01 => 3.0,
                0b00 => 1.0,
                0b10 => -1.0,
                _ => -3.0,
            } * 648.0;
            *phase += 2.0 * std::f64::consts::PI * (offset_hz + dev) / rate;
            let k = ((i as f64 / rate * SYMBOL_RATE) as usize).min(dibits.len() - 1);
            let a = if on.is_none_or(|o| o[k]) { amp } else { 0.0 };
            Complex32::from_polar(a, *phase as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dmr::{Channel, Framer, SlotEvent};
    use crate::dsp::c4fm::C4fm;
    use crate::dsp::{Receiver, Symbol};
    use crate::trunk::conventional::{ConvChannel, ConvMode};
    use crate::trunk::{Engine, EngineConfig, Event, SourceConfig, SiteConfig, SystemConfig};

    fn tx() -> Tx {
        Tx { cc: 5, slot: 1, talkgroup: 4321, source: 98765, superframes: 6, idle_before: 20, idle_after: 20, csbks: vec![], mobile: false }
    }

    #[test]
    fn a_synthetic_transmission_decodes() {
        let d = dibits(&tx());
        let mut ph = 0.0;
        let iq = modulate(&d, 24_000.0, 0.0, 1.0, &mut ph);
        let mut rx = C4fm::dmr(24_000.0);
        let mut syms = Vec::new();
        for (k, c) in iq.chunks(2400).enumerate() {
            rx.push(c, &mut syms);
            if k % 2 == 0 {
                let l = rx.levels();
                eprintln!("t {:.1} levels {:?} sep {:.1}", k as f64 * 0.1, l.map(|v| v.round()), rx.separation());
            }
        }
        let (mut f, mut ch) = (Framer::new(), Channel::default());
        let mut bursts = Vec::new();
        for s in &syms {
            f.push(s, &mut bursts);
        }
        let mut ev = Vec::new();
        for b in &bursts {
            ch.burst(b, &mut ev);
        }
        let errs: Vec<u32> = ev.iter().filter_map(|(s, e)| if let (1, SlotEvent::Voice { frame, .. }) = (*s, e) { Some(frame.errs) } else { None }).collect();
        assert!(errs.iter().filter(|&&e| e > 0).count() < 20, "{errs:?}");
        let voice = ev.iter().filter(|(s, e)| *s == 1 && matches!(e, SlotEvent::Voice { frame, .. } if frame.errs <= 1)).count();
        assert_eq!(voice, 6 * 6 * 3);
        let lcs: Vec<_> = ev.iter().filter_map(|(s, e)| if let SlotEvent::Lc { lc, from } = e { Some((*s, *from, lc.target(), lc.source())) } else { None }).collect();
        assert!(lcs.iter().all(|&(s, _, tg, src)| s == 1 && tg == 4321 && src == 98765), "{lcs:?}");
        assert_eq!(lcs.iter().filter(|l| l.1 == crate::dmr::LcFrom::Embedded).count(), 6);
        assert_eq!(ch.slots[1].color_code, Some(5));
        // Each link control a good block, the embedded ones too (a failed one is a lost block).
        assert_eq!((ch.slots[1].good_blocks, ch.slots[1].bad_blocks), (lcs.len() as u64, 0));
    }


    /// Every dibit sign-flipped, as spectrally inverted IQ gives them: the
    /// framer locks on the syncs (each voice sync flipped is a data sync),
    /// finds the bursts' codes read clean only flipped, and turns them back.
    #[test]
    fn an_inverted_transmission_decodes() {
        let (mut f, mut ch) = (Framer::new(), Channel::default());
        let mut bursts = Vec::new();
        for (i, &d) in dibits(&tx()).iter().enumerate() {
            f.push(&Symbol { dibit: d ^ 2, sample: i as f64, rel_hi: 1.0, rel_lo: 1.0 }, &mut bursts);
        }
        assert!(f.inverted);
        let mut ev = Vec::new();
        for b in &bursts {
            ch.burst(b, &mut ev);
        }
        // All but the superframe the framer spent finding out.
        let voice = ev.iter().filter(|(s, e)| *s == 1 && matches!(e, SlotEvent::Voice { frame, .. } if frame.errs == 0)).count();
        assert!(voice >= 5 * 6 * 3, "{voice} voice frames");
        assert_eq!(ch.slots[1].color_code, Some(5));
    }

    /// Standard voice headers, GPS interleaved with ordinary embedded voice LC.
    fn gps_dibits(t: &Tx, fid: u8) -> Vec<u8> {
        let mut d = dibits(t);
        let gps = [8, fid, 1, 0x80, 0, 0, 0x40, 0, 0]; // 45 N, 90 W
        let emb = embedded_lc_encode(&unpack(&gps).try_into().unwrap());
        for sf in (1..t.superframes).step_by(2) {
            for pos in 1..=4 {
                let burst = (t.idle_before + 3 + sf * 6 + pos) * 2 + t.slot as usize;
                let start = burst * 144 + 12 + 54 + 4;
                d[start..start + 16].copy_from_slice(&bits_to_dibits(&emb[(pos - 1) * 32..pos * 32]));
            }
        }
        d
    }

    #[test]
    fn embedded_gps_reaches_voice_outputs_through_fec() {
        for fid in [0, 0x68] {
            let t = tx();
            let mut ph = 0.0;
            let iq = modulate(&gps_dibits(&t, fid), 24_000.0, 0.0, 1.0, &mut ph);
            let mut rx = C4fm::dmr(24_000.0);
            let mut syms = Vec::new();
            rx.push(&iq, &mut syms);
            let mut voice = crate::dmr::DmrVoice::new(1);
            let mut out = Vec::new();
            voice.push(&syms, 0.0, 24_000.0, &mut out);
            let positions: Vec<_> = out.iter().filter_map(|o| match o.out {
                crate::trunk::voice::TrackerOut::Position(p) => Some((o.slot, p)),
                _ => None,
            }).collect();
            assert_eq!(positions.len(), t.superframes / 2);
            for (slot, p) in positions {
                assert_eq!((slot, p.unit, p.lat, p.lon), (t.slot, t.source, 45.0, -90.0));
            }
        }
    }

    fn packet_dibits(damaged: bool) -> Vec<u8> {
        let (h, mut b) = crate::dmr::data::tests::gps();
        if damaged { b[16] ^= 1; } // FEC-valid blocks, invalid packet CRC.
        let idle = data_burst(5, DT_IDLE, &[0; 196]);
        let mut out = Vec::new();
        for i in 0..60 {
            for slot in 0..2 {
                out.extend(cach_dibits(slot));
                let bytes = if slot != 1 { None } else {
                    match i { 30 => Some(h.as_slice()), 31..=33 => Some(&b[(i-31)*12..(i-30)*12]), _ => None }
                };
                out.extend(bytes.map_or(idle, |b| data_burst(5, if i == 30 { 6 } else { 7 }, &bptc196_encode(&unpack(b).try_into().unwrap()))));
            }
        }
        out
    }

    #[test]
    fn standalone_packet_gps_emits_positions_without_creating_voice_calls() {
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        for damaged in [false, true] {
            let mut ph = 0.0;
            let iq = modulate(&packet_dibits(damaged), fs, freq - center, 0.3, &mut ph);
            for (trunked, wrong_code) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut cfg = EngineConfig {
                    sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
                    ..Default::default()
                };
                if trunked {
                    cfg.systems = vec![SystemConfig::trunked("gps", vec![SiteConfig { control_channels: vec![freq], protocol: crate::trunk::Protocol::Dmr(crate::dmr::DmrConfig { color_code: wrong_code.then_some(6), ..Default::default() }), ..Default::default() }])];
                } else {
                    let mut ch = ConvChannel::new(freq, ConvMode::Dmr);
                    if wrong_code { ch.access = Some(crate::trunk::conventional::Access::Dmr { cc: Some(6), slot: None, tg: None }); }
                    cfg.conventional = vec![ch];
                }
                let e = Engine::new(cfg).unwrap();
                for c in iq.chunks(8192) { e.push_iq(0, c); }
                e.finish(); let ev = e.drain_events();
                let positions: Vec<_> = ev.iter().filter_map(|e| match e {
                    Event::UnitPosition { unit, lat, lon, talkgroup, .. } => Some((*unit, *lat, *lon, *talkgroup)), _ => None
                }).collect();
                assert_eq!(positions, if damaged || wrong_code { vec![] } else { vec![(123,45.5,-90.25,0)] }, "damaged {damaged}, trunked {trunked}, wrong code {wrong_code}");
                assert!(!ev.iter().any(|e| matches!(e, Event::Concluded(_))), "data must not create a voice call");
            }
        }
    }

    #[test]
    fn packet_header_crc_is_required_even_on_a_keyed_system() {
        use crate::dmr::slot::SlotDecoder;
        let (mut h, _) = crate::dmr::data::tests::gps(); h[10] ^= 1;
        let b = crate::dmr::Burst { cach: [0;12], dibits: data_burst(5,6,&bptc196_encode(&unpack(&h).try_into().unwrap())), rel: [1.0;264], sync: Some(SyncKind::BsData), sync_errs: 0, sample: 0.0 };
        let mut s = SlotDecoder::default(); s.keyed = true;
        let mut out=Vec::new();s.burst(&b,&mut out);
        assert!(matches!(out.as_slice(), [SlotEvent::Data { data_type: 6, ok: false }]));
    }

    /// Unified Single Block Data has a CRC-CCITT under mask $3333 (ETSI TS 102 361-1
    /// Table B.21): a block that passes its BPTC but not its CRC is bad, keyed system or
    /// not, and USBD doesn't vote on whether the system keys its CRCs.
    #[test]
    fn usbd_crc_is_checked() {
        use crate::dmr::slot::{SlotDecoder, DT_USBD};
        let usbd = |good: bool| {
            let mut bits = unpack(&[0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a]);
            let crc = crc_ccitt(&bits) ^ super::super::fec::MASK_USBD ^ (!good) as u16;
            bits.extend((0..16).rev().map(|i| (crc >> i & 1) as u8));
            crate::dmr::Burst { cach: [0; 12], dibits: data_burst(5, DT_USBD, &bptc196_encode(&bits.try_into().unwrap())), rel: [1.0; 264], sync: Some(SyncKind::BsData), sync_errs: 0, sample: 0.0 }
        };
        for keyed in [false, true] {
            let mut s = SlotDecoder::default();
            s.keyed = keyed;
            let mut out = Vec::new();
            s.burst(&usbd(true), &mut out);
            assert!(matches!(out.as_slice(), [SlotEvent::Data { data_type: 11, ok: true }]), "keyed {keyed}: {out:?}");
            assert_eq!((s.good_blocks, s.color_code), (1, Some(5)));
            let mut s = SlotDecoder::default();
            s.keyed = keyed;
            let mut out = Vec::new();
            for _ in 0..8 {
                s.burst(&usbd(false), &mut out);
            }
            assert!(out.iter().all(|e| matches!(e, SlotEvent::Data { data_type: 11, ok: false })), "keyed {keyed}: {out:?}");
            assert_eq!((s.bad_blocks, s.color_code, s.keyed), (8, None, keyed));
        }
    }

    #[test]
    fn gps_reaches_call_json_and_unit_events_on_conventional_and_trunked_channels() {
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        for fid in [0, 0x68] {
            let mut ph = 0.0;
            let iq = modulate(&gps_dibits(&tx(), fid), fs, freq - center, 0.3, &mut ph);
            for trunked in [false, true] {
                let mut cfg = EngineConfig {
                    sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
                    ..Default::default()
                };
                if trunked {
                    cfg.systems = vec![SystemConfig::trunked("gps", vec![SiteConfig { control_channels: vec![freq], protocol: crate::trunk::Protocol::Dmr(Default::default()), ..Default::default() }])];
                } else {
                    cfg.conventional = vec![ConvChannel::new(freq, ConvMode::Dmr)];
                }
                let e = Engine::new(cfg).unwrap();
                for c in iq.chunks(8192) {
                    e.push_iq(0, c);
                }
                e.finish();
                let events = e.drain_events();
                assert!(events.iter().any(|ev| matches!(ev, Event::UnitPosition { unit: 98765, lat, lon, .. } if (*lat, *lon) == (45.0, -90.0))), "fid {fid}, trunked {trunked}: position event");
                let done: Vec<_> = events.iter().filter_map(|ev| match ev { Event::Concluded(c) => Some(c), _ => None }).collect();
                assert_eq!(done.len(), 1, "fid {fid}, trunked {trunked}");
                let src = done[0].record.src_list.iter().find(|s| s.src == 98765).unwrap();
                assert_eq!((src.lat, src.lon), (Some(45.0), Some(-90.0)));
                let json = done[0].record.to_json();
                assert!(json.contains("\"lat\":45") && json.contains("\"lon\":-90"), "{json}");
            }
        }
    }

    #[test]
    fn xpt_gps_uses_normalized_talker_ids_without_altering_coordinates() {
        let t = Tx { talkgroup: 0xab0019, source: 0xcd1234, ..tx() };
        let mut ph = 0.0;
        let iq = modulate(&gps_dibits(&t, 0x68), 24_000.0, 0.0, 1.0, &mut ph);
        let mut rx = C4fm::dmr(24_000.0);
        let mut syms = Vec::new();
        rx.push(&iq, &mut syms);
        let mut voice = crate::dmr::DmrVoice::new(1);
        voice.chan.variant = Some(crate::dmr::Variant::Xpt);
        let mut out = Vec::new();
        voice.push(&syms, 0.0, 24_000.0, &mut out);
        assert_eq!(voice.talkgroup(t.slot), Some(25));
        let positions: Vec<_> = out.iter().filter_map(|o| match o.out {
            crate::trunk::voice::TrackerOut::Position(p) => Some(p),
            _ => None,
        }).collect();
        assert_eq!(positions.len(), t.superframes / 2);
        assert!(positions.iter().all(|p| (p.unit, p.lat, p.lon) == (0x1234, 45.0, -90.0)));
    }

    fn run(cfg: EngineConfig, iq: &[Complex32]) -> Vec<crate::trunk::Concluded> {
        run_on(cfg, iq).0
    }

    /// What `run` concludes, and the engine after.
    fn run_on(cfg: EngineConfig, iq: &[Complex32]) -> (Vec<crate::trunk::Concluded>, Engine) {
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(8192) {
            e.push_iq(0, c);
        }
        e.finish();
        (e.drain_events().into_iter().filter_map(|ev| if let Event::Concluded(k) = ev { Some(k) } else { None }).collect(), e)
    }

    fn wideband(fs: f64, offset: f64) -> Vec<Complex32> {
        wideband_of(&tx(), fs, offset)
    }

    fn wideband_of(t: &Tx, fs: f64, offset: f64) -> Vec<Complex32> {
        let (d, on) = dibits_on(t);
        let mut ph = 0.0;
        let mut iq = modulate_on(&d, Some(&on), fs, offset, 0.3, &mut ph);
        let mut x = 0x9e37_79b9u32;
        for v in iq.iter_mut() {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let a = (x >> 8) as f32 / 16_777_216.0 - 0.5;
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let b = (x >> 8) as f32 / 16_777_216.0 - 0.5;
            *v += Complex32::new(0.02 * a, 0.02 * b);
        }
        iq
    }

    #[test]
    fn an_auto_channel_settles_on_dmr() {
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: vec![ConvChannel::new(freq, ConvMode::Auto)],
            ..Default::default()
        };
        let done = run(cfg, &wideband(fs, freq - center));
        assert_eq!(done.len(), 1, "{:?}", done.iter().map(|k| &k.call).collect::<Vec<_>>());
        let c = &done[0].call;
        assert_eq!((c.talkgroup, c.voice.slot(), c.voice.color_code()), (4321, Some(1), Some(5)));
        assert_eq!(c.sources.iter().map(|s| s.src).collect::<Vec<_>>(), [98765]);
        let secs = done[0].audio.len() as f64 / 8000.0;
        assert!((secs - 6.0 * 0.36).abs() < 0.2, "{secs:.2} s of audio");
    }

    #[test]
    fn engine_records_a_conventional_dmr_call_on_its_slot() {
        // The squelch's noise floor is per 1/64 of the band: wide enough here that the carrier isn't it.
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        let iq = wideband(fs, freq - center);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: vec![ConvChannel::new(freq, ConvMode::Dmr)],
            ..Default::default()
        };
        let done = run(cfg, &iq);
        assert_eq!(done.len(), 1, "{:?}", done.iter().map(|k| &k.call).collect::<Vec<_>>());
        let c = &done[0].call;
        assert_eq!((c.talkgroup, c.voice.slot(), c.voice.color_code()), (4321, Some(1), Some(5)));
        assert_eq!(c.sources.iter().map(|s| s.src).collect::<Vec<_>>(), [98765]);
        let secs = done[0].audio.len() as f64 / 8000.0;
        assert!((secs - 6.0 * 0.36).abs() < 0.2, "{secs:.2} s of audio");
        assert!(done[0].base_name.ends_with("_460050000.1") && done[0].record.to_json().contains("\"color_code\":5"), "{} {}", done[0].base_name, done[0].record.to_json());
    }

    /// A private call on a conventional channel says its number is a radio's, but not when its row files
    /// it under a talkgroup; a group's call of the same number is another.
    #[test]
    fn a_conventional_private_call_says_so() {
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        // FLCO 3: unit to unit voice.
        let lc = |flco: u8| { let mut lc = lc_bytes(4321, 98765); lc[0] = flco; lc };
        let calls = |flcos: &[u8], tg: Option<u32>| {
            let (mut d, mut on) = (Vec::new(), Vec::new());
            for &flco in flcos {
                let (a, b) = dibits_on_lc(&Tx { idle_after: if flcos.len() > 1 { 2 } else { 20 }, ..tx() }, lc(flco));
                d.extend(a);
                on.extend(b);
            }
            let iq = modulate_on(&d, Some(&on), fs, freq - center, 0.3, &mut 0.0);
            let cfg = EngineConfig {
                sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
                conventional: vec![ConvChannel { talkgroup: tg, ..ConvChannel::new(freq, ConvMode::Dmr) }],
                ..Default::default()
            };
            run(cfg, &iq).into_iter().map(|k| (k.record.talkgroup, k.record.talkgroup_ota, k.record.unit_to_unit)).collect::<Vec<_>>()
        };
        assert_eq!(calls(&[3], None), [(4321, Some(4321), true)]);
        assert_eq!(calls(&[0], None), [(4321, Some(4321), false)]);
        assert_eq!(calls(&[3], Some(9001)), [(9001, Some(4321), false)], "filed under a talkgroup");
        assert_eq!(calls(&[0, 3], None), [(4321, Some(4321), false), (4321, Some(4321), true)]);
    }

    #[test]
    fn rows_pick_dmr_calls_by_colour_code_slot_and_talkgroup() {
        use crate::trunk::{Access, Talkgroup};
        // The air: CC 5, slot 2 (tdma_slot 1), TG 4321.
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        let iq = wideband(fs, freq - center);
        let row = |code: &str, tg: Option<u32>, name: &str| ConvChannel {
            access: Access::parse(ConvMode::Dmr, code).unwrap(),
            talkgroup: tg,
            info: Some(Talkgroup { number: tg.unwrap_or(0), alpha_tag: name.into(), ..Default::default() }),
            ..ConvChannel::new(freq, ConvMode::Dmr)
        };
        let calls = |rows: Vec<ConvChannel>| {
            let cfg = EngineConfig { sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }], conventional: rows, ..Default::default() };
            run(cfg, &iq).into_iter().map(|k| (k.call.talkgroup, k.call.talkgroup_ota, k.call.talkgroup_info.map(|t| t.alpha_tag))).collect::<Vec<_>>()
        };
        // The most specific row that fits wins; no number of its own: the air's.
        let rows = vec![row("CC5", Some(1), "Repeater"), row("CC5 TS2 TG4321", None, "Ops"), row("CC5 TS1", Some(2), "Slot 1"), row("", Some(3), "Other")];
        assert_eq!(calls(rows), [(4321, Some(4321), Some("Ops".to_string()))]);
        // With one: filed under it, the air's kept.
        let rows = vec![row("CC5 TS2 TG4321", Some(9001), "Dispatch"), row("CC5", None, "Repeater")];
        assert_eq!(calls(rows), [(9001, Some(4321), Some("Dispatch".to_string()))]);
        // Only the colour code: the row's names for the air's talkgroup.
        assert_eq!(calls(vec![row("CC 5", None, "Repeater")]), [(4321, Some(4321), Some("Repeater".to_string()))]);
        // Nothing fits, no row without a code: not recorded, reported once.
        let rows = vec![row("CC3", Some(1), "A"), row("CC5 TS1", Some(2), "B"), row("CC5 TG 999", Some(3), "C")];
        assert!(calls(rows.clone()).is_empty());
        let cfg = EngineConfig { sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }], conventional: rows, ..Default::default() };
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(8192) {
            e.push_iq(0, c);
        }
        e.finish();
        let skipped: Vec<String> = e.drain_events().into_iter().filter_map(|ev| if let Event::ConvSkipped { code, .. } = ev { Some(code) } else { None }).collect();
        assert_eq!(skipped, ["CC 5 TS 2 TG 4321"]);
        // … with one: it takes the rest.
        assert_eq!(calls(vec![row("CC3", Some(1), "A"), row("", None, "Other")]), [(4321, Some(4321), Some("Other".to_string()))]);
    }

    #[test]
    fn a_mobile_in_simplex_is_recorded() {
        // Bursts on one slot only, nothing on the air between them: talkaround.
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        let t = Tx { mobile: true, slot: 0, ..tx() };
        let iq = wideband_of(&t, fs, freq - center);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            conventional: vec![ConvChannel::new(freq, ConvMode::Dmr)],
            ..Default::default()
        };
        let done = run(cfg, &iq);
        assert_eq!(done.len(), 1, "{:?}", done.iter().map(|k| (&k.call.talkgroup, k.audio.len())).collect::<Vec<_>>());
        let c = &done[0].call;
        assert_eq!((c.talkgroup, c.voice.color_code()), (4321, Some(5)));
        assert_eq!(c.sources.iter().map(|s| s.src).collect::<Vec<_>>(), [98765]);
        let secs = done[0].audio.len() as f64 / 8000.0;
        assert!((secs - 6.0 * 0.36).abs() < 0.2, "{secs:.2} s of audio");
    }

    /// Spectrally inverted IQ (I and Q swapped somewhere upstream): a
    /// repeater's call and a mobile's in simplex are recorded all the same.
    #[test]
    fn calls_on_inverted_iq_are_recorded() {
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        for mobile in [false, true] {
            let t = Tx { mobile, slot: if mobile { 0 } else { 1 }, ..tx() };
            let iq: Vec<Complex32> = wideband_of(&t, fs, center - freq).iter().map(|v| v.conj()).collect();
            let cfg = EngineConfig {
                sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
                conventional: vec![ConvChannel::new(freq, ConvMode::Dmr)],
                ..Default::default()
            };
            let done = run(cfg, &iq);
            assert_eq!(done.len(), 1, "mobile {mobile}: {:?}", done.iter().map(|k| &k.call).collect::<Vec<_>>());
            let c = &done[0].call;
            assert_eq!((c.talkgroup, c.voice.color_code()), (4321, Some(5)), "mobile {mobile}");
            let secs = done[0].audio.len() as f64 / 8000.0;
            assert!(secs > 5.0 * 0.36 - 0.2, "mobile {mobile}: {secs:.2} s of audio");
        }
    }

    #[test]
    fn a_conventional_dmr_call_has_its_frequency_error() {
        // A repeater and a mobile in simplex, both 600 Hz above the channel.
        let (fs, center, freq) = (1_200_000.0, 460_000_000.0, 460_050_000.0);
        for t in [tx(), Tx { mobile: true, slot: 0, ..tx() }] {
            let iq = wideband_of(&t, fs, freq - center + 600.0);
            let cfg = EngineConfig {
                sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
                conventional: vec![ConvChannel::new(freq, ConvMode::Dmr)],
                ..Default::default()
            };
            let done = run(cfg, &iq);
            assert_eq!(done.len(), 1);
            let err = done[0].record.freq_error;
            assert!((err - 600).abs() < 100, "mobile {}: {err} Hz", t.mobile);
        }
    }

    #[test]
    fn a_trunked_dmr_sites_control_carrier_is_measured_for_autotune() {
        // A control channel (CSBKs on the other slot) 600 Hz above where it should be, for 13 s.
        let (fs, center, freq) = (240_000.0, 460_000_000.0, 460_050_000.0);
        let t = Tx { superframes: 1, idle_before: 420, idle_after: 10, csbks: vec![[0x19, 0, 0, 0, 0, 0, 0, 0, 0, 0]], ..tx() };
        let iq = wideband_of(&t, fs, freq - center + 600.0);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            systems: vec![SystemConfig::trunked("cap", vec![SiteConfig { control_channels: vec![freq], protocol: crate::trunk::Protocol::Dmr(Default::default()), ..Default::default() }])],
            ..Default::default()
        };
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(8192) {
            e.push_iq(0, c);
        }
        let ppm = e.status().sources[0].error_ppm.expect("the control carrier measured");
        assert!((ppm - 600.0 / 460.05).abs() < 0.2, "{ppm:.3} ppm");
        // … and its history: the offset, eye opening and SNR a hunted channel's gives.
        #[derive(Default)]
        struct Collect(Vec<(String, f64)>);
        impl crate::metrics::Sink for Collect {
            fn counter(&mut self, _: &str, _: u64) {}
            fn gauge(&mut self, name: &str, value: f64) {
                self.0.push((name.to_string(), value));
            }
        }
        let mut c = Collect::default();
        e.report(&[Some("src".to_string())], &mut c);
        let cc = |n: &str| c.0.iter().find(|(k, _)| k.ends_with(&format!("/cc/{n}"))).map(|(_, v)| *v);
        let off = cc("offset").expect("the offset reported");
        assert!((off - 600.0).abs() < 100.0, "{off:.0} Hz");
        // (A narrow source's noise slices are no wider than the carrier: only that there's an SNR.)
        assert!(cc("sep").is_some() && cc("snr").is_some(), "{:?}", c.0);
    }

    #[test]
    fn engine_records_a_trunked_dmr_call_found_by_its_link_control() {
        let (fs, center, freq) = (240_000.0, 460_000_000.0, 460_050_000.0);
        let iq = wideband(fs, freq - center);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            systems: vec![SystemConfig::trunked("cap", vec![SiteConfig { control_channels: vec![freq], protocol: crate::trunk::Protocol::Dmr(Default::default()), ..Default::default() }])],
            ..Default::default()
        };
        let (done, e) = run_on(cfg, &iq);
        assert_eq!(done.len(), 1);
        let c = &done[0].call;
        assert_eq!((c.system, c.talkgroup, c.voice.slot(), c.voice.color_code(), c.freq_hz), (0, 4321, Some(1), Some(5), 460_050_000));
        assert_eq!(e.status().sources[0].voice_channels, 1, "the source says it carried a voice channel");
        // The voice head opens at the LC with a second of pre-roll: the whole transmission.
        let secs = done[0].audio.len() as f64 / 8000.0;
        assert!((secs - 6.0 * 0.36).abs() < 0.2, "{secs:.2} s of audio");
    }
    #[test]
    fn xpt_records_concurrent_repeaters_with_correct_tgid_and_rid() {
        use crate::dmr::{DmrConfig, Variant};
        use crate::trunk::control::ProtocolStatus;
        use std::collections::BTreeMap;
        let (fs, center) = (240_000.0, 460_000_000.0);
        let frequencies = [459_950_000u64, 460_050_000];
        let mut iq = Vec::<Complex32>::new();
        for (i, &hz) in frequencies.iter().enumerate() {
            let t = Tx { cc: 5 + i as u8, slot: i as u8, csbks: vec![[0x0a, 0x68, 0x10, 0, 0, 0, 0, 0, 0, 0]], ..tx() };
            // Adjacent signaling bytes must not become the high byte of the IDs.
            let lc = [if i == 0 { 0 } else { 3 }, 0x68, 0, 0xab, 0, 25 + i as u8, 0xcd, 0x12, 0x34 + i as u8];
            let (d, on) = dibits_on_lc(&t, lc);
            let mut ph = 0.0;
            let channel = modulate_on(&d, Some(&on), fs, hz as f64 - center, 0.25, &mut ph);
            iq.resize(channel.len(), Complex32::new(0.0, 0.0));
            for (sum, sample) in iq.iter_mut().zip(channel) { *sum += sample; }
        }
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: center, rate_hz: fs, auto_tune: false, guard_hz: crate::trunk::DEFAULT_GUARD_HZ, ..Default::default() }],
            systems: vec![SystemConfig::trunked("xpt", vec![SiteConfig {
                control_channels: vec![frequencies[0] as f64],
                protocol: crate::trunk::Protocol::Dmr(DmrConfig { channels: vec![frequencies[1] as f64], lcn_table: BTreeMap::from([(1, frequencies[0]), (2, frequencies[1])]), ..Default::default() }),
                ..Default::default()
            }])], ..Default::default()
        };
        let (mut done, engine) = run_on(cfg, &iq);
        done.sort_by_key(|d| d.call.freq_hz);
        assert_eq!(done.len(), 2, "{:?}", done.iter().map(|d| &d.call).collect::<Vec<_>>());
        for (i, d) in done.iter().enumerate() {
            assert_eq!((d.call.talkgroup, d.call.freq_hz, d.call.voice.slot()), (25 + i as u32, frequencies[i], Some(i as u8)));
            assert_eq!(d.call.sources.iter().map(|s| s.src).collect::<Vec<_>>(), [0x1234 + i as u32]);
            assert!(d.audio.len() > 8_000, "clear voice passes the existing AMBE decoder");
        }
        assert!(matches!(&engine.status().sites[0].protocol, ProtocolStatus::Dmr(d) if d.variant == Some(Variant::Xpt)));
    }

    /// A carrier's link control reaches the decoders with XPT's 16-bit IDs only
    /// once the channel knows it is XPT's (its site or control channel said so).
    #[test]
    fn xpt_ids_come_from_the_channel_once_it_knows_the_variant() {
        use crate::dmr::{Burst, Variant};
        let lc = [3, 0x68, 0x40, 0xab, 0, 25, 0xcd, 0x12, 0x34];
        let burst = Burst { cach: cach_dibits(0), dibits: lc_burst(1, DT_VOICE_LC_HEADER, &lc, SyncKind::BsData), rel: [1.0; 264], sync: Some(SyncKind::BsData), sync_errs: 0, sample: 0.0 };
        for (variant, ids) in [(None, (0xab0019, 0xcd1234)), (Some(Variant::CapacityPlus), (0xab0019, 0xcd1234)), (Some(Variant::Xpt), (25, 0x1234))] {
            let mut chan = Channel::default();
            chan.variant = variant;
            let mut out = Vec::new();
            chan.burst(&burst, &mut out);
            let lc = out.iter().find_map(|(_, e)| match e { SlotEvent::Lc { lc, .. } => Some(*lc), _ => None }).unwrap();
            assert_eq!((lc.target(), lc.source()), ids, "{variant:?}");
        }
    }

}

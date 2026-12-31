//! A synthetic TETRA downlink, for tests: bursts from their blocks' bits, and their IQ.

use super::burst::{NTS1, NTS2, SLOT_SYMBOLS, STS};
use super::fec::{self, BSCH, SCH_F, SCH_HD};
use super::mac::{Sync, Sysinfo, Time};
use super::speech::{self, Frame};
use crate::dsp::filters::rrc;
use crate::Complex32;

fn dibits(bits: &[u8]) -> Vec<u8> {
    bits.chunks(2).map(|b| b[0] << 1 | b[1]).collect()
}

fn push(v: &mut Vec<u8>, x: u32, n: usize) {
    v.extend((0..n).rev().map(|k| (x >> k & 1) as u8));
}

/// The SYNC PDU's 60 bits.
pub fn sync_bits(s: &Sync) -> Vec<u8> {
    let mut v = Vec::new();
    for (x, n) in [(1, 4), (s.colour as u32, 6), (s.time.slot as u32 - 1, 2), (s.time.frame as u32, 5), (s.time.multiframe as u32, 6), (0, 8), (s.mcc as u32, 10), (s.mnc as u32, 14), (0, 5)] {
        push(&mut v, x, n);
    }
    v
}

/// The SYSINFO PDU's 124 bits.
pub fn sysinfo_bits(s: &Sysinfo) -> Vec<u8> {
    let mut v = Vec::new();
    for (x, n) in [(0b1000, 4), (s.main_carrier as u32, 12), (s.band as u32, 4), (s.offset as u32, 2), (0, 4), (s.secondary as u32, 2), (0, 32), (0, 22), (s.location_area as u32, 14), (s.subscriber_class as u32, 16), (s.services as u32, 12)] {
        push(&mut v, x, n);
    }
    v
}

/// What a slot carries.
pub enum Slot<'a> {
    /// SYNC, and a half slot's 124 bits.
    Sync(Sync, &'a [u8]),
    /// A full slot's 268 bits.
    Full(&'a [u8]),
    /// Two half slots' 124 bits each.
    Halves(&'a [u8], &'a [u8]),
    /// Two speech frames.
    Speech(&'a [Frame; 2]),
}

/// A slot's 255 dibits, its blocks scrambled with `seed` and its AACH saying `access_assign`.
pub fn burst(slot: &Slot, access_assign: u16, seed: u32) -> Vec<u8> {
    let aach = dibits(&fec::aach_encode(access_assign, seed));
    let mut d: Vec<u8> = vec![0, 3, 1, 2, 2, 1, 0];
    let half = |b: &[u8]| dibits(&fec::encode(&SCH_HD, b, seed));
    let (b1, training, b2): (Vec<u8>, &[u8], Vec<u8>) = match slot {
        Slot::Sync(s, b) => {
            d.extend([3; 4].iter().chain(&[0; 32]).chain(&[3; 4]));
            d.extend(dibits(&fec::encode(&BSCH, &sync_bits(s), fec::BSCH_SEED)));
            d.extend(STS);
            d.extend(&aach);
            d.extend(half(b));
            d.extend([0, 1, 3, 2, 2, 1]);
            return d;
        }
        Slot::Full(b) => {
            let all = dibits(&fec::encode(&SCH_F, b, seed));
            (all[..108].to_vec(), &NTS1, all[108..].to_vec())
        }
        Slot::Halves(a, b) => (half(a), &NTS2, half(b)),
        Slot::Speech(f) => {
            let all = dibits(&speech::encode_full(f, seed));
            (all[..108].to_vec(), &NTS1, all[108..].to_vec())
        }
    };
    d.extend(b1);
    d.extend(&aach[..7]);
    d.extend(training);
    d.extend(&aach[7..]);
    d.extend(b2);
    d.extend([0, 1, 3, 2, 2, 1]);
    debug_assert_eq!(d.len(), SLOT_SYMBOLS);
    d
}

/// The cell [`site_downlink`] is of.
pub const CELL: Sync = Sync { mcc: 310, mnc: 42, colour: 17, time: Time { slot: 1, frame: 1, multiframe: 1 } };
pub const INFO: Sysinfo = Sysinfo { main_carrier: 2342, band: 8, offset: 3, secondary: 0, location_area: 401, subscriber_class: 0xffff, services: 0x5 };

/// D-SETUP of call 291 to group 10091 with a channel on slot 2, in a half slot.
fn setup() -> Vec<u8> {
    setup_of(291, 10_091, 2)
}

pub fn setup_of(id: u32, group: u32, slot: u32) -> Vec<u8> {
    setup_under(id, group, slot, None, true)
}

/// D-SETUP of call `id` to `to` (a group, or a radio) with a channel on slot `slot`, naming usage marker `marker`.
fn setup_under(id: u32, to: u32, slot: u32, marker: Option<u32>, group: bool) -> Vec<u8> {
    let mut v = Vec::new();
    // (16 octets with the marker, else 15; the address is an SSI, with it or alone.)
    for (x, n) in [(0, 2), (1, 1), (0, 1), (0, 2), (0, 1), (15 + marker.is_some() as u32, 6), (if marker.is_some() { 6 } else { 1 }, 3), (to, 24)] {
        push(&mut v, x, n);
    }
    if let Some(m) = marker {
        push(&mut v, m, 6);
    }
    for (x, n) in [(0, 2), (1, 1), (0, 2), (1 << (4 - slot), 4), (3, 2), (0, 2), (2342, 12), (0, 1), (1, 2)] {
        push(&mut v, x, n);
    }
    // (Basic service: speech, clear, point to multipoint or point to point.)
    for (x, n) in [(2, 4), (2, 3), (7, 5), (id, 14), (5, 4), (0, 2), ((group as u32) << 2, 8), (3, 2), (0, 1), (3, 4), (0, 1)] {
        push(&mut v, x, n);
    }
    v.push(1);
    v.resize(124, 0);
    v
}

/// `n` slots of a cell's main carrier: a SYNC burst on frame 18's slot 1, and D-SETUP in the first half of every other.
pub fn site_downlink(n: u64) -> Vec<u8> {
    let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
    let (info, call) = (sysinfo_bits(&INFO), setup());
    let null = { let mut v = Vec::new(); for (x, n) in [(0, 2), (1, 1), (0, 4), (2, 6), (0, 3)] { push(&mut v, x, n); } v.push(1); v.resize(124, 0); v };
    // (From frame 18 of a multiframe.)
    (0..n)
        .flat_map(|k| {
            let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
            let slot = if time.frame == 18 && time.slot == 1 { Slot::Sync(Sync { time, ..CELL }, &info) } else { Slot::Halves(&call, &null) };
            burst(&slot, 9 << 6 | 9, seed)
        })
        .collect()
}

/// π/4-DQPSK at `rate` (RRC α 0.35), `offset_hz` off centre, with Gaussian noise of `sigma` a component.
pub fn modulate(dibits: &[u8], rate: f64, offset_hz: f64, sigma: f32) -> Vec<Complex32> {
    use std::f64::consts::PI;
    let sps = rate / super::BAUD;
    let mut ph = 0.0f64;
    let points: Vec<Complex32> = dibits
        .iter()
        .map(|&d| {
            ph += [PI / 4.0, 3.0 * PI / 4.0, -PI / 4.0, -3.0 * PI / 4.0][d as usize];
            Complex32::new(ph.cos() as f32, ph.sin() as f32)
        })
        .collect();
    let mut x = 0x1234_5678_9abc_def1u64;
    let mut uniform = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..(dibits.len() as f64 * sps) as usize)
        .map(|n| {
            let t = n as f64 / sps;
            let k = t.floor() as i64;
            let s: Complex32 = (k - 7..=k + 8).filter_map(|j| points.get(usize::try_from(j).ok()?).map(|p| p * rrc(t - j as f64, 0.35) as f32)).sum();
            let (r, a) = ((-2.0 * (1.0 - uniform()).ln()).sqrt(), 2.0 * PI * uniform());
            let noise = Complex32::new((r * a.cos()) as f32, (r * a.sin()) as f32) * sigma;
            s * Complex32::from_polar(1.0, (2.0 * PI * offset_hz * n as f64 / rate % (2.0 * PI)) as f32) + noise
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::cell::{Carrier, Event};
    use super::super::cmce::{CallKind, Pdu};
    use super::*;


    fn downlink(n: u64) -> Vec<u8> {
        site_downlink(n)
    }

    fn receive(iq: &[Complex32], rate: f64) -> (Carrier, Vec<Event>) {
        let (mut c, mut out) = (Carrier::new(rate), Vec::new());
        for chunk in iq.chunks((rate * 0.005) as usize) {
            c.push(chunk, &mut out);
        }
        (c, out)
    }

    #[test]
    fn a_downlink_is_received() {
        // (Offsets to where the carrier estimate needs the sync's help, and rates heads come out at.)
        for (rate, offset) in [(75_000.0, 0.0), (75_000.0, 700.0), (75_000.0, -2100.0), (62_500.0, 1500.0), (72_000.0, 3000.0)] {
            let iq = modulate(&downlink(220), rate, offset, 0.1);
            let (c, ev) = receive(&iq, rate);
            let id = c.cell.identity().unwrap_or_else(|| panic!("{rate} {offset}: no cell; {} slots, {:?}", c.downlink.framer.good, c.cell.counts));
            assert_eq!((id.mcc, id.mnc, id.colour), (310, 42, 17));
            assert_eq!(c.cell.sysinfo(), Some(INFO));
            let calls: Vec<_> = ev.iter().filter_map(|e| match e { Event::Signalling { sdu, pdu: Some(Pdu::Call(call)), .. } => Some((sdu, call)), _ => None }).collect();
            // Two multiframes from the second SYNC (the first may go to acquisition).
            assert!(calls.len() > 100, "{rate} {offset}: {} calls, {:?}", calls.len(), c.cell.counts);
            let (sdu, call) = calls[0];
            assert_eq!((sdu.to.ssi, call.kind, call.id), (Some(10_091), CallKind::Setup, Some(291)));
            assert_eq!(sdu.allocation.unwrap().hz(&INFO), Some(858_562_500.0));
            assert_eq!(c.cell.counts.bsch_bad, 0);
            let got = c.offset_hz().unwrap() as f64;
            assert!((got - offset).abs() < 100.0, "{rate}: {offset} read as {got}");
        }
    }

    /// A clean downlink is all decoded air and no time without sync; a stretch of noise in it is
    /// air not decoded and, past the slots the framer holds the grid through, time without sync.
    #[test]
    fn air_and_sync_loss_are_counted() {
        let rate = 75_000.0;
        let slots = 420u64;
        let (c, _) = receive(&modulate(&downlink(slots), rate, 0.0, 0.1), rate);
        let air = c.cell.counts.air_sym;
        // (Acquisition takes the first SYNC's multiframe.)
        assert!(air >= (slots - 80) * 255 && air <= slots * 255, "{air} of {}", slots * 255);
        assert_eq!(c.sync_loss_symbols(), 0);

        // 100 slots of noise in the middle.
        let mut iq = modulate(&downlink(slots), rate, 0.0, 0.1);
        let per_slot = rate * 255.0 / super::super::BAUD;
        let (from, to) = ((200.0 * per_slot) as usize, (300.0 * per_slot) as usize);
        let mut x = 7u32;
        for v in &mut iq[from..to] {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let a = (x >> 8) as f32 / (1u32 << 24) as f32 * std::f32::consts::TAU;
            *v = Complex32::from_polar(0.3, a);
        }
        let (c, _) = receive(&iq, rate);
        let lost = c.sync_loss_symbols();
        // About the 100 slots, less what the framer took back on relocking.
        assert!(lost >= 80 * 255 && lost <= 110 * 255, "{lost} symbols ({} slots)", lost / 255);
        let gone = air - c.cell.counts.air_sym;
        assert!(gone >= 90 * 255, "{gone}");
    }

    /// A SYSINFO read once that isn't the cell's (a block garbled past its CRC, as on a weak site:
    /// "main carrier 143.3938 MHz") changes nothing; one read twice running is the cell's new one.
    #[test]
    fn a_sysinfo_read_once_is_not_believed() {
        let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
        let bad = Sysinfo { main_carrier: 1234, band: 1, ..INFO };
        let new = Sysinfo { main_carrier: 2380, ..INFO };
        let null = { let mut v = Vec::new(); for (x, n) in [(0, 2), (1, 1), (0, 4), (2, 6), (0, 3)] { push(&mut v, x, n); } v.push(1); v.resize(124, 0); v };
        // Each multiframe's SYNC carries one SYSINFO, in turn these.
        let said = [INFO, INFO, INFO, bad, INFO, INFO, new, new, new];
        let bits: Vec<Vec<u8>> = said.iter().map(sysinfo_bits).collect();
        let d: Vec<u8> = (0..72 * said.len() as u64 + 8)
            .flat_map(|k| {
                let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                let slot = if time.frame == 18 && time.slot == 1 { Slot::Sync(Sync { time, ..CELL }, &bits[(k / 72) as usize % said.len()]) } else { Slot::Halves(&null, &null) };
                burst(&slot, 9 << 6 | 9, seed)
            })
            .collect();
        let rate = 75_000.0;
        let (c, ev) = receive(&modulate(&d, rate, 0.0, 0.1), rate);
        let told: Vec<_> = ev.iter().filter_map(|e| match e { Event::Sysinfo(s) => Some(*s), _ => None }).collect();
        assert_eq!(told, [INFO, new]);
        assert_eq!(c.cell.sysinfo(), Some(new));
    }

    /// A SYNC read once that names another cell (garbled past its CRC: "MCC 666 MNC 7859" on a
    /// weak site) changes nothing, the cell's SYSINFO kept; another cell read twice running is the cell.
    #[test]
    fn a_cell_read_once_is_not_believed() {
        let bad = Sync { mcc: 666, mnc: 7859, ..CELL };
        let new = Sync { mnc: 43, ..CELL };
        let null = { let mut v = Vec::new(); for (x, n) in [(0, 2), (1, 1), (0, 4), (2, 6), (0, 3)] { push(&mut v, x, n); } v.push(1); v.resize(124, 0); v };
        let info = sysinfo_bits(&INFO);
        // Each multiframe's SYNC names, in turn, these.
        let said = [CELL, CELL, CELL, bad, CELL, CELL, new, new, new];
        let d: Vec<u8> = (0..72 * said.len() as u64 + 8)
            .flat_map(|k| {
                let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                let cell = said[(k / 72) as usize % said.len()];
                let slot = if time.frame == 18 && time.slot == 1 { Slot::Sync(Sync { time, ..cell }, &info) } else { Slot::Halves(&null, &null) };
                burst(&slot, 9 << 6 | 9, fec::seed(cell.mcc, cell.mnc, cell.colour))
            })
            .collect();
        let rate = 75_000.0;
        let (c, ev) = receive(&modulate(&d, rate, 0.0, 0.1), rate);
        let cells: Vec<_> = ev.iter().filter_map(|e| match e { Event::Cell(s) => Some((s.mcc, s.mnc)), _ => None }).collect();
        assert_eq!(cells, [(310, 42), (310, 43)]);
        let id = c.cell.identity().unwrap();
        assert_eq!((id.mcc, id.mnc), (310, 43));
        // The cell's SYSINFO wasn't dropped by the garbled one: told once, and again for the new cell.
        assert_eq!(ev.iter().filter(|e| matches!(e, Event::Sysinfo(_))).count(), 2);
    }

    /// The same through the engine: one call, followed, not recorded for want of a decoder; the site named.
    #[test]
    fn the_engine_follows_its_calls() {
        use crate::trunk::{calls::NotRecorded, Engine, EngineConfig, Event as Ev, Protocol, SiteConfig, SourceConfig, SystemConfig, Voice};
        let rate = 288_000.0;
        let iq = modulate(&downlink(420), rate, 0.0, 0.1);
        let cfg = EngineConfig {
            sources: vec![SourceConfig { center_hz: 858_562_500.0, rate_hz: rate, guard_hz: 10_000.0, ..Default::default() }],
            systems: vec![SystemConfig::trunked("metro", vec![SiteConfig { control_channels: vec![858_562_500.0], protocol: Protocol::Tetra, ..Default::default() }])],
            ..Default::default()
        };
        let e = Engine::new(cfg).unwrap();
        for c in iq.chunks(4096) {
            e.push_iq(0, c);
        }
        e.finish();
        let ev = e.drain_events();
        let starts: Vec<_> = ev.iter().filter_map(|x| match x { Ev::CallStart(c) => Some(c.clone()), _ => None }).collect();
        assert_eq!(starts.len(), 1, "{starts:?}");
        let c = &starts[0];
        assert_eq!((c.talkgroup, c.freq_hz, c.voice, c.recording, c.reason), (10_091, 858_562_500, Voice::Tetra { slot: 1 }, false, Some(NotRecorded::NoDecoder)));
        // By the air's clock: told of from its start to the end of the signal (5.95 s).
        let last = ev.iter().filter_map(|x| match x { Ev::CallUpdate(c) | Ev::CallEnd(c) => Some(c.last_update_s), _ => None }).fold(0.0, f64::max);
        assert!(c.start_s < 1.5 && last > 4.5 && last < 6.0, "{} {last}", c.start_s);
    }

    /// Three calls at once, on slots 2, 3 and 4 of the carrier the control channel is on: each
    /// recorded, its own frames in its own recording, whatever slot it's on.
    #[test]
    fn the_engine_records_calls_on_every_slot() {
        use crate::trunk::taps::{Tap, TapData, TapSet};
        use crate::trunk::{Engine, EngineConfig, Event as Ev, Protocol, SiteConfig, SourceConfig, SystemConfig, Voice};
        let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
        let info = sysinfo_bits(&INFO);
        let mut x = 17u64;
        let mut random = || -> Frame { std::array::from_fn(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 20 & 1) as u8 }) };
        let talk: Vec<[Frame; 2]> = (0..3).map(|_| [random(), random()]).collect();
        let setups: Vec<Vec<u8>> = (0..3).map(|k| setup_of(301 + k, 2001 + k, 2 + k)).collect();
        // (From frame 18 of a multiframe.) Control on slot 1, setting the calls up over and over;
        // frame 18 signalling on every slot.
        let d: Vec<u8> = (0..560u64)
            .flat_map(|k| {
                let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                let n = (time.frame as usize) % 3;
                let control = 9u16 << 6 | 9;
                match (time.slot, time.frame) {
                    (1, 18) => burst(&Slot::Sync(Sync { time, ..CELL }, &info), control, seed),
                    (1, _) | (_, 18) => burst(&Slot::Halves(&setups[n], &setups[(n + 1) % 3]), control, seed),
                    (s, _) => burst(&Slot::Speech(&talk[s as usize - 2]), 3 << 12 | (15 + s as u16) << 6 | 9, seed),
                }
            })
            .collect();
        let rate = 288_000.0;
        let iq = modulate(&d, rate, 300.0, 0.1);
        let cfg = || EngineConfig {
            sources: vec![SourceConfig { center_hz: 858_562_500.0, rate_hz: rate, guard_hz: 10_000.0, ..Default::default() }],
            systems: vec![SystemConfig::trunked("metro", vec![SiteConfig { control_channels: vec![858_562_500.0], protocol: Protocol::Tetra, ..Default::default() }])],
            codecs: made_up(),
            ..Default::default()
        };
        let e = Engine::new(cfg()).unwrap();
        // Each call's frames by the voice.frames tap.
        e.set_taps(0, TapSet::of([Tap::VoiceFrames]));
        for c in iq.chunks(4096) {
            e.push_iq(0, c);
        }
        e.finish();
        let ev = e.drain_events();
        let done: Vec<_> = ev.iter().filter_map(|x| match x { Ev::Concluded(k) => Some(k), _ => None }).collect();
        let frames_of = |id: u32, slot: u8| -> Vec<Vec<u8>> {
            ev.iter()
                .filter_map(|x| match x { Ev::Tap { chunk, .. } if chunk.tap == Tap::VoiceFrames && chunk.call_id == Some(id) => Some(chunk), _ => None })
                .inspect(|c| assert_eq!((c.slot, c.voice_mode.map(|m| m.name())), (slot, Some("tetra"))))
                .flat_map(|c| match &c.data { TapData::Frames { codec: crate::trunk::frames::Codec::Acelp, frames } => frames.clone(), d => panic!("{d:?}") })
                .collect()
        };
        assert_eq!(done.len(), 3, "{:?}", done.iter().map(|k| (k.call.talkgroup, k.audio.len())).collect::<Vec<_>>());
        for k in &done {
            let slot = match k.call.voice { Voice::Tetra { slot } => slot, v => panic!("{v:?}") };
            assert_eq!(k.call.talkgroup, 2000 + slot as u32);
            assert_eq!(k.call.freq_hz, 858_562_500);
            // 560 slots are 7.9 s; less the start, and each frame 18.
            let secs = k.audio.len() as f64 / 8000.0;
            assert!(secs > 5.5 && secs < 8.0, "{secs}");
            let frames = frames_of(k.call.id, slot);
            assert_eq!(frames.len() * 240, k.audio.len());
            let want = &talk[slot as usize - 1];
            assert!(frames.iter().all(|f| want.iter().any(|w| w[..] == f[..w.len()])), "slot {slot}: another's frames");
        }
        // What the node health report is made of: the carrier's air, traffic slots too, all
        // decoded; no time without sync; its phase error; the calls' ACELP frames.
        #[derive(Default)]
        struct Collect(Vec<(String, f64)>);
        impl crate::metrics::Sink for Collect {
            fn counter(&mut self, name: &str, total: u64) {
                self.0.push((name.to_string(), total as f64));
            }
            fn gauge(&mut self, name: &str, value: f64) {
                self.0.push((name.to_string(), value));
            }
        }
        let mut c = Collect::default();
        e.report(&[Some("src".to_string())], &mut c);
        let get = |n: &str| c.0.iter().find(|(k, _)| k.ends_with(n)).map(|(_, v)| *v);
        let air = get("/cc/airSym").expect("airSym");
        assert!(air >= 480.0 * 255.0 && air <= 560.0 * 255.0, "{air} of {}", 560 * 255);
        assert_eq!(get("/cc/syncLossSym"), Some(0.0));
        let phase = get("/cc/phaseErr").expect("phaseErr");
        assert!(phase < 10.0, "{phase}°");
        assert!(get("/voice/acelp/frames").is_some_and(|n| n > 500.0), "{:?}", c.0);
        assert_eq!(e.status().sites[0].symbol_rate, Some(18_000));
    }

    /// Made-up codec tables, as found.
    fn made_up() -> crate::trunk::CodecTables {
        let codecs = crate::trunk::CodecTables::default();
        codecs.set_acelp(Some(super::super::acelp::tests::made_up()));
        codecs
    }

    /// Slot 2's speech that never came is counted with the frame after it, frame 18 (control) left out:
    /// what is heard or stood in for, and what is lost, are all that was sent.
    #[test]
    fn a_fades_lost_frames_are_counted() {
        use super::super::voice::{Heard, Voice};
        let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
        let (info, call) = (sysinfo_bits(&INFO), setup());
        let mut x = 23u64;
        let talk: [Frame; 2] = std::array::from_fn(|_| std::array::from_fn(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 20 & 1) as u8 }));
        let d: Vec<u8> = (0..288u64)
            .flat_map(|k| {
                let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                match (time.slot, time.frame) {
                    (1, 18) => burst(&Slot::Sync(Sync { time, ..CELL }, &info), 9 << 6 | 9, seed),
                    (2, f) if f != 18 => burst(&Slot::Speech(&talk), 3 << 12 | 17 << 6 | 9, seed),
                    _ => burst(&Slot::Halves(&call, &call), 9 << 6 | 9, seed),
                }
            })
            .collect();
        let rate = 75_000.0;
        let sent = modulate(&d, rate, 0.0, 0.1);
        let through = |faded: std::ops::Range<f64>| {
            let mut iq = sent.clone();
            iq[(faded.start * rate) as usize..(faded.end * rate) as usize].fill(Default::default());
            let mut v = Voice::new(rate, 0.0, made_up().acelp());
            let mut out = Vec::new();
            for c in iq.chunks(4096) {
                v.push(c, &mut out);
            }
            crate::trunk::frames::heard_and_lost(out.iter().filter_map(|h| if let Heard::Audio(1, _, f) = h { Some(f) } else { None }))
        };
        let clean = through(0.0..0.0);
        assert!(clean.0 > 100 && clean.1 == 0, "{clean:?}");
        // (Frame 18 is at 2.04 s and 3.06 s.)
        for faded in [1.5..1.9, 1.75..2.35] {
            let (heard, lost) = through(faded.clone());
            assert!(lost > 0 && heard + lost == clean.0, "{faded:?}: {heard} heard, {lost} lost of {}", clean.0);
        }
    }

    /// Conversation mode off: a slot's talk ends when its AACH stops carrying its usage marker (the
    /// slot given back to signalling), as a terminator ends one; the other slots' talk goes on.
    #[test]
    fn a_slots_talk_ends_with_its_usage_marker() {
        use crate::trunk::{CallEnd, Engine, EngineConfig, Event as Ev, Protocol, SiteConfig, SourceConfig, SystemConfig, Voice};
        let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
        let info = sysinfo_bits(&INFO);
        let mut x = 23u64;
        let mut random = || -> Frame { std::array::from_fn(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 20 & 1) as u8 }) };
        let talk: Vec<[Frame; 2]> = (0..2).map(|_| [random(), random()]).collect();
        let setups: Vec<Vec<u8>> = (0..2).map(|k| setup_of(301 + k, 2001 + k, 2 + k)).collect();
        // Slot 2 talks for the first half, slot 3 throughout.
        let d: Vec<u8> = (0..560u64)
            .flat_map(|k| {
                let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                let control = 9u16 << 6 | 9;
                match (time.slot, time.frame) {
                    (1, 18) => burst(&Slot::Sync(Sync { time, ..CELL }, &info), control, seed),
                    (2, f) if f != 18 && k < 280 => burst(&Slot::Speech(&talk[0]), 3 << 12 | 17 << 6 | 9, seed),
                    (3, f) if f != 18 => burst(&Slot::Speech(&talk[1]), 3 << 12 | 18 << 6 | 9, seed),
                    _ => burst(&Slot::Halves(&setups[0], &setups[1]), control, seed),
                }
            })
            .collect();
        let rate = 288_000.0;
        let iq = modulate(&d, rate, 0.0, 0.1);
        let mut sys = SystemConfig::trunked("metro", vec![SiteConfig { control_channels: vec![858_562_500.0], protocol: Protocol::Tetra, ..Default::default() }]);
        sys.calls.conversation = false;
        let e = Engine::new(EngineConfig {
            sources: vec![SourceConfig { center_hz: 858_562_500.0, rate_hz: rate, guard_hz: 10_000.0, ..Default::default() }],
            systems: vec![sys],
            codecs: made_up(),
            ..Default::default()
        })
        .unwrap();
        for c in iq.chunks(4096) {
            e.push_iq(0, c);
        }
        e.finish();
        let done: Vec<_> = e.drain_events().into_iter().filter_map(|x| match x { Ev::Concluded(k) => Some((k.call.voice, k.record.end_reason, k.audio.len() as f64 / 8000.0)), _ => None }).collect();
        let of = |slot| done.iter().filter(|d| d.0 == Voice::Tetra { slot }).map(|d| (d.1, d.2)).collect::<Vec<_>>();
        let (first, second) = (of(1), of(2));
        assert!(first.len() == 1 && first[0].0 == Some(CallEnd::Terminator) && first[0].1 < 4.5, "{done:?}");
        assert!(second.len() == 1 && second[0].0 != Some(CallEnd::Terminator) && second[0].1 > 5.5, "{done:?}");
    }

    /// What a cell's slots carry, slot by slot of the air: what its control slot says (None: nothing), and
    /// what slot 2 carries (a talk of [`two_calls`], under a usage marker; None: signalling).
    type Script<'a> = &'a dyn Fn(u64) -> (Option<Vec<u8>>, Option<(usize, u16)>);

    /// The calls saved of `n` slots of `script`: talkgroup (or radio), between two radios, why it ended,
    /// and how many of its frames are the first talk's and the second's.
    fn two_calls(n: u64, script: Script, set: fn(&mut crate::trunk::SystemConfig)) -> Vec<(u32, bool, Option<crate::trunk::CallEnd>, usize, usize)> {
        use crate::trunk::{Engine, EngineConfig, Event as Ev, Protocol, SiteConfig, SourceConfig, SystemConfig};
        let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
        let info = sysinfo_bits(&INFO);
        let mut x = 23u64;
        let mut random = || -> Frame { std::array::from_fn(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 20 & 1) as u8 }) };
        let talk: [[Frame; 2]; 2] = std::array::from_fn(|_| [random(), random()]);
        let null = { let mut v = Vec::new(); for (x, n) in [(0, 2), (1, 1), (0, 4), (2, 6), (0, 3)] { push(&mut v, x, n); } v.push(1); v.resize(124, 0); v };
        let d: Vec<u8> = (0..n)
            .flat_map(|k| {
                let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                let control = 9u16 << 6 | 9;
                let (said, talking) = script(k);
                match (time.slot, time.frame, talking) {
                    (1, 18, _) => burst(&Slot::Sync(Sync { time, ..CELL }, &info), control, seed),
                    (2, f, Some((who, marker))) if f != 18 => burst(&Slot::Speech(&talk[who]), 3 << 12 | marker << 6 | 9, seed),
                    (1, ..) => burst(&Slot::Halves(said.as_ref().unwrap_or(&null), &null), control, seed),
                    _ => burst(&Slot::Halves(&null, &null), control, seed),
                }
            })
            .collect();
        let rate = 72_000.0;
        let iq = modulate(&d, rate, 0.0, 0.1);
        let mut sys = SystemConfig::trunked("metro", vec![SiteConfig { control_channels: vec![858_562_500.0], protocol: Protocol::Tetra, ..Default::default() }]);
        sys.keep_frames = true;
        set(&mut sys);
        let e = Engine::new(EngineConfig {
            sources: vec![SourceConfig { center_hz: 858_562_500.0, rate_hz: rate, guard_hz: 10_000.0, ..Default::default() }],
            systems: vec![sys],
            codecs: made_up(),
            ..Default::default()
        })
        .unwrap();
        for c in iq.chunks(1024) {
            e.push_iq(0, c);
        }
        e.finish();
        e.drain_events()
            .into_iter()
            .filter_map(|x| match x { Ev::Concluded(k) => Some(k), _ => None })
            .map(|k| {
                let frames = k.frames.as_ref().expect("frames kept");
                let of = |t: &[Frame; 2]| frames.iter().filter(|f| t.iter().any(|w| w[..] == f.frame.bits[..])).count();
                (k.call.talkgroup, k.call.unit_to_unit, k.record.end_reason, of(&talk[0]), of(&talk[1]))
            })
            .collect()
    }

    /// Issue 540: a group's call on slot 2 whose release isn't heard, then a private call on the slot, under
    /// another usage marker. None of the private call is saved as the group's: however it was set up
    /// (its D-SETUP heard, or nothing), and whether or not private calls are recorded.
    #[test]
    fn a_slot_given_to_another_call_ends_the_one_it_had() {
        use crate::trunk::CallEnd::Reassigned;
        // The group talks to slot 400, and 40 slots (0.6 s) later the private call does.
        let heard: Script = &|k| match k {
            0..400 => (Some(setup_under(301, 2001, 2, Some(17), true)), Some((0, 17))),
            400..440 => (None, None),
            _ => (Some(setup_under(302, 5003, 2, Some(18), false)), Some((1, 18))),
        };
        let unheard: Script = &|k| if k < 440 { heard(k) } else { (None, Some((1, 18))) };
        // (The slot straight from one call to the other, nothing between.)
        let at_once: Script = &|k| if k < 400 { heard(k) } else { (None, Some((1, 18))) };
        for (what, script, uu) in [("set up, recorded", heard, true), ("set up, not recorded", heard, false), ("not heard set up", unheard, true), ("not heard set up, nothing between", at_once, true)] {
            let calls = two_calls(800, script, if uu { |_| {} } else { |s| s.calls.record_unit_to_unit = false });
            let (group, private): (Vec<_>, Vec<_>) = calls.iter().partition(|c| !c.1);
            assert!(matches!(group[..], [&(2001, _, Some(Reassigned), own, 0)] if own > 150), "{what}: {calls:?}");
            assert_eq!(private.len(), (what == "set up, recorded") as usize, "{what}: {calls:?}");
            assert!(private.iter().all(|c| c.0 == 5003 && c.3 == 0 && c.4 > 130), "{what}: {calls:?}");
        }
    }

    /// The other way round, a group's call after a private one, and set up late: each has its own voice and no other's.
    #[test]
    fn a_slots_next_call_has_none_of_the_last() {
        // The group's D-SETUP comes 20 slots after it began to talk.
        let calls = two_calls(800, &|k| match k {
            0..400 => (Some(setup_under(302, 5003, 2, Some(18), false)), Some((0, 18))),
            400..420 => (None, Some((1, 17))),
            _ => (Some(setup_under(301, 2001, 2, Some(17), true)), Some((1, 17))),
        }, |_| {});
        assert!(matches!(calls[..], [(5003, true, _, a, 0), (2001, false, _, 0, b)] if a > 150 && b > 150), "{calls:?}");
    }

    /// Its usage marker gone between transmissions and back is the same call still; so is a call whose
    /// marker its site changes, and one whose D-SETUP names none, whatever its voice is under.
    #[test]
    fn a_call_keeps_its_voice_under_its_own_marker() {
        let pauses: Script = &|k| (Some(setup_under(301, 2001, 2, Some(17), true)), (k / 100 % 2 == 0).then_some((k as usize / 200 % 2, 17)));
        let changed: Script = &|k| (Some(setup_under(301, 2001, 2, Some(if k < 390 { 17 } else { 21 }), true)), Some(if k < 400 { (0, 17) } else { (1, 21) }));
        let unnamed: Script = &|k| (Some(setup_of(301, 2001, 2)), Some(if k < 400 { (0, 17) } else { (1, 21) }));
        for (what, script, least) in [("pauses", pauses, 50), ("changed", changed, 150), ("unnamed", unnamed, 150)] {
            let calls = two_calls(800, script, |_| {});
            assert!(matches!(calls[..], [(2001, false, _, a, b)] if a > least && b > least), "{what}: {calls:?}");
        }
    }

    /// Conversation mode off: each transmission a call of its own, and still none of another call's voice.
    #[test]
    fn transmissions_apart_have_no_other_calls_voice() {
        let calls = two_calls(1000, &|k| match k {
            0..200 | 300..500 => (Some(setup_under(301, 2001, 2, Some(17), true)), Some((0, 17))),
            200..300 => (Some(setup_under(301, 2001, 2, Some(17), true)), None),
            500..600 => (None, None),
            _ => (None, Some((1, 18))),
        }, |s| s.calls.conversation = false);
        assert!(calls.len() == 2 && calls.iter().all(|c| c.0 == 2001 && c.3 > 50 && c.4 == 0), "{calls:?}");
    }

    /// A call on a carrier no source covers says so, as any system's does.
    #[test]
    fn a_call_out_of_reach_says_so() {
        use crate::trunk::{calls::NotRecorded, Engine, EngineConfig, Event as Ev, Protocol, SiteConfig, SourceConfig, SystemConfig};
        // The source is 1 MHz below the channel the cell says the call is on (858.5625 MHz).
        let rate = 288_000.0;
        let iq = modulate(&downlink(300), rate, 0.0, 0.1);
        let e = Engine::new(EngineConfig {
            sources: vec![SourceConfig { center_hz: 857_562_500.0, rate_hz: rate, guard_hz: 10_000.0, ..Default::default() }],
            systems: vec![SystemConfig::trunked("metro", vec![SiteConfig { control_channels: vec![857_562_500.0], protocol: Protocol::Tetra, ..Default::default() }])],
            codecs: made_up(),
            ..Default::default()
        })
        .unwrap();
        for c in iq.chunks(4096) {
            e.push_iq(0, c);
        }
        e.finish();
        let why: Vec<_> = e.drain_events().into_iter().filter_map(|x| match x { Ev::CallStart(c) => Some((c.freq_hz, c.reason)), _ => None }).collect();
        assert_eq!(why, [(858_562_500, Some(NotRecorded::NoSource))]);
    }

    /// What [`on_another_carrier`] saw: the carriers tuned, the warnings, where it ended up,
    /// where control was said to be unreceived, and the calls' groups.
    type Followed = (Vec<u64>, Vec<String>, Option<u64>, Option<u64>, Vec<u32>);

    /// A cell's other carrier, tuned as its control channel ([`INFO`]: that's on 858.5625 MHz): what
    /// the site tunes, the warnings, where it ends up, and where control is said to be unreceived.
    fn on_another_carrier(main_on_air: bool, center_hz: f64, seconds: f64) -> Followed {
        use crate::trunk::{Engine, EngineConfig, Event as Ev, NoteLevel, Protocol, SiteConfig, SourceConfig, SystemConfig};
        let (rate, other) = (1_152_000.0, 858_062_500.0);
        let n = (seconds / (0.085 / 6.0)) as u64;
        let seed = fec::seed(CELL.mcc, CELL.mnc, CELL.colour);
        let info = sysinfo_bits(&INFO);
        // Its broadcasts and no calls.
        let idle: Vec<u8> = {
            let mut null = vec![];
            for (x, n) in [(0, 2), (1, 1), (0, 4), (2, 6), (0, 3)] { push(&mut null, x, n); }
            null.push(1);
            null.resize(124, 0);
            (0..n)
                .flat_map(|k| {
                    let time = Time { slot: 1, frame: 18, multiframe: 60 }.after(k);
                    burst(&if time.frame == 18 && time.slot == 1 { Slot::Sync(Sync { time, ..CELL }, &info) } else { Slot::Halves(&null, &null) }, 9 << 6 | 9, seed)
                })
                .collect()
        };
        let mut iq = modulate(&idle, rate, other - center_hz, 0.05);
        if main_on_air {
            for (a, b) in iq.iter_mut().zip(modulate(&downlink(n), rate, 858_562_500.0 - center_hz, 0.05)) {
                *a = (*a + b) * 0.5;
            }
        }
        let e = Engine::new(EngineConfig {
            sources: vec![SourceConfig { center_hz, rate_hz: rate, guard_hz: 10_000.0, ..Default::default() }],
            systems: vec![SystemConfig::trunked("metro", vec![SiteConfig { control_channels: vec![other], protocol: Protocol::Tetra, ..Default::default() }])],
            ..Default::default()
        })
        .unwrap();
        for c in iq.chunks(4096) {
            e.push_iq(0, c);
        }
        e.finish();
        let st = e.status().sites.remove(0);
        let ev = e.drain_events();
        (
            ev.iter().filter_map(|x| match x { Ev::ControlChannel { freq_hz, .. } => Some(*freq_hz), _ => None }).collect(),
            ev.iter().filter_map(|x| match x { Ev::Note { level: NoteLevel::Warning, text, .. } => Some(text.clone()), _ => None }).collect(),
            st.control_channel_hz,
            st.control_elsewhere_hz,
            ev.iter().filter_map(|x| match x { Ev::CallStart(c) => Some(c.talkgroup), _ => None }).collect(),
        )
    }

    /// Its control channel is in reach: the site goes there, and nothing is wrong.
    #[test]
    fn another_carrier_leads_to_the_control_channel() {
        let (tuned, warned, at, elsewhere, calls) = on_another_carrier(true, 858_312_500.0, 8.0);
        assert_eq!((tuned, warned, at, elsewhere), (vec![858_062_500, 858_562_500], vec![], Some(858_562_500), None));
        assert_eq!(calls, [10_091], "and its calls are followed");
    }

    /// It's in reach and silent: tried, back to the carrier that decodes, and told of once.
    #[test]
    fn a_control_channel_that_doesnt_decode_is_told_of() {
        let (tuned, warned, at, elsewhere, _) = on_another_carrier(false, 858_312_500.0, 14.0);
        assert_eq!((tuned, at, elsewhere), (vec![858_062_500, 858_562_500, 858_062_500], Some(858_062_500), Some(858_562_500)));
        assert!(warned.len() == 1 && warned[0].contains("858.5625 MHz, doesn't decode"), "{warned:?}");
    }

    /// No source covers it: told of once, and what decodes is kept.
    #[test]
    fn a_control_channel_out_of_reach_is_told_of() {
        let (tuned, warned, at, elsewhere, _) = on_another_carrier(false, 857_825_000.0, 5.0);
        assert_eq!((tuned, at, elsewhere), (vec![858_062_500], Some(858_062_500), Some(858_562_500)));
        assert!(warned.len() == 1 && warned[0].contains("which no source covers"), "{warned:?}");
    }

    #[test]
    fn noise_is_no_cell() {
        let iq = modulate(&[0; 1], 72_000.0, 0.0, 1.0).into_iter().cycle().take(72_000).collect::<Vec<_>>();
        let (c, ev) = receive(&iq, 72_000.0);
        assert!(ev.is_empty() && c.cell.identity().is_none());
        // And real noise, 10 s of it.
        let mut x = 99u64;
        let mut g = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0 };
        let iq: Vec<Complex32> = (0..720_000).map(|_| Complex32::new(g() + g() + g(), g() + g() + g())).collect();
        let (c, ev) = receive(&iq, 72_000.0);
        assert!(ev.is_empty() && c.downlink.framer.good < 5, "{ev:?} {}", c.downlink.framer.good);
    }
}

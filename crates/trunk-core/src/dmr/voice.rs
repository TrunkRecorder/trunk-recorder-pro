//! A DMR carrier's voice, both slots: decided symbols → bursts → per slot,
//! who is talking (link control), the cipher, and audio — the same outputs
//! as the P25 trackers, tagged with the slot, so a call can be recorded on
//! each slot independently.

use crate::trunk::Flags;
use super::alias::{self, Assembler};
use super::burst::{Burst, Framer};
use super::slot::{Channel, LcFrom, SlotEvent};
use crate::dsp::Symbol;
use crate::mbe::{self, Kind, FRAME_SAMPLES};
use crate::trunk::frames::{Codec, VoiceFrame, VoiceGaps};
use crate::trunk::taps::{AirFrame, Tap, TapPiece, TapSet};
use crate::trunk::voice::TrackerOut;

/// A voice burst carries 60 ms of one slot's speech.
pub const VOICE_BURST_S: f64 = 0.06;

struct Slot {
    dec: mbe::Decoder,
    talkgroup: Option<u32>,
    source: Option<u32>,
    group: bool,
    encrypted: bool,
    /// The transmission's privacy indicator header, once heard: algorithm, key, IV.
    privacy: Option<(u8, u8, [u8; 4])>,
    emergency: bool,
    /// The talker alias being put together, and when voice LC last named the talker for alias/GPS attribution.
    alias: Assembler,
    lc_s: f64,
    /// Voice heard since its last terminator.
    voiced: bool,
    /// The transmission's last voice burst: when, and which of its superframe's six by then (none: not known).
    gaps: VoiceGaps,
    pos: Option<u8>,
}

impl Slot {
    fn new(seed: u32) -> Self {
        Slot { dec: mbe::Decoder::new(mbe::lcg(seed), mbe::Sound::default()), talkgroup: None, source: None, group: true, encrypted: false, privacy: None, emergency: false, alias: Assembler::default(), lc_s: f64::NEG_INFINITY, voiced: false, gaps: VoiceGaps::default(), pos: None }
    }

    /// A voice burst at `t`, `pos` of its superframe as decoded: the voice frames before it that never arrived.
    /// Only a superframe's first burst is sure of its place (its sync says it; the others' are counted on from
    /// the last burst decoded, whatever was missed since): where that isn't when one was due, it is another
    /// transmission's, its start not heard.
    fn lost(&mut self, t: f64, pos: Option<u8>) -> u32 {
        let n = self.gaps.block(t, VOICE_BURST_S);
        let due = self.pos.map(|p| ((p as u32 + n + 1) % 6) as u8);
        self.pos = if pos == Some(0) { pos } else { due.or(pos) };
        if due.is_some() && due != self.pos { 0 } else { 3 * n }
    }
}

/// What one slot produced, at air time `t` (s).
pub struct Out {
    pub slot: u8,
    pub t: f64,
    pub out: TrackerOut,
}

pub struct DmrVoice {
    framer: Framer,
    pub chan: Channel,
    slots: [Slot; 2],
    bursts: Vec<Burst>,
    ev: Vec<(u8, SlotEvent)>,
    /// The taps on: [`Tap::VoiceAir`] is this decoder's.
    pub taps: TapSet,
    /// Voice codewords / those not synthesized as sent, over the carrier's life.
    pub frames: u64,
    pub bad_frames: u64,
}

impl DmrVoice {
    pub fn new(seed: u32) -> Self {
        DmrVoice {
            framer: Framer::new(),
            chan: Channel::default(),
            slots: [Slot::new(seed), Slot::new(seed ^ 0x5a5a_5a5a)],
            bursts: Vec::new(),
            ev: Vec::new(),
            taps: TapSet::NONE,
            frames: 0,
            bad_frames: 0,
        }
    }

    /// Its decoded voice as `sound` plays it.
    pub fn sounding(mut self, sound: mbe::Sound) -> Self {
        self.slots.iter_mut().for_each(|s| s.dec.set_sound(sound));
        self
    }

    /// With `taps` on.
    pub fn tapped(mut self, taps: TapSet) -> Self {
        self.taps = taps;
        self
    }

    /// The talkgroup (or, unit to unit, the radio) slot `slot` is talking to, once link control named it.
    pub fn talkgroup(&self, slot: u8) -> Option<u32> {
        self.slots[slot as usize & 1].talkgroup
    }
    /// Unit to unit rather than to a group.
    pub fn private(&self, slot: u8) -> bool {
        !self.slots[slot as usize & 1].group
    }
    pub fn color_code(&self, slot: u8) -> Option<u8> {
        self.chan.slots[slot as usize & 1].color_code
    }

    /// Symbols from the receiver; `t0` + sample / `rate` is a symbol's air time.
    pub fn push(&mut self, syms: &[Symbol], t0: f64, rate: f64, out: &mut Vec<Out>) {
        self.bursts.clear();
        for s in syms {
            self.framer.push(s, &mut self.bursts);
        }
        for b in std::mem::take(&mut self.bursts) {
            let t = t0 + b.sample / rate;
            self.ev.clear();
            self.chan.burst_at(&b, t, &mut self.ev);
            for (slot, e) in std::mem::take(&mut self.ev) {
                self.event(slot, e, t, out);
            }
        }
    }

    /// The talker alias slot `slot`'s transmission has sent so far, whole or not (`tool dmr`).
    pub fn alias_so_far(&self, slot: u8) -> Option<&alias::Decoded> {
        self.slots[slot as usize & 1].alias.so_far()
    }

    /// One of [`Self::chan`]'s events, at air time `t`: what [`Self::push`] does with each.
    pub fn event(&mut self, slot: u8, e: SlotEvent, t: f64, out: &mut Vec<Out>) {
        let s = &mut self.slots[slot as usize];
        let mut push = |o: TrackerOut| out.push(Out { slot, t, out: o });
        // (A data burst: a header, a terminator, signalling. The CACH's short LC is neither slot's, and a packet is told after its bursts.)
        if !matches!(e, SlotEvent::Voice { .. } | SlotEvent::Lc { from: LcFrom::Embedded, .. } | SlotEvent::Slco(_) | SlotEvent::Packet(_)) {
            s.gaps.over();
            s.pos = None;
        }
        match e {
            SlotEvent::Packet(p) => {
                if let Some(p) = super::hytera::packet(&p).position { push(TrackerOut::Position(p)); }
            }
            SlotEvent::Lc { lc, from } => {
                if from == LcFrom::Embedded {
                    let talker = s.source.filter(|_| t - s.lc_s < super::gps::HOLD_S);
                    if let Some(p) = super::gps::lc(&lc, talker) {
                        push(TrackerOut::Position(p));
                    }
                    // A talker alias block: whole, it names the radio voice LC named lately.
                    let fresh = t - s.lc_s < alias::HOLD_S;
                    let name = s.alias.push(lc, t).and_then(|d| d.alias(s.source.filter(|&u| u != 0 && fresh)?, s.talkgroup));
                    if let Some(a) = name {
                        push(TrackerOut::Alias(a));
                    }
                }
                if from == LcFrom::Terminator && lc.ends_voice() {
                    // End of the transmission (repeated through the hang time): not a call of its own.
                    if std::mem::take(&mut s.voiced) {
                        push(TrackerOut::Ended);
                    }
                    s.alias.reset();
                    s.source = None;
                    s.encrypted = false;
                    s.privacy = None;
                    s.emergency = false;
                    return;
                }
                let Some(group) = lc.voice_user() else { return };
                let (tg, src) = (lc.target(), lc.source());
                let fresh = s.talkgroup != Some(tg) || s.source != Some(src) || s.encrypted != lc.encrypted() || s.emergency != lc.emergency();
                if s.source != Some(src) {
                    // Another talker: the alias heard so far isn't its.
                    s.alias.reset();
                }
                s.lc_s = t;
                s.talkgroup = Some(tg);
                s.group = group;
                s.source = Some(src);
                if from == LcFrom::Header {
                    // A new transmission: what an earlier one was (its
                    // terminator lost in a fade) doesn't carry over.
                    s.encrypted = lc.encrypted();
                    // (After a privacy header, one repeated that doesn't say so isn't believed.)
                    if s.privacy.take().is_none() && !s.encrypted {
                        push(TrackerOut::Clear);
                    }
                    s.emergency = lc.emergency();
                } else {
                    s.encrypted |= lc.encrypted();
                    s.emergency |= lc.emergency();
                }
                if fresh {
                    push(TrackerOut::Info { source: (src != 0).then_some(src), flags: Flags { emergency: s.emergency, encrypted: s.encrypted, ..Default::default() } });
                }
            }
            SlotEvent::Privacy { alg, key, iv } => {
                s.privacy = Some((alg, key, iv));
                if !s.encrypted {
                    s.encrypted = true;
                    push(TrackerOut::Info { source: s.source.filter(|&u| u != 0), flags: Flags { emergency: s.emergency, encrypted: true, ..Default::default() } });
                }
            }
            SlotEvent::Voice { frame, air, pos, k } => {
                self.frames += 1;
                s.voiced = true;
                let lost = if k == 0 { s.lost(t, pos) } else { 0 };
                if pos == Some(0) && s.source.is_none() {
                    // A new superframe with no LC yet: a fresh transmission's vocoder state.
                    s.dec.reset();
                }
                if self.taps.has(Tap::VoiceAir) {
                    let note = AirFrame {
                        n: pos.map(|p| p * 3 + k),
                        errs: frame.errs,
                        // (Until link control or a privacy header has said, it isn't known.)
                        encrypted: (s.encrypted || s.source.is_some()).then_some(s.encrypted),
                        algid: s.privacy.map(|p| p.0),
                        keyid: s.privacy.map(|p| p.1 as u16),
                        mi: s.privacy.map(|p| AirFrame::hex(&p.2)),
                        ..Default::default()
                    };
                    push(TrackerOut::Tap(TapPiece::frame(Tap::VoiceAir, Codec::Ambe, &frame.bits, &note)));
                }
                if s.encrypted {
                    return;
                }
                let mut buf = [0f32; FRAME_SAMPLES];
                let kind = s.dec.ambe(&frame.bits, frame.errs, &mut buf);
                if !matches!(kind, Kind::Voice | Kind::Tone) {
                    self.bad_frames += 1;
                }
                mbe::to_limited(&mut buf);
                let vf = VoiceFrame { codec: Codec::Ambe, bits: frame.bits.to_vec(), e0: 0, errs: frame.errs, erased: false, kind, tone: s.dec.tone_played(kind), lost: Some(lost), air: Some(air) };
                push(TrackerOut::Audio(buf.to_vec(), vf));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dmr::slot::{Lc, FID_MOTOROLA};

    /// Slot 1's voice frames heard and lost of six superframes (108 frames), with its IQ silent from `silent.0`
    /// to `silent.1` (s), and the symbols received from `cut.0` to `cut.1` left out. The other slot idles
    /// between its bursts all along.
    fn through(silent: (f64, f64), cut: (f64, f64)) -> (u32, u32) {
        use crate::dmr::synth::{dibits, modulate, Tx};
        use crate::dsp::Receiver;
        let rate = 24_000.0;
        let tx = Tx { cc: 5, slot: 1, talkgroup: 4321, source: 98765, superframes: 6, idle_before: 20, idle_after: 20, csbks: vec![], mobile: false };
        let mut iq = modulate(&dibits(&tx), rate, 0.0, 1.0, &mut 0.0);
        iq[(silent.0 * rate) as usize..(silent.1 * rate) as usize].fill(Default::default());
        let (mut rx, mut syms, mut v, mut out) = (crate::dsp::c4fm::C4fm::dmr(rate), Vec::new(), DmrVoice::new(1), Vec::new());
        rx.push(&iq, &mut syms);
        syms.retain(|s| !(cut.0..cut.1).contains(&(s.sample / rate)));
        v.push(&syms, 0.0, rate, &mut out);
        assert!(out.iter().all(|o| o.slot == 1), "nothing on the slot that idles");
        crate::trunk::frames::heard_and_lost(out.iter().filter_map(|o| if let TrackerOut::Audio(_, f) = &o.out { Some(f) } else { None }))
    }

    /// Voice that never came is counted with the frame after it: none of a clean transmission's or of a
    /// damaged one's that still came, and in a fade every one that isn't heard.
    #[test]
    fn a_fades_lost_frames_are_counted() {
        let none = (0.0, 0.0);
        assert_eq!(through(none, none), (108, 0));
        // Its voice is from 1.41 s to 3.57 s, a burst every 60 ms.
        for cut in [(2.0, 2.3), (1.9, 2.74), (2.02, 2.08), (1.9, 2.5)] {
            let (heard, lost) = through(none, cut);
            assert!(lost > 0 && heard + lost == 108, "{cut:?}: {heard} heard, {lost} lost");
        }
        // (A receiver coming out of silence garbles a burst or two: heard, and bad. The five in it are lost.)
        assert_eq!(through((2.0, 2.3), none).1, 15);
        // Too long to be one transmission's.
        assert_eq!(through(none, (1.8, 3.1)).1, 0);
    }

    /// A gap isn't counted across a data burst, nor where the superframe doesn't go on from the last burst.
    #[test]
    fn frames_arent_lost_between_transmissions() {
        let voice = |pos| SlotEvent::Voice { frame: crate::ambe::AmbeFrame { bits: [0; 49], errs: 0, word_errs: [0, 0] }, air: Default::default(), pos, k: 0 };
        let lost = |then: &[(f64, SlotEvent)]| {
            let (mut v, mut out) = (DmrVoice::new(1), Vec::new());
            v.event(0, voice(Some(1)), 0.0, &mut out);
            for (t, e) in then {
                v.event(0, e.clone(), *t, &mut out);
            }
            crate::trunk::frames::heard_and_lost(out.iter().filter_map(|o| if let TrackerOut::Audio(_, f) = &o.out { Some(f) } else { None })).1
        };
        assert_eq!(lost(&[(0.18, voice(Some(4)))]), 6);
        assert_eq!(lost(&[(0.18, voice(Some(0)))]), 0, "another transmission's first burst");
        assert_eq!(lost(&[(0.18, voice(None))]), 6, "its place not known");
        for data in [SlotEvent::Data { data_type: 9, ok: true }, SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Terminator }, SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Header }] {
            assert_eq!(lost(&[(0.06, data), (0.18, voice(Some(4)))]), 0);
        }
        assert_eq!(lost(&[(0.09, SlotEvent::Slco([0; 5])), (0.18, voice(Some(4)))]), 6, "the CACH's isn't the slot's");
    }

    /// Voice link control `flco` (feature set `fid`) to 201 from radio 5;
    /// `privacy`: the service options' privacy bit.
    fn lc(flco: u8, fid: u8, privacy: bool) -> Lc {
        Lc([flco, fid, if privacy { 0x40 } else { 0 }, 0, 0, 201, 0, 0, 5])
    }

    /// An encrypted transmission whose terminator is lost (a fade), then a
    /// clear one on the same slot: the clear one is not taken for encrypted.
    #[test]
    fn a_new_transmission_starts_clear() {
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        v.event(0, SlotEvent::Lc { lc: lc(0, 0, true), from: LcFrom::Header }, 0.0, &mut out);
        assert!(v.slots[0].encrypted);
        v.event(0, SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Header }, 1.0, &mut out);
        assert!(!v.slots[0].encrypted);
        // Embedded link control saying so mid-transmission still counts.
        v.event(0, SlotEvent::Lc { lc: lc(0, 0, true), from: LcFrom::Embedded }, 1.2, &mut out);
        assert!(v.slots[0].encrypted);
    }

    #[test]
    fn gps_belongs_to_a_recent_talker_on_its_slot() {
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        let gps = Lc([8, 0x68, 1, 0x80, 0, 0, 0x40, 0, 0]); // 45 N, 90 W
        let report = SlotEvent::Lc { lc: gps, from: LcFrom::Embedded };
        v.event(0, report.clone(), 0.0, &mut out);
        assert!(out.is_empty(), "GPS cannot name its own talker");
        v.event(0, SlotEvent::Lc { lc: lc(0, 0, true), from: LcFrom::Header }, 0.1, &mut out);
        out.clear();
        v.event(1, report.clone(), 0.2, &mut out);
        assert!(out.is_empty(), "the other slot has no talker");
        v.event(0, report.clone(), 0.3, &mut out);
        assert_eq!(out.len(), 1, "encrypted voice still has clear GPS metadata");
        assert_eq!((out[0].slot, out[0].t), (0, 0.3));
        let TrackerOut::Position(p) = out[0].out else { panic!("position output") };
        assert_eq!((p.unit, p.lat, p.lon, p.source), (5, 45.0, -90.0, "HyteraDMR"));
        assert_eq!(v.talkgroup(0), Some(201));
        assert!(v.slots[0].encrypted, "coordinates are not service options");
        out.clear();
        v.event(0, SlotEvent::Lc { lc: lc(0, 0, true), from: LcFrom::Terminator }, 0.4, &mut out);
        v.event(0, report.clone(), 0.5, &mut out);
        assert!(out.is_empty(), "the transmission ended");
        let mut next = lc(0, 0, false);
        next.0[8] = 7;
        v.event(0, SlotEvent::Lc { lc: next, from: LcFrom::Header }, 0.6, &mut out);
        out.clear();
        v.event(0, report.clone(), 0.7, &mut out);
        assert!(matches!(out[0].out, TrackerOut::Position(p) if p.unit == 7));
        out.clear();
        v.event(0, SlotEvent::Lc { lc: gps, from: LcFrom::Header }, 0.8, &mut out);
        v.event(0, SlotEvent::Lc { lc: gps, from: LcFrom::Terminator }, 0.9, &mut out);
        assert!(out.is_empty(), "only embedded GPS describes the active talker");
        let terminator = Lc([0x30, 0x68, 0, 0, 0, 201, 0, 0, 7]);
        v.event(0, SlotEvent::Lc { lc: terminator, from: LcFrom::Terminator }, 1.0, &mut out);
        v.event(0, report.clone(), 1.1, &mut out);
        assert!(out.is_empty(), "Hytera's own terminator clears its talker");
        v.event(0, SlotEvent::Lc { lc: next, from: LcFrom::Header }, 2.0, &mut out);
        out.clear();
        v.event(0, report.clone(), 2.0 + super::super::gps::HOLD_S, &mut out);
        assert!(out.is_empty(), "a missed terminator cannot keep the talker forever");
        v.event(0, SlotEvent::Lc { lc: next, from: LcFrom::Embedded }, 6.1, &mut out);
        v.event(0, report, 6.2, &mut out);
        assert!(matches!(out[0].out, TrackerOut::Position(p) if p.unit == 7), "repeated voice LC refreshes the talker");
    }

    /// The terminator's link control after voice ends the transmission,
    /// once: not again as it repeats through the hang time, nor with no voice before it.
    #[test]
    fn a_terminator_after_voice_ends_the_transmission_once() {
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        let ended = |out: &[Out]| out.iter().filter(|o| matches!(o.out, TrackerOut::Ended)).count();
        let term = SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Terminator };
        v.event(0, term.clone(), 0.0, &mut out);
        assert_eq!(ended(&out), 0, "no voice yet");
        v.event(0, SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Header }, 0.1, &mut out);
        v.event(0, SlotEvent::Voice { frame: crate::ambe::AmbeFrame { bits: [0; 49], errs: 0, word_errs: [0, 0] }, air: Default::default(), pos: Some(0), k: 0 }, 0.2, &mut out);
        for t in [0.5, 0.86, 1.22] {
            v.event(0, term.clone(), t, &mut out);
        }
        assert_eq!(ended(&out), 1);
        assert_eq!(out.iter().filter(|o| matches!(o.out, TrackerOut::Ended)).map(|o| (o.slot, o.t)).collect::<Vec<_>>(), [(0, 0.5)]);
    }

    /// Motorola restricted access (RAS): a call's embedded LC sets the FLCO's
    /// 0x20 bit. It is still a clear call, group (0x20) or private (0x23).
    #[test]
    fn restricted_access_link_control_is_a_clear_call() {
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        v.event(0, SlotEvent::Lc { lc: lc(0, FID_MOTOROLA, false), from: LcFrom::Header }, 0.0, &mut out);
        v.event(0, SlotEvent::Lc { lc: lc(0x20, FID_MOTOROLA, false), from: LcFrom::Embedded }, 0.4, &mut out);
        assert!(!v.slots[0].encrypted && v.slots[0].group);
        assert_eq!((v.slots[0].talkgroup, v.slots[0].source), (Some(201), Some(5)));
        v.event(1, SlotEvent::Lc { lc: lc(0x23, FID_MOTOROLA, false), from: LcFrom::Embedded }, 0.4, &mut out);
        assert!(!v.slots[1].encrypted && !v.slots[1].group);
        // Encrypted is the privacy bit, restricted access or not.
        v.event(0, SlotEvent::Lc { lc: lc(0x20, FID_MOTOROLA, true), from: LcFrom::Embedded }, 0.8, &mut out);
        assert!(v.slots[0].encrypted);
    }

    #[test]
    fn complete_alias_reaches_existing_unit_name_path_without_changing_privacy() {
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        // XPT voice LC as the channel hands it on: 16-bit IDs.
        v.event(0, SlotEvent::Lc { lc: crate::dmr::Lc([0, 0x68, 0, 0, 0, 149, 0, 0x13, 0x8e]), from: LcFrom::Header }, 0.0, &mut out);
        // The captured UTF-16 payload, with its declared length set to the six
        // units actually supplied. The original declares 13 and stays partial.
        v.event(0, SlotEvent::Lc { lc: crate::dmr::Lc([4, 0x68, 0xcc, 0, 0x48, 0, 0x79, 0, 0x74]), from: LcFrom::Embedded }, 0.2, &mut out);
        v.event(0, SlotEvent::Lc { lc: crate::dmr::Lc([5, 0x68, 0, 0x65, 0, 0x72, 0, 0x61, 0]), from: LcFrom::Embedded }, 0.9, &mut out);
        let aliases: Vec<_> = out.iter().filter_map(|o| match &o.out { TrackerOut::Alias(a) => Some((o.slot, a)), _ => None }).collect();
        assert_eq!(aliases.len(), 1);
        assert_eq!((aliases[0].0, aliases[0].1.unit, aliases[0].1.alias.as_str(), aliases[0].1.talkgroup), (0, 5006, "Hytera", Some(149)));
        assert!(!v.slots[0].encrypted && !v.slots[0].emergency, "alias format byte is not service options");
        assert!(v.slots[1].source.is_none());
    }

    #[test]
    fn gps_interleaved_with_an_alias_preserves_both() {
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        v.event(0, SlotEvent::Lc { lc: lc(0, 0x68, true), from: LcFrom::Header }, 0.0, &mut out);
        for (i, raw) in [
            [4, 0x68, 0x50, 0x44, 0x45, 0x53, 0x4b, 0x20, 0x31], // "DESK 123"
            [8, 0x68, 1, 0x80, 0, 0, 0x40, 0, 0], // GPS, 45 N, 90 W
            [5, 0x68, 0x32, 0x33, 0, 0, 0, 0, 0],
        ].into_iter().enumerate() {
            v.event(0, SlotEvent::Lc { lc: Lc(raw), from: LcFrom::Embedded }, 0.2 + i as f64 * 0.36, &mut out);
        }
        assert_eq!(out.iter().filter(|o| matches!(&o.out, TrackerOut::Alias(a) if a.unit == 5 && a.alias == "DESK 123")).count(), 1);
        assert_eq!(out.iter().filter(|o| matches!(o.out, TrackerOut::Position(p) if (p.unit, p.lat, p.lon) == (5, 45.0, -90.0))).count(), 1);
        assert!(v.slots[0].encrypted && v.slots[0].source == Some(5));
    }

    #[test]
    fn alias_names_the_slots_talker_until_it_changes_ends_or_goes_stale() {
        use crate::dmr::{slot::FID_HYTERA, Lc};
        // "DESK 123", Latin-1, Hytera FID: a header block and one more.
        let ms = [Lc([4, FID_HYTERA, 0x50, 0x44, 0x45, 0x53, 0x4b, 0x20, 0x31]), Lc([5, FID_HYTERA, 0x32, 0x33, 0, 0, 0, 0, 0])];
        let voice = |src: u8, enc: bool| Lc([0, FID_HYTERA, if enc { 0x40 } else { 0 }, 0, 0, 149, 0, 0x13, src]);
        let names = |out: &[Out]| out.iter().filter_map(|o| match &o.out { TrackerOut::Alias(a) => Some((o.slot, a.unit, a.alias.clone())), _ => None }).collect::<Vec<_>>();
        let mut v = DmrVoice::new(1);
        let mut out = Vec::new();
        v.event(0, SlotEvent::Lc { lc: voice(0x8e, true), from: LcFrom::Header }, 0.0, &mut out);
        v.event(1, SlotEvent::Lc { lc: voice(0x8f, false), from: LcFrom::Header }, 0.0, &mut out);
        v.event(0, SlotEvent::Lc { lc: ms[0], from: LcFrom::Embedded }, 0.2, &mut out);
        v.event(1, SlotEvent::Lc { lc: ms[1], from: LcFrom::Embedded }, 0.3, &mut out);
        v.event(0, SlotEvent::Lc { lc: ms[1], from: LcFrom::Embedded }, 0.9, &mut out);
        assert_eq!(names(&out), [(0, 5006, "DESK 123".to_string())], "slot-local, and an encrypted call's alias is clear");
        out.clear();
        v.event(0, SlotEvent::Lc { lc: ms[0], from: LcFrom::Embedded }, 1.0, &mut out);
        v.event(0, SlotEvent::Lc { lc: voice(0x8f, false), from: LcFrom::Embedded }, 1.1, &mut out);
        v.event(0, SlotEvent::Lc { lc: ms[1], from: LcFrom::Embedded }, 1.7, &mut out);
        v.event(0, SlotEvent::Lc { lc: ms[0], from: LcFrom::Embedded }, 1.8, &mut out);
        v.event(0, SlotEvent::Lc { lc: voice(0x8f, false), from: LcFrom::Terminator }, 1.9, &mut out);
        v.event(0, SlotEvent::Lc { lc: ms[1], from: LcFrom::Embedded }, 2.0, &mut out);
        assert!(names(&out).is_empty(), "a new talker or the end of the transmission starts over");
        v.event(1, SlotEvent::Lc { lc: ms[0], from: LcFrom::Embedded }, 4.1, &mut out);
        v.event(1, SlotEvent::Lc { lc: ms[1], from: LcFrom::Embedded }, 4.5, &mut out);
        assert!(names(&out).is_empty(), "no name for a talker last named long ago");
    }

    /// The air tap has every codeword as it was sent, with its place in the superframe and
    /// what the air has said of its encryption: an encrypted one too, which is never vocoded.
    #[test]
    fn the_air_tap_gives_each_frame_clear_or_encrypted() {
        let mut v = DmrVoice { taps: TapSet::of([Tap::VoiceAir]), ..DmrVoice::new(1) };
        let mut out = Vec::new();
        let bits: [u8; 49] = std::array::from_fn(|i| (i % 3 == 0) as u8);
        let voice = |pos, k| SlotEvent::Voice { frame: crate::ambe::AmbeFrame { bits, errs: 1, word_errs: [1, 0] }, air: Default::default(), pos, k };
        let air = |out: &[Out]| -> Vec<(Vec<u8>, AirFrame)> {
            out.iter()
                .filter_map(|o| match &o.out {
                    TrackerOut::Tap(p) => {
                        assert_eq!((p.tap, o.slot), (Tap::VoiceAir, 1));
                        let crate::trunk::taps::TapData::Frames { codec: Codec::Ambe, frames } = &p.data else { panic!("AMBE frames") };
                        Some((frames[0].clone(), p.notes[0].get().unwrap()))
                    }
                    _ => None,
                })
                .collect()
        };
        // Joined late: no place, and nothing known of its encryption.
        v.event(1, voice(None, 2), 0.0, &mut out);
        let a = air(&out);
        assert_eq!(a[0].0, bits);
        assert_eq!(a[0].1, AirFrame { errs: 1, ..Default::default() });
        out.clear();
        v.event(1, SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Header }, 0.1, &mut out);
        v.event(1, voice(Some(4), 1), 0.2, &mut out);
        assert_eq!(air(&out)[0].1, AirFrame { n: Some(13), errs: 1, encrypted: Some(false), ..Default::default() });
        assert_eq!(out.iter().filter(|o| matches!(o.out, TrackerOut::Audio(..))).count(), 1);
        out.clear();
        v.event(1, SlotEvent::Lc { lc: lc(0, 0, true), from: LcFrom::Header }, 1.0, &mut out);
        v.event(1, SlotEvent::Privacy { alg: 5, key: 9, iv: [0xde, 0xad, 0xbe, 0xef] }, 1.1, &mut out);
        v.event(1, voice(Some(0), 0), 1.2, &mut out);
        let want = AirFrame { n: Some(0), errs: 1, encrypted: Some(true), algid: Some(5), keyid: Some(9), mi: Some("deadbeef".into()), ..Default::default() };
        assert_eq!(air(&out), [(bits.to_vec(), want)]);
        assert!(!out.iter().any(|o| matches!(o.out, TrackerOut::Audio(..))));
        // The next transmission isn't under the last one's privacy header.
        out.clear();
        v.event(1, SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Header }, 2.0, &mut out);
        v.event(1, voice(Some(0), 0), 2.1, &mut out);
        assert_eq!(air(&out)[0].1.algid, None);
        // Untapped, nothing more comes out.
        let mut v = DmrVoice::new(1);
        out.clear();
        v.event(1, voice(Some(0), 0), 0.0, &mut out);
        assert!(!out.iter().any(|o| matches!(o.out, TrackerOut::Tap(_))));
    }

    /// A header that says its voice is clear is told, for what an encrypted transmission before it left
    /// (#547); not one of an encrypted transmission, whether link control or a privacy header says so.
    #[test]
    fn a_clear_header_is_told() {
        let mut v = DmrVoice::new(1);
        let mut told = |e: SlotEvent, t: f64| {
            let mut out = Vec::new();
            v.event(0, e, t, &mut out);
            (out.iter().any(|o| matches!(o.out, TrackerOut::Clear)), out.iter().any(|o| matches!(o.out, TrackerOut::Info { source: Some(5), flags: Flags { encrypted: true, .. } })))
        };
        let head = |enc| SlotEvent::Lc { lc: lc(0, 0, enc), from: LcFrom::Header };
        let end = || SlotEvent::Lc { lc: lc(0, 0, false), from: LcFrom::Terminator };
        assert_eq!(told(head(true), 0.0), (false, true));
        told(end(), 1.0);
        assert_eq!(told(head(false), 2.0), (true, false));
        // Its privacy header says otherwise, of the radio talking.
        assert_eq!(told(SlotEvent::Privacy { alg: 1, key: 1, iv: [1; 4] }, 2.1), (false, true));
        assert!(!told(head(false), 2.2).0);
    }

    #[test]
    fn xpt_private_encrypted_voice_is_never_vocoded() {
        let mut v = DmrVoice::new(1);
        let lc = Lc([3, 0x68, 0x40, 0, 0, 25, 0, 0x12, 0x34]);
        let mut out = Vec::new();
        v.event(0, SlotEvent::Lc { lc, from: LcFrom::Embedded }, 0.0, &mut out);
        assert_eq!(v.talkgroup(0), Some(25));
        assert_eq!(v.slots[0].source, Some(0x1234));
        assert!(v.private(0) && v.slots[0].encrypted);
        v.event(0, SlotEvent::Voice { frame: crate::ambe::AmbeFrame { bits: [0; 49], errs: 0, word_errs: [0, 0] }, air: Default::default(), pos: Some(0), k: 0 }, 0.1, &mut out);
        assert!(out.iter().all(|v| !matches!(v.out, TrackerOut::Audio(..))), "encrypted frames are never vocoded");
    }

}

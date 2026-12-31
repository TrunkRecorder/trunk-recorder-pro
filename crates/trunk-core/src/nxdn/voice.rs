//! An NXDN traffic (or conventional) channel's voice: decided symbols →
//! frames → who is talking (VCALL in FACCH1 and the SACCH superframe; on a
//! Type-D traffic channel the SCCH's INFO1–4), the cipher, the RAN, and
//! audio — the same outputs as the P25 and DMR trackers, so the engine
//! records it the same way.

use crate::trunk::Flags;
use super::alias::Aliases;
use super::channel::{self, SacchAssembler};
use super::frame::{Body, Frame, Framer, RfChannel};
use super::layer3::{Context, Message};
use crate::alias::Alias;
use crate::ambe::{air_bits, decode_vcw};
use crate::dsp::Symbol;
use crate::mbe::{self, Kind, FRAME_SAMPLES};
use crate::trunk::frames::{Codec, VoiceFrame, VoiceGaps};
use crate::trunk::taps::{AirFrame, Tap, TapPiece, TapSet};
use crate::trunk::voice::TrackerOut;

/// A voice codeword carries 20 ms of speech.
pub const VCH_S: f64 = 0.02;
/// Voice frames are this far apart, four codewords in each: every frame at 4800, every other at 9600.
const VOICE_FRAME_S: f64 = 4.0 * VCH_S;

/// What the channel said, at air time `t` (s).
pub struct Out {
    pub t: f64,
    pub out: TrackerOut,
}

pub struct NxdnVoice {
    framer: Framer,
    frames: Vec<Frame>,
    sf: SacchAssembler,
    dec: mbe::Decoder,
    talkgroup: Option<u32>,
    source: Option<u32>,
    group: bool,
    encrypted: bool,
    /// The transmission's cipher type and key (a Type-D SCCH names no key) and its IV, once heard.
    cipher: Option<(u8, Option<u8>)>,
    iv: Option<[u8; 8]>,
    emergency: bool,
    /// Full-rate voice (not decoded).
    efr: bool,
    /// Voice heard since the transmission's last release.
    voiced: bool,
    /// The transmission's last voice frame, and codewords that never arrived, not yet told with the one after them.
    gaps: VoiceGaps,
    lost: u32,
    ran: Option<u8>,
    /// Kenwood talker alias segments heard in this transmission.
    aliases: Aliases,
    /// The alias heard before a VCALL named its radio.
    alias: Option<String>,
    /// Layer 3 messages heard on the channel since the last [`NxdnVoice::take_messages`] (the trunk follower's).
    pub messages: Vec<(f64, Message)>,
    /// Keep `messages` (a trunked voice channel, for late entry and other calls' DUPs).
    pub keep_messages: bool,
    /// The taps on ([`Tap::VoiceAir`] is this decoder's).
    pub taps: TapSet,
    /// Voice codewords / those not synthesized as sent, over the carrier's life.
    pub vch: u64,
    pub bad_vch: u64,
}

impl NxdnVoice {
    pub fn new(seed: u32) -> Self {
        NxdnVoice {
            framer: Framer::new(),
            frames: Vec::new(),
            sf: SacchAssembler::default(),
            dec: mbe::Decoder::new(mbe::lcg(seed), mbe::Sound::default()),
            talkgroup: None,
            source: None,
            group: true,
            encrypted: false,
            cipher: None,
            iv: None,
            emergency: false,
            efr: false,
            voiced: false,
            gaps: VoiceGaps::default(),
            lost: 0,
            ran: None,
            aliases: Aliases::default(),
            alias: None,
            messages: Vec::new(),
            keep_messages: false,
            taps: TapSet::NONE,
            vch: 0,
            bad_vch: 0,
        }
    }

    /// Its decoded voice as `sound` plays it.
    pub fn sounding(mut self, sound: mbe::Sound) -> Self {
        self.dec.set_sound(sound);
        self
    }

    /// With `taps` on.
    pub fn tapped(mut self, taps: TapSet) -> Self {
        self.taps = taps;
        self
    }

    /// The group (or, unit to unit, the radio) being talked to, once a VCALL named it.
    pub fn talkgroup(&self) -> Option<u32> {
        self.talkgroup
    }
    pub fn private(&self) -> bool {
        !self.group
    }
    pub fn ran(&self) -> Option<u8> {
        self.ran
    }
    /// Symbols arrive sign-flipped (spectrally inverted IQ).
    pub fn inverted(&self) -> bool {
        self.framer.inverted
    }

    /// Symbols from the receiver; `t0` + sample / `rate` is a symbol's air time.
    pub fn push(&mut self, syms: &[Symbol], t0: f64, rate: f64, out: &mut Vec<Out>) {
        self.frames.clear();
        for s in syms {
            self.framer.push(s, &mut self.frames);
        }
        for f in std::mem::take(&mut self.frames) {
            let t = t0 + f.sample / rate;
            self.frame(&f, t, out);
        }
    }

    fn frame(&mut self, f: &Frame, t: f64, out: &mut Vec<Out>) {
        let Some((lich, _)) = f.lich() else {
            self.sf.miss();
            return;
        };
        if lich.is_cac() {
            return;
        }
        let mut msgs: Vec<Message> = Vec::new();
        match lich.body() {
            Body::Voice { superframe, facch, idle } => {
                // (Its halves both signalling where voice is due, that voice isn't lost; at 9600 it is the frame between two voice frames.)
                let signalling = idle || facch == [true, true];
                if !signalling || self.gaps.due(t, VOICE_FRAME_S) {
                    if signalling && (idle || !superframe) {
                        // No voice where it was due, or a transmission's start or end: the last one's is over, its release missed or not.
                        self.gaps.over();
                        self.lost = 0;
                    } else {
                        self.lost += 4 * self.gaps.block(t, VOICE_FRAME_S);
                    }
                }
                // The frame's place in its superframe, where its SACCH says.
                let mut place = None;
                if lich.rf() == RfChannel::Composite {
                    // Type-D: the SCCH says who in pieces, one per frame.
                    if let Some(s) = channel::scch(f) {
                        self.scch(&s, t, out);
                    }
                } else {
                    match channel::sacch(f) {
                        Some(s) => {
                            self.ran = Some(s.sr.ran);
                            if superframe {
                                place = Some(3 - s.sr.structure);
                                if let Some(o) = self.sf.push(&s) {
                                    msgs.push(Message::parse(&o, Context::Traffic, false));
                                }
                            }
                        }
                        None => self.sf.miss(),
                    }
                }
                // Messages first (a VCALL in the first half names the voice after it).
                for h in 0..2 {
                    if facch[h] {
                        if let Some((o, _)) = channel::facch1(f, h) {
                            msgs.push(Message::parse(&o, Context::Traffic, false));
                        }
                    }
                }
                for m in msgs.drain(..) {
                    self.message(m, t, out);
                }
                for h in 0..2 {
                    if !facch[h] && !idle {
                        for k in 0..2 {
                            let (d, r) = f.voice_frame(2 * h + k);
                            self.voice(&d, &r, place.map(|p| 4 * p + (2 * h + k) as u8), t + VCH_S * (2 * h + k) as f64, out);
                        }
                    }
                }
            }
            Body::Facch2 => {
                self.gaps.over();
                if let Some((_, o, _)) = channel::udch(f) {
                    self.message(Message::parse(&o, Context::Traffic, false), t, out);
                }
            }
            Body::Udch => self.gaps.over(),
        }
    }

    /// The transmission is over: whether there was voice in it.
    fn release(&mut self) -> bool {
        self.gaps.over();
        self.lost = 0;
        std::mem::take(&mut self.voiced)
    }

    /// The transmission's cipher type and key, as said: told when it's first said to be clear.
    fn ciphered(&mut self, cipher: (u8, Option<u8>), t: f64, out: &mut Vec<Out>) {
        let was = self.cipher.replace(cipher);
        if cipher.0 == 0 && was.is_none_or(|w| w.0 != 0) {
            out.push(Out { t, out: TrackerOut::Clear });
        }
    }

    /// A Type-D SCCH: INFO1 the cipher, INFO2 / INFO4 the destination,
    /// INFO3 the source (special IDs 2041–2046 are the repeater's own news).
    fn scch(&mut self, s: &channel::Scch, t: f64, out: &mut Vec<Out>) {
        let special = (2041..=2046).contains(&s.short_id());
        match s.info() {
            1 => {
                let encrypted = s.cipher() != 0;
                self.ciphered((s.cipher(), None), t, out);
                if encrypted != self.encrypted {
                    self.encrypted = encrypted;
                    out.push(Out { t, out: TrackerOut::Info { source: self.source, flags: Flags { emergency: self.emergency, encrypted, ..Default::default() } } });
                }
            }
            2 | 4 if !special && s.short_id() != 0 => {
                if s.repeater() == 31 {
                    // The end of a transmission ("go to repeater" 31).
                    if self.release() {
                        out.push(Out { t, out: TrackerOut::Ended });
                    }
                    self.source = None;
                    self.encrypted = false;
                    self.cipher = None;
                    return;
                }
                self.talkgroup = Some(s.id() as u32);
                self.group = s.group();
            }
            3 if s.short_id() != 0 => {
                let src = Some(s.id() as u32);
                if self.source != src {
                    self.source = src;
                    out.push(Out { t, out: TrackerOut::Info { source: src, flags: Flags { emergency: self.emergency, encrypted: self.encrypted, ..Default::default() } } });
                }
            }
            _ => {}
        }
    }

    fn message(&mut self, m: Message, t: f64, out: &mut Vec<Out>) {
        match &m {
            Message::VCallIv { iv } => self.iv = Some(*iv),
            Message::VCall { head, cipher, key_id } => {
                self.ciphered((*cipher, Some(*key_id)), t, out);
                let tg = (head.destination != 0).then_some(head.destination as u32);
                let src = (head.source != 0).then_some(head.source as u32);
                let encrypted = *cipher != 0;
                let fresh = self.source != src || self.encrypted != encrypted || self.emergency != head.emergency() || (tg.is_some() && self.talkgroup != tg);
                if tg.is_some() {
                    self.talkgroup = tg;
                }
                if self.source.is_some() && self.source != src {
                    // Another radio took over mid-call: the alias heard so far isn't its.
                    self.aliases.reset();
                    self.alias = None;
                }
                self.group = head.group();
                self.source = src;
                self.encrypted = encrypted;
                self.emergency = head.emergency();
                self.efr = head.efr();
                if fresh {
                    out.push(Out { t, out: TrackerOut::Info { source: src, flags: Flags { emergency: self.emergency, encrypted, ..Default::default() } } });
                }
                self.name_source(t, out);
            }
            Message::TalkerAlias(seg) => {
                // Kenwood radios name themselves in the SACCH and FACCH1, whole once its checksum is good.
                if let Some(alias) = self.aliases.push(*seg) {
                    self.alias = Some(alias);
                    self.name_source(t, out);
                }
            }
            Message::TxRel { .. } | Message::TxRelEx { .. } | Message::Disc { .. } => {
                // End of the transmission: what it was doesn't carry over to the next.
                if self.release() {
                    out.push(Out { t, out: TrackerOut::Ended });
                }
                self.source = None;
                self.encrypted = false;
                self.cipher = None;
                self.iv = None;
                self.emergency = false;
                self.efr = false;
                self.aliases.reset();
                self.alias = None;
                self.dec.reset();
            }
            _ => {}
        }
        if self.keep_messages {
            self.messages.push((t, m));
        }
    }

    /// Tell the engine the talker's alias, once the VCALL has said who that is.
    /// It goes to the last VCALL's source: with both a TX_REL and the next
    /// radio's opening VCALL missed, that radio's alias goes to the one before
    /// (as a Harris P25 alias, which names no radio either, would).
    fn name_source(&mut self, t: f64, out: &mut Vec<Out>) {
        if let Some(unit) = self.source {
            let Some(alias) = self.alias.take() else { return };
            out.push(Out { t, out: TrackerOut::Alias(Alias { unit, alias, source: "KenwoodNXDN", talkgroup: self.talkgroup }) });
        }
    }

    /// A voice codeword, `n` of its superframe where that's known.
    fn voice(&mut self, d: &[u8; 36], r: &[f32; 72], n: Option<u8>, t: f64, out: &mut Vec<Out>) {
        self.vch += 1;
        self.voiced = true;
        let lost = std::mem::take(&mut self.lost);
        // (Full rate is another codeword: neither vocoded nor tapped.)
        let tapped = self.taps.has(Tap::VoiceAir) && !self.efr;
        if (self.encrypted || self.efr) && !tapped {
            return;
        }
        let v = decode_vcw(d, Some(r));
        if tapped {
            let cipher = self.cipher.filter(|c| c.0 != 0);
            let note = AirFrame {
                n,
                errs: v.errs,
                encrypted: self.cipher.map(|c| c.0 != 0),
                algid: cipher.map(|c| c.0),
                keyid: cipher.and_then(|c| c.1).map(u16::from),
                mi: self.iv.filter(|_| cipher.is_some()).map(|iv| AirFrame::hex(&iv)),
                ..Default::default()
            };
            out.push(Out { t, out: TrackerOut::Tap(TapPiece::frame(Tap::VoiceAir, Codec::Ambe, &v.bits, &note)) });
        }
        if self.encrypted {
            return;
        }
        let mut buf = [0f32; FRAME_SAMPLES];
        let kind = self.dec.ambe(&v.bits, v.errs, &mut buf);
        if !matches!(kind, Kind::Voice | Kind::Tone) {
            self.bad_vch += 1;
        }
        mbe::to_limited(&mut buf);
        let vf = VoiceFrame { codec: Codec::Ambe, bits: v.bits.to_vec(), e0: 0, errs: v.errs, erased: false, kind, tone: self.dec.tone_played(kind), lost: Some(lost), air: Some(air_bits(d, Some(r), &v)) };
        out.push(Out { t, out: TrackerOut::Audio(buf.to_vec(), vf) });
    }

    /// The messages kept since the last call.
    pub fn take_messages(&mut self) -> Vec<(f64, Message)> {
        std::mem::take(&mut self.messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Receiver;
    use crate::nxdn::layer3::{CallHead, CALL_CONFERENCE};
    use crate::nxdn::channel::Sr;
    use crate::nxdn::frame::FRAME_SYMBOLS;
    use crate::nxdn::layer3::build::idle;
    use crate::nxdn::synth::{dibits, modulate, voice_frame, Half, Tx};
    use crate::nxdn::Rate;

    fn run(tx: &Tx) -> (NxdnVoice, Vec<Out>) {
        run_tapped(tx, TapSet::NONE)
    }

    fn run_tapped(tx: &Tx, taps: TapSet) -> (NxdnVoice, Vec<Out>) {
        run_faded(tx, taps, (0.0, 0.0))
    }

    /// With nothing received from `faded.0` to `faded.1` (s).
    fn run_faded(tx: &Tx, taps: TapSet, faded: (f64, f64)) -> (NxdnVoice, Vec<Out>) {
        run_frames(&tx.frames(), tx.rate, taps, faded)
    }

    /// [`run_faded`], of any frames.
    fn run_frames(frames: &[[u8; FRAME_SYMBOLS]], rate: Rate, taps: TapSet, faded: (f64, f64)) -> (NxdnVoice, Vec<Out>) {
        let mut d = vec![0u8, 1, 2, 3].repeat(200);
        d.extend(dibits(frames));
        d.extend(vec![3u8, 2, 1, 0].repeat(400));
        let fs = 24_000.0;
        let mut ph = 0.0;
        let mut iq = modulate(&d, None, rate, fs, -200.0, 1.0, &mut ph);
        iq[(faded.0 * fs) as usize..(faded.1 * fs) as usize].fill(Default::default());
        let mut rx = rate.receiver(fs);
        let mut syms = Vec::new();
        rx.push(&iq, &mut syms);
        let mut v = NxdnVoice { taps, ..NxdnVoice::new(1) };
        let mut out = Vec::new();
        v.push(&syms, 0.0, fs, &mut out);
        (v, out)
    }

    fn tx(rate: Rate, cipher: u8) -> Tx {
        Tx { cipher, ..Tx::new(rate, 3, CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source: 501, destination: 3100 }, 2, 4) }
    }

    /// Voice that never came is counted with the frame after it, at either rate (at 9600 every other
    /// frame is signalling: none of those is).
    #[test]
    fn a_fades_lost_frames_are_counted() {
        for (rate, sent, begins) in [(Rate::N48, 64, 0.42), (Rate::N96, 32, 0.21)] {
            let through = |faded| {
                let (_, out) = run_faded(&tx(rate, 0), TapSet::NONE, faded);
                crate::trunk::frames::heard_and_lost(out.iter().filter_map(|o| if let TrackerOut::Audio(_, f) = &o.out { Some(f) } else { None }))
            };
            assert_eq!(through((0.0, 0.0)), (sent, 0), "{rate:?}");
            let (heard, lost) = through((begins + 0.15, begins + 0.45));
            assert!(lost > 0 && lost % 4 == 0 && heard + lost == sent, "{rate:?}: {heard} heard, {lost} lost");
        }
    }

    /// A fade over a transmission's TX_REL, on a repeater that keeps its timing: idle frames, or the next
    /// one's header, say that no voice was due, so none was lost.
    #[test]
    fn a_missed_release_is_not_lost_voice() {
        for (rate, sent) in [(Rate::N48, 64), (Rate::N96, 32)] {
            let t = tx(rate, 0);
            // (LICH: idle, FACCH1 in both halves.)
            let idle = voice_frame(t.rf << 5 | 3 << 3 | 1, Sr { structure: 0, ran: t.ran }, 0, &[Half::Facch1(idle()), Half::Facch1(idle())]);
            for (idles, header) in [(0, true), (1, true), (4, true), (1, false), (4, false)] {
                let mut frames = t.frames();
                *frames.last_mut().unwrap() = std::array::from_fn(|i| (i * i / 3 % 4) as u8);
                // (Whole voice frames apart: at 9600, two frames each.)
                let per = if rate == Rate::N96 { 2 } else { 1 };
                frames.extend(vec![idle; idles * per + (per - 1) * (1 + header as usize)]);
                frames.extend(t.frames().split_off(!header as usize));
                let (_, out) = run_frames(&frames, rate, TapSet::NONE, (0.0, 0.0));
                let through = crate::trunk::frames::heard_and_lost(out.iter().filter_map(|o| if let TrackerOut::Audio(_, f) = &o.out { Some(f) } else { None }));
                assert_eq!(through, (2 * sent, 0), "{rate:?}, {idles} idle, header {header}");
            }
        }
    }

    /// Its TX_REL ends the transmission, once (the synthetic one sends it after the voice).
    #[test]
    fn a_release_after_voice_ends_the_transmission() {
        for rate in [Rate::N48, Rate::N96] {
            let (_, out) = run(&tx(rate, 0));
            let ended: Vec<usize> = out.iter().enumerate().filter(|(_, o)| matches!(o.out, TrackerOut::Ended)).map(|(i, _)| i).collect();
            let last_audio = out.iter().rposition(|o| matches!(o.out, TrackerOut::Audio(..))).unwrap();
            assert_eq!(ended.len(), 1, "{rate:?}");
            assert!(ended[0] > last_audio, "after its voice");
        }
    }

    #[test]
    fn a_call_names_its_group_source_and_ran_and_has_audio() {
        for rate in [Rate::N48, Rate::N96] {
            let (v, out) = run(&tx(rate, 0));
            assert_eq!(v.talkgroup(), Some(3100), "{rate:?}");
            assert_eq!(v.ran(), Some(3));
            assert!(out.iter().any(|o| matches!(o.out, TrackerOut::Info { source: Some(501), flags: Flags { encrypted: false, .. } })));
            let audio = out.iter().filter(|o| matches!(o.out, TrackerOut::Audio(..))).count();
            // 4 superframes: 16 frames × 4 codewords (at 9600 every other frame is FACCH1).
            let want = if rate == Rate::N96 { 32 } else { 64 };
            assert_eq!(audio, want, "{rate:?}");
        }
    }

    fn heard(v: &mut NxdnVoice, o: &[u8], out: &mut Vec<Out>) {
        v.message(Message::parse(o, Context::Traffic, false), 0.0, out);
    }

    fn aliases(out: &[Out]) -> Vec<(u32, String, Option<u32>)> {
        out.iter()
            .filter_map(|o| match &o.out {
                TrackerOut::Alias(a) => Some((a.unit, a.alias.clone(), a.talkgroup)),
                _ => None,
            })
            .collect()
    }

    fn vcall(source: u16) -> Vec<u8> {
        let head = CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source, destination: 3100 };
        crate::nxdn::layer3::build::vcall(&head, 0, 0)
    }

    #[test]
    fn a_kenwood_alias_names_the_radio_that_called() {
        let mut v = NxdnVoice::new(1);
        let mut out = Vec::new();
        heard(&mut v, &vcall(501), &mut out);
        for _ in 0..3 {
            for s in crate::nxdn::alias::build::segments("E12 CAPT") {
                heard(&mut v, &s, &mut out);
            }
        }
        assert_eq!(aliases(&out), [(501, "E12 CAPT".to_string(), Some(3100))]);
    }

    #[test]
    fn an_alias_heard_before_the_call_names_its_radio_afterwards() {
        let mut v = NxdnVoice::new(1);
        let mut out = Vec::new();
        for s in crate::nxdn::alias::build::segments("MEDIC 7") {
            heard(&mut v, &s, &mut out);
        }
        assert!(aliases(&out).is_empty());
        heard(&mut v, &vcall(77), &mut out);
        assert_eq!(aliases(&out), [(77, "MEDIC 7".to_string(), Some(3100))]);
    }

    #[test]
    fn the_next_radio_gets_its_own_alias_not_the_last_ones() {
        let mut v = NxdnVoice::new(1);
        let mut out = Vec::new();
        heard(&mut v, &vcall(1), &mut out);
        for s in crate::nxdn::alias::build::segments("ALPHA") {
            heard(&mut v, &s, &mut out);
        }
        // Another radio keys up without an alias of its own: it isn't called ALPHA.
        heard(&mut v, &vcall(2), &mut out);
        for _ in 0..2 {
            heard(&mut v, &vcall(2), &mut out);
        }
        assert_eq!(aliases(&out), [(1, "ALPHA".to_string(), Some(3100))]);
        for s in crate::nxdn::alias::build::segments("BRAVO") {
            heard(&mut v, &s, &mut out);
        }
        assert_eq!(aliases(&out).last(), Some(&(2, "BRAVO".to_string(), Some(3100))));
    }

    /// The air tap has every codeword with its place in the superframe: each one vocoded has
    /// the same bits just before it, and an encrypted call's come with its cipher and key.
    #[test]
    fn the_air_tap_gives_each_frame_clear_or_encrypted() {
        let air = |out: &[Out]| -> Vec<(Vec<u8>, AirFrame)> {
            out.iter()
                .filter_map(|o| match &o.out {
                    TrackerOut::Tap(p) => {
                        assert_eq!(p.tap, Tap::VoiceAir);
                        let crate::trunk::taps::TapData::Frames { codec: Codec::Ambe, frames } = &p.data else { panic!("AMBE frames") };
                        Some((frames[0].clone(), p.notes[0].get().unwrap()))
                    }
                    _ => None,
                })
                .collect()
        };
        for rate in [Rate::N48, Rate::N96] {
            let (_, out) = run_tapped(&tx(rate, 0), TapSet::of([Tap::VoiceAir]));
            let a = air(&out);
            assert_eq!(a.len(), if rate == Rate::N96 { 32 } else { 64 }, "{rate:?}");
            for (i, o) in out.iter().enumerate() {
                if let TrackerOut::Audio(_, vf) = &o.out {
                    let TrackerOut::Tap(p) = &out[i - 1].out else { panic!("its tap piece first") };
                    assert_eq!(p.data, crate::trunk::taps::TapData::Frames { codec: Codec::Ambe, frames: vec![vf.bits.clone()] });
                }
            }
            assert!(a.iter().all(|(_, f)| f.errs <= 1 && f.encrypted != Some(true) && f.algid.is_none() && f.mi.is_none()), "{rate:?}");
            assert_eq!(a.last().unwrap().1.encrypted, Some(false), "{rate:?}: once its VCALL has said");
            let places: Vec<u8> = a.iter().filter_map(|(_, f)| f.n).collect();
            assert_eq!(places.len(), a.len(), "{rate:?}: every frame's SACCH said where it is");
            assert!(places.iter().all(|&n| n < 16) && places.windows(2).all(|w| w[1] != w[0]), "{rate:?}: {places:?}");
            assert_eq!(places[..4], [0, 1, 2, 3], "{rate:?}: {places:?}");
        }
        let (_, out) = run_tapped(&tx(Rate::N48, 3), TapSet::of([Tap::VoiceAir]));
        let a = air(&out);
        assert_eq!(a.len(), 64, "encrypted voice is tapped, not vocoded");
        assert!(!out.iter().any(|o| matches!(o.out, TrackerOut::Audio(..))));
        assert!(a.iter().all(|(_, f)| (f.encrypted, f.algid) == (Some(true), Some(3)) && f.keyid.is_some()));
        // Its IV, once a VCALL_IV has brought it.
        let mut v = NxdnVoice { taps: TapSet::of([Tap::VoiceAir]), ..NxdnVoice::new(1) };
        let mut out = Vec::new();
        heard(&mut v, &crate::nxdn::layer3::build::vcall(&CallHead { cc_option: 0, call_type: CALL_CONFERENCE, option: 0, source: 501, destination: 3100 }, 3, 5), &mut out);
        heard(&mut v, &[crate::nxdn::layer3::VCALL_IV, 1, 2, 3, 4, 5, 6, 7, 8], &mut out);
        v.voice(&[0; 36], &[1.0; 72], Some(7), 0.0, &mut out);
        let f = &air(&out)[0].1;
        assert_eq!((f.n, f.algid, f.keyid, f.mi.as_deref()), (Some(7), Some(3), Some(5), Some("0102030405060708")));
    }

    #[test]
    fn an_encrypted_call_is_flagged_and_not_vocoded() {
        let (_, out) = run(&tx(Rate::N48, 3));
        assert!(out.iter().any(|o| matches!(o.out, TrackerOut::Info { flags: Flags { encrypted: true, .. }, .. })));
        assert!(!out.iter().any(|o| matches!(o.out, TrackerOut::Audio(..))));
    }
}

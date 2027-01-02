//! One Phase 2 TDMA voice channel's tracker: slot packets → descramble →
//! burst type → voice codewords (AMBE+2, per logical channel) or MAC PDUs
//! (who is talking, which cipher, where the voice frames fall). Two logical
//! channels (TDMA slots 0 and 1) share the frequency; each has its own
//! vocoder and burst counting. After op25 p25p2_tdma.cc handle_packet,
//! checked against TIA-102.BBAC / BBAC-1. With the system's keys, encrypted
//! voice is decrypted (AMBE frame f of a superframe: 4 per 4V burst, then
//! the 2V's two).

use super::frames::{AirBits, Codec, VoiceFrame, MAX_GAP_S};
use super::calls::Flags;
use super::taps::{Tap, TapPiece, TapSet};
use super::tracker::air_frame;
use super::voice::{CipherId, Crypt, Encryption, TrackerOut};
use crate::ambe::{air_bits, decode_vcw};
use crate::mbe::{self, Kind, FRAME_SAMPLES};
use crate::p25::alias::{is_alias_msg, AliasLc, MacAliases};
use crate::p25::crypt::{next_mi, prev_mi, Keyring, Phase};
use crate::p25::gps;
use crate::p25::mac::{parse_mac_end_ptt, parse_mac_ptt, Mac, MacPdu, MAC_END_PTT, MAC_HANGTIME, MAC_IDLE, MAC_PTT};
use crate::p25::diversity::{best_ambe, best_burst_kind};
use crate::p25::phase2::{
    decode_acch, decode_ess, duid_decode, duid_decode_soft, read_ess_a, read_ess_b, xor_mask, Packet, BURST_2V, BURST_4V, BURST_DIBITS, BURST_FACCH_S,
    BURST_FACCH_U, BURST_LCCH_S, BURST_SACCH_S, BURST_SACCH_U, SLOT_CHANNEL, SLOT_DIBITS, VCW_AT_2V, VCW_AT_4V, VCW_DIBITS,
};
use crate::p25::voice::{EncryptionSync, ALGID_CLEAR};
use std::collections::VecDeque;
use std::sync::Arc;

/// A logical channel's voice bursts more than this far apart (s) have a
/// whole superframe, and so a 2V burst, between them.
const SUPERFRAME_GAP_S: f64 = 0.3;

/// A superframe's length, s, and the time between a logical channel's bursts in it.
const SUPERFRAME_S: f64 = 0.36;
const BURST_S: f64 = SUPERFRAME_S / 6.0;

/// Slot packets heard before the scrambling (NAC, System ID, WACN) is known
/// wait this long (s) for it: the control channel's, or the voice channel's
/// own Network Status Broadcast among them. A voice channel opened as the
/// recorder starts is often heard first. After that they go on without it,
/// their scrambled bursts undecodable.
const KEY_WAIT_S: f64 = 2.0;

/// A copy's burst's bit reliabilities (`soft`: when they are used).
fn burst_rel(soft: bool, p: &Packet) -> Option<&[f32]> {
    (soft && p.rel.len() >= 2 * (10 + BURST_DIBITS)).then(|| &p.rel[20..20 + 2 * BURST_DIBITS])
}

/// A copy's burst type.
fn burst_kind(soft: bool, p: &Packet) -> i8 {
    match burst_rel(soft, p) {
        Some(r) => duid_decode_soft(&p.dibits[10..], r),
        None => duid_decode(&p.dibits[10..]),
    }
}

/// The scrambling a Network Status Broadcast among a group's copies names
/// (it is sent unscrambled, BBAC Figure 8-47): NAC, System ID, WACN.
fn network_status(soft: bool, g: &[Packet]) -> Option<(u32, u32, u32)> {
    g.iter().find_map(|p| {
        let kind = burst_kind(soft, p);
        if !matches!(kind, BURST_FACCH_U | BURST_SACCH_U) {
            return None;
        }
        let pdu = decode_acch(&p.dibits[10..10 + BURST_DIBITS], burst_rel(soft, p), kind == BURST_FACCH_U)?;
        pdu.messages().iter().find_map(|m| match m.decode() {
            Mac::NetworkStatus { wacn, sys_id, color_code } => Some((color_code as u32, sys_id as u32, wacn)),
            _ => None,
        })
    })
}

/// A unit address that names a radio: not "no one" or "everyone" (BAAC-C §2.4).
fn radio(id: u32) -> Option<u32> {
    (id != 0 && id != 0xff_ffff).then_some(id)
}

/// An AMBE frame as it came.
struct Ambe {
    /// Its frame of the superframe, 0..18, if known.
    f: Option<usize>,
    bits: [u8; 49],
    errs: u32,
    /// Frames before it that never arrived.
    lost: u32,
    /// Its bits as they came.
    air: AirBits,
}

struct Slot {
    dec: mbe::Decoder,
    active: bool,
    /// Its encryption: the syncs the MAC_PTT and each 2V burst's ESS bring.
    crypt: Crypt,
    /// Where the slot's voice frames fall: the position (0..5 among its
    /// non-SACCH bursts) of the superframe's first 4V, once a MAC PDU's
    /// offset or a 2V said.
    first4v: Option<usize>,
    /// The last voice burst's place in its superframe (0..3 4V, 4 the 2V).
    burst_id: i32,
    /// This superframe's ESS-B segments as they came (none: not heard).
    ess_b: [Option<([u8; 4], [f32; 4])>; 4],
    /// The last voice burst heard (burst 0..4 of its superframe) and when,
    /// to notice a 2V that never arrived.
    last_vb: Option<(i32, f64)>,
    /// The transmission's last burst heard that could have been voice: its place
    /// among the superframe's five non-SACCH bursts, and when. None before its
    /// first voice. To count the voice that never arrived ([`Slot::missed`]).
    last_burst: Option<(usize, f64)>,
    /// Those it counted at a FACCH, for the next voice burst to tell.
    missing: u32,
    /// Frames that never arrived, not yet told with the frame after them ([`VoiceFrame::lost`]).
    lost: u32,
    /// Voice held until the superframe's ESS: of unknown encryption (joined with no MAC_PTT), or
    /// encrypted with no sync (joined late, or the last one lost). The ESS
    /// gives the next superframe's MI, and the LFSR run back the one this
    /// voice is under.
    held: Vec<Ambe>,
    end_s: f64,
    /// Who is talking (MAC_PTT, voice channel user messages), and what its
    /// messages said of the transmission. Named until the next transmission
    /// starts (or the slot's next call): a Harris talker alias or position
    /// often follows MAC_END_PTT.
    talker: Option<u32>,
    flags: Flags,
    /// The group the MAC_PTT named, and the one the slot was granted for: a
    /// key by talkgroup is found with them.
    talkgroup: Option<u32>,
    granted: Option<u32>,
    aliases: MacAliases,
}

impl Slot {
    fn new(rng: mbe::Rng) -> Self {
        Slot {
            dec: mbe::Decoder::new(rng, mbe::Sound::default()),
            active: false,
            crypt: Crypt::new(Phase::Two),
            first4v: None,
            burst_id: -1,
            ess_b: [None; 4],
            last_vb: None,
            last_burst: None,
            missing: 0,
            lost: 0,
            held: Vec::new(),
            end_s: 0.0,
            talker: None,
            flags: Flags::default(),
            talkgroup: None,
            granted: None,
            aliases: MacAliases::default(),
        }
    }

    /// A new transmission: everything of the last one forgotten (but where
    /// the voice frames fall, which is the channel's).
    fn start(&mut self, t: f64, keys: &Option<Arc<Keyring>>) {
        self.dec.reset();
        self.active = true;
        self.crypt.reset();
        self.end_s = t;
        self.ess_b = [None; 4];
        self.last_vb = None;
        self.last_burst = None;
        self.missing = 0;
        self.lost = 0;
        self.held.clear();
        self.talker = None;
        self.flags = Flags::default();
        self.talkgroup = None;
        self.set_es(None, keys);
    }

    /// The voice from now on is under `es`: its keystream, when the system
    /// has the key (by talkgroup: the MAC_PTT's, or the grant's).
    fn set_es(&mut self, es: Option<EncryptionSync>, keys: &Option<Arc<Keyring>>) {
        self.crypt.set_es(es, keys, self.talkgroup.or(self.granted));
    }

    /// Whether a 2V burst went missing since the last voice burst: burst
    /// `b` (now, at `t`) starts a superframe the last 2V didn't end, or a
    /// whole superframe passed unheard.
    fn lost_2v(&self, b: i32, t: f64) -> bool {
        let Some((last, lt)) = self.last_vb else { return false };
        t - lt > SUPERFRAME_GAP_S || (b <= last && last != 4)
    }

    /// A burst heard at `t`, at `pos` among the superframe's non-SACCH five: the voice
    /// frames of those between it and the last one, which never arrived. (A 4V's four
    /// each, where it isn't known yet which was the 2V.)
    fn missed(&mut self, pos: usize, t: f64) -> u32 {
        let Some((last, lt)) = self.last_burst.replace((pos, t)) else { return 0 };
        let ahead = pos as i64 - last as i64;
        let superframes = ((t - lt - ahead as f64 * BURST_S) / SUPERFRAME_S).round() as i64;
        let was_2v = |k: i64| self.first4v.is_some_and(|f| (pos as i64 - k - f as i64).rem_euclid(5) == 4);
        (1..5 * superframes + ahead).map(|k| if was_2v(k) { 2 } else { 4 }).sum()
    }

    /// One AMBE frame:
    /// decrypted when it must be and can be, then vocoded. Returns whether
    /// the vocoder took it for something other than voice.
    fn voice(&mut self, c: usize, a: Ambe, out: &mut Vec<(usize, TrackerOut)>) -> bool {
        let Ambe { f, mut bits, mut errs, lost, air } = a;
        self.lost += lost;
        let mut erased = false;
        if self.crypt.voice.encrypted() {
            match (self.crypt.keystream(), f) {
                (Some(ks), Some(f)) => {
                    ks.apply_p2(f, &mut bits);
                    // (Half-rate voice has no tell of a wrong key: decrypted, as far as anyone can say.)
                    let (_, told) = self.crypt.decrypted(None);
                    out.extend(told.map(|o| (c, o)));
                }
                // Too many errors to be voice: repeats, then mutes.
                _ if self.crypt.decrypting => (bits, errs, erased) = ([0; 49], 99, true),
                _ => return false,
            }
        }
        let mut buf = [0f32; FRAME_SAMPLES];
        let kind = self.dec.ambe(&bits, errs, &mut buf);
        mbe::to_limited(&mut buf);
        let frame = VoiceFrame { codec: Codec::Ambe, bits: bits.to_vec(), e0: 0, errs, erased, kind, tone: self.dec.tone_played(kind), lost: Some(std::mem::take(&mut self.lost)), air: Some(air) };
        out.push((c, TrackerOut::Audio(buf.to_vec(), frame)));
        kind != Kind::Voice
    }

    /// Vocode the voice held for a sync (`clear`: none says it's encrypted,
    /// so it plays; else it is decrypted or muted as it can be).
    fn release_held(&mut self, c: usize, out: &mut Vec<(usize, TrackerOut)>) -> u64 {
        let mut bad = 0;
        for a in std::mem::take(&mut self.held) {
            bad += self.voice(c, a, out) as u64;
        }
        bad
    }

    /// What a sync says the voice is.
    fn set_voice(&mut self, v: Encryption, c: usize, out: &mut Vec<(usize, TrackerOut)>) {
        out.extend(self.crypt.set_voice(v, self.active).map(|o| (c, o)));
    }

    fn report_cipher(&mut self, c: usize, es: &EncryptionSync, out: &mut Vec<(usize, TrackerOut)>) {
        out.extend(self.crypt.report_cipher(es, self.active).map(|o| (c, o)));
    }

    /// The voice channel named `group` for the transmission: told when the
    /// slot was granted for another talkgroup.
    fn named(&self, c: usize, group: u32, out: &mut Vec<(usize, TrackerOut)>) {
        out.extend(super::voice::reassigned(self.granted, group).map(|o| (c, o)));
    }

    /// A talker named (MAC_PTT, a voice channel user message) and what the
    /// message said (its service options): told when it is new, or says
    /// something new. (Encrypted as the voice is: a sync overrules a
    /// message's protected bit.)
    fn talker(&mut self, c: usize, source: Option<u32>, flags: Flags, out: &mut Vec<(usize, TrackerOut)>) {
        let (Some(src), true) = (source, self.active) else { return };
        let flags = Flags { encrypted: self.crypt.voice.encrypted(), ..flags };
        let merged = if self.talker == Some(src) { self.flags.merge(flags) } else { flags };
        if self.talker != Some(src) || merged != self.flags {
            (self.talker, self.flags) = (Some(src), merged);
            out.push((c, TrackerOut::Info { source: Some(src), flags: merged }));
        }
    }

    /// The transmission is over (MAC_END_PTT, hangtime, idle): voice still
    /// waiting for a sync that won't come goes out (or is dropped). (Its
    /// talker stays named, for what comes after: [`Slot::start`] forgets it.)
    fn end(&mut self, c: usize, keys: &Option<Arc<Keyring>>, out: &mut Vec<(usize, TrackerOut)>) -> u64 {
        let bad = self.release_held(c, out);
        if self.active {
            out.push((c, TrackerOut::Ended));
        }
        self.active = false;
        self.set_es(None, keys);
        self.last_vb = None;
        bad
    }
}

pub struct TdmaTracker {
    slots: [Slot; 2],
    mask: Option<Vec<u8>>,
    key: Option<(u32, u32, u32)>,
    /// The system's keys, to decrypt the voice it has keys for.
    keys: Option<Arc<Keyring>>,
    /// Use bit reliabilities (the DUID, the AMBE c1 word, the RS codes).
    pub soft: bool,
    /// The taps on: [`Tap::VoiceAir`] is this decoder's.
    pub taps: TapSet,
    /// Vocoder frames / repeated, muted or erased, over the channel's life.
    pub frames: u64,
    pub bad_frames: u64,
    /// Scrambled bursts that waited for the key (WACN / System ID / NAC) in vain.
    pub undecodable: u64,
    /// Slot packets waiting for the key (with their times, s; [`KEY_WAIT_S`]).
    waiting: VecDeque<(Vec<Packet>, f64)>,
    /// MAC PDUs decoded (PTT, END_PTT, …).
    pub mac_pdus: u64,
}

impl TdmaTracker {
    /// The system's keys changed (a container unlocked, or locked): each slot's
    /// voice from now on is decrypted with these (none, or no keys: not).
    pub fn set_keys(&mut self, keys: Option<Arc<Keyring>>) {
        self.keys = keys.filter(|k| !k.is_empty());
        for s in &mut self.slots {
            let es = s.crypt.es;
            s.set_es(es, &self.keys);
        }
    }

    /// The talkgroup each slot's call was granted for (None: no call there).
    pub fn listen(&mut self, slots: [Option<u32>; 2]) {
        for (s, tg) in self.slots.iter_mut().zip(slots) {
            if super::voice::regranted(&mut s.granted, tg, s.active, &mut s.talker) {
                let es = s.crypt.es.take();
                s.set_es(es, &self.keys);
                // (Another call's voice follows none of this one's.)
                (s.last_burst, s.missing) = (None, 0);
            }
        }
    }

    /// `keys`: the system's, to decrypt the voice it has keys for.
    pub fn new(seed: u32, keys: Option<Arc<Keyring>>) -> Self {
        TdmaTracker {
            slots: [Slot::new(mbe::lcg(seed)), Slot::new(mbe::lcg(seed ^ 0x5a5a_5a5a))],
            mask: None,
            key: None,
            keys,
            soft: true,
            taps: TapSet::NONE,
            frames: 0,
            bad_frames: 0,
            undecodable: 0,
            waiting: VecDeque::new(),
            mac_pdus: 0,
        }
    }

    /// Its decoded voice as `sound` plays it.
    pub fn sounding(mut self, sound: mbe::Sound) -> Self {
        self.slots.iter_mut().for_each(|s| s.dec.set_sound(sound));
        self
    }

    /// The talkgroup logical channel `c`'s transmission is for (its MAC_PTT's,
    /// or a voice channel user message's), when one has named it.
    pub fn talkgroup(&self, c: usize) -> Option<u32> {
        self.slots[c & 1].talkgroup
    }

    /// The encryption sync logical channel `c`'s current superframe is under
    /// (None: clear, or not known yet).
    pub fn encryption_sync(&self, c: usize) -> Option<EncryptionSync> {
        self.slots[c].crypt.es
    }

    /// The scrambler seed: NAC (the color code), System ID, WACN (from the
    /// control channel, or the voice channel's network status).
    pub fn set_key(&mut self, nac: u32, sys_id: u32, wacn: u32) {
        if self.key != Some((nac, sys_id, wacn)) {
            self.key = Some((nac, sys_id, wacn));
            self.mask = Some(xor_mask(nac, sys_id, wacn));
        }
    }

    /// One slot packet at time `t` (s); what it produced goes to `out` as
    /// (logical channel, output).
    pub fn packet(&mut self, p: &Packet, t: f64, out: &mut Vec<(usize, TrackerOut)>) {
        self.group(std::slice::from_ref(p), t, out);
    }

    /// One slot packet as several receivers framed it (a
    /// [`Group`](crate::p25::diversity::Group) of the receiver bank), the first the reference.
    /// Before the scrambling is known it waits for it ([`KEY_WAIT_S`]).
    pub fn group(&mut self, g: &[Packet], t: f64, out: &mut Vec<(usize, TrackerOut)>) {
        if let Some((nac, sys_id, wacn)) = self.mask.is_none().then(|| network_status(self.soft, g)).flatten() {
            self.set_key(nac, sys_id, wacn);
        }
        if self.mask.is_none() {
            self.waiting.push_back((g.to_vec(), t));
            while self.waiting.front().is_some_and(|(_, at)| t - at > KEY_WAIT_S) {
                let (g, at) = self.waiting.pop_front().unwrap();
                self.decode(&g, at, out);
            }
            return;
        }
        self.flush(out);
        self.decode(g, t, out);
    }

    /// The slot packets waiting for the scrambling, decoded (with it, or
    /// without it at the end of input).
    pub fn flush(&mut self, out: &mut Vec<(usize, TrackerOut)>) {
        for (g, at) in std::mem::take(&mut self.waiting) {
            self.decode(&g, at, out);
        }
    }

    /// Copies the reference's superframe slot disagrees with are left out;
    /// the rest are chosen from ([`best_burst_kind`], [`best_ambe`], a MAC
    /// PDU the first copy's that passes its CRC).
    fn decode(&mut self, g: &[Packet], t: f64, out: &mut Vec<(usize, TrackerOut)>) {
        let at = out.len();
        self.burst(g, t, out);
        out[at..].iter_mut().for_each(|(c, o)| o.talker(self.slots[*c].talker));
    }

    fn burst(&mut self, g: &[Packet], t: f64, out: &mut Vec<(usize, TrackerOut)>) {
        let Some(base) = g.first() else { return };
        let copies: Vec<&Packet> = g.iter().filter(|p| p.sf_slot == base.sf_slot).collect();
        let c = SLOT_CHANNEL[base.sf_slot];
        let kinds: Vec<i8> = copies.iter().map(|p| burst_kind(self.soft, p)).collect();
        let Some(kind) = best_burst_kind(&kinds) else { return };
        let scrambled = matches!(kind, BURST_4V | BURST_2V | BURST_SACCH_S | BURST_LCCH_S | BURST_FACCH_S);
        if scrambled && self.mask.is_none() {
            self.undecodable += 1;
            return;
        }
        // The copies that agree on it, descrambled.
        let bursts: Vec<([u8; BURST_DIBITS], Option<&[f32]>)> = copies
            .iter()
            .zip(&kinds)
            .filter(|(_, k)| **k == kind)
            .map(|(p, _)| {
                let mut x = [0u8; BURST_DIBITS];
                x.copy_from_slice(&p.dibits[10..10 + BURST_DIBITS]);
                if let (true, Some(m)) = (scrambled, self.mask.as_ref()) {
                    let at = p.sf_slot * SLOT_DIBITS;
                    for (i, v) in x.iter_mut().enumerate() {
                        *v ^= m[at + i];
                    }
                }
                (x, burst_rel(self.soft, p))
            })
            .collect();
        let p = copies[kinds.iter().position(|k| *k == kind).unwrap_or(0)];
        if kind == BURST_4V || kind == BURST_2V {
            let (x, rel) = best_ambe(&bursts, kind == BURST_4V);
            self.voice_burst(c, kind, &x, rel.as_deref(), p, t, out);
        } else if matches!(kind, BURST_SACCH_S | BURST_SACCH_U | BURST_FACCH_S | BURST_FACCH_U) {
            let sacch = matches!(kind, BURST_SACCH_S | BURST_SACCH_U);
            // A FACCH among the voice was sent instead of it: nothing lost.
            let s = &mut self.slots[c];
            if !sacch && s.last_burst.is_some() {
                s.missing += s.missed(p.sf_slot >> 1, t);
            }
            if let Some(pdu) = bursts.iter().find_map(|(x, r)| decode_acch(x, *r, !sacch)) {
                self.mac_pdus += 1;
                self.mac(c, &pdu, sacch, p, t, out);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn voice_burst(&mut self, c: usize, kind: i8, x: &[u8; BURST_DIBITS], rel: Option<&[f32]>, p: &Packet, t: f64, out: &mut Vec<(usize, TrackerOut)>) {
        let keys = &self.keys;
        let s = &mut self.slots[c];
        // Its place among the slot's five non-SACCH bursts (the framer only
        // passes packets whose slot it knows), and so in the superframe.
        let pos = p.sf_slot >> 1;
        if kind == BURST_2V {
            s.first4v = Some((pos + 1) % 5);
        }
        s.burst_id = match s.first4v {
            _ if kind == BURST_2V => 4,
            Some(f) => ((pos + 5 - f) % 5) as i32,
            None => (s.burst_id + 1) % 5,
        };
        // A 4V where the 2V should be: the 2V before it never came, and it
        // starts the next superframe (the framing moved: anchored again).
        let skipped_2v = kind == BURST_4V && s.burst_id == 4;
        if skipped_2v {
            (s.burst_id, s.first4v) = (0, Some(pos));
        }
        if !s.active || t - s.end_s > MAX_GAP_S {
            // Joined mid-transmission (no MAC_PTT heard): cipher unknown until the ESS.
            s.start(t, keys);
        }
        s.end_s = t;
        if skipped_2v || s.lost_2v(s.burst_id, t) {
            // Its ESS, the sync for the superframe after it, is gone with it:
            // wait for the next good one. Voice held for it can't be
            // decrypted now; of unknown encryption, it isn't played.
            s.crypt.es_next = None;
            s.ess_b = [None; 4];
            s.set_es(None, keys);
            if s.crypt.voice == Encryption::Unknown {
                s.held.clear();
            }
            self.bad_frames += s.release_held(c, out);
        }
        let mut lost = std::mem::take(&mut s.missing) + s.missed(pos, t);
        if skipped_2v {
            // Its superframe doesn't go on from the last burst's: another transmission's.
            lost = 0;
        }
        s.last_vb = Some((s.burst_id, t));
        if s.burst_id < 4 {
            s.ess_b[s.burst_id as usize] = Some(read_ess_b(x, rel));
        } else {
            let (ess_a, ess_a_rel) = read_ess_a(x, rel);
            let heard = s.crypt.heard(decode_ess(&s.ess_b, &ess_a, &ess_a_rel), s.active, |o| out.push((c, o)));
            s.ess_b = [None; 4];
            s.crypt.es_next = s.crypt.chain.next(s.crypt.es, heard);
            if let Some(es) = s.crypt.es_next {
                s.set_voice(Encryption::from_sync(&es), c, out);
                if es.algid != ALGID_CLEAR {
                    s.report_cipher(c, &es, out);
                    // No sync for this superframe: the ESS's, run back.
                    if s.crypt.es.is_none() {
                        s.set_es(Some(EncryptionSync { mi: prev_mi(&es.mi), ..es }), keys);
                    }
                }
            }
            self.bad_frames += s.release_held(c, out);
        }
        let at: &[usize] = if kind == BURST_4V { &VCW_AT_4V } else { &VCW_AT_2V };
        for (j, &a) in at.iter().enumerate() {
            let (d, r) = (&x[a..a + VCW_DIBITS], rel.map(|r| &r[2 * a..2 * (a + VCW_DIBITS)]));
            let v = decode_vcw(d, r);
            self.frames += 1;
            // Its frame of the superframe (none where the count is off).
            let f = match kind {
                BURST_2V => Some(16 + j),
                _ => (0..4).contains(&s.burst_id).then(|| 4 * s.burst_id as usize + j),
            };
            if self.taps.has(Tap::VoiceAir) {
                let note = air_frame(f, v.errs, 0, false, &s.crypt);
                out.push((c, TrackerOut::Tap(TapPiece::frame(Tap::VoiceAir, Codec::Ambe, &v.bits, &note))));
            }
            let a = Ambe { f, bits: v.bits, errs: v.errs, lost: std::mem::take(&mut lost), air: air_bits(d, r, &v) };
            if s.crypt.voice == Encryption::Unknown || (s.crypt.voice.encrypted() && s.crypt.keystream().is_none() && keys.is_some()) {
                s.held.push(a);
            } else {
                self.bad_frames += s.voice(c, a, out) as u64;
            }
        }
        if kind == BURST_2V {
            // The next superframe is under the ESS this one brought; lost to
            // errors, the MI it would have said follows from the last.
            let es = match s.crypt.es_next.take() {
                Some(es) => Some(es).filter(|es| es.algid != ALGID_CLEAR),
                None => s.crypt.es.map(|es| EncryptionSync { mi: next_mi(&es.mi), ..es }),
            };
            s.set_es(es, keys);
        }
    }

    fn mac(&mut self, c: usize, pdu: &MacPdu, sacch: bool, p: &Packet, t: f64, out: &mut Vec<(usize, TrackerOut)>) {
        let keys = &self.keys;
        let s = &mut self.slots[c];
        // The slot's next non-SACCH burst after this one: the superframe's
        // first after a SACCH, else the one after this FACCH's.
        let next = if sacch { 0 } else { (p.sf_slot >> 1) + 1 };
        // A protected PDU's contents are encrypted (BBAD-A §4.3): none is read
        // (nor messages() from it). Its header is clear: the opcode and offset.
        match pdu.opcode {
            MAC_PTT if !pdu.protected => {
                let ptt = parse_mac_ptt(&pdu.bytes);
                let es = EncryptionSync { algid: ptt.algid, keyid: ptt.keyid, mi: ptt.mi };
                // A SACCH may repeat the transmission's MAC_PTT ("transitional
                // cases", BBAC-1 §7.3.2): the same one starts nothing new.
                let cipher = if ptt.algid == ALGID_CLEAR { s.crypt.voice == Encryption::Clear } else { s.crypt.cipher() == Some(CipherId { algid: ptt.algid, keyid: ptt.keyid }) };
                let same = s.active && cipher && radio(ptt.source) == s.talker && (ptt.group != 0).then_some(ptt.group) == s.talkgroup;
                if !(sacch && same) {
                    // (First, so the call it isn't for ends before its cipher and talker are taken.)
                    s.named(c, ptt.group, out);
                    s.start(t, keys);
                    s.talkgroup = (ptt.group != 0).then_some(ptt.group);
                    s.set_voice(Encryption::from_sync(&es), c, out);
                    if ptt.algid != ALGID_CLEAR {
                        s.set_es(Some(es), keys);
                        s.report_cipher(c, &es, out);
                    }
                    s.talker(c, radio(ptt.source), Flags::default(), out);
                }
                s.first4v = pdu.first_4v(next).or(s.first4v);
            }
            MAC_END_PTT if !pdu.protected => {
                // Sent unscrambled with the color code (BBAC §8.4.8): a
                // co-channel system's isn't this one's (BBAC-1 §7.3.3.1).
                let end = parse_mac_end_ptt(&pdu.bytes);
                if self.key.is_none_or(|(nac, _, _)| nac as u16 == end.color_code) {
                    self.bad_frames += s.end(c, keys, out);
                }
            }
            _ => {
                if let Some(f) = pdu.first_4v(next) {
                    s.first4v = Some(f);
                }
            }
        }
        // The messages a SIGNAL / IDLE / ACTIVE / HANGTIME PDU carries (op25 decode_mac_msg).
        for m in pdu.messages() {
            match m.decode() {
                Mac::GroupVoiceUser { opts, .. } | Mac::UnitVoiceUser { opts, .. } | Mac::PhoneVoiceUser { opts, .. } => {
                    // The 4th superframe's SACCH names the inbound talker, for
                    // it to check: listeners take the first three's (BBAC §3.2.2).
                    if !(sacch && p.ultraframe == Some(3)) {
                        if let Mac::GroupVoiceUser { group, .. } = m.decode() {
                            s.named(c, group as u32, out);
                            // (Joined after its MAC_PTT.)
                            if s.active && s.talkgroup.is_none() && group != 0 {
                                s.talkgroup = Some(group as u32);
                            }
                        }
                        s.talker(c, m.talker().and_then(radio), opts.into(), out);
                    }
                    if opts.protected() {
                        out.extend(s.crypt.hint(s.active).map(|o| (c, o)));
                    }
                }
                Mac::PatchVoiceUser { .. } => {
                    if !(sacch && p.ultraframe == Some(3)) {
                        s.talker(c, m.talker().and_then(radio), Flags::default(), out);
                    }
                }
                Mac::BaseStationId(cs) if !cs.text().is_empty() => out.push((c, TrackerOut::BaseStationId(cs.text()))),
                _ => {}
            }
            if is_alias_msg(&m) {
                out.push((c, TrackerOut::AliasLc(AliasLc::MacFragment)));
            }
            if let Some(a) = s.aliases.msg(&m, s.talker, s.talkgroup) {
                out.push((c, TrackerOut::Alias(a)));
            }
            if let Some(p) = gps::mac(&m, s.talker) {
                out.push((c, TrackerOut::Position(p)));
            }
        }
        // Between transmissions: the last is over, and the next starts afresh
        // (BBAC-1 §7.3.3.2, §7.3.4).
        if matches!(pdu.opcode, MAC_HANGTIME | MAC_IDLE) && s.active {
            self.bad_frames += s.end(c, keys, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::p25::crypt::{ALGID_ADP, ALGID_AES_128, ALGID_AES_256, ALGID_DES_OFB, ALGID_TDES};
    use crate::p25::mac::{MAC_ACTIVE, MAC_END_PTT, MAC_HANGTIME, MAC_PTT};
    use crate::p25::phase2::{BURST_FACCH_S, BURST_FACCH_U, BURST_SACCH_S};
    use crate::p25::synth::{ambe, Tx2};

    const SEED: (u32, u32, u32) = (0x293, 0x1a5, 0xbee00);

    fn es(algid: u8, keyid: u16) -> EncryptionSync {
        EncryptionSync { algid, keyid, mi: [0x31, 0x4f, 0x02, 0xa7, 0x9c, 0x55, 0xe0, 0x18, 0] }
    }

    fn tx(cipher: Option<(EncryptionSync, Vec<u8>)>, superframes: usize) -> Tx2 {
        Tx2 { nac: SEED.0, sys_id: SEED.1, wacn: SEED.2, cipher, voice: (0..18 * superframes).map(ambe).collect() }
    }

    fn keyring(algid: u8, keyid: u16, key: &[u8]) -> Arc<Keyring> {
        let mut k = Keyring::default();
        k.add(algid, Some(keyid), key.to_vec(), vec![]).unwrap();
        Arc::new(k)
    }

    struct Heard {
        cipher: Vec<CipherId>,
        decrypted: usize,
        voice: Vec<([u8; 49], bool)>,
    }

    fn hear(packets: &[(Packet, f64)], keys: Option<Arc<Keyring>>) -> Heard {
        let mut t = TdmaTracker::new(1, keys);
        t.set_key(SEED.0, SEED.1, SEED.2);
        let mut out = Vec::new();
        for (p, at) in packets {
            t.packet(p, *at, &mut out);
        }
        let mut h = Heard { cipher: Vec::new(), decrypted: 0, voice: Vec::new() };
        for (c, o) in out {
            assert_eq!(c, 0);
            match o {
                TrackerOut::Cipher(id) => h.cipher.push(id),
                TrackerOut::Decrypted => h.decrypted += 1,
                TrackerOut::Audio(_, f) => h.voice.push((f.bits.try_into().unwrap(), f.erased)),
                _ => {}
            }
        }
        h
    }

    /// Clear Phase 2 voice comes through as sent (the bursts are right).
    #[test]
    fn clear_bursts_decode_as_built() {
        let t = tx(None, 2);
        let h = hear(&t.packets(), None);
        assert_eq!(h.voice.len(), t.voice.len());
        assert!(h.voice.iter().zip(&t.voice).all(|((b, e), v)| !e && b == v));
    }

    /// Every cipher, all of it: no MAC_PTT, so the first superframe is held
    /// until its ESS, and decrypted with the MI before the ESS's.
    #[test]
    fn each_cipher_decrypts_phase2_voice() {
        let key = |n: usize| (0..n).map(|i| (i * 37 + 11) as u8).collect::<Vec<u8>>();
        for (algid, len) in [(ALGID_ADP, 5), (ALGID_DES_OFB, 8), (ALGID_TDES, 24), (ALGID_AES_128, 16), (ALGID_AES_256, 32)] {
            let t = tx(Some((es(algid, 0x0009), key(len))), 4);
            let h = hear(&t.packets(), Some(keyring(algid, 0x0009, &key(len))));
            assert_eq!(h.cipher, [CipherId { algid, keyid: 0x0009 }], "{algid:#x}");
            assert_eq!(h.decrypted, 1, "{algid:#x}");
            assert_eq!(h.voice.len(), t.voice.len(), "{algid:#x}");
            for (i, (bits, erased)) in h.voice.iter().enumerate() {
                assert!(!erased && *bits == t.voice[i], "{algid:#x}: frame {i} isn't the clear voice");
            }
        }
    }

    /// No key, or the wrong one.
    #[test]
    fn without_the_key_phase2_stays_secret() {
        let t = tx(Some((es(ALGID_AES_256, 0x370E), vec![1; 32])), 3);
        for keys in [None, Some(Arc::new(Keyring::default()))] {
            let h = hear(&t.packets(), keys);
            assert_eq!((h.decrypted, h.voice.len()), (0, 0));
        }
        let h = hear(&t.packets(), Some(keyring(ALGID_AES_256, 0x370E, &[2; 32])));
        assert_eq!(h.voice.len(), 54);
        assert!(h.voice.iter().zip(&t.voice).all(|((b, _), v)| b != v));
    }

    /// ESSs that are never as the standard has them (#547; a null MI's next is null): the second says encrypted.
    #[test]
    fn odd_syncs_still_say_encrypted() {
        let h = hear(&tx(Some((EncryptionSync { mi: [0; 9], ..es(ALGID_AES_256, 0x370E) }, vec![7; 32])), 6).packets(), None);
        assert_eq!(h.cipher, [CipherId { algid: ALGID_AES_256, keyid: 0x370E }]);
        assert!(h.voice.len() <= 36, "{} frames", h.voice.len());
    }

    /// An ESS that fails its FEC: the next MI follows from the LFSR.
    #[test]
    fn a_damaged_ess_is_predicted() {
        let t = tx(Some((es(ALGID_ADP, 0x1B50), vec![9, 8, 7, 6, 5])), 4);
        let mut p = t.packets();
        // Superframe 1's 2V: 20 of its ESS-A hexbits wrong.
        for i in 0..20 {
            p[9].0.dibits[10 + 84 + 3 * i + (i > 15) as usize] ^= 1;
        }
        let mask = xor_mask(SEED.0, SEED.1, SEED.2);
        let burst = |p: &Packet| -> [u8; BURST_DIBITS] { std::array::from_fn(|i| p.dibits[10 + i] ^ mask[p.sf_slot * SLOT_DIBITS + i]) };
        let ess_b: [Option<([u8; 4], [f32; 4])>; 4] = std::array::from_fn(|b| Some(read_ess_b(&burst(&p[5 + b].0), None)));
        let (a, ar) = read_ess_a(&burst(&p[9].0), None);
        assert!(decode_ess(&ess_b, &a, &ar).is_none(), "the ESS is broken");
        let h = hear(&p, Some(keyring(ALGID_ADP, 0x1B50, &[9, 8, 7, 6, 5])));
        assert_eq!(h.voice.len(), 72);
        assert!(h.voice.iter().zip(&t.voice).all(|((b, e), v)| !e && b == v));
    }

    /// A 2V burst lost: the superframe after it is held for its own ESS,
    /// whose MI run back is its own. Only the 2V's voice is missing.
    #[test]
    fn a_lost_2v_costs_only_its_own_voice() {
        let t = tx(Some((es(ALGID_AES_128, 0x4319), vec![3; 16])), 4);
        let mut p = t.packets();
        p.remove(9);
        let h = hear(&p, Some(keyring(ALGID_AES_128, 0x4319, &[3; 16])));
        let want: Vec<&[u8; 49]> = t.voice.iter().enumerate().filter(|(i, _)| !(34..36).contains(i)).map(|(_, v)| v).collect();
        assert_eq!(h.voice.len(), want.len());
        assert!(h.voice.iter().zip(want).all(|((b, e), v)| !e && b == v));
    }

    /// The voice that never arrived is told with the first frame after it: four frames a 4V burst, two a
    /// 2V, after voice held for a sync or not. A burst sent as a FACCH instead of voice isn't lost.
    #[test]
    fn frames_that_never_arrived_are_counted() {
        let cipher = (es(ALGID_AES_128, 0x4319), vec![3; 16]);
        let lost = |tx: &Tx2, p: &[(Packet, f64)]| -> Vec<(usize, u32)> {
            let mut t = TdmaTracker::new(1, tx.cipher.as_ref().map(|(e, k)| keyring(e.algid, e.keyid, k)));
            t.set_key(SEED.0, SEED.1, SEED.2);
            let voice = outs(&mut t, p).into_iter().filter_map(|o| if let TrackerOut::Audio(_, f) = o { Some(f) } else { None }).inspect(|f| {
                // As received, its errors are the frame's.
                let air = f.air.as_ref().expect("its bits as they came");
                assert_eq!((air.bits.len(), air.errs.iter().map(|&e| e as u32).sum::<u32>()), (72, f.errs));
            });
            voice.map(|f| f.lost).enumerate().map(|(i, l)| (i, l.expect("P25 says"))).filter(|(_, l)| *l > 0).collect()
        };
        for cipher in [None, Some(cipher)] {
            let t = tx(cipher, 5);
            let without = |gone: std::ops::Range<usize>| -> Vec<(Packet, f64)> {
                t.packets().into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, p)| p).collect()
            };
            assert_eq!(lost(&t, &t.packets()), []);
            // (Bursts five a superframe, 18 frames.) A 4V; a 2V; a superframe and more.
            assert_eq!(lost(&t, &without(6..7)), [(22, 4)]);
            assert_eq!(lost(&t, &without(9..10)), [(34, 2)]);
            assert_eq!(lost(&t, &without(6..12)), [(22, 22)]);
            assert_eq!(lost(&t, &without(6..16)), [(22, 36)]);
            // In the first superframe, held for its ESS: still where it happened.
            assert_eq!(lost(&t, &without(2..3)), [(8, 4)]);
            // A FACCH in a burst's place; and one with the burst before it lost.
            let mut p = t.packets();
            p[7].0 = t.mac_packet(p[7].0.sf_slot, BURST_FACCH_S, &pdu(MAC_ACTIVE, 7, &[]), None);
            assert_eq!(lost(&t, &p), []);
            p.remove(6);
            assert_eq!(lost(&t, &p), [(22, 4)]);
        }
    }

    /// One transmission's end and the next one's start missed: what's between isn't lost voice when the
    /// slot was granted for another talkgroup by then, or the next one's superframe is seen to begin elsewhere.
    #[test]
    fn quiet_between_transmissions_is_not_lost_voice() {
        let tx = tx(None, 2);
        let lost = |first: usize, regranted: bool| -> u32 {
            let mut t = TdmaTracker::new(1, None);
            t.set_key(SEED.0, SEED.1, SEED.2);
            t.listen([Some(100), None]);
            let mut o = outs(&mut t, &tx.packets());
            if regranted {
                t.listen([Some(200), None]);
            }
            let next: Vec<_> = tx.packets_from(first).into_iter().map(|(p, at)| (p, at + 3.0 * SUPERFRAME_S)).collect();
            o.extend(outs(&mut t, &next));
            o.iter().filter_map(|o| if let TrackerOut::Audio(_, f) = o { f.lost } else { None }).sum()
        };
        assert_eq!(lost(0, false), 18, "nothing tells it from a fade");
        assert_eq!(lost(0, true), 0, "another call's");
        assert_eq!(lost(4, false), 0, "a 4V where the 2V would be");
    }

    /// A MAC PDU's octets: opcode, offset, then `rest`.
    fn pdu(opcode: u8, offset: u8, rest: &[u8]) -> Vec<u8> {
        let mut b = vec![opcode << 5 | offset << 2];
        b.extend_from_slice(rest);
        b
    }

    fn outs(t: &mut TdmaTracker, packets: &[(Packet, f64)]) -> Vec<TrackerOut> {
        let mut out = Vec::new();
        for (p, at) in packets {
            t.packet(p, *at, &mut out);
        }
        out.into_iter().map(|(_, o)| o).collect()
    }

    fn tracker() -> TdmaTracker {
        let mut t = TdmaTracker::new(1, None);
        t.set_key(SEED.0, SEED.1, SEED.2);
        t
    }

    /// A Group Voice Channel User (BBAC Figure 8-13) in a MAC_ACTIVE names
    /// the talker, emergency and all; the 4th superframe's SACCH (the
    /// inbound talker's, BBAC §3.2.2) doesn't.
    #[test]
    fn a_voice_channel_user_names_the_talker() {
        let tx = tx(None, 1);
        let vcu = |src: u32| pdu(MAC_ACTIVE, 7, &[0x01, 0x80, 0x08, 0x9f, (src >> 16) as u8, (src >> 8) as u8, src as u8]);
        let mut t = tracker();
        let mut p = tx.packets();
        p.push((tx.mac_packet(11, BURST_SACCH_S, &vcu(0x123456), Some(3)), 0.35));
        p.push((tx.mac_packet(11, BURST_SACCH_S, &vcu(0x654321), Some(0)), 0.36));
        let infos: Vec<(Option<u32>, bool)> = outs(&mut t, &p).into_iter().filter_map(|o| if let TrackerOut::Info { source, flags } = o { Some((source, flags.emergency)) } else { None }).collect();
        assert_eq!(infos, [(Some(0x654321), true)]);
    }

    /// BBAC-1 Table 8-7: a SACCH's MAC_PTT offset counts from the
    /// superframe's first burst.
    #[test]
    fn a_sacch_offset_counts_from_the_superframe_start() {
        let tx = tx(None, 1);
        let mut t = tracker();
        let ptt = pdu(MAC_PTT, 1, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0x12, 0x34, 0x56, 0x08, 0x9f]);
        outs(&mut t, &[(tx.mac_packet(11, BURST_SACCH_S, &ptt, Some(0)), 0.0)]);
        assert_eq!(t.slots[0].first4v, Some(1));
        assert_eq!((t.slots[0].talker, t.slots[0].talkgroup), (Some(0x123456), Some(0x089f)));
    }

    /// A MAC_PTT naming another talkgroup than the slot's grant says so,
    /// before the cipher and talker it brings; its own says nothing.
    #[test]
    fn a_mac_ptt_for_another_talkgroup_is_told_first() {
        let tx = tx(None, 1);
        let ptt = pdu(MAC_PTT, 1, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0x84, 0x12, 0x34, 0x12, 0x34, 0x56, 0x08, 0x9f]);
        let heard = |granted: u32| {
            let mut t = tracker();
            t.listen([Some(granted), None]);
            outs(&mut t, &[(tx.mac_packet(11, BURST_SACCH_S, &ptt, Some(0)), 0.0)])
        };
        assert!(!heard(0x089f).iter().any(|o| matches!(o, TrackerOut::Talkgroup(_))));
        let o = heard(401);
        assert!(matches!(o.first(), Some(TrackerOut::Talkgroup(0x089f))), "{o:?}");
        assert!(o.iter().any(|o| matches!(o, TrackerOut::Cipher(_))));
    }

    /// Hangtime ends the transmission (BBAC-1 §7.3.4): the next one isn't
    /// taken for its continuation.
    #[test]
    fn hangtime_ends_the_transmission() {
        let tx = tx(None, 1);
        let mut t = tracker();
        outs(&mut t, &tx.packets());
        assert!(t.slots[0].active);
        outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_S, &pdu(MAC_HANGTIME, 7, &[]), Some(0)), 0.4)]);
        assert!(!t.slots[0].active);
    }

    /// A co-channel system's MAC_END_PTT (another color code, BBAC §8.4.8)
    /// ends nothing here; this one's ends the transmission, once.
    #[test]
    fn another_systems_end_ptt_is_ignored() {
        let tx = tx(None, 1);
        let end = |cc: u16| pdu(MAC_END_PTT, 7, &[(cc >> 8) as u8, cc as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x12, 0x34, 0x56, 0x08, 0x9f]);
        let ended = |o: &[TrackerOut]| o.iter().filter(|o| matches!(o, TrackerOut::Ended)).count();
        let mut t = tracker();
        outs(&mut t, &tx.packets());
        assert_eq!(ended(&outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_U, &end(0x111), None), 0.4)])), 0);
        assert!(t.slots[0].active, "another system's");
        assert_eq!(ended(&outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_U, &end(SEED.0 as u16), None), 0.4)])), 1);
        assert!(!t.slots[0].active);
        assert_eq!(ended(&outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_U, &end(SEED.0 as u16), None), 0.5)])), 0, "repeated: nothing more");
    }

    /// A Harris talker alias (MAC message 0xA8, MFID 0xA4) often comes after
    /// the transmission's MAC_END_PTT, in the hangtime that follows: it names
    /// the radio that just talked, until the next transmission names another.
    #[test]
    fn a_harris_alias_after_end_ptt_names_the_last_talker() {
        let tx = tx(None, 1);
        let cc = SEED.0 as u16;
        let ptt = |src: u32| pdu(MAC_PTT, 1, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, (src >> 16) as u8, (src >> 8) as u8, src as u8, 0x08, 0x9f]);
        let end = pdu(MAC_END_PTT, 7, &[(cc >> 8) as u8, cc as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x12, 0x34, 0x56, 0x08, 0x9f]);
        let alias = pdu(MAC_HANGTIME, 7, &[0xa8, 0xa4, 11, b'M', b'E', b'D', b'I', b'C', b' ', b'4', b'1']);
        let aliases = |o: Vec<TrackerOut>| o.into_iter().filter_map(|o| if let TrackerOut::Alias(a) = o { Some((a.unit, a.alias)) } else { None }).collect::<Vec<_>>();
        let mut t = tracker();
        let o = outs(&mut t, &[
            (tx.mac_packet(11, BURST_SACCH_S, &ptt(0x123456), Some(0)), 0.0),
            (tx.mac_packet(0, BURST_FACCH_U, &end, None), 0.4),
        ]);
        assert!(o.iter().any(|o| matches!(o, TrackerOut::Ended)) && !t.slots[0].active);
        // Twice: hangtime after hangtime still names it.
        for at in [0.45, 0.5] {
            let o = outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_S, &alias, Some(0)), at)]);
            assert_eq!(aliases(o), [(0x123456, "MEDIC 41".to_string())], "at {at}");
        }
        // Its position (MAC message 0xAA, SDRTrunk's L3Harris sample) too.
        let gps = pdu(MAC_HANGTIME, 7, &[0xaa, 0xa4, 0x11, 0x06, 0xcc, 0x03, 0x1e, 0x15, 0x0e, 0x8a, 0x53, 0xc0, 0xe6, 0x92, 0x00, 0x06, 0x1c]);
        let o = outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_S, &gps, Some(0)), 0.55)]);
        assert_eq!(o.iter().filter_map(|o| if let TrackerOut::Position(p) = o { Some(p.unit) } else { None }).collect::<Vec<_>>(), [0x123456]);
        // The slot granted to another call: the last talker isn't its.
        t.listen([Some(401), None]);
        let o = outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_S, &alias, Some(0)), 0.6)]);
        assert_eq!(aliases(o), []);
        // The next transmission's talker is another radio: the alias is its.
        let o = outs(&mut t, &[
            (tx.mac_packet(11, BURST_SACCH_S, &ptt(0x0a0b0c), Some(1)), 1.0),
            (tx.mac_packet(0, BURST_FACCH_S, &alias, Some(1)), 1.1),
        ]);
        assert_eq!(aliases(o), [(0x0a0b0c, "MEDIC 41".to_string())]);
    }

    /// A protected MAC PDU (BBAD-A §4.3) is discarded: its contents,
    /// encrypted, start, name and tell nothing. The same in the clear do.
    #[test]
    fn a_protected_mac_pdu_is_discarded() {
        let tx = tx(None, 1);
        let noise: Vec<u8> = (0..17).map(|i| (i * 73 + 29) as u8).collect();
        let vcu = [0x01, 0x80, 0x08, 0x9f, 0x12, 0x34, 0x56];
        let heard = |p: u8| {
            let mut t = tracker();
            let ptt = [&[MAC_PTT << 5 | 1 << 2 | p][..], &noise].concat();
            let active = [&[MAC_ACTIVE << 5 | 7 << 2 | p][..], &vcu].concat();
            let o = outs(&mut t, &[(tx.mac_packet(11, BURST_SACCH_S, &ptt, Some(0)), 0.0), (tx.mac_packet(11, BURST_SACCH_S, &active, Some(1)), 0.1)]);
            (o, t.slots[0].active, t.slots[0].talker, t.slots[0].first4v)
        };
        let (o, active, talker, first4v) = heard(0);
        assert!(active && talker.is_some() && first4v.is_some());
        assert!(o.iter().any(|o| matches!(o, TrackerOut::Cipher(_))) && o.iter().any(|o| matches!(o, TrackerOut::Info { .. })));
        let (o, active, talker, first4v) = heard(1);
        assert!(o.is_empty(), "{o:?}");
        assert_eq!((active, talker, first4v), (false, None, Some(1)), "the header's offset is clear");
    }

    /// A protected MAC_END_PTT's color code can't be read: it ends nothing.
    /// Hangtime's opcode is in the clear header: it still ends the transmission.
    #[test]
    fn a_protected_end_ptt_ends_nothing_and_hangtime_still_ends() {
        let tx = tx(None, 1);
        let cc = SEED.0 as u16;
        let end = [&[MAC_END_PTT << 5 | 7 << 2 | 1, (cc >> 8) as u8, cc as u8][..], &[0; 14]].concat();
        let mut t = tracker();
        outs(&mut t, &tx.packets());
        let o = outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_U, &end, None), 0.4)]);
        assert!(t.slots[0].active && !o.iter().any(|o| matches!(o, TrackerOut::Ended)));
        let o = outs(&mut t, &[(tx.mac_packet(0, BURST_FACCH_S, &[MAC_HANGTIME << 5 | 7 << 2 | 1], Some(0)), 0.5)]);
        assert!(!t.slots[0].active && o.iter().any(|o| matches!(o, TrackerOut::Ended)));
    }

    /// A protected Network Status Broadcast doesn't seed the scrambling.
    #[test]
    fn a_protected_network_status_names_nothing() {
        let (w, sy, cc) = (SEED.2, SEED.1, SEED.0);
        let nsb = [0x7b, 0x01, (w >> 12) as u8, (w >> 4) as u8, ((w & 0xf) << 4 | sy >> 8) as u8, sy as u8, 0x10, 0x01, 0x70, (cc >> 8) as u8, cc as u8];
        let tx = tx(None, 1);
        let heard = |p: u8| {
            let mut t = TdmaTracker::new(1, None);
            let mut pk = vec![(tx.mac_packet(0, BURST_FACCH_U, &[&[MAC_ACTIVE << 5 | 7 << 2 | p][..], &nsb].concat(), None), 0.0)];
            pk.extend(tx.packets());
            outs(&mut t, &pk).into_iter().filter(|o| matches!(o, TrackerOut::Audio(..))).count()
        };
        assert_eq!((heard(0), heard(1)), (18, 0));
    }

    /// An encrypted transmission after a protected MAC_PTT: its cipher is
    /// the ESS's, not one read from the PTT's encrypted contents.
    #[test]
    fn a_protected_mac_ptt_leaves_the_cipher_to_the_ess() {
        let t = tx(Some((es(ALGID_AES_256, 0x370E), vec![1; 32])), 3);
        let noise: Vec<u8> = (0..17).map(|i| (i * 73 + 29) as u8).collect();
        let ptt = [&[MAC_PTT << 5 | 1 << 2 | 1][..], &noise].concat();
        let mut p = vec![(t.mac_packet(11, BURST_SACCH_S, &ptt, Some(0)), 0.0)];
        p.extend(t.packets().into_iter().map(|(q, at)| (q, at + 0.01)));
        let h = hear(&p, Some(keyring(ALGID_AES_256, 0x370E, &[1; 32])));
        assert_eq!(h.cipher, [CipherId { algid: ALGID_AES_256, keyid: 0x370E }]);
        assert_eq!((h.decrypted, h.voice.len()), (1, t.voice.len()));
        assert!(h.voice.iter().zip(&t.voice).all(|((b, e), v)| !e && b == v));
    }

    /// The voice channel's own Network Status Broadcast (BBAC Figure 8-47,
    /// sent unscrambled) seeds the scrambling before the control channel does.
    #[test]
    fn the_voice_channel_names_its_scrambling() {
        let tx = tx(None, 1);
        let (w, sy, cc) = (SEED.2, SEED.1, SEED.0);
        let nsb = [0x7b, 0x01, (w >> 12) as u8, (w >> 4) as u8, ((w & 0xf) << 4 | sy >> 8) as u8, sy as u8, 0x10, 0x01, 0x70, (cc >> 8) as u8, cc as u8];
        let mut t = TdmaTracker::new(1, None);
        let mut p = vec![(tx.mac_packet(0, BURST_FACCH_U, &pdu(MAC_ACTIVE, 7, &nsb), None), 0.0)];
        p.extend(tx.packets());
        let heard = outs(&mut t, &p).into_iter().filter(|o| matches!(o, TrackerOut::Audio(..))).count();
        assert_eq!((t.undecodable, heard), (0, 18));
    }

    /// Voice heard before the control channel names the scrambling waits
    /// for it, and is heard once it does.
    #[test]
    fn voice_waits_for_the_scrambling() {
        let tx = tx(None, 1);
        let mut t = TdmaTracker::new(1, None);
        let audio = |o: &[TrackerOut]| o.iter().filter(|o| matches!(o, TrackerOut::Audio(..))).count();
        let p = tx.packets();
        let (first, rest) = p.split_at(p.len() / 2);
        assert_eq!(audio(&outs(&mut t, first)), 0, "nothing yet");
        t.set_key(SEED.0, SEED.1, SEED.2);
        assert_eq!((audio(&outs(&mut t, rest)), t.undecodable), (18, 0));
    }

    /// Without it, packets go on after a while, their scrambled bursts lost.
    #[test]
    fn packets_wait_for_the_scrambling_only_so_long() {
        let p = tx(None, 1).packets();
        let mut t = TdmaTracker::new(1, None);
        outs(&mut t, &p);
        assert_eq!(t.undecodable, 0, "all waiting");
        t.flush(&mut Vec::new());
        let lost = t.undecodable;
        assert!(lost > 0);
        // A packet this much later: the others have waited long enough.
        let mut t = TdmaTracker::new(1, None);
        let late = (p[0].0.clone(), p[p.len() - 1].1 + KEY_WAIT_S + 0.1);
        outs(&mut t, &[p.as_slice(), &[late]].concat());
        assert_eq!(t.undecodable, lost);
    }

    /// A slot nobody records is vocoded all the same (the engine keeps its
    /// voice for a call put on it later), and says whose it is.
    #[test]
    fn an_unrecorded_slot_is_vocoded_and_named() {
        let tx = tx(None, 1);
        let vcu = pdu(MAC_ACTIVE, 7, &[0x01, 0x80, 0x08, 0x9f, 0x12, 0x34, 0x56]);
        let mut t = tracker();
        t.listen([None, Some(101)]);
        let mut p = tx.packets();
        p.push((tx.mac_packet(11, BURST_SACCH_S, &vcu, Some(0)), 0.36));
        assert_eq!(outs(&mut t, &p).iter().filter(|o| matches!(o, TrackerOut::Audio(..))).count(), 18, "for a call put on it later");
        assert_eq!(t.talkgroup(0), Some(0x089f), "joined after its MAC_PTT: a voice channel user names it");
    }
}

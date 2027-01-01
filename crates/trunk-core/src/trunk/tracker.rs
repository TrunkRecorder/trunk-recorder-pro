//! One voice channel's call tracker (Phase 1): HDU / LDU1 / LDU2 / TDU(LC)
//! frames → encryption and link-control state → IMBE vocoder → audio.
//! Takes receiver-diversity groups: header fields from the best NID, link
//! control / encryption sync from whichever copy decodes, each codeword from
//! the receiver the soft decoder trusted most.

use super::frames::{on_grid, AirBits, Codec, VoiceFrame, MAX_GAP_S};
use crate::mbe::{self, Kind, FRAME_SAMPLES};
use crate::p25::alias::{is_alias_lcw, AliasLc, LcAliases};
use crate::p25::crypt::{imbe_voice, next_mi, prev_mi, Keyring, Phase};
use crate::p25::diversity::{best_es, best_frame, best_hdu, best_imbe_of, best_lc, Group};
use crate::p25::frame::{HDU, LDU1, LDU2, TDU, TDULC};
use crate::p25::gps::LcPositions;
use crate::p25::lc::{self, Lc, LinkControl};
use crate::p25::voice::{decode_tdulc, imbe_bits_to_params, imbe_params_to_bits, ldu_codeword, ldu_codeword_end_bit, EncryptionSync, ALGID_CLEAR};
use super::calls::Flags;
use super::taps::{AirFrame, Tap, TapPiece, TapSet};
use super::voice::{Crypt, Encryption, TrackerOut};
use std::sync::Arc;

/// An LDU's length, s (1728 symbols at 4800 baud).
const LDU_S: f64 = 0.18;
/// A frame starting this soon after an LDU did, s, is the one right after it: none was missed between.
const NEXT_FRAME_S: f64 = 1.5 * LDU_S;
/// The longest fade a transmission is known again after, s ([`VoiceTracker::goes_on`]). A radio sends its LDUs
/// on a beat of its own, LDU1 and LDU2 in turn, so another transmission's first would pass for the next of
/// this one's about one time in 60. (Longer than other protocols' [`MAX_GAP_S`](super::frames::MAX_GAP_S):
/// a repeater's slots keep one beat whoever talks.)
const FADE_S: f64 = 3.0;

/// A unit address that names a radio: not "no one" or "everyone" (BAAC-C §2.4).
fn radio(id: u32) -> Option<u32> {
    (id != 0 && id != 0xff_ffff).then_some(id)
}

/// An IMBE frame as it came.
struct Imbe {
    /// 0: LDU1, 1: LDU2.
    ldu: usize,
    /// Its place in the LDU, 0..9.
    k: usize,
    u: [u32; 8],
    e0: u32,
    errs: u32,
    erased: bool,
    /// Frames before it that never arrived.
    lost: u32,
    /// Its bits as they came.
    air: AirBits,
}

pub struct VoiceTracker {
    dec: mbe::Decoder,
    active: bool,
    /// Its encryption: the syncs the HDU and each LDU2 bring.
    crypt: Crypt,
    /// The system's keys.
    keys: Option<Arc<Keyring>>,
    /// The last LDU's DUID and time, to notice LDUs that never arrived.
    last_ldu: Option<(u8, f64)>,
    /// Voice held for an LDU2's sync: encrypted with no sync (joined late,
    /// or the last LDU2 lost), its sync the next superframe's and the LFSR
    /// run back this one's; or of unknown encryption (joined late), until a
    /// sync says.
    held: Vec<Imbe>,
    /// Frames that never arrived, not yet told with the frame after them ([`VoiceFrame::lost`]).
    lost: u32,
    /// How many of the last LDU's frames at its end are doubtful ([`mbe::imbe_doubtful`]). A radio that
    /// unkeys inside an LDU leaves the rest of it to be filled, and sites fill it with patterns that are
    /// no voice: before a terminator they are that filler ([`TrackerOut::Filler`]), before anything
    /// else damaged voice.
    doubtful: usize,
    /// The group link control named, and whether it was Motorola's patch
    /// word (a supergroup, where the standard's word names a member).
    tgid: Option<u32>,
    patch_word: bool,
    /// The talkgroup the channel was granted for: a key by talkgroup is
    /// found with it before link control names the group.
    granted: Option<u32>,
    /// A conventional channel's ([`Self::conventional`]).
    conventional: bool,
    /// A unit-to-unit call's target.
    target: Option<u32>,
    /// The unit link control named for the current transmission.
    talker: Option<u32>,
    aliases: LcAliases,
    positions: LcPositions,
    call_frames: u64,
    end_s: f64,
    /// The taps on: [`Tap::VoiceAir`] is this decoder's.
    taps: TapSet,
    /// Vocoder frames / repeated or muted, over the channel's life.
    pub frames: u64,
    pub bad_frames: u64,
}

/// What [`Tap::VoiceAir`] says of a P25 frame as it was sent: frame `n` of its superframe,
/// under the encryption `crypt` knows of so far.
pub(super) fn air_frame(n: Option<usize>, errs: u32, e0: u32, erased: bool, crypt: &Crypt) -> AirFrame {
    let es = crypt.es;
    AirFrame {
        n: n.map(|n| n as u8),
        errs,
        e0,
        erased,
        encrypted: crypt.voice.known(),
        algid: es.map(|es| es.algid),
        keyid: es.map(|es| es.keyid),
        mi: es.map(|es| AirFrame::hex(&es.mi)),
    }
}

impl VoiceTracker {
    /// `keys`: the system's, to decrypt the voice it has keys for.
    pub fn new(rng: mbe::Rng, sound: mbe::Sound, keys: Option<Arc<Keyring>>) -> Self {
        VoiceTracker {
            dec: mbe::Decoder::new(rng, sound),
            active: false,
            crypt: Crypt::new(Phase::One),
            keys,
            last_ldu: None,
            held: Vec::new(),
            lost: 0,
            doubtful: 0,
            tgid: None,
            patch_word: false,
            granted: None,
            conventional: false,
            target: None,
            talker: None,
            aliases: LcAliases::default(),
            positions: LcPositions::default(),
            call_frames: 0,
            end_s: 0.0,
            taps: TapSet::NONE,
            frames: 0,
            bad_frames: 0,
        }
    }

    /// With these taps on.
    pub fn tapped(mut self, taps: TapSet) -> Self {
        self.taps = taps;
        self
    }

    /// On a conventional channel (or not): what the standard keeps for trunked ones isn't read
    /// there (a unit-to-unit word's service options, BAAD-B §6.4.1.1).
    pub fn conventional(mut self, conventional: bool) -> Self {
        self.conventional = conventional;
        self
    }

    /// The talkgroup link control named for the current transmission.
    pub fn talkgroup(&self) -> Option<u32> {
        self.tgid
    }

    /// A unit-to-unit call's target, as link control named it.
    pub fn target(&self) -> Option<u32> {
        self.target
    }

    /// The talkgroup the channel was granted for (None: not a trunked call).
    pub fn set_granted(&mut self, tg: Option<u32>) {
        if super::voice::regranted(&mut self.granted, tg, self.active, &mut self.talker) {
            let es = self.crypt.es;
            self.set_es(es);
        }
    }

    /// The encryption sync the current superframe's voice is under (None:
    /// clear, or not known yet).
    pub fn encryption_sync(&self) -> Option<EncryptionSync> {
        self.crypt.es
    }

    /// A frame group at time `t` (s, sample clock).
    pub fn group(&mut self, g: &Group, t: f64, out: &mut Vec<TrackerOut>) {
        let at = out.len();
        self.frames_of(g, t, out);
        out[at..].iter_mut().for_each(|o| o.talker(self.talker));
    }

    fn frames_of(&mut self, g: &Group, t: f64, out: &mut Vec<TrackerOut>) {
        let best = best_frame(g);
        match best.nid.duid {
            HDU => {
                self.end(out);
                let h = best_hdu(g);
                // (One whose sync isn't plausible may be a miscorrection: its talkgroup isn't taken.)
                self.start(t, h.filter(|h| h.es.plausible()).map(|h| h.tgid as u32).filter(|&tg| tg != 0));
                // The HDU's sync is the first superframe's; without it, the
                // first LDU2 says what the voice is.
                if let Some(es) = self.crypt.heard(h.map(|h| h.es), true, |o| out.push(o)) {
                    self.set_voice(Encryption::from_sync(&es), out);
                    if es.algid != ALGID_CLEAR {
                        self.set_es(Some(es));
                        self.report_cipher(&es, out);
                    }
                }
            }
            LDU1 | LDU2 => {
                let goes_on = self.goes_on(best.nid.duid, t);
                self.touch(t, goes_on, out);
                if self.lost_ldu2(best.nid.duid, t) {
                    // Its sync is gone with it: wait for the next good one.
                    // Voice held for it can't be decrypted now.
                    self.crypt.es_next = None;
                    self.set_es(None);
                    self.release_held(out);
                }
                let mut lost = if goes_on { self.missed_ldus(t) * 9 } else { 0 };
                self.last_ldu = Some((best.nid.duid, t));
                if best.nid.duid == LDU1 {
                    if let Some(lc) = best_lc(g) {
                        self.link_control(lc, t, out);
                    }
                    if self.last_ldu.is_none() {
                        // Another group's transmission, begun with this LDU: nothing of it was lost before.
                        lost = 0;
                    }
                } else {
                    let heard = self.crypt.heard(best_es(g), self.active, |o| out.push(o));
                    self.crypt.es_next = self.crypt.chain.next(self.crypt.es, heard);
                    if let Some(es) = self.crypt.es_next {
                        self.set_voice(Encryption::from_sync(&es), out);
                        if es.algid != ALGID_CLEAR {
                            self.report_cipher(&es, out);
                            // No sync for this superframe: the LDU2's, run back.
                            if self.crypt.es.is_none() {
                                self.set_es(Some(EncryptionSync { mi: prev_mi(&es.mi), ..es }));
                            }
                        }
                    }
                    self.release_held(out);
                }
                // A cut frame (the next sync came early, in every receiver):
                // from the first codeword that fails its FEC or runs past the
                // cut, nothing is trusted — erasures.
                let complete = g.iter().any(|f| f.complete);
                let cut_at = (!complete).then(|| best.raw.len());
                let chosen = best_imbe_of(g);
                let ldu = (best.nid.duid == LDU2) as usize;
                let mut erased = false;
                self.doubtful = 0;
                for (k, (p, from)) in chosen.iter().enumerate() {
                    if cut_at.is_some_and(|c| p.errs > 2 || ldu_codeword_end_bit(k) >= c) {
                        erased = true;
                    }
                    let (cw, rel) = ldu_codeword(&g[*from], k);
                    let air = AirBits::new(cw.to_vec(), if g[*from].raw_soft.is_empty() { &[] } else { &rel }, p.word_errs.to_vec());
                    self.voice_frame(Imbe { ldu, k, u: p.u, e0: p.e0, errs: p.errs, erased, lost: std::mem::take(&mut lost), air }, out);
                }
                if best.nid.duid == LDU2 {
                    self.next_superframe();
                }
            }
            TDU | TDULC => {
                // Link control from whichever receiver's copy decodes. Motorola
                // sends talker aliases here, in the terminators after the voice.
                let lc = g.iter().filter(|f| f.nid.duid == TDULC).find_map(|f| decode_tdulc(f, true));
                if let Some(lc) = lc {
                    let sign = if lc.protected {
                        AliasLc::Protected
                    } else if is_alias_lcw(&lc.raw) {
                        AliasLc::Fragment
                    } else {
                        AliasLc::Clear
                    };
                    out.push(TrackerOut::AliasLc(sign));
                }
                if let Some(lc) = lc.filter(|lc| !lc.protected) {
                    if self.active && self.tgid.is_none() {
                        self.tgid = lc.group().filter(|&g| g != 0);
                    }
                    // (A call termination, AABF-D §7.3.8, ends no call here:
                    // Motorola sends one after every transmission, the channel
                    // released between talkers, and a call is the talkgroup's
                    // conversation until it has been quiet for the timeout.)
                    self.other_lc(&lc, out);
                }
                // Voice still waiting for a sync that won't come.
                self.release_held(out);
                self.filler(t, out);
                self.end(out);
                if self.active {
                    out.push(TrackerOut::Ended);
                }
                self.active = false;
                self.set_es(None);
                self.last_ldu = None;
            }
            _ => {}
        }
    }

    /// LDU1's link control. Encrypted (P), it is readable with the
    /// superframe's keystream (AAAD-B Table 5-2); what it says then fills in
    /// what clear words would, but doesn't start a new transmission.
    fn link_control(&mut self, lc: LinkControl, t: f64, out: &mut Vec<TrackerOut>) {
        let mut lc = lc;
        let mut clear = true;
        if lc.protected {
            match self.crypt.keystream() {
                Some(ks) => {
                    let mut w = lc.raw;
                    ks.apply_lc(&mut w);
                    w[0] &= 0x7f;
                    lc = lc::parse(&w);
                    clear = false;
                }
                None => return self.hint(out),
            }
        }
        match lc.msg {
            Lc::GroupVoiceUser { .. } | Lc::PatchVoiceUser { .. } | Lc::UnitVoiceUser { .. } | Lc::PhoneVoiceUser { .. } => self.voice_user(&lc, clear, t, out),
            // The full ID of a talker the voice user word couldn't address.
            Lc::SourceIdExtension { id, .. } => {
                if let (None, Some(id)) = (self.talker, radio(id)) {
                    self.talker = Some(id);
                    out.push(TrackerOut::Info { source: Some(id), flags: Flags { encrypted: self.crypt.voice.encrypted(), ..Default::default() } });
                }
            }
            _ => self.other_lc(&lc, out),
        }
    }

    /// A voice channel user word: the call's group (or target) and talker.
    fn voice_user(&mut self, lc: &LinkControl, clear: bool, t: f64, out: &mut Vec<TrackerOut>) {
        let group = lc.group().filter(|&g| g != 0);
        let patch = matches!(lc.msg, Lc::PatchVoiceUser { .. });
        // (First, so the call it isn't for ends before its talker is taken.)
        if let Some(o) = group.filter(|_| clear).and_then(|g| super::voice::reassigned(self.granted, g)) {
            out.push(o);
        }
        if let (Some(cur), Some(g)) = (self.tgid, group) {
            // Another group mid-transmission: a new one, its HDU lost. (Not
            // a patch's supergroup word between its member's: one call.)
            if clear && cur != g && patch == self.patch_word && self.call_frames > 0 {
                self.end(out);
                self.start(t, None);
            }
        }
        if group.is_some() && (clear || self.tgid.is_none()) {
            (self.tgid, self.patch_word) = (group, patch);
        }
        if let Some(target) = lc.target() {
            self.target = radio(target);
        }
        let source = lc.source().and_then(radio);
        if source.is_some() {
            self.talker = source;
        }
        // Conventional, a unit-to-unit word's service options are reserved
        // (BAAD-B §6.4.1.1): there is no conventional unit-to-unit emergency.
        let reserved = self.conventional && matches!(lc.msg, Lc::UnitVoiceUser { .. });
        let opts = if reserved { Default::default() } else { lc.opts().unwrap_or_default() };
        if opts.protected() {
            self.hint(out);
        }
        // (Encrypted as the voice is: a sync overrules the word's protected bit.)
        let flags = Flags { encrypted: self.crypt.voice.encrypted(), ..opts.into() };
        out.push(TrackerOut::Info { source, flags });
    }

    /// Words of the manufacturers' own: talker aliases and positions.
    fn other_lc(&mut self, lc: &LinkControl, out: &mut Vec<TrackerOut>) {
        if let Some(a) = self.aliases.lcw(&lc.raw, self.talker, self.tgid) {
            out.push(TrackerOut::Alias(a));
        }
        if let Some(p) = self.positions.lcw(&lc.raw, lc.mfid, self.talker) {
            out.push(TrackerOut::Position(p));
        }
        if let Lc::BaseStationId(c) = lc.msg {
            let c = c.text();
            if !c.is_empty() {
                out.push(TrackerOut::BaseStationId(c));
            }
        }
    }

    /// Link control says the voice is encrypted: until a sync says.
    fn hint(&mut self, out: &mut Vec<TrackerOut>) {
        out.extend(self.crypt.hint(self.active));
    }

    fn set_voice(&mut self, v: Encryption, out: &mut Vec<TrackerOut>) {
        out.extend(self.crypt.set_voice(v, self.active));
    }

    fn start(&mut self, t: f64, tgid: Option<u32>) {
        self.dec.reset();
        self.active = true;
        self.tgid = tgid;
        self.patch_word = false;
        self.target = None;
        self.talker = None;
        self.crypt.reset();
        self.set_es(None);
        self.last_ldu = None;
        self.held.clear();
        self.lost = 0;
        self.end_s = t;
        self.call_frames = 0;
    }

    /// The transmission is over: its key's verdict, if none came yet.
    fn end(&mut self, out: &mut Vec<TrackerOut>) {
        out.extend(self.crypt.end());
    }

    /// An LDU2's voice is done: the next superframe is under the sync it
    /// brought. Lost to errors, the MI it would have said follows from the
    /// last one (the MI LFSR).
    fn next_superframe(&mut self) {
        let es = match self.crypt.es_next.take() {
            Some(es) => Some(es).filter(|es| es.algid != ALGID_CLEAR),
            None => self.crypt.es.map(|es| EncryptionSync { mi: next_mi(&es.mi), ..es }),
        };
        self.set_es(es);
    }

    /// The system's keys changed (a container unlocked, or locked): the voice
    /// from now on, a call in progress too, is decrypted with these (none, or
    /// no keys: not).
    pub fn set_keys(&mut self, keys: Option<Arc<Keyring>>) {
        self.keys = keys.filter(|k| !k.is_empty());
        let es = self.crypt.es;
        self.set_es(es);
    }

    /// The voice from now on is under `es`: its keystream, when the system
    /// has the key (by talkgroup: link control's, or the grant's).
    fn set_es(&mut self, es: Option<EncryptionSync>) {
        self.crypt.set_es(es, &self.keys, self.tgid.or(self.granted));
    }

    /// LDUs that never arrived between the transmission's last and one now, at `t`.
    fn missed_ldus(&self, t: f64) -> u32 {
        self.last_ldu.map_or(0, |(_, lt)| super::frames::blocks_missed(lt, t, LDU_S))
    }

    /// Whether an LDU of kind `duid` is the one due after those missed since the last.
    fn due(&self, last: u8, duid: u8, t: f64) -> bool {
        (duid == last) == (self.missed_ldus(t) % 2 == 1)
    }

    /// Whether an LDU at `t` goes on with the transmission of the last one: on its beat, and the kind due there.
    /// Else another transmission's, the end of this one and its own start missed.
    fn goes_on(&self, duid: u8, t: f64) -> bool {
        self.last_ldu.is_some_and(|(last, lt)| t - lt <= FADE_S && on_grid(lt, t, LDU_S) && self.due(last, duid, t))
    }

    /// Whether an LDU2 went missing since the last LDU (an LDU1 after an
    /// LDU1, or a gap with an LDU2 in it): the sync it carried is lost.
    fn lost_ldu2(&self, duid: u8, t: f64) -> bool {
        let Some((last, _)) = self.last_ldu else { return false };
        let missed = self.missed_ldus(t);
        !self.due(last, duid, t) || missed >= if last == LDU1 { 1 } else { 2 }
    }

    fn report_cipher(&mut self, es: &EncryptionSync, out: &mut Vec<TrackerOut>) {
        out.extend(self.crypt.report_cipher(es, self.active));
    }

    fn touch(&mut self, t: f64, goes_on: bool, out: &mut Vec<TrackerOut>) {
        if self.active && t - self.end_s > MAX_GAP_S {
            if goes_on {
                // The same one: but its voice, and the errors in it, are too long ago to smooth what comes with.
                self.dec.reset();
            } else {
                // Quiet with no terminator: the next transmission re-learns its cipher.
                self.end(out);
                self.active = false;
            }
        }
        if !self.active {
            self.start(t, None);
        }
        self.end_s = t;
    }

    /// Vocode the voice held for a sync: decrypted if one came, clear if
    /// none said otherwise.
    fn release_held(&mut self, out: &mut Vec<TrackerOut>) {
        for f in std::mem::take(&mut self.held) {
            self.vocode(f, out);
        }
    }

    /// A terminator at `t`: right after the last LDU, that one's doubtful end was filler. (With an LDU
    /// missed between them, the voice went on past it.)
    fn filler(&mut self, t: f64, out: &mut Vec<TrackerOut>) {
        let n = std::mem::take(&mut self.doubtful);
        if n > 0 && self.last_ldu.is_some_and(|(_, lt)| t - lt <= NEXT_FRAME_S) {
            out.push(TrackerOut::Filler(n));
        }
    }

    /// An IMBE frame: vocoded, or held for a sync: when it's encrypted under
    /// none yet and there are keys, or nothing has said yet whether it is.
    fn voice_frame(&mut self, f: Imbe, out: &mut Vec<TrackerOut>) {
        self.frames += 1;
        self.call_frames += 1;
        if self.taps.has(Tap::VoiceAir) {
            let note = air_frame(Some(f.ldu * 9 + f.k), f.errs, f.e0, f.erased, &self.crypt);
            out.push(TrackerOut::Tap(TapPiece::frame(Tap::VoiceAir, Codec::Imbe, &imbe_params_to_bits(&f.u), &note)));
        }
        if f.errs == 0 && !f.erased {
            out.extend(self.crypt.tell(imbe_voice(&f.u), self.active));
        }
        let unsure = self.crypt.voice == Encryption::Unknown;
        let waiting = self.crypt.voice.encrypted() && self.crypt.keystream().is_none() && self.keys.is_some();
        if f.ldu == 0 && (unsure || waiting) {
            self.held.push(f);
            return;
        }
        self.vocode(f, out);
    }

    fn vocode(&mut self, f: Imbe, out: &mut Vec<TrackerOut>) {
        let Imbe { ldu, k, u, e0, errs, mut erased, lost, air } = f;
        self.lost += lost;
        let mut bits = imbe_params_to_bits(&u);
        if self.crypt.voice.encrypted() {
            match self.crypt.keystream() {
                Some(ks) => {
                    ks.apply_p1(ldu, k, &mut bits);
                    let (play, told) = self.crypt.decrypted(Some(imbe_voice(&imbe_bits_to_params(&bits))));
                    out.extend(told);
                    if !play {
                        return;
                    }
                }
                None if self.crypt.decrypting => {
                    erased = true;
                    bits = [0; 88];
                }
                None => return,
            }
        }
        let doubtful = mbe::imbe_doubtful(&imbe_bits_to_params(&bits), e0, errs, erased);
        self.doubtful = if doubtful { self.doubtful + 1 } else { 0 };
        let mut buf = [0f32; FRAME_SAMPLES];
        let kind = self.dec.imbe(&bits, e0, if erased { 0 } else { errs }, erased, &mut buf);
        if kind != Kind::Voice {
            self.bad_frames += 1;
        }
        mbe::to_limited(&mut buf);
        let frame = VoiceFrame { codec: Codec::Imbe, bits: bits.to_vec(), e0, errs, erased, kind, tone: None, lost: Some(std::mem::take(&mut self.lost)), air: Some(air) };
        out.push(TrackerOut::Audio(buf.to_vec(), frame));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::p25::crypt::{Keystream, ALGID_ADP};
    use super::super::voice::CipherId;

    fn tracker(keys: Option<Keyring>) -> VoiceTracker {
        VoiceTracker::new(mbe::lcg(1), mbe::Sound::default(), keys.map(Arc::new))
    }

    fn imbe(ldu: usize, k: usize, u: [u32; 8], e0: u32, errs: u32) -> Imbe {
        Imbe { ldu, k, u, e0, errs, erased: false, lost: 0, air: AirBits::default() }
    }

    #[test]
    fn notices_a_lost_ldu2() {
        let mut t = tracker(None);
        let lost = |t: &mut VoiceTracker, last: u8, duid: u8, dt: f64| {
            t.last_ldu = Some((last, 10.0));
            t.lost_ldu2(duid, 10.0 + dt)
        };
        assert!(!lost(&mut t, LDU1, LDU2, 0.18));
        assert!(!lost(&mut t, LDU2, LDU1, 0.18));
        assert!(lost(&mut t, LDU1, LDU1, 0.18));
        // An LDU1 lost: the superframe's sync was still heard.
        assert!(!lost(&mut t, LDU2, LDU2, 0.36));
        assert!(lost(&mut t, LDU2, LDU1, 0.54));
        assert!(lost(&mut t, LDU1, LDU2, 0.54));
        t.last_ldu = None;
        assert!(!t.lost_ldu2(LDU1, 3.0));
    }

    #[test]
    fn ldus_back_on_their_beat_are_the_same_transmission() {
        let mut t = tracker(None);
        let goes_on = |t: &mut VoiceTracker, last: u8, duid: u8, dt: f64| {
            t.last_ldu = Some((last, 10.0));
            t.goes_on(duid, 10.0 + dt)
        };
        assert!(goes_on(&mut t, LDU1, LDU2, 0.18), "the next LDU");
        // Fades of seven LDUs, ten and sixteen: the kind due there, give or take a few symbols.
        assert!(goes_on(&mut t, LDU1, LDU2, 7.0 * LDU_S + 0.002));
        assert!(goes_on(&mut t, LDU2, LDU2, 10.0 * LDU_S - 0.002));
        assert!(goes_on(&mut t, LDU1, LDU1, 16.0 * LDU_S));
        assert!(!goes_on(&mut t, LDU1, LDU2, 7.0 * LDU_S + 0.05), "off the beat: a new key-up");
        assert!(!goes_on(&mut t, LDU1, LDU1, 7.0 * LDU_S), "on the beat, but not the kind due");
        assert!(!goes_on(&mut t, LDU1, LDU2, 21.0 * LDU_S), "too long after");
        t.last_ldu = None;
        assert!(!t.goes_on(LDU1, 10.0));
    }

    /// One LDU's nine frames of `clear` voice under `ks` (as the air carries them).
    fn superframe(t: &mut VoiceTracker, ks: &Keystream, clear: &[u8; 88]) -> Vec<TrackerOut> {
        let mut out = Vec::new();
        for ldu in 0..2 {
            for k in 0..9 {
                let mut bits = *clear;
                ks.apply_p1(ldu, k, &mut bits);
                t.voice_frame(imbe(ldu, k, imbe_bits_to_params(&bits), 0, 0), &mut out);
            }
        }
        out
    }

    fn adp() -> (Keyring, EncryptionSync, Keystream) {
        let mut keys = Keyring::default();
        keys.add(ALGID_ADP, Some(0x1B50), vec![0x12, 0x34, 0x56, 0x78, 0x90], vec![]).unwrap();
        let es = EncryptionSync { algid: ALGID_ADP, keyid: 0x1B50, mi: [1, 2, 3, 4, 5, 6, 7, 8, 0] };
        let ks = keys.keystream(&es, None, Phase::One).unwrap();
        (keys, es, ks)
    }

    /// Voice whose pitch (b0, the first 8 bits) is a real one.
    fn clear_voice() -> [u8; 88] {
        std::array::from_fn(|i| (i * 5 % 7 < 3) as u8)
    }

    fn begin(t: &mut VoiceTracker, es: EncryptionSync) {
        t.start(0.0, Some(100));
        t.crypt.voice = Encryption::Encrypted(es.algid);
        t.set_es(Some(es));
    }

    fn audio(out: &[TrackerOut]) -> Vec<&VoiceFrame> {
        out.iter().filter_map(|o| if let TrackerOut::Audio(_, f) = o { Some(f) } else { None }).collect()
    }

    #[test]
    fn decrypts_phase1_voice_with_the_key() {
        let (keys, es, ks) = adp();
        let clear = clear_voice();
        let mut t = tracker(Some(keys.clone()));
        begin(&mut t, es);
        // Decrypted, and said so once two superframes of it are voice.
        let first = superframe(&mut t, &ks, &clear);
        assert!(audio(&first).iter().all(|f| f.bits == clear && !f.erased));
        assert!(!first.iter().any(|o| matches!(o, TrackerOut::Decrypted)));
        let second = superframe(&mut t, &ks, &clear);
        assert_eq!(second.iter().filter(|o| matches!(o, TrackerOut::Decrypted)).count(), 1);
        // The sync lost to a fade: LDU1 voice is held for the next one…
        t.set_es(None);
        let mut out = Vec::new();
        t.voice_frame(imbe(0, 0, imbe_bits_to_params(&clear), 0, 0), &mut out);
        assert!(out.is_empty());
        // …and muted, not dropped, if none comes; so is LDU2 voice.
        t.release_held(&mut out);
        t.voice_frame(imbe(1, 0, imbe_bits_to_params(&clear), 0, 0), &mut out);
        assert!(audio(&out).len() == 2 && audio(&out).iter().all(|f| f.erased && f.bits == [0; 88]), "{out:?}");

        // No key for it: dropped.
        for keys in [Some(Keyring::default()), None] {
            let mut t = tracker(keys);
            begin(&mut t, es);
            assert!(audio(&superframe(&mut t, &ks, &clear)).is_empty());
        }

        // Unlocked in the middle of the call: decrypted from the next frame. Locked again: not, at once.
        let mut t = tracker(None);
        begin(&mut t, es);
        t.set_keys(Some(Arc::new(keys.clone())));
        assert!(audio(&superframe(&mut t, &ks, &clear)).iter().all(|f| f.bits == clear));
        t.set_keys(None);
        let out = superframe(&mut t, &ks, &clear);
        assert!(audio(&out).iter().all(|f| f.erased && f.bits == [0; 88]));
    }

    /// A wrong key's "voice" is noise, much of it pitches no encoder sends:
    /// found out within a superframe, never reported decrypted, the rest dropped.
    #[test]
    fn a_wrong_key_is_found_out() {
        let (_, es, ks) = adp();
        let mut wrong = Keyring::default();
        wrong.add(ALGID_ADP, Some(0x1B50), vec![9, 9, 9, 9, 9], vec![]).unwrap();
        let mut t = tracker(Some(wrong));
        begin(&mut t, es);
        assert!(t.crypt.report_cipher(&es, true).is_some());
        let mut out = superframe(&mut t, &ks, &clear_voice());
        out.extend(superframe(&mut t, &ks, &clear_voice()));
        assert!(out.iter().any(|o| matches!(o, TrackerOut::WrongKey(CipherId { keyid: 0x1B50, .. }))));
        assert!(!out.iter().any(|o| matches!(o, TrackerOut::Decrypted)));
        let after = out.iter().rposition(|o| matches!(o, TrackerOut::WrongKey(_))).unwrap();
        assert!(audio(&out[after..]).is_empty());
    }

    /// A site's filler, with the errors it comes with (e0, all): some of it the vocoder plays as voice.
    /// The terminator right after it tells; with an LDU missed between, it was damaged voice.
    #[test]
    fn a_terminator_tells_the_filler_before_it() {
        let told = |tdu_s: f64, errs: [(u32, u32); 9]| {
            let mut t = tracker(None);
            let mut out = Vec::new();
            t.start(0.0, None);
            t.crypt.voice = Encryption::Clear;
            t.last_ldu = Some((LDU1, 1.0));
            for (k, (e0, errs)) in errs.into_iter().enumerate() {
                t.voice_frame(imbe(0, k, imbe_bits_to_params(&clear_voice()), e0, errs), &mut out);
            }
            assert_eq!(audio(&out).len(), 9, "played as it comes");
            t.filler(1.0 + tdu_s, &mut out);
            out.iter().find_map(|o| if let TrackerOut::Filler(n) = o { Some(*n) } else { None })
        };
        // (The frame damaged before good voice is voice.)
        let unkeyed = [(0, 0), (4, 17), (0, 2), (1, 5), (3, 16), (4, 22), (3, 16), (4, 14), (4, 24)];
        assert_eq!(told(LDU_S, unkeyed), Some(5));
        assert_eq!(told(2.0 * LDU_S, unkeyed), None);
        assert_eq!(told(LDU_S, [(0, 0); 9]), None);
    }

    /// Link control's hint (P) is overruled by a sync that says clear (AAAD-B §5.1).
    #[test]
    fn a_clear_sync_overrules_link_control() {
        let mut t = tracker(None);
        let mut out = Vec::new();
        t.start(0.0, None);
        t.hint(&mut out);
        assert!(t.crypt.voice.encrypted());
        t.set_voice(Encryption::from_sync(&EncryptionSync { algid: ALGID_CLEAR, keyid: 0, mi: [0; 9] }), &mut out);
        assert_eq!(t.crypt.voice, Encryption::Clear);
        // From then on a hint changes nothing.
        t.hint(&mut out);
        assert_eq!(t.crypt.voice, Encryption::Clear);
    }

    /// An LDU2 sync off the LFSR's chain (AAAD-B §3) is doubted: the
    /// prediction stands until the next LDU2 runs on from the new one.
    #[test]
    fn a_sync_off_the_chain_is_doubted() {
        let (_, es, _) = adp();
        let mut t = tracker(None);
        begin(&mut t, es);
        let next = EncryptionSync { mi: next_mi(&es.mi), ..es };
        assert_eq!(t.crypt.chain.next(t.crypt.es, Some(next)), Some(next));
        let odd = EncryptionSync { mi: [9, 9, 9, 9, 9, 9, 9, 9, 0], ..es };
        assert_eq!(t.crypt.chain.next(t.crypt.es, Some(odd)), Some(next), "the prediction");
        // The next superframe's runs on from the odd one: it was right.
        t.set_es(Some(next));
        let after = EncryptionSync { mi: next_mi(&odd.mi), ..es };
        assert_eq!(t.crypt.chain.next(t.crypt.es, Some(after)), Some(after));
    }

    /// Protected link control is read with the key (AAAD-B Table 5-2): the talker.
    #[test]
    fn protected_link_control_is_read_with_the_key() {
        let (keys, es, ks) = adp();
        let mut t = tracker(Some(keys));
        begin(&mut t, es);
        let mut w = [0x80, 0x00, 0x40, 0x00, 0x00, 100, 0x12, 0x34, 0x56];
        ks.apply_lc(&mut w);
        let mut out = Vec::new();
        t.link_control(lc::parse(&w), 0.0, &mut out);
        assert_eq!(t.talker, Some(0x123456));
        assert!(out.iter().any(|o| matches!(o, TrackerOut::Info { source: Some(0x123456), .. })));
    }

    /// AABF-D §7.3.32: a talker with no address here (S set, source 0) is named by the extension.
    #[test]
    fn a_source_id_extension_names_the_talker() {
        let mut t = tracker(None);
        t.start(0.0, None);
        let mut out = Vec::new();
        t.link_control(lc::parse(&[0x00, 0x00, 0x00, 0x01, 0x00, 100, 0, 0, 0]), 0.0, &mut out);
        assert_eq!(t.talker, None);
        t.link_control(lc::parse(&[0x49, 0, 0xbe, 0xe0, 0x03, 0xa9, 0x01, 0x02, 0x03]), 0.0, &mut out);
        assert_eq!(t.talker, Some(0x010203));
    }

    /// Link control naming another group than the channel's grant says so
    /// before its talker (the site gave the channel away, by a grant not
    /// heard), as Phase 2's MAC_PTT does; its own group says nothing.
    #[test]
    fn link_control_for_another_group_is_told_first() {
        let heard = |granted: u32| {
            let mut t = tracker(None);
            t.set_granted(Some(granted));
            t.start(0.0, None);
            let mut out = Vec::new();
            // Group voice user: group 100, talker 0x010203.
            t.link_control(lc::parse(&[0x00, 0x00, 0x00, 0x00, 0x00, 100, 0x01, 0x02, 0x03]), 0.0, &mut out);
            out
        };
        assert!(!heard(100).iter().any(|o| matches!(o, TrackerOut::Talkgroup(_))));
        let o = heard(401);
        assert_eq!(o.first(), Some(&TrackerOut::Talkgroup(100)), "{o:?}");
    }

    /// A unit-to-unit word's service options are reserved on a conventional
    /// channel (BAAD-B §6.4.1.1): its emergency bit says nothing there. A
    /// trunked channel's are read, with a grant and between calls.
    #[test]
    fn unit_to_unit_options_are_reserved_on_conventional() {
        let emergency = |conventional: bool, granted: Option<u32>| {
            let mut t = tracker(None).conventional(conventional);
            t.set_granted(granted);
            t.start(0.0, None);
            let mut out = Vec::new();
            // LC_UU_V_CH_USR: options emergency, target 0x000064, source 0x010203.
            t.link_control(lc::parse(&[0x03, 0x00, 0x80, 0x00, 0x00, 100, 0x01, 0x02, 0x03]), 0.0, &mut out);
            assert_eq!(t.talker, Some(0x010203));
            out.iter().find_map(|o| if let TrackerOut::Info { flags, .. } = o { Some(flags.emergency) } else { None })
        };
        assert_eq!(emergency(true, None), Some(false), "conventional");
        assert_eq!(emergency(false, Some(100)), Some(true));
        assert_eq!(emergency(false, None), Some(true), "trunked, between calls");
    }

    /// Motorola's LC_MOT_BSI on a voice channel: its call sign, once heard; an empty one is none.
    #[test]
    fn a_voice_channel_says_its_call_sign() {
        let mut t = tracker(None);
        t.start(0.0, None);
        // "KNJU834": K=$20 N=$23 J=$1F U=$2A 8=$0D 3=$08 4=$09, none.
        let v = [0x20u64, 0x23, 0x1f, 0x2a, 0x0d, 0x08, 0x09, 0x00].iter().fold(0u64, |v, &c| v << 6 | c);
        let mut w = [0x05, 0x90, 0, 0, 0, 0, 0, 0, 0];
        w[2..8].copy_from_slice(&v.to_be_bytes()[2..]);
        let mut out = Vec::new();
        t.link_control(lc::parse(&w), 0.0, &mut out);
        assert!(out.contains(&TrackerOut::BaseStationId("KNJU834".into())), "{out:?}");
        let mut out = Vec::new();
        t.link_control(lc::parse(&[0x05, 0x90, 0, 0, 0, 0, 0, 0, 0]), 0.0, &mut out);
        assert!(!out.iter().any(|o| matches!(o, TrackerOut::BaseStationId(_))));
    }

    /// The last talker stays named after the terminator (a Harris alias in the
    /// TDULCs is its), and through repeats of the same grant; once the channel
    /// is granted to another call it names nobody until that call's link
    /// control names its own, as Phase 2's slot does.
    #[test]
    fn a_regrant_forgets_the_last_talker() {
        let mut t = tracker(None);
        t.set_granted(Some(100));
        t.start(0.0, None);
        let mut out = Vec::new();
        t.link_control(lc::parse(&[0x00, 0x00, 0x00, 0x00, 0x00, 100, 0x01, 0x02, 0x03]), 0.0, &mut out);
        t.active = false;
        t.set_granted(Some(100));
        assert_eq!(t.talker, Some(0x010203), "the same grant");
        t.set_granted(Some(401));
        assert_eq!(t.talker, None, "another call's channel now");
        // A Harris alias then names nobody.
        let mut out = Vec::new();
        t.other_lc(&lc::parse(&[0x32, 0xa4, b'M', b'E', b'D', b'I', b'C', b' ', b'4']), &mut out);
        t.other_lc(&lc::parse(&[0x33, 0xa4, b'1', 0, 0, 0, 0, 0, 0]), &mut out);
        assert!(!out.iter().any(|o| matches!(o, TrackerOut::Alias(_))), "{out:?}");
        // Mid-transmission, a grant change doesn't drop the talker (its link control says what it is).
        t.start(1.0, None);
        t.link_control(lc::parse(&[0x00, 0x00, 0x00, 0x00, 0x01, 0x91, 0x0a, 0x0b, 0x0c]), 1.0, &mut out);
        t.set_granted(Some(100));
        assert_eq!(t.talker, Some(0x0a0b0c));
    }
}

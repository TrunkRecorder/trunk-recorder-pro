//! The per-call JSON, with Trunk Recorder's field names (call_concluder.cc
//! create_call_json) so existing tooling reads it, and TR's file base name.


pub use trunk_recorder_plugin::{CallCopy, CallRecord, ErrorInterval, FreqEntry, SrcEntry, SystemKind, ToneEntry, TonePattern};

use super::calls::{Call, NotSaved};
use crate::dsp::inband::pattern::info;
use crate::dsp::inband::signal::{matching, Signal};
use crate::dsp::inband::{self, ToneSeg};
use crate::dsp::inband::subaudible::Tone;
use super::frames::FrameErrors;
use super::multisite::Held;
use super::recorded::{kept_before, Recorded, Seam};
use super::units::{UnitAliases, UnitTags};
use crate::denoise::Cleaning;
use crate::loudness::{Level, Normalize, Parts};
use crate::mbe;

pub struct ConcludeInfo<'a> {
    pub short_name: &'a str,
    /// Its system's kind ([`super::Protocol::kind`], or "conventional").
    pub system_type: SystemKind,
    /// Its system's id ([`CallRecord::system_id`]).
    pub system_id: super::SystemId,
    /// Its site's name and id (empty, 0: a conventional system's call, which has none).
    pub site: &'a str,
    pub site_id: super::SiteId,
    /// Wall-clock epoch ms at sample-clock time 0.
    pub epoch_ms_at_zero: f64,
    pub audio_seconds: f64,
    pub errors: &'a FrameErrors,
    /// How its voice was played: its system's ([`super::SystemConfig::sound`]).
    pub sound: mbe::Sound,
    /// Its in-band tones, and the patterns they made (as told live), placed in the saved audio.
    pub tones: &'a [ToneSeg],
    pub patterns: &'a [inband::pattern::Pattern],
    /// The system's signals, which name its tones' patterns.
    pub signals: &'a [Signal],
    /// Where it was recorded: written as `recorder_num` and `source_num`.
    pub on: RecordedOn,
    pub end_s: f64,
    /// The system's talker aliases (each source's `tag_ota`).
    pub units: Option<&'a UnitAliases>,
    /// The system's own unit names, and which come first (each source's `tag`).
    pub unit_tags: Option<&'a UnitTags>,
    /// How far off its channel the voice was, Hz (0: not measured).
    pub freq_error_hz: i32,
    /// How strong it came in.
    pub reception: Reception,
    /// When the first of its copies began (multi-site; None: its own start).
    pub first_s: Option<f64>,
    /// What its call is known by: its conversation's id, the first copy's
    /// (multi-site; None: its own). Its `call_num`.
    pub call_num: Option<super::CallId>,
    /// The talker its `transmission_id` names, the same for each of its
    /// copies: its call's best copy's first (multi-site; None: its own first).
    pub first_talker: Option<u32>,
    /// Where the site moved it to another channel ([`Recorded::seams`]): its `freqList` names each.
    pub seams: &'a [Seam],
}

#[cfg(test)]
impl<'a> ConcludeInfo<'a> {
    /// A second of a P25 system's call with nothing else known of it.
    pub(crate) fn plain(errors: &'a FrameErrors) -> ConcludeInfo<'a> {
        ConcludeInfo {
            short_name: "s",
            system_type: SystemKind::P25,
            system_id: Default::default(),
            site: "",
            site_id: Default::default(),
            epoch_ms_at_zero: 0.0,
            audio_seconds: 1.0,
            errors,
            sound: mbe::Sound::default(),
            tones: &[],
            patterns: &[],
            signals: &[],
            on: RecordedOn::default(),
            end_s: 1.0,
            units: None,
            unit_tags: None,
            freq_error_hz: 0,
            reception: Reception::default(),
            first_s: None,
            call_num: None,
            first_talker: None,
            seams: &[],
        }
    }
}

/// How strong a call came in: its channel's power while it carried the call,
/// and the noise floor under the channel, both in dB full scale (a
/// full-scale carrier is 0 dBFS; the same units on every source).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reception {
    sum: f64,
    n: u32,
    noise: f64,
}

impl Reception {
    /// The channel's power (|x|², head output) at a moment the call was on the air.
    pub fn signal(&mut self, power: f64) {
        if power > 0.0 && power.is_finite() {
            self.sum += power;
            self.n += 1;
        }
    }
    /// The noise power under the channel (same units).
    pub fn noise(&mut self, power: f64) {
        if power > 0.0 && power.is_finite() {
            self.noise = power;
        }
    }
    pub fn signal_db(&self) -> Option<f64> {
        (self.n > 0).then(|| 10.0 * (self.sum / self.n as f64).log10())
    }
    pub fn noise_db(&self) -> Option<f64> {
        (self.noise > 0.0).then(|| 10.0 * self.noise.log10())
    }
    /// Signal over noise, dB.
    pub fn snr_db(&self) -> Option<f64> {
        Some(self.signal_db()? - self.noise_db()?)
    }
}

/// A transmission's audio ends when none comes for this long: a unit
/// unkeying and the next keying up (and its header) take longer than the
/// gaps between voice frames inside one (P25 delivers 180 ms at a time).
pub const TRANSMISSION_GAP_S: f64 = 0.5;
/// That much of a call's audio, samples.
pub const TRANSMISSION_GAP: usize = (TRANSMISSION_GAP_S * mbe::SAMPLE_RATE as f64) as usize;

/// What the air said of one transmission.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct TxFlags {
    encrypted: bool,
    decrypted: bool,
}

impl TxFlags {
    /// Left out: encrypted, not decrypted.
    fn dropped(self) -> bool {
        self.encrypted && !self.decrypted
    }
}

/// One transmission of a call: where in its audio it starts (sample
/// index), and whether it was encrypted, and if so decrypted.
#[derive(Clone, Copy, Debug)]
struct Tx {
    start: usize,
    flags: TxFlags,
    /// Its flags were all said before its audio: they may be those of one before it that had none.
    before: bool,
}

/// A call's transmissions ([`Tx`]), in order.
#[derive(Clone, Debug, Default)]
pub struct Transmissions {
    txs: Vec<Tx>,
    /// Announced before the next transmission's audio came.
    next: TxFlags,
    last_s: Option<f64>,
    /// (time, sample index) of each piece of audio appended.
    marks: Vec<(f64, usize)>,
    /// Those to leave out have been ([`Transmissions::keep`]): all of what's here is kept.
    trimmed: bool,
}

impl Transmissions {
    /// Audio is about to be appended at `at` (the call's sample count), at time `t_s`. After a gap it's another
    /// transmission's, unless it `faded` ([`super::frames::after_fade`]) and nothing was said of one meanwhile.
    pub fn note(&mut self, at: usize, t_s: f64, faded: bool) {
        let goes_on = faded && !self.txs.is_empty() && self.next == TxFlags::default();
        if !goes_on && self.last_s.is_none_or(|l| t_s - l > TRANSMISSION_GAP_S) && self.txs.last().is_none_or(|x| x.start != at) {
            self.txs.push(Tx { start: at, flags: std::mem::take(&mut self.next), before: true });
        }
        self.last_s = Some(t_s);
        if self.marks.last().is_none_or(|&(_, a)| a != at) {
            self.marks.push((t_s, at));
        }
    }

    /// When its audio was appended, the first piece to the last: (start, end), s. None: none was.
    pub fn heard(&self) -> Option<(f64, f64)> {
        Some((self.marks.first()?.0, self.last_s?))
    }

    /// When its audio was appended, each stretch with no gap over
    /// [`TRANSMISSION_GAP_S`]: (start, end), s, in order.
    pub fn stretches(&self) -> Vec<(f64, f64)> {
        self.stretches_where(|_| true)
    }

    /// [`Transmissions::stretches`] of only the pieces of audio `keep` takes, each by the samples it is
    /// (the last one's run on without end).
    pub fn stretches_where(&self, keep: impl Fn(std::ops::Range<usize>) -> bool) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = Vec::new();
        let ends = self.marks.iter().skip(1).map(|m| m.1).chain([usize::MAX]);
        for (&(t, _), _) in self.marks.iter().zip(ends).filter(|&(&(_, at), end)| keep(at..end)) {
            match out.last_mut() {
                Some(r) if t - r.1 <= TRANSMISSION_GAP_S => r.1 = t,
                _ => out.push((t, t)),
            }
        }
        // (The last piece's time, when it's taken: appended at an index already marked, it's no mark of its own.)
        if let (Some(&(_, at)), Some(r), Some(l)) = (self.marks.last(), out.last_mut(), self.last_s) {
            if keep(at..usize::MAX) {
                r.1 = r.1.max(l);
            }
        }
        out
    }

    /// Where in the call's `len` samples of audio each source not yet
    /// placed starts talking: the first audio appended at or after it was
    /// heard (the gaps between transmissions aren't in the audio, so its
    /// time since the call started is no guide).
    pub fn place(&self, sources: &mut [super::calls::CallSource], len: usize) {
        for s in sources.iter_mut().filter(|s| s.audio_pos.is_none()) {
            let i = self.marks.partition_point(|&(t, _)| t < s.time_s);
            s.audio_pos = Some(self.marks.get(i).map_or(len, |&(_, at)| at.min(len)));
        }
    }

    /// The flags of the transmission going on at `t_s`, or (none is) the next one's.
    fn at(&mut self, t_s: f64) -> &mut TxFlags {
        match self.txs.last_mut() {
            Some(x) if self.last_s.is_some_and(|l| t_s - l <= TRANSMISSION_GAP_S) => {
                x.before = false;
                &mut x.flags
            }
            _ => &mut self.next,
        }
    }

    /// The air said, at `t_s`, that the call is encrypted: the transmission
    /// going on then, or (none is) the next one.
    pub fn mark_encrypted(&mut self, t_s: f64) {
        self.at(t_s).encrypted = true;
    }

    /// The voice tracker decrypted, at `t_s`: the transmission going on
    /// then, or (none is) the next one.
    pub fn mark_decrypted(&mut self, t_s: f64) {
        self.at(t_s).decrypted = true;
    }

    /// The air said, at `t_s`, that the voice is clear: so is the transmission to come, or the one going
    /// on, whatever was said before its audio. (An encrypted one that wasn't decrypted leaves none, and
    /// its mark waiting: #547. Until this, what follows it isn't known to be clear.) What was said of the
    /// one going on since stands.
    pub fn mark_clear(&mut self, t_s: f64) {
        let going = self.last_s.is_some_and(|l| t_s - l <= TRANSMISSION_GAP_S);
        match self.txs.last_mut().filter(|_| going) {
            Some(x) if x.before => x.flags = TxFlags::default(),
            Some(_) => {}
            None => self.next = TxFlags::default(),
        }
    }

    /// The transmission going on now is left out: encrypted, not decrypted.
    pub fn current_dropped(&self) -> bool {
        self.txs.last().map_or(self.next, |x| x.flags).dropped()
    }

    /// Where each starts in the call's audio.
    pub fn starts(&self) -> Vec<usize> {
        self.txs.iter().map(|x| x.start).collect()
    }

    /// Only `ranges` of the call's `len` samples of audio are kept: each goes on from where its audio is now, and
    /// one with none left is gone. What's left isn't judged again: one may be shorter now than it was on the air.
    pub fn keep(&mut self, ranges: &[std::ops::Range<usize>], len: usize) {
        fn left<T>(v: &mut Vec<T>, ranges: &[std::ops::Range<usize>], len: usize, at: impl Fn(&mut T) -> &mut usize) {
            let end = kept_before(ranges, len);
            v.retain_mut(|x| {
                let p = at(x);
                *p = kept_before(ranges, *p);
                *p < end
            });
            // (Of those at one place, all but the last have nothing left.)
            v.reverse();
            v.dedup_by_key(|x| *at(x));
            v.reverse();
        }
        let last = self.marks.last().map(|m| m.0);
        left(&mut self.txs, ranges, len, |x| &mut x.start);
        left(&mut self.marks, ranges, len, |m| &mut m.1);
        if self.marks.last().map(|m| m.0) != last {
            self.last_s = self.marks.last().map(|m| m.0);
        }
        self.trimmed = true;
    }

    /// The parts of a call's `len` samples of audio to keep: every
    /// transmission but those shorter than `min_s` (Trunk Recorder's
    /// minTransmissionDuration: key-ups, data bursts) and the encrypted ones
    /// that weren't decrypted (what a vocoder makes of them before the
    /// cipher is known is noise). None: all of it, as it is once they've been left out.
    pub fn kept(&self, len: usize, min_s: f64, rate: u32) -> Option<Vec<std::ops::Range<usize>>> {
        if self.trimmed || (min_s <= 0.0 && !self.txs.iter().any(|x| x.flags.dropped())) || self.txs.is_empty() {
            return None;
        }
        let min = (min_s.max(0.0) * rate as f64) as usize;
        // Each transmission runs to the next one's start (audio before the first, if any, is kept as it is).
        let mut txs: Vec<Tx> = self.txs.iter().copied().filter(|x| x.start < len).collect();
        if txs.first().is_none_or(|x| x.start > 0) {
            txs.insert(0, Tx { start: 0, flags: TxFlags::default(), before: false });
        }
        let ends = txs.iter().skip(1).map(|x| x.start).chain([len]);
        Some(txs.iter().zip(ends).filter(|(x, end)| end - x.start >= min && !x.flags.dropped()).map(|(x, end)| x.start..end).collect())
    }
}

/// A call's record (Trunk Recorder's call JSON, [`CallRecord`]), and its
/// base name `<talkgroup>-<start epoch>_<freq>[.slot]`.
/// Its `freqList`: an entry for each channel it was recorded on, in order (more than one when the site
/// moved it: [`ConcludeInfo::seams`]), each with when it began there, where in its audio and for how
/// long, and the frame errors in that stretch.
fn freq_list(call: &Call, info: &ConcludeInfo, ms: impl Fn(f64) -> i64) -> Vec<FreqEntry> {
    let secs = info.audio_seconds;
    let round = |s: f64| (s * 100.0).round() / 100.0;
    let pos_of = |s: &Seam| (s.at_sample as f64 / crate::mbe::SAMPLE_RATE as f64).min(secs);
    let seams = info.seams;
    (0..=seams.len())
        .map(|k| {
            // (The last stretch's errors run to the end, past `secs` if they were counted there.)
            let (freq, end, errors_to) = match seams.get(k) {
                Some(s) => (s.left_hz, pos_of(s), pos_of(s)),
                None => (call.freq_hz, secs, f64::INFINITY),
            };
            let (pos, at_s) = match k.checked_sub(1).map(|j| &seams[j]) {
                Some(s) => (pos_of(s), s.at_s),
                None => (0.0, call.start_s),
            };
            FreqEntry {
                freq,
                time: ms(at_s).div_euclid(1000),
                pos: round(pos),
                len: round((end - pos).max(0.0)),
                error_count: info.errors.errors_in(pos, errors_to),
                spike_count: 0,
                extra: Default::default(),
            }
        })
        .collect()
}

pub fn call_record(call: &Call, info: &ConcludeInfo) -> (CallRecord, String) {
    let ms = |s: f64| (info.epoch_ms_at_zero + s * 1000.0).round() as i64;
    let (start_ms, stop_ms) = (ms(call.start_s), ms(info.end_s));
    let tg = call.talkgroup_info.as_ref();
    let t = |f: fn(&super::talkgroups::Talkgroup) -> &str| tg.map_or(String::new(), |t| f(t).to_string());
    let secs = info.audio_seconds;
    let talker = info.first_talker.or_else(|| call.sources.iter().map(|s| s.src).find(|&s| s != 0)).unwrap_or(0);
    let record = CallRecord {
        call_num: info.call_num.unwrap_or(call.id) as u64,
        transmission_id: format!("{}-{}-{talker}-{}", info.short_name, call.talkgroup, ms(info.first_s.unwrap_or(call.start_s))),
        end_reason: call.end,
        freq: call.freq_hz,
        freq_error: info.freq_error_hz as i64,
        signal: info.reception.signal_db(),
        noise: info.reception.noise_db(),
        snr: info.reception.snr_db(),
        clean_voice_pct: info.errors.clean_share().map(|c| c * 100.0),
        source_num: info.on.source as i64,
        recorder_num: info.on.recorder as i64,
        tdma_slot: call.voice.slot().unwrap_or(0) as i64,
        phase2_tdma: call.voice.tdma(),
        start_time: start_ms.div_euclid(1000),
        stop_time: stop_ms.div_euclid(1000),
        start_time_ms: start_ms,
        stop_time_ms: stop_ms,
        emergency: call.emergency,
        priority: call.priority as i64,
        mode: call.mode,
        duplex: call.duplex,
        encrypted: call.encrypted,
        // The cipher its encryption sync named (-1: none heard).
        algid: call.cipher.map_or(-1, |c| c.algid as i64),
        key_id: call.cipher.map_or(-1, |c| c.keyid as i64),
        decrypted: call.decrypted,
        clock_off: false,
        call_length: secs.round(),
        call_length_ms: (secs * 1000.0).round() as i64,
        talkgroup: call.talkgroup,
        talkgroup_ota: call.talkgroup_ota,
        unit_to_unit: call.unit_to_unit,
        talkgroup_tag: t(|t| &t.alpha_tag),
        talkgroup_description: t(|t| &t.description),
        talkgroup_group_tag: t(|t| &t.tag),
        talkgroup_group: t(|t| &t.group),
        nac: call.nac.filter(|_| call.voice.decryptable()).map_or(String::new(), |n| format!("{n:03X}")),
        color_code: call.voice.color_code().map_or(-1, i64::from),
        ran: call.ran.map_or(-1, i64::from),
        // Trunk Recorder's (PR #1137) tone fields; "search": identified, not matched.
        tone_mode: match call.tone_set {
            Some(Tone::Ctcss(_)) => "ctcss",
            Some(Tone::Dcs(..)) => "dcs",
            None if call.voice.analog() && call.site.is_none() => "search",
            None => "off",
        }
        .into(),
        tone_detected: call.tone.map_or(String::new(), |t| t.tone.to_string()),
        tone_confidence: call.tone.map_or(0.0, |t| t.confidence as f64),
        audio_type: if call.voice.analog() { "analog" } else if call.voice.tdma() { "digital tdma" } else { "digital" }.into(),
        system_type: info.system_type.name().to_string(),
        voice_mode: call.voice.mode().name().to_string(),
        vocoder: info.errors.codec().and_then(|c| info.sound.of(c)).map_or("", mbe::Profile::name).into(),
        short_name: info.short_name.to_string(),
        system_id: info.system_id.0,
        site: info.site.to_string(),
        site_id: info.site_id.0,
        // (Told once each copy is judged: the engine's save_copies.)
        copies: Vec::new(),
        // Only when patched with another, as Trunk Recorder writes it.
        patched_talkgroups: if super::patches::patched(call.patched_talkgroups.len()) { call.patched_talkgroups.clone() } else { Vec::new() },
        freq_list: freq_list(call, info, ms),
        error_list: info.errors.intervals(),
        lost_frames: info.errors.lost(),
        src_list: call
            .sources
            .iter()
            .map(|s| SrcEntry {
                src: s.src as i64,
                time: ms(s.time_s).div_euclid(1000),
                // Seconds into the saved audio, as Trunk Recorder's (the WAV's length when it was heard).
                pos: (s.audio_pos.unwrap_or(0) as f64 / mbe::SAMPLE_RATE as f64 * 100.0).round() / 100.0,
                // What its transmission said of itself (the call's own flags
                // are above; these are this radio's): Trunk Recorder's names.
                emergency: s.flags.emergency,
                encrypted: s.flags.encrypted,
                duplex: s.flags.duplex,
                mode: s.flags.packet,
                priority: s.flags.priority as i64,
                signal_system: s.signal.map_or("", |k| k.name()).into(),
                tag: UnitTags::name(info.unit_tags, info.units, s.src).unwrap_or_default(),
                tag_ota: info.units.and_then(|u| u.get(s.src)).unwrap_or("").to_string(),
                lat: s.position.map(|p| p.0),
                lon: s.position.map(|p| p.1),
                extra: Default::default(),
            })
            .collect(),
        tones: info.tones.iter().map(|t| tone_entry(t, &call.sources)).collect(),
        tone_patterns: info.patterns.iter().map(|p| tone_pattern(p, talking_at(&call.sources, p.start), matching(info.signals, p, call.talkgroup).map(String::from).collect())).collect(),
        signals: {
            let mut ids: Vec<String> = Vec::new();
            for p in info.patterns {
                for id in matching(info.signals, p, call.talkgroup) {
                    if !ids.iter().any(|i| i == id) {
                        ids.push(id.into());
                    }
                }
            }
            ids
        },
        extra: Default::default(),
    };
    let base = format!(
        "{}-{}_{}{}",
        call.talkgroup,
        start_ms.div_euclid(1000),
        call.freq_hz,
        call.voice.slot().map_or(String::new(), |s| format!(".{s}"))
    );
    (record, base)
}

/// Seconds, to a hundredth.
fn hundredths(s: f64) -> f64 {
    (s * 100.0).round() / 100.0
}

fn secs(n: usize) -> f64 {
    hundredths(n as f64 / mbe::SAMPLE_RATE as f64)
}

/// The source talking at sample `at` of the audio, its sources placed in it
/// ([`Transmissions::place`]) (0: none known).
pub fn talking_at(sources: &[super::calls::CallSource], at: usize) -> u32 {
    sources.iter().filter(|s| s.audio_pos.is_some_and(|p| p <= at)).max_by_key(|s| s.audio_pos).map_or(0, |s| s.src)
}

/// [`talking_at`] for one place after another, each no earlier than the last: the sources are gone
/// through once in all, not for each.
pub fn talkers(sources: &[super::calls::CallSource]) -> impl FnMut(usize) -> u32 {
    let mut placed: Vec<(usize, u32)> = sources.iter().filter_map(|s| Some((s.audio_pos?, s.src))).collect();
    // (Stable: of two at one place, the later one is talking.)
    placed.sort_by_key(|p| p.0);
    let (mut next, mut src) = (0, 0);
    move |at| {
        while let Some(p) = placed.get(next).filter(|p| p.0 <= at) {
            (next, src) = (next + 1, p.1);
        }
        src
    }
}

/// A tone as the call JSON has it: its sender is the source talking where it starts.
fn tone_entry(t: &ToneSeg, sources: &[super::calls::CallSource]) -> ToneEntry {
    ToneEntry {
        kind: t.kind.name().into(),
        value: t.kind.to_string(),
        pos: secs(t.start),
        len: secs(t.len),
        src: talking_at(sources, t.start) as i64,
        origin: t.origin.name().into(),
        level: t.level.map(inband::level_dbm0),
        extra: Default::default(),
    }
}

/// A pattern as the call JSON and plugins have it: `src` its sender, `signals` the system's it is.
pub fn tone_pattern(p: &inband::pattern::Pattern, src: u32, signals: Vec<String>) -> TonePattern {
    TonePattern {
        signals,
        pattern: p.kind,
        tones: p.hz.iter().map(|&f| hundredths(f as f64)).collect(),
        lengths: p.lengths.iter().map(|&l| hundredths(l as f64)).collect(),
        digits: p.digits.clone(),
        knox: p.knox,
        cycles: p.cycles,
        format: p.format.unwrap_or("").into(),
        pos: secs(p.start),
        len: secs(p.len),
        src: src as i64,
        origin: p.origin.name().into(),
        text: p.describe(),
        extra: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::calls::Voice;

    /// Going through the sources once finds who was talking at each place as looking each up does:
    /// whatever order they're in, two at one place, one not placed, none.
    #[test]
    fn talkers_in_turn_are_those_at_each_place() {
        use super::super::calls::CallSource;
        let mut rand = 1u32;
        let mut next = |n: u32| {
            rand = rand.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (rand >> 16) % n
        };
        for _ in 0..500 {
            let sources: Vec<CallSource> = (0..next(9)).map(|i| CallSource { src: 100 + i, audio_pos: (next(5) > 0).then(|| next(20) as usize * 80), ..Default::default() }).collect();
            let mut talker = talkers(&sources);
            for at in (0..20).map(|k| k * 160) {
                assert_eq!(talker(at), talking_at(&sources, at), "at {at} of {sources:?}");
            }
        }
    }

    /// `secs` of a call on `voice` in hiss, a 1 kHz tone held through its second half, saved with its
    /// channel's `denoise_db` and its system's `system_db`.
    fn saved(voice: Voice, denoise_db: Option<f32>, system_db: f32, secs: f64) -> Concluded {
        let audio: Vec<f32> = crate::dsp::inband::units::tests::noise((secs * 8000.0) as usize, 1)
            .into_iter()
            .enumerate()
            .map(|(i, hiss)| {
                let tone = if i as f64 >= secs * 4000.0 { 0.3 * (std::f32::consts::TAU * i as f32 / 8.0).sin() } else { 0.0 };
                tone + 0.01 * hiss
            })
            .collect();
        let mut rec = Recorded::new(crate::trunk::inband::InBandSpec::default());
        rec.push(&audio, &[], 0.0);
        rec.finish();
        assert!(!rec.inband.segs().is_empty(), "the tone is found");
        kept(Call { voice, denoise_db, ..Default::default() }, rec, SaveRules { normalize: Normalize::Off, analog_denoise_db: system_db, ..Default::default() })
    }

    /// `call`, recorded as `rec`, saved by `rules`.
    fn kept(call: Call, rec: Recorded, rules: SaveRules) -> Concluded {
        let cx = SaveContext {
            rules,
            keep_encrypted: false,
            short_name: "conv",
            system_type: SystemKind::Conventional,
            system_id: Default::default(),
            site: "",
            site_id: Default::default(),
            epoch_ms_at_zero: 0.0,
            units: None,
            unit_tags: None,
            signals: &[],
            sound: mbe::Sound::default(),
            first_s: None,
            call_num: None,
            first_talker: None,
        };
        save_call(Held::ended(call, rec, RecordedOn { recorder: 0, source: 0 }, cx.rules.min_transmission_s), &cx).expect("kept")
    }

    /// Asked for on its channel or its system, an analog call asks for a cleaned copy beside its audio,
    /// which is as it was: quieter where there was only hiss, its tone untouched. Not a digital one, nor
    /// one whose channel says 0.
    #[test]
    fn an_analog_call_asks_for_a_cleaned_copy() {
        let db = |x: &[f32]| 10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10();
        for voice in [Voice::Fm, Voice::Am] {
            let (off, on) = (saved(voice, None, 0.0, 8.0), saved(voice, Some(12.0), 0.0, 8.0));
            assert!(off.cleaning.is_none());
            assert_eq!((&on.audio, on.record.to_json()), (&off.audio, off.record.to_json()));
            let cleaned = on.cleaning.expect("asked for").cleaned();
            assert_eq!(cleaned.len(), on.audio.len());
            assert!(db(&cleaned[4000..28_000]) < db(&on.audio[4000..28_000]) - 8.0);
            assert_eq!(cleaned[40_000..56_000], on.audio[40_000..56_000], "the tone");
        }
        assert_eq!(saved(Voice::Fm, None, 9.0, 8.0).cleaning.map(|c| c.max_db), Some(9.0), "its system's");
        assert_eq!(saved(Voice::Fm, Some(12.0), 9.0, 8.0).cleaning.map(|c| c.max_db), Some(12.0), "its channel's wins");
        assert!(saved(Voice::Fm, Some(0.0), 9.0, 8.0).cleaning.is_none(), "off on its channel");
        assert!(saved(Voice::P25, Some(12.0), 9.0, 8.0).cleaning.is_none(), "digital");
        // (Asked for, levelled as the call is.)
        let level = saved(Voice::Fm, Some(12.0), 0.0, 8.0).cleaning.unwrap().level;
        assert_eq!(level, Level { parts: None, gain_db: 0.0 });
    }

    /// Levelled by transmission, a call has each of its talkers as loud, its page too, and hiss with nobody talking
    /// left down, in its cleaned copy as in its own audio. Nothing else of it is otherwise than by the call.
    #[test]
    fn each_transmission_of_a_call_is_levelled() {
        use crate::dsp::content::tests::{talk, tone};
        use crate::loudness::{speech_level_db, TARGET_DB};
        // (The limiter takes this off the peaks of this test's speech.)
        const LIMITED_DB: f64 = 2.7;
        let noise = |n: usize, by: f32| crate::dsp::inband::units::tests::noise(n, 1).into_iter().map(move |v| v * by);
        // A key-up too short to keep, a loud talker, a page and then a quiet talker, hiss alone.
        let page = [tone(600.9, 8000, 0.5), tone(832.5, 24_000, 0.25), talk(0.12, 4.0)].concat();
        let said = [talk(0.6, 0.2), talk(0.6, 4.0), page, noise(24_000, 0.02).collect()];
        let saved = |voice: Voice, rules: SaveRules| {
            let mut rec = Recorded::new(crate::trunk::inband::InBandSpec::default());
            let mut now_s = 0.0;
            for s in &said {
                let s: Vec<f32> = s.iter().zip(noise(s.len(), 0.001)).map(|(a, b)| a + b).collect();
                for piece in s.chunks(1440) {
                    rec.push(piece, &[], now_s);
                    now_s += 0.18;
                }
                now_s += 2.0;
            }
            kept(Call { voice, ..Default::default() }, rec, SaveRules { min_transmission_s: 0.5, analog_denoise_db: 12.0, ..rules })
        };
        let at = [0, 32_000, 40_000, 64_000, 96_000, 120_000];
        let level = |x: &[f32], k: usize| speech_level_db(&x[at[k] + 400..at[k + 1] - 400]).unwrap_or(-99.0);
        let all = |x: &[f32]| speech_level_db(x).unwrap();
        for voice in [Voice::Fm, Voice::P25] {
            let call = saved(voice, SaveRules::default());
            let each = saved(voice, SaveRules { normalize: Normalize::Transmission, ..Default::default() });
            assert_eq!(each.audio.len(), at[5]);
            assert_eq!(each.record.to_json(), call.record.to_json());
            assert_eq!(each.record.tone_patterns.len(), 1, "the page: {:?}", each.record.tone_patterns);
            assert!(level(&call.audio, 3) < level(&call.audio, 0) - 10.0, "by the call the quiet talker stays so");
            assert_eq!(each.cleaning.is_some(), voice.analog());
            for x in std::iter::once(each.audio).chain(each.cleaning.map(|c| c.cleaned())) {
                assert!((level(&x, 0) - level(&x, 3)).abs() < 1.0, "the talkers: {} and {}", level(&x, 0), level(&x, 3));
                assert!((level(&x, 0) - (TARGET_DB - LIMITED_DB)).abs() < 1.0, "{}", level(&x, 0));
                assert!((all(&x[at[1]..at[3]]) - TARGET_DB).abs() < 0.5, "the page: {}", all(&x[at[1]..at[3]]));
                assert!((level(&x, 1) - level(&x, 2) - 6.02).abs() < 0.1, "its tones as far apart");
                assert!(level(&x, 4) < -25.0, "hiss: {}", level(&x, 4));
            }
        }
    }

    /// Two talkers on a carrier held between them, the second quiet, and a beep as loud as the first in the
    /// second's pause: levelled by transmission the talkers are as loud, and the beep has the gain of the one it's in.
    #[test]
    fn talkers_on_a_held_carrier_are_levelled_and_a_beep_goes_with_its_own() {
        use super::super::calls::CallSource;
        use crate::dsp::content::tests::{talk, tone};
        use crate::loudness::speech_level_db;
        let audio = [talk(0.6, 4.0), talk(0.12, 2.0), vec![0.0; 800], tone(1000.0, 3200, 0.05), vec![0.0; 800], talk(0.12, 3.0)].concat();
        let beep = 49_000..51_500;
        let saved = |normalize| {
            let mut rec = Recorded::new(crate::trunk::inband::InBandSpec::default());
            audio.chunks(1440).enumerate().for_each(|(k, a)| _ = rec.push(a, &[], k as f64 * 0.18));
            let sources = vec![CallSource { src: 7, ..Default::default() }, CallSource { src: 9, time_s: 4.0, ..Default::default() }];
            kept(Call { voice: Voice::Fm, sources, ..Default::default() }, rec, SaveRules { normalize, ..Default::default() })
        };
        let level = |x: &[f32]| speech_level_db(x).unwrap();
        let apart = |x: &[f32]| level(&x[..32_000]) - level(&[&x[33_000..47_000], &x[54_000..]].concat());
        let (call, each) = (saved(Normalize::Call), saved(Normalize::Transmission));
        assert_eq!(each.record.tone_patterns.iter().map(|p| p.pattern).collect::<Vec<_>>(), [trunk_recorder_plugin::PatternKind::Beep]);
        assert!(apart(&call.audio) > 8.0 && apart(&each.audio).abs() < 1.0, "{} {}", apart(&call.audio), apart(&each.audio));
        let raised = |r: std::ops::Range<usize>| level(&each.audio[r.clone()]) - level(&audio[r]);
        let own = crate::loudness::TARGET_DB - level(&audio[33_000..]);
        assert!((raised(beep.clone()) - own).abs() < 1.0, "the beep by {}, its talker by {own}", raised(beep));
    }

    /// A faint whistle held in a pause, which is heard as a long tone, is as far under the speech as it was.
    #[test]
    fn a_whistle_in_a_call_isnt_brought_up() {
        use crate::dsp::content::tests::{talk, tone};
        let audio = [talk(0.3, 4.0), vec![0.0; 800], tone(1800.0, 12_000, 0.03), vec![0.0; 800], talk(0.3, 4.0)].concat();
        let mut rec = Recorded::new(crate::trunk::inband::InBandSpec::default());
        audio.chunks(1440).enumerate().for_each(|(k, a)| _ = rec.push(a, &[], k as f64 * 0.18));
        let saved = kept(Call { voice: Voice::Fm, ..Default::default() }, rec, SaveRules { normalize: Normalize::Transmission, ..Default::default() });
        assert_eq!(saved.record.tone_patterns.iter().map(|p| p.pattern).collect::<Vec<_>>(), [trunk_recorder_plugin::PatternKind::Long]);
        let raised = |r: std::ops::Range<usize>| crate::loudness::speech_level_db(&saved.audio[r.clone()]).unwrap() - crate::loudness::speech_level_db(&audio[r]).unwrap();
        let (whistle, own) = (raised(37_000..44_000), crate::loudness::TARGET_DB - crate::loudness::speech_level_db(&audio[..32_000]).unwrap());
        assert!((whistle - own).abs() < 0.5, "{whistle}, the speech {own}");
    }

    #[test]
    fn tones_are_written_with_their_sender() {
        use super::super::calls::CallSource;
        use crate::dsp::inband::{Origin, ToneKind};
        let src = |src, audio_pos| CallSource { src, time_s: 0.0, audio_pos, ..Default::default() };
        let sources = [src(7, Some(0)), src(9, Some(16000)), src(11, None)];
        let t = ToneSeg { kind: ToneKind::Dtmf('#'), start: 20000, len: 800, level: Some(127), origin: Origin::Frame, doubtful: false };
        let e = tone_entry(&t, &sources);
        assert_eq!((e.kind.as_str(), e.value.as_str(), e.pos, e.len, e.src, e.origin.as_str()), ("dtmf", "#", 2.5, 0.1, 9, "frame"));
        let r = CallRecord { tones: vec![e], ..Default::default() };
        let json = r.to_json();
        assert!(json.contains(r##""tones":[{"type":"dtmf","value":"#","pos":2.5,"len":0.1,"src":9,"origin":"frame","level":3.2}]"##), "{json}");
        assert!(!CallRecord::default().to_json().contains("tones"), "none: no field");
        // Its pattern: a page, written with its format.
        let page = [ToneSeg { kind: ToneKind::Single(781.25), start: 16000, len: 7840, level: None, origin: Origin::Frame, doubtful: false }, ToneSeg { kind: ToneKind::Single(875.0), start: 24000, len: 23840, level: None, origin: Origin::Frame, doubtful: false }];
        let p: Vec<TonePattern> = inband::pattern::patterns(&page).iter().map(|p| tone_pattern(p, talking_at(&sources, p.start), vec!["NORWALK_EMS".into()])).collect();
        let r = CallRecord { tone_patterns: p, ..Default::default() };
        let json = r.to_json();
        assert!(json.contains(r#""tone_patterns":[{"pattern":"two_tone","tones":[781.25,875.0],"lengths":[0.98,2.98],"format":"Quick Call II","pos":2,"len":3.98,"src":9,"origin":"frame","text":"two-tone 781.25 → 875 Hz, 0.98 + 2.98 s (Quick Call II)","signals":["NORWALK_EMS"]}]"#), "{json}");
    }

    #[test]
    fn short_transmissions_are_dropped() {
        let mut tx = Transmissions::default();
        // 1 s at t 0, a 0.2 s key-up at 3 s, 2 s at 5 s; frames 0.18 s apart inside each.
        let mut audio = Vec::new();
        for (t0, secs) in [(0.0, 1.0), (3.0, 0.2), (5.0, 2.0)] {
            let mut t = t0;
            let end = audio.len() + (secs * 8000.0) as usize;
            while audio.len() < end {
                tx.note(audio.len(), t, false);
                audio.extend(std::iter::repeat_n(t0 as f32, 1440.min(end - audio.len())));
                t += 0.18;
            }
        }
        assert_eq!(tx.txs.iter().map(|x| x.start).collect::<Vec<_>>(), [0, 8000, 9600]);
        assert_eq!(tx.kept(audio.len(), 0.5, 8000), Some(vec![0..8000, 9600..25600]));
        assert_eq!(tx.kept(audio.len(), 0.0, 8000), None);
        // Left out, the others are where their audio went, heard when they were; those left aren't judged again.
        let [first, _, third] = tx.stretches()[..] else { panic!("three of them") };
        for (ranges, starts, heard) in [(vec![0..8000, 9600..25600], vec![0, 8000], vec![first, third]), (vec![0..8000], vec![0], vec![first])] {
            let mut left = tx.clone();
            left.keep(&ranges, audio.len());
            assert_eq!((left.starts(), left.stretches(), left.heard()), (starts, heard.clone(), Some((first.0, heard[heard.len() - 1].1))));
            assert_eq!(left.kept(audio.len(), 60.0, 8000), None);
        }
        // The last one turns out encrypted: only it goes.
        tx.mark_encrypted(5.3);
        assert_eq!(tx.kept(audio.len(), 0.0, 8000), Some(vec![0..8000, 8000..9600]));
        assert!(tx.current_dropped());
        // Unless it was decrypted.
        tx.mark_decrypted(5.4);
        assert!(!tx.current_dropped());
        assert_eq!(tx.kept(audio.len(), 0.0, 8000), None);
        // Encrypted, with no audio of it: the next one is left out too, unless it's said to be clear.
        for clear in [false, true] {
            let mut tx = tx.clone();
            tx.mark_encrypted(8.0);
            if clear {
                tx.mark_clear(9.0);
            }
            tx.note(audio.len(), 9.0, false);
            assert_eq!(tx.current_dropped(), !clear);
            // Said once its audio has begun: the mark was the last one's.
            tx.mark_clear(9.2);
            assert!(!tx.current_dropped());
            // Not one said of itself.
            tx.mark_encrypted(9.3);
            tx.mark_clear(9.4);
            assert!(tx.current_dropped());
        }
        // Announced before its audio: the next transmission's.
        let mut tx = Transmissions::default();
        tx.mark_encrypted(0.0);
        tx.mark_decrypted(0.0);
        tx.note(0, 0.1, false);
        assert!(!tx.current_dropped());
    }

    /// What follows a fade is the same transmission's: a piece of it too short to be one isn't left out, and it's
    /// encrypted or clear as one. When it was heard still shows the gap. Said to be encrypted meanwhile, it's another's.
    #[test]
    fn a_fade_doesnt_divide_a_transmission() {
        let heard = |faded: bool, encrypted: bool| {
            let mut tx = Transmissions::default();
            tx.note(0, 0.0, false);
            if encrypted {
                tx.mark_encrypted(0.8);
            }
            tx.note(1440, 0.9, faded);
            tx.note(2880, 1.08, false);
            (tx.kept(4320, 0.2, 8000), tx.stretches())
        };
        let apart = vec![(0.0, 0.0), (0.9, 1.08)];
        assert_eq!(heard(true, false), (Some(vec![0..4320]), apart.clone()));
        assert_eq!(heard(false, false), (Some(vec![1440..4320]), apart.clone()), "a key-up, then a transmission");
        assert_eq!(heard(true, true), (Some(vec![]), apart));
    }

    /// A call the site moved has a `freqList` entry for each channel: when it
    /// began there, where in its audio and how long, and that stretch's errors.
    #[test]
    fn a_moved_call_lists_each_channel() {
        use super::super::frames::ErrorInterval as Interval;
        let call = Call { talkgroup: 3017, freq_hz: 771_831_250, start_s: 100.0, ..Default::default() };
        let mut errors = FrameErrors::default();
        // 12 s of IMBE frames: 10 s, then 2 s.
        errors.intervals = vec![Interval { frames: 500, errors: 7, ..Default::default() }, Interval { frames: 100, errors: 3, ..Default::default() }];
        let seams = [Seam { left_hz: 771_506_250, at_sample: 8000, at_s: 101.0 }];
        let info = ConcludeInfo { epoch_ms_at_zero: 1_700_000_000_000.0, audio_seconds: 12.0, end_s: 112.0, seams: &seams, ..ConcludeInfo::plain(&errors) };
        let f = call_record(&call, &info).0.freq_list;
        let got: Vec<_> = f.iter().map(|e| (e.freq, e.time, e.pos, e.len, e.error_count)).collect();
        assert_eq!(got, [(771_506_250, 1_700_000_100, 0.0, 1.0, 0), (771_831_250, 1_700_000_101, 1.0, 11.0, 10)]);
        // Not moved: one entry, the whole call, every error.
        let f = call_record(&call, &ConcludeInfo { seams: &[], ..info }).0.freq_list;
        assert_eq!(f.iter().map(|e| (e.freq, e.pos, e.len, e.error_count)).collect::<Vec<_>>(), [(771_831_250, 0.0, 12.0, 10)]);
    }

    #[test]
    fn a_sources_position_is_in_the_call_json() {
        use crate::position::Position;
        use crate::trunk::calls::{CallManager, Flags};
        let mut call = Call { talkgroup: 101, ..Default::default() };
        for src in [7, 8] {
            CallManager::note_source(&mut call, Some(src), 0.0, Default::default());
        }
        assert!(CallManager::note_position(&mut call, &Position { unit: 8, lat: 30.0529, lon: -83.17565, source: "HarrisP25_TDMA" }));
        assert!(!CallManager::note_position(&mut call, &Position { unit: 8, lat: 30.0529, lon: -83.17565, source: "HarrisP25_TDMA" }), "the same again");
        assert!(!CallManager::note_position(&mut call, &Position { unit: 9, lat: 1.0, lon: 1.0, source: "HarrisP25_TDMA" }), "not on the call");
        let errors = FrameErrors::default();
        let info = ConcludeInfo { on: RecordedOn { recorder: 0, source: 2 }, ..ConcludeInfo::plain(&errors) };
        let json = call_record(&call, &info).0.to_json();
        assert!(json.contains("\"src\":7,") && json.matches("\"lat\"").count() == 1, "{json}");
        assert!(json.contains("\"source_num\":2,"), "the radio it was heard on: {json}");
        // What it was and what the air carried: its system's kind, its voice, its NAC (P25 only).
        call.nac = Some(0x293);
        let r = call_record(&call, &info).0;
        assert_eq!((r.system_type.as_str(), r.voice_mode.as_str(), r.nac.as_str()), ("p25", "p25", "293"));
        // What made its audio: the setting's for its codec, for those that have a choice.
        assert_eq!(r.vocoder, "", "no voice frames");
        use trunk_recorder_plugin::Codec;
        for (codec, name) in [(Codec::Imbe, "radio"), (Codec::Ambe, "enhanced"), (Codec::Acelp, "")] {
            let mut errors = FrameErrors::default();
            errors.add(&super::super::frames::VoiceFrame { codec, kind: trunk_recorder_plugin::FrameKind::Voice, errs: 0, e0: 0, erased: false, bits: vec![], tone: None, lost: None, air: None });
            assert_eq!(call_record(&call, &ConcludeInfo { errors: &errors, ..info }).0.vocoder, name);
        }
        call.voice = Voice::Fm;
        let r = call_record(&call, &info).0;
        assert_eq!((r.voice_mode.as_str(), r.nac.as_str()), ("fm", ""), "an analog call has no NAC");
        call.voice = Voice::P25;
        call.nac = Some(0x2a);
        assert_eq!(call_record(&call, &info).0.nac, "02A", "three digits, as the NAC is written");
        call.voice = Voice::P25;
        // Each source's own flags.
        CallManager::note_source(&mut call, Some(8), 0.0, Flags { emergency: true, priority: 7, ..Default::default() });
        let json = call_record(&call, &info).0.to_json();
        assert!(json.contains("\"src\":7,\"time\":0,\"pos\":0,\"emergency\":0,\"encrypted\":0,\"duplex\":0,\"mode\":0,\"priority\":0,"), "{json}");
        assert!(json.contains("\"src\":8,\"time\":0,\"pos\":0,\"emergency\":1,\"encrypted\":0,\"duplex\":0,\"mode\":0,\"priority\":7,"), "{json}");
        assert!(json.contains("\"tag_ota\":\"\",\"lat\":30.052900,\"lon\":-83.175650}]"), "{json}");
        // An analog radio's ID: the signalling it came in, by Trunk Recorder's decoders' names.
        use crate::dsp::inband::units::{Kind, UnitId};
        let mut tx = Transmissions::default();
        let mdc = UnitId { kind: Kind::Mdc1200, unit: 0x1c13, emergency: false };
        assert!(CallManager::note_units(&mut call, &mut tx, &[mdc], 1.0));
        assert!(!CallManager::note_units(&mut call, &mut tx, &[mdc], 1.1), "the same again");
        CallManager::note_units(&mut call, &mut tx, &[UnitId { kind: Kind::FleetSync, unit: 1_011_270, emergency: false }], 2.0);
        let r = call_record(&call, &info).0;
        let signals: Vec<_> = r.src_list.iter().map(|s| (s.src, s.signal_system.as_str())).collect();
        assert_eq!(signals, [(7, ""), (8, ""), (7187, "MDC1200"), (1_011_270, "FLEETSYNC")]);
    }
}

/// What becomes of a finished call's audio: which calls are kept, and how
/// they sound.
#[derive(Clone, Copy, Debug)]
pub struct SaveRules {
    /// Keep calls with no decoded audio (encrypted, lost).
    pub keep_silent: bool,
    /// Drop calls with less audio than this, s (Trunk Recorder's minDuration).
    pub min_call_s: f64,
    /// Leave out transmissions shorter than this, s (minTransmissionDuration).
    pub min_transmission_s: f64,
    /// What is brought to one level ([`crate::loudness`]).
    pub normalize: Normalize,
    /// Then raise (or lower) digital and analog audio by this much, dB,
    /// under the limiter (Trunk Recorder's digitalLevels / analogLevels).
    pub digital_gain_db: f32,
    pub analog_gain_db: f32,
    /// Analog calls' steady noise reduced by up to this in their .m4a, dB; 0 = left as it is (a
    /// conventional channel's own wins: [`Call::denoise_db`]).
    pub analog_denoise_db: f32,
    /// Drop an analog conventional call that held one steady sound throughout (hiss, a whistle:
    /// [`NotSaved::Noise`]). The app's config turns it on (`keepNoiseCalls` off), except where calls
    /// are kept for what's decoded from them (`dataOnly`).
    pub drop_noise: bool,
}

impl Default for SaveRules {
    fn default() -> Self {
        SaveRules { keep_silent: false, min_call_s: 0.0, min_transmission_s: 0.0, normalize: Normalize::Call, digital_gain_db: 0.0, analog_gain_db: 0.0, analog_denoise_db: 0.0, drop_noise: false }
    }
}

#[derive(Clone, Debug)]
pub struct Concluded {
    pub call: Call,
    /// Its record: Trunk Recorder's call JSON.
    pub record: CallRecord,
    /// The call's system's short name (its folder).
    pub short_name: String,
    /// The site its copy was kept from ([`super::engine::SiteConfig::name`]; empty: conventional).
    pub site: String,
    /// `<talkgroup>-<start epoch>_<freq>[.slot]`
    pub base_name: String,
    /// 8 kHz mono in [−1, 1].
    pub audio: Vec<f32>,
    /// Its .m4a's cleaned copy, to be made where the .m4a is ([`Cleaning::cleaned`]). None: not asked
    /// for ([`denoise_asked`]), or not analog.
    pub cleaning: Option<Cleaning>,
    /// The vocoder frames `audio` was made from, all of them in order. None: not asked for
    /// ([`super::engine::Engine::keep_frames`]), or analog.
    pub frames: Option<Vec<super::frames::CallFrame>>,
}

/// How far a call's steady noise is reduced in its .m4a, dB: an analog one's, as its channel says, else
/// its system ([`SaveRules::analog_denoise_db`]). None: it isn't.
fn denoise_asked(call: &Call, rules: &SaveRules) -> Option<f32> {
    Some(call.denoise_db.unwrap_or(rules.analog_denoise_db)).filter(|&db| db > 0.0 && call.voice.analog())
}

/// What saving a call needs from its system.
pub struct SaveContext<'a> {
    pub rules: SaveRules,
    /// An encrypted call is kept though silent: its system records them
    /// ([`super::CallConfig::record_encrypted`], the one setting for both).
    pub keep_encrypted: bool,
    pub short_name: &'a str,
    /// Its system's kind ([`super::Protocol::kind`], or "conventional").
    pub system_type: SystemKind,
    /// Its system's id.
    pub system_id: super::SystemId,
    /// The site's name and id (empty, 0: conventional).
    pub site: &'a str,
    pub site_id: super::SiteId,
    /// Wall clock (Unix ms) at the engine's time 0.
    pub epoch_ms_at_zero: f64,
    /// Its radios' talker aliases, and its unit names file.
    pub units: Option<&'a UnitAliases>,
    pub unit_tags: Option<&'a UnitTags>,
    /// The system's signals: its calls' tone patterns are named by them.
    pub signals: &'a [Signal],
    /// How its voice was played ([`ConcludeInfo::sound`]).
    pub sound: mbe::Sound,
    /// When the first of its copies began (multi-site; None: its own start).
    pub first_s: Option<f64>,
    /// Its call's id, as the world knows it ([`ConcludeInfo::call_num`]).
    pub call_num: Option<super::CallId>,
    /// The talker its `transmission_id` names ([`ConcludeInfo::first_talker`]).
    pub first_talker: Option<u32>,
}

/// Where a call was recorded: its recorder (the call JSON's `recorder_num`:
/// a trunked call's slot in the recorder pool, a conventional call's channel)
/// and the source it was heard on (`source_num`: its position in `sources`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordedOn {
    pub recorder: u32,
    pub source: usize,
}

/// A recorded call that wasn't saved ([`save_call`]), and what it had.
#[derive(Clone, Debug)]
pub struct Unsaved {
    pub call: Call,
    /// Its call's id, as the world knows it (as a saved one's `call_num`).
    pub call_num: super::CallId,
    /// Silent, short, encrypted or noise (never [`NotSaved::WriteFailed`] or [`NotSaved::NoData`]: the platform's).
    pub why: NotSaved,
    /// What it had: its record as a saved call's is (its length is the audio left once short and encrypted
    /// transmissions were), and its voice frames and how many were bad.
    pub record: CallRecord,
    pub frames: u64,
    pub bad_frames: u64,
}

/// A finished call made ready to save: transmissions shorter than its
/// rules allow left out, its loudness and level set, Trunk Recorder's call
/// JSON written. `Err` when it isn't kept (silent, encrypted, or shorter
/// than its system's minimum).
pub fn save_call(h: Held, cx: &SaveContext) -> Result<Concluded, Unsaved> {
    let rules = &cx.rules;
    let freq_error_hz = h.rec.freq_error_hz();
    let talks = h.talks();
    let Held { call, rec, on, .. } = h;
    let Recorded { mut audio, frames, inband, reception, steady, seams, filler, .. } = rec;
    let record_of = |call: &Call, audio_seconds: f64| {
        call_record(
            call,
            &ConcludeInfo {
                short_name: cx.short_name,
                system_type: cx.system_type,
                system_id: cx.system_id,
                site: cx.site,
                site_id: cx.site_id,
                epoch_ms_at_zero: cx.epoch_ms_at_zero,
                audio_seconds,
                errors: &frames.errors,
                sound: cx.sound,
                tones: inband.segs(),
                patterns: inband.patterns(),
                signals: cx.signals,
                on,
                end_s: call.last_audio_s,
                units: cx.units,
                unit_tags: cx.unit_tags,
                reception,
                freq_error_hz: freq_error_hz.map_or(0, |e| e.round() as i32),
                first_s: cx.first_s,
                call_num: cx.call_num,
                first_talker: cx.first_talker,
                seams: &seams,
            },
        )
    };
    // (As long as it was on the air: what filled its end counts here, though it isn't saved.)
    let short = ((audio.len() + filler) as f64) < rules.min_call_s * mbe::SAMPLE_RATE as f64 && !audio.is_empty();
    let noise = rules.drop_noise && steady == Some(true);
    if (audio.is_empty() && !(rules.keep_silent || call.encrypted && cx.keep_encrypted)) || short || noise {
        let bad_frames = frames.errors.intervals.iter().map(|i| i.bad_frames as u64).sum();
        let why = if short {
            NotSaved::Short
        } else if noise {
            NotSaved::Noise
        } else if call.encrypted {
            NotSaved::Encrypted
        } else {
            NotSaved::Silent
        };
        let record = record_of(&call, audio.len() as f64 / mbe::SAMPLE_RATE as f64).0;
        return Err(Unsaved { call_num: cx.call_num.unwrap_or(call.id), why, record, frames: frames.count() as u64, bad_frames, call });
    }
    let gain_db = if call.voice.analog() { rules.analog_gain_db } else { rules.digital_gain_db } as f64;
    let parts = match rules.normalize {
        Normalize::Off => None,
        Normalize::Call => Some(Parts::whole(audio.len())),
        Normalize::Transmission => Some(Parts::of(&audio, &talks, inband.patterns().iter().map(|p| (p.range(), info(p.kind).levelled)))),
    };
    let level = Level { parts, gain_db };
    // (Before levelling, so its level is set from the cleaned speech; done off this thread.)
    let cleaning = denoise_asked(&call, &rules).map(|max_db| Cleaning { audio: audio.clone(), max_db, tones: inband.segs().iter().map(ToneSeg::range).collect(), level: level.clone() });
    level.apply(&mut audio);
    let (record, base_name) = record_of(&call, audio.len() as f64 / mbe::SAMPLE_RATE as f64);
    let frames = frames.placed(audio.len(), &call.sources);
    Ok(Concluded { call, record, short_name: cx.short_name.to_string(), site: cx.site.to_string(), base_name, audio, cleaning, frames })
}

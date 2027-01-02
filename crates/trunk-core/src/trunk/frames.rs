//! Per-call vocoder frame records: the FEC error summary written to the call
//! JSON (in intervals, so bursts stand out), and the frames themselves when a
//! plugin takes them with the finished call. (As they're decoded they are a
//! signal tap, `voice.frames`: [`super::taps`].)

use crate::mbe::{FRAME_SAMPLES, SAMPLE_RATE};
// (The plugin SDK's, which plugins get on the `voice` topic.)
pub use trunk_recorder_plugin::{AirBits, CallFrame, Codec, VoiceFrame};

/// Seconds of audio per [`ErrorInterval`].
pub const ERROR_INTERVAL_S: f64 = 10.0;
const INTERVAL_SAMPLES: usize = (ERROR_INTERVAL_S * SAMPLE_RATE as f64) as usize;

/// The longest gap in a transmission's voice, s: after a longer one, what comes next is another's.
/// (P25 Phase 1 tells its own from another's after longer: [`super::tracker`].)
pub const MAX_GAP_S: f64 = 1.0;
/// How far off its grid a voice block after a gap may come, s: further off, it is another radio's.
const GRID_S: f64 = 0.003;

/// Voice blocks, sent every `block_s`, that never arrived between one heard at `last` and the next at `t` (s).
pub fn blocks_missed(last: f64, t: f64, block_s: f64) -> u32 {
    ((t - last) / block_s).round().max(1.0) as u32 - 1
}

/// Whether `t` is a whole number of blocks (one or more) after `last`.
pub fn on_grid(last: f64, t: f64, block_s: f64) -> bool {
    (t - last - (blocks_missed(last, t, block_s) + 1) as f64 * block_s).abs() <= GRID_S
}

/// Voice blocks lost between one heard at `last` and the next at `t`: those missed, or none when the
/// next is off the last one's grid (another transmission's, the end of the one before missed).
fn blocks_lost(last: f64, t: f64, block_s: f64) -> u32 {
    if on_grid(last, t, block_s) { blocks_missed(last, t, block_s) } else { 0 }
}

/// Whether `frames`, heard after none for a while, go on with the transmission before: their decoder says the
/// voice between was its own and never arrived ([`VoiceFrame::lost`]), a fade. The one answer to that, for where
/// calls and their transmissions divide ([`super::calls::CallConfig::new_transmission`], [`super::record::Transmissions`]).
pub fn after_fade(frames: &[VoiceFrame]) -> bool {
    frames.first().and_then(|f| f.lost).is_some_and(|n| n > 0)
}

/// When a transmission's last voice block came, to tell what never arrived before the next
/// ([`VoiceFrame::lost`]): only inside a transmission, so its decoder says when one is over.
#[derive(Clone, Copy, Debug, Default)]
pub struct VoiceGaps {
    last: Option<f64>,
}

impl VoiceGaps {
    /// A block heard at `t`: those missed since the last one (0 with none before it, after more than
    /// [`MAX_GAP_S`], or off the last one's grid).
    pub fn block(&mut self, t: f64, block_s: f64) -> u32 {
        self.last.replace(t).filter(|l| t - l <= MAX_GAP_S).map_or(0, |last| blocks_lost(last, t, block_s))
    }

    /// Whether, in a transmission's voice, a block is due at `t`.
    pub fn due(&self, t: f64, block_s: f64) -> bool {
        self.last.is_some_and(|l| on_grid(l, t, block_s))
    }

    /// The transmission is over, or something other than voice was sent.
    pub fn over(&mut self) {
        self.last = None;
    }
}

/// Lost frames of two stretches together (None: not known of either).
fn lost_in_both(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (None, None) => None,
        _ => Some(a.unwrap_or(0) + b.unwrap_or(0)),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ErrorInterval {
    pub frames: u32,
    /// FEC-corrected bit errors.
    pub errors: u64,
    /// Frames repeated, muted or erased.
    pub bad_frames: u32,
    /// The most errors in one frame.
    pub max_frame_errors: u32,
    /// Frames that never arrived, so are in none of the above ([`VoiceFrame::lost`]; None: not known).
    pub lost: Option<u32>,
}

/// A call's FEC errors, per [`ERROR_INTERVAL_S`] of its audio.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameErrors {
    pub intervals: Vec<ErrorInterval>,
    /// The codec its frames are in (none: no frames yet).
    codec: Option<Codec>,
}

impl FrameErrors {
    /// The codec its frames are in (none: no frames yet).
    pub fn codec(&self) -> Option<Codec> {
        self.codec
    }

    /// Samples of audio each of its frames is ([`Codec::samples`]; with none yet, [`FRAME_SAMPLES`]).
    pub fn frame_samples(&self) -> usize {
        self.codec.map_or(FRAME_SAMPLES, Codec::samples)
    }

    fn interval_frames(&self) -> u32 {
        (INTERVAL_SAMPLES / self.frame_samples()) as u32
    }

    pub fn add(&mut self, f: &VoiceFrame) {
        self.codec.get_or_insert(f.codec);
        self.add_stat(FrameStat::of(f));
    }

    fn add_stat(&mut self, f: FrameStat) {
        let full = self.interval_frames();
        if self.intervals.last().is_none_or(|i| i.frames >= full) {
            self.intervals.push(ErrorInterval::default());
        }
        let i = self.intervals.last_mut().unwrap();
        i.frames += 1;
        if let Some(errs) = f.errs {
            i.errors += errs as u64;
            i.max_frame_errors = i.max_frame_errors.max(errs);
        }
        i.bad_frames += f.bad as u32;
        i.lost = lost_in_both(i.lost, f.lost);
    }

    /// The share of voice frames decoded cleanly (not repeated, muted or
    /// lost), 0–1; None with no frames (analog).
    pub fn clean_share(&self) -> Option<f64> {
        let (n, bad) = self.intervals.iter().fold((0u64, 0u64), |(n, b), i| (n + i.frames as u64, b + i.bad_frames as u64));
        (n > 0).then(|| (n - bad) as f64 / n as f64)
    }

    pub fn total_errors(&self) -> u64 {
        self.intervals.iter().map(|i| i.errors).sum()
    }

    /// Frames that never arrived (None: not known, or no frames).
    pub fn lost(&self) -> Option<u64> {
        self.intervals.iter().fold(None, |n, i| lost_in_both(n, i.lost)).map(u64::from)
    }

    /// Seconds of the call's audio each interval is.
    fn interval_s(&self) -> f64 {
        self.interval_frames() as f64 * self.frame_samples() as f64 / SAMPLE_RATE as f64
    }

    /// The errors of the intervals centred in `from_s..to_s` of the call's audio
    /// (each interval is [`ERROR_INTERVAL_S`]: one goes wholly to the stretch with most of it).
    pub fn errors_in(&self, from_s: f64, to_s: f64) -> u64 {
        let (s, frame_s) = (self.interval_s(), self.frame_samples() as f64 / SAMPLE_RATE as f64);
        let mid = |k: usize, i: &ErrorInterval| k as f64 * s + i.frames as f64 * frame_s / 2.0;
        self.intervals.iter().enumerate().filter(|&(k, i)| (from_s..to_s).contains(&mid(k, i))).map(|(_, i)| i.errors).sum()
    }

    /// The call record's `errorList`: `pos` / `len` in seconds of the call's audio.
    pub fn intervals(&self) -> Vec<super::record::ErrorInterval> {
        let frame = self.frame_samples() as f64;
        let interval_s = self.interval_s();
        self.intervals
            .iter()
            .enumerate()
            .map(|(k, i)| super::record::ErrorInterval {
                pos: k as f64 * interval_s,
                len: (i.frames as f64 * frame / SAMPLE_RATE as f64 * 100.0).round() / 100.0,
                frames: i.frames as u64,
                error_count: i.errors as u64,
                bad_frames: i.bad_frames as u64,
                max_frame_errors: i.max_frame_errors as u64,
                lost_frames: i.lost.map(u64::from),
            })
            .collect()
    }
}

/// A call's frame bookkeeping: the error summary, and (asked for) the frames.
#[derive(Clone, Debug, Default)]
pub struct CallFrames {
    pub errors: FrameErrors,
    /// Each frame's errors, in order (so the summary can be redone for
    /// the frames a call keeps: [`CallFrames::keep`]).
    stats: Vec<FrameStat>,
    /// The frames, in step with `stats` (none: not asked for, [`CallFrames::keeping`]).
    voice: Option<Vec<VoiceFrame>>,
}

/// What [`FrameErrors`] needs of a frame.
#[derive(Clone, Copy, Debug)]
struct FrameStat {
    /// Bit errors corrected; None when it was lost.
    errs: Option<u32>,
    bad: bool,
    /// Frames before it that never arrived ([`VoiceFrame::lost`]).
    lost: Option<u32>,
    /// No voice of its call's: neither counted nor saved ([`CallFrames::filler`]).
    filler: bool,
}

impl FrameStat {
    fn of(f: &VoiceFrame) -> FrameStat {
        FrameStat { errs: (!f.erased).then_some(f.errs), bad: f.bad(), lost: f.lost, filler: false }
    }
}

impl CallFrames {
    /// Of a new call, the frames themselves kept too if `on`, for its frames file ([`CallFrames::placed`]).
    pub fn keeping(on: bool) -> CallFrames {
        CallFrames { voice: on.then(Vec::new), ..Default::default() }
    }

    /// The frames kept, each where it is in the call's `audio_len` samples as saved, with which of
    /// `sources` (placed in it) was talking. None: not kept, none (analog), or not in step with the audio.
    pub fn placed(self, audio_len: usize, sources: &[super::calls::CallSource]) -> Option<Vec<CallFrame>> {
        let frame = self.errors.frame_samples();
        let voice = self.voice.filter(|v| !v.is_empty() && v.len() * frame == audio_len)?;
        let mut talker = super::record::talkers(sources);
        let place = |(k, f)| {
            let at: usize = k * frame;
            CallFrame { pos_ms: (at * 1000 / SAMPLE_RATE as usize) as u64, unit: talker(at), frame: f }
        };
        Some(voice.into_iter().enumerate().map(place).collect())
    }

    pub fn push(&mut self, f: &VoiceFrame) {
        if let Some(v) = &mut self.voice {
            v.push(f.clone());
        }
        self.stats.push(FrameStat::of(f));
        self.errors.add(f);
    }

    /// Whether any of samples `at` of the call's `audio_len` is voice decoded as sent: a frame neither repeated nor
    /// muted, nor filler. Audio with no frames (analog), or not in step with them: all of it is.
    pub fn decoded_in(&self, at: &std::ops::Range<usize>, audio_len: usize) -> bool {
        let frame = self.errors.frame_samples();
        self.stats.is_empty() || self.stats.len() * frame != audio_len || self.stats.iter().take(at.end.div_ceil(frame)).skip(at.start / frame).any(|s| !s.bad && !s.filler)
    }

    /// Frames so far.
    pub fn count(&self) -> usize {
        self.stats.len()
    }

    /// The last `n` frames, before the last `after`, filled the end of a voice block and were no voice
    /// ([`super::voice::TrackerOut::Filler`]): from now on they aren't counted, and the saved call leaves
    /// them out ([`super::recorded::Recorded::trim`]). They stay until then, so the audio's frames are in step.
    pub fn filler(&mut self, n: usize, after: usize) {
        let end = self.stats.len().saturating_sub(after);
        for st in &mut self.stats[end.saturating_sub(n)..end] {
            st.filler = true;
        }
        self.sum();
    }

    /// `ranges` of the call's `audio_len` samples without the filler's ([`Self::filler`]); None: it has none.
    pub fn without_filler(&self, ranges: &[std::ops::Range<usize>], audio_len: usize) -> Option<Vec<std::ops::Range<usize>>> {
        let frame = self.errors.frame_samples();
        if !self.stats.iter().any(|s| s.filler) || self.stats.len() * frame != audio_len {
            return None;
        }
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        for r in ranges {
            let from = out.len();
            for k in (r.start / frame..r.end.div_ceil(frame)).filter(|&k| !self.stats[k].filler) {
                let f = (k * frame).max(r.start)..((k + 1) * frame).min(r.end);
                match out[from..].last_mut() {
                    Some(l) if l.end == f.start => l.end = f.end,
                    _ => out.push(f),
                }
            }
        }
        Some(out)
    }

    /// The error summary, of the frames that are its voice.
    fn sum(&mut self) {
        self.errors = FrameErrors { intervals: Vec::new(), codec: self.errors.codec };
        for &st in self.stats.iter().filter(|s| !s.filler) {
            self.errors.add_stat(st);
        }
    }

    /// Keep only the frames whose audio is in `ranges` (sample ranges of the
    /// call's `audio_len` samples), the error summary redone for them. A
    /// call's digital audio is its frames one after another; when it isn't
    /// (analog: no frames), nothing changes.
    pub fn keep(&mut self, ranges: &[std::ops::Range<usize>], audio_len: usize) {
        let frame = self.errors.frame_samples();
        if self.stats.is_empty() || self.stats.len() * frame != audio_len {
            return;
        }
        let kept = |k: usize| ranges.iter().any(|r| r.contains(&(k * frame)));
        // (What was lost after a frame left out isn't between two that are kept: it goes too.)
        for k in (1..self.stats.len()).filter(|&k| kept(k) && !kept(k - 1)) {
            let lost = self.stats[k].lost.map(|_| 0);
            self.stats[k].lost = lost;
            if let Some(v) = &mut self.voice {
                v[k].lost = lost;
            }
        }
        let mut k = 0;
        self.stats.retain(|_| (kept(k), k += 1).0);
        if let Some(v) = &mut self.voice {
            let mut k = 0;
            v.retain(|_| (kept(k), k += 1).0);
        }
        self.sum();
    }
}

/// What a decoder's test heard of a transmission: its voice frames, and how many it says were lost
/// (each frame must say, 0 or more).
#[cfg(test)]
pub(crate) fn heard_and_lost<'a>(frames: impl Iterator<Item = &'a VoiceFrame>) -> (u32, u32) {
    frames.fold((0, 0), |(n, lost), f| (n + 1, lost + f.lost.expect("known")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mbe::Kind;

    /// Filler isn't counted once told, and is left out of what's kept, with other parts or alone.
    #[test]
    fn filler_is_no_voice() {
        let mut f = CallFrames::default();
        for k in 0..20 {
            let kind = if k % 10 >= 7 { Kind::Repeat } else { Kind::Voice };
            f.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 1, erased: false, kind, tone: None, lost: None, air: None });
        }
        let len = 20 * FRAME_SAMPLES;
        assert_eq!(f.without_filler(&[0..len], len), None);
        assert_eq!(f.errors.clean_share(), Some(14.0 / 20.0));
        // Two transmissions' ends: the first's told with the second's voice already in.
        f.filler(3, 10);
        f.filler(3, 0);
        assert_eq!((f.errors.clean_share(), f.errors.total_errors(), f.count()), (Some(1.0), 14, 20));
        let at = |k: usize| k * FRAME_SAMPLES;
        assert_eq!(f.without_filler(&[0..len], len), Some(vec![0..at(7), at(10)..at(17)]));
        assert_eq!(f.without_filler(&[at(5)..at(10), at(10)..at(20)], len), Some(vec![at(5)..at(7), at(10)..at(17)]));
        // More than there is: all of it.
        f.filler(99, 0);
        assert_eq!((f.errors.clean_share(), f.without_filler(&[0..len], len)), (None, Some(vec![])));
    }

    fn frame(errs: u32, kind: Kind) -> VoiceFrame {
        VoiceFrame { codec: Codec::Imbe, bits: vec![1; 88], e0: 0, errs, erased: false, kind, tone: None, lost: None, air: None }
    }

    /// Lost frames are counted once each, in the interval of the frame after them; not known isn't 0;
    /// and trimmed, only those between two frames kept.
    #[test]
    fn lost_frames_are_counted_where_the_next_one_came() {
        let of = |lost: &[(usize, u32)], n: usize| {
            let mut f = CallFrames::keeping(true);
            for k in 0..n {
                let lost = lost.iter().find(|l| l.0 == k).map_or(0, |l| l.1);
                f.push(&VoiceFrame { lost: Some(lost), ..frame(0, Kind::Voice) });
            }
            f
        };
        assert_eq!(of(&[(1, 2), (3, 3)], 4).errors.lost(), Some(5));
        let mut f = of(&[(100, 2), (500, 3)], 600);
        assert_eq!(f.errors.intervals().iter().map(|i| i.lost_frames).collect::<Vec<_>>(), [Some(2), Some(3)]);
        assert_eq!((f.errors.lost(), f.errors.clean_share()), (Some(5), Some(1.0)), "none of them in the frames that came");
        let mut unknown = CallFrames::default();
        assert_eq!(unknown.errors.lost(), None);
        unknown.push(&frame(0, Kind::Voice));
        assert_eq!((unknown.errors.lost(), unknown.errors.intervals()[0].lost_frames), (None, None));
        // The first 100 left out, and the gap after them; the second gap is inside what's kept.
        let at = |k: usize| k * FRAME_SAMPLES;
        f.keep(&[at(100)..at(600)], at(600));
        assert_eq!(f.errors.lost(), Some(3));
        let voice = f.placed(at(500), &[]).unwrap();
        assert_eq!(voice.iter().filter_map(|v| v.frame.lost).sum::<u32>(), 3, "the frames kept say the same");
    }

    #[test]
    fn gaps_are_told_only_inside_a_transmission() {
        let mut g = VoiceGaps::default();
        assert_eq!([0.0, 0.06, 0.24, 0.3].map(|t| g.block(t, 0.06)), [0, 0, 2, 0]);
        assert_eq!(g.block(0.3 + 0.21, 0.06), 0, "off its grid: another radio's");
        assert_eq!(g.block(0.51 + 1.2, 0.06), 0, "too long after");
        g.over();
        assert!(!g.due(1.77, 0.06));
        assert_eq!(g.block(1.71 + 0.18, 0.06), 0, "another transmission");
    }

    #[test]
    fn errors_bucket_by_ten_seconds() {
        let mut e = FrameErrors::default();
        for k in 0..1200 {
            e.add(&frame(if k == 700 { 9 } else { 1 }, if k == 1100 { Kind::Repeat } else { Kind::Voice }));
        }
        assert_eq!(e.intervals.len(), 3);
        assert_eq!(e.intervals[0], ErrorInterval { frames: 500, errors: 500, bad_frames: 0, max_frame_errors: 1, lost: None });
        assert_eq!(e.intervals[1], ErrorInterval { frames: 500, errors: 508, bad_frames: 0, max_frame_errors: 9, lost: None });
        assert_eq!(e.intervals[2], ErrorInterval { frames: 200, errors: 200, bad_frames: 1, max_frame_errors: 1, lost: None });
        assert_eq!(e.total_errors(), 1208);
        let list = e.intervals();
        assert_eq!((list[0].pos, list[0].len, list[0].frames), (0.0, 10.0, 500));
        assert_eq!((list[2].pos, list[2].len, list[2].frames, list[2].error_count, list[2].bad_frames, list[2].max_frame_errors), (20.0, 4.0, 200, 200, 1, 1));
    }
}

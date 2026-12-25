//! Per-call vocoder frame records: the FEC error summary written to the call
//! JSON (in intervals, so bursts stand out), and the frames themselves when a
//! plugin takes them with the finished call. (As they're decoded they are a
//! signal tap, `voice.frames`: [`super::taps`].)

use crate::mbe::{FRAME_SAMPLES, SAMPLE_RATE};
// (The plugin SDK's, which plugins get on the `voice` topic.)
pub use trunk_recorder_plugin::{CallFrame, Codec, VoiceFrame};

/// Seconds of audio per [`ErrorInterval`].
pub const ERROR_INTERVAL_S: f64 = 10.0;
const INTERVAL_SAMPLES: usize = (ERROR_INTERVAL_S * SAMPLE_RATE as f64) as usize;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ErrorInterval {
    pub frames: u32,
    /// FEC-corrected bit errors.
    pub errors: u64,
    /// Frames repeated, muted or erased.
    pub bad_frames: u32,
    /// The most errors in one frame.
    pub max_frame_errors: u32,
}

/// A call's FEC errors, per [`ERROR_INTERVAL_S`] of its audio.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameErrors {
    pub intervals: Vec<ErrorInterval>,
    /// The codec its frames are in (none: no frames yet).
    codec: Option<Codec>,
}

impl FrameErrors {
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
    /// No voice of its call's: neither counted nor saved ([`CallFrames::filler`]).
    filler: bool,
}

impl FrameStat {
    fn of(f: &VoiceFrame) -> FrameStat {
        FrameStat { errs: (!f.erased).then_some(f.errs), bad: f.bad(), filler: false }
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
        let mut k = 0;
        self.stats.retain(|_| (kept(k), k += 1).0);
        if let Some(v) = &mut self.voice {
            let mut k = 0;
            v.retain(|_| (kept(k), k += 1).0);
        }
        self.sum();
    }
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
            f.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 1, erased: false, kind, tone: None });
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
        VoiceFrame { codec: Codec::Imbe, bits: vec![1; 88], e0: 0, errs, erased: false, kind, tone: None }
    }

    #[test]
    fn errors_bucket_by_ten_seconds() {
        let mut e = FrameErrors::default();
        for k in 0..1200 {
            e.add(&frame(if k == 700 { 9 } else { 1 }, if k == 1100 { Kind::Repeat } else { Kind::Voice }));
        }
        assert_eq!(e.intervals.len(), 3);
        assert_eq!(e.intervals[0], ErrorInterval { frames: 500, errors: 500, bad_frames: 0, max_frame_errors: 1 });
        assert_eq!(e.intervals[1], ErrorInterval { frames: 500, errors: 508, bad_frames: 0, max_frame_errors: 9 });
        assert_eq!(e.intervals[2], ErrorInterval { frames: 200, errors: 200, bad_frames: 1, max_frame_errors: 1 });
        assert_eq!(e.total_errors(), 1208);
        let list = e.intervals();
        assert_eq!((list[0].pos, list[0].len, list[0].frames), (0.0, 10.0, 500));
        assert_eq!((list[2].pos, list[2].len, list[2].frames, list[2].error_count, list[2].bad_frames, list[2].max_frame_errors), (20.0, 4.0, 200, 200, 1, 1));
    }
}

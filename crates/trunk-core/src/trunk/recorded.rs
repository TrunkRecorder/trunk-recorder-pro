//! What a call has recorded so far, trunked or conventional alike: its
//! audio, the vocoder frames behind it, where each transmission starts, what
//! its voice carried besides speech, and how it came in. Voice goes in one
//! way ([`Recorded::push`]), whatever the call is.

use std::ops::Range;

use super::calls::CallSource;
use super::frames::{after_fade, CallFrames, VoiceFrame};
use super::inband::{InBand, InBandSpec, News};
use super::record::{talking_at, Reception, Transmissions};
use crate::dsp::inband::pattern::Pattern;
use crate::mbe::SAMPLE_RATE;

#[derive(Clone, Debug)]
pub struct Recorded {
    pub audio: Vec<f32>,
    pub frames: CallFrames,
    /// Where each transmission starts in `audio`.
    pub tx: Transmissions,
    pub inband: InBand,
    /// How strong it came in.
    pub reception: Reception,
    /// An analog conventional call, judged as it ended ([`crate::dsp::content`]): one steady sound
    /// throughout, hiss or a whistle, with no signalling the in-band detector named. None: not judged.
    pub steady: Option<bool>,
    /// How far off its channel the voice came in, Hz from the nominal
    /// frequency: the sum of the measurements and their number.
    freq_error: (f64, u32),
    /// Where the site moved it to another channel, in order ([`Seam`]).
    pub seams: Vec<Seam>,
    /// Where each transmission starts in the audio, once it's trimmed.
    pub starts: Vec<usize>,
    /// Samples of filler [`Recorded::trim`] took out: the transmissions were this much longer on the air.
    pub filler: usize,
}

/// Where a call's recording went on on another channel, the site having moved
/// the call ([`super::calls::RecorderHost::relocate`]): the channel it left,
/// how far its audio had come (samples) and when (sample-clock seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seam {
    pub left_hz: u64,
    pub at_sample: usize,
    pub at_s: f64,
}

impl Recorded {
    pub fn new(inband: InBandSpec) -> Self {
        Recorded { audio: Vec::new(), frames: CallFrames::default(), tx: Transmissions::default(), inband: InBand::new(inband), reception: Reception::default(), steady: None, freq_error: (0.0, 0), seams: Vec::new(), starts: Vec::new(), filler: 0 }
    }

    /// Its vocoder frames kept too, if `on` ([`CallFrames::keeping`]).
    pub fn keeping_frames(self, on: bool) -> Self {
        Recorded { frames: CallFrames::keeping(on), ..self }
    }

    /// Voice heard by air time `now_s`: `samples`, and (digital) the frames
    /// they were vocoded from. What it carried besides speech, newly found.
    pub fn push(&mut self, samples: &[f32], frames: &[VoiceFrame], now_s: f64) -> News {
        let at = self.audio.len();
        self.tx.note(at, now_s, after_fade(frames));
        self.audio.extend_from_slice(samples);
        for f in frames {
            self.inband.frame(f, self.frames.count());
            self.frames.push(f);
        }
        self.inband.audio(samples, at)
    }

    /// Patterns with who sent each: the source talking where it starts (0: none known).
    pub fn talkers(&self, sources: &[CallSource], patterns: Vec<Pattern>) -> Vec<(Pattern, u32)> {
        if patterns.is_empty() {
            return Vec::new();
        }
        let mut placed = sources.to_vec();
        self.tx.place(&mut placed, self.audio.len());
        patterns.into_iter().map(|p| { let src = talking_at(&placed, p.start); (p, src) }).collect()
    }

    /// FM: the voice just pushed, before its high-pass (sub-audible tones).
    pub fn subaudible(&mut self, samples: &[f32]) -> News {
        let at = self.audio.len().saturating_sub(samples.len());
        self.inband.subaudible(samples, at)
    }

    /// The call is over: what its detectors were in the middle of.
    pub fn finish(&mut self) -> News {
        self.inband.finish()
    }

    /// A measurement of how far off its channel the voice is, Hz.
    pub fn freq_error(&mut self, hz: f64) {
        self.freq_error.0 += hz;
        self.freq_error.1 += 1;
    }

    /// The average of its measurements, if any.
    pub fn freq_error_hz(&self) -> Option<f64> {
        (self.freq_error.1 > 0).then(|| self.freq_error.0 / self.freq_error.1 as f64)
    }

    /// Leave out what the saved call won't have: transmissions shorter than
    /// `min_tx_s` and encrypted ones not decrypted ([`Transmissions::kept`]),
    /// and what filled a transmission's end after its radio unkeyed ([`CallFrames::filler`];
    /// a transmission's length is with it, as it was on the air), their frames, tones and error
    /// summary with them. Each source is placed in the audio first, and moves with it.
    pub fn trim(&mut self, sources: &mut [CallSource], min_tx_s: f64) {
        self.finish();
        self.tx.place(sources, self.audio.len());
        let len = self.audio.len();
        // (None noted: trimmed before, and they're as that left them.)
        let starts = self.tx.starts();
        if !starts.is_empty() {
            self.starts = starts;
        }
        let kept = self.tx.kept(len, min_tx_s, SAMPLE_RATE);
        let voice = self.frames.without_filler(kept.as_deref().unwrap_or(&[0..len]), len);
        let total = |r: &[Range<usize>]| r.iter().map(Range::len).sum::<usize>();
        if let Some(v) = &voice {
            self.filler += kept.as_deref().map_or(len, total) - total(v);
        }
        if let Some(ranges) = voice.or(kept) {
            // Kept audio before it (a source in a part left out starts where the next kept part does).
            let moved = |p: usize| ranges.iter().map(|r| p.clamp(r.start, r.end) - r.start).sum::<usize>();
            for s in sources.iter_mut() {
                s.audio_pos = s.audio_pos.map(moved);
            }
            for s in &mut self.seams {
                s.at_sample = moved(s.at_sample);
            }
            for s in &mut self.starts {
                *s = moved(*s);
            }
            // (One left out starts where the next does.)
            self.starts.dedup();
            self.keep(&ranges);
            self.tx = Default::default();
        }
    }

    fn keep(&mut self, ranges: &[Range<usize>]) {
        self.frames.keep(ranges, self.audio.len());
        self.inband.keep(ranges);
        self.audio = ranges.iter().flat_map(|r| self.audio[r.clone()].iter().copied()).collect();
    }

    /// Seconds of audio decoded cleanly: the vocoder frames not repeated,
    /// muted or lost (analog: all of it). Encrypted: none.
    pub fn clean_s(&self) -> f64 {
        if self.audio.is_empty() {
            return 0.0;
        }
        let iv = &self.frames.errors.intervals;
        if iv.is_empty() && self.frames.count() == 0 {
            return self.audio.len() as f64 / SAMPLE_RATE as f64;
        }
        let good: u32 = iv.iter().map(|i| i.frames - i.bad_frames).sum();
        good as f64 * self.frames.errors.frame_samples() as f64 / SAMPLE_RATE as f64
    }
}

#[cfg(test)]
mod tests {
    use super::super::frames::Codec;
    use super::*;
    use crate::mbe::{Kind, FRAME_SAMPLES};

    fn say(r: &mut Recorded, frames: usize, filler: usize, at_s: f64) {
        for k in 0..frames {
            let kind = if k + filler >= frames { Kind::Repeat } else { Kind::Voice };
            let f = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind, tone: None, lost: None, air: None };
            r.push(&[0.1; FRAME_SAMPLES], &[f], at_s);
        }
        r.frames.filler(filler, 0);
    }

    /// Two transmissions, each ending in filler: cut from both, with what comes after moved up. The
    /// second is kept: it was as long as asked on the air, though its voice alone isn't.
    #[test]
    fn trimming_cuts_filler_and_keeps_a_short_reply() {
        let mut r = Recorded::new(InBandSpec::default());
        say(&mut r, 54, 4, 1.0);
        r.seams.push(Seam { left_hz: 1, at_sample: r.audio.len(), at_s: 5.0 });
        say(&mut r, 27, 5, 5.0);
        // (0.54 s with its filler, 0.44 s without.)
        r.trim(&mut [], 0.5);
        assert_eq!((r.audio.len(), r.frames.count(), r.filler), (72 * FRAME_SAMPLES, 72, 9 * FRAME_SAMPLES));
        assert_eq!(r.frames.errors.clean_share(), Some(1.0));
        assert_eq!(r.seams[0].at_sample, 50 * FRAME_SAMPLES);
        assert_eq!(r.starts, [0, 50 * FRAME_SAMPLES]);
        r.trim(&mut [], 0.5);
        assert_eq!(r.starts, [0, 50 * FRAME_SAMPLES], "trimmed again, as they were");
        // Its frames, when they're kept, are cut as its audio is, and each placed in what's left.
        let mut r = Recorded::new(InBandSpec::default()).keeping_frames(true);
        let mut sources = [CallSource { src: 7, time_s: 1.0, ..Default::default() }, CallSource { src: 9, time_s: 5.0, ..Default::default() }];
        // (Frame k's errors are k, and its audio.)
        let mut k = 0;
        for (frames, filler, at_s) in [(54, 4, 1.0), (5, 0, 3.0), (27, 5, 5.0)] {
            for _ in 0..frames {
                let f = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: k, erased: false, kind: Kind::Voice, tone: None, lost: None, air: None };
                r.push(&[k as f32; FRAME_SAMPLES], &[f], at_s);
                k += 1;
            }
            r.frames.filler(filler, 0);
        }
        r.trim(&mut sources, 0.5);
        assert_eq!(r.starts, [0, 50 * FRAME_SAMPLES], "the short one's gone");
        let placed = r.frames.clone().placed(r.audio.len(), &sources).unwrap();
        assert_eq!(placed.iter().map(|f| f.frame.errs).collect::<Vec<_>>(), (0..50).chain(59..81).collect::<Vec<_>>(), "no filler, nor the short one");
        for (i, f) in placed.iter().enumerate() {
            assert_eq!((f.pos_ms, f.unit), (i as u64 * 20, if i < 50 { 7 } else { 9 }));
            assert_eq!(r.audio[f.pos_ms as usize * 8], f.frame.errs as f32, "the audio at its place is its own");
        }
        assert_eq!(placed.len() * FRAME_SAMPLES, r.audio.len());
        assert!(r.frames.placed(r.audio.len() + 1, &sources).is_none(), "out of step with the audio: none, not wrong ones");
        // Not asked for: none are kept.
        let mut r = Recorded::new(InBandSpec::default());
        say(&mut r, 9, 0, 1.0);
        assert!(r.frames.placed(r.audio.len(), &[]).is_none());
        // Nothing but filler: no voice.
        let mut r = Recorded::new(InBandSpec::default());
        say(&mut r, 9, 9, 1.0);
        assert_eq!(r.clean_s(), 0.0);
        r.trim(&mut [], 0.0);
        assert!(r.audio.is_empty() && r.clean_s() == 0.0);
    }
}

//! What became of the calls a trunked site or a conventional channel heard, counted where they
//! happen and at the finest grain: each copy of a call (a call heard on two sites is two
//! copies) once, when it ends, by what finally became of it, with the vocoder frames it decoded
//! (every copy's, saved or not). They go out as series under the site's or channel's key
//! ([`CopyTally::report`]): a system's figures are the sum of its sites' and channels'.

use std::collections::BTreeSet;

use super::calls::{Call, NotSaved, NotRecorded};
use super::frames::{Codec, FrameErrors};
use crate::metrics::{Scoped, Sink};

/// Vocoder frames decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameCount {
    pub frames: u64,
    /// Repeated, muted or lost: too damaged to play.
    pub bad: u64,
    /// Bit errors FEC corrected.
    pub errors: u64,
}

impl FrameCount {
    pub fn of(e: &FrameErrors) -> FrameCount {
        e.intervals.iter().fold(FrameCount::default(), |n, i| FrameCount { frames: n.frames + i.frames as u64, bad: n.bad + i.bad_frames as u64, errors: n.errors + i.errors })
    }
}

/// A site's or conventional channel's copies of calls, since recording started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CopyTally {
    /// Copies of calls: announced by a grant (trunked) or taken by a row (conventional).
    pub started: u64,
    /// Of those, recorded.
    pub recorded: u64,
    /// Of those, not recorded, by why ([`NotRecorded::ALL`]'s order).
    not_recorded: [u64; NotRecorded::ALL.len()],
    /// Recorded copies not kept, by why ([`NotSaved::ALL`]'s order; a call not kept for
    /// its files is counted by its system alone, which writes them).
    not_saved: [u64; NotSaved::ALL.len()],
    /// Conventional: transmissions no row took (another code, or none where every row has one).
    pub skipped: u64,
    /// By codec ([`Codec::ALL`]'s order).
    voice: [FrameCount; Codec::ALL.len()],
    /// The radios its recorded copies were heard on ([`super::record::RecordedOn::source`]).
    radios: BTreeSet<usize>,
}

fn slot(r: NotRecorded) -> usize {
    NotRecorded::ALL.iter().position(|&x| x == r).unwrap_or(0)
}

fn codec_slot(c: Codec) -> usize {
    Codec::ALL.iter().position(|&x| x == c).unwrap_or(0)
}

impl CopyTally {
    /// Copy `c` ended, as it finally was (a call refused as an unknown talkgroup and taken when
    /// patched to a known one counts as recorded), having decoded `frames`, recorded on radio
    /// `radio` (none: not recorded).
    pub fn copy_end(&mut self, c: &Call, frames: FrameCount, radio: Option<usize>) {
        self.started += 1;
        self.radios.extend(radio);
        if c.recording {
            self.recorded += 1;
        } else if let Some(r) = c.reason {
            self.not_recorded[slot(r)] += 1;
        }
        if let Some(codec) = c.voice.codec() {
            let v = &mut self.voice[codec_slot(codec)];
            *v = FrameCount { frames: v.frames + frames.frames, bad: v.bad + frames.bad, errors: v.errors + frames.errors };
        }
    }

    /// A call that never became one, for reason `r` (a grant on a channel never resolved).
    pub fn missed(&mut self, r: NotRecorded) {
        self.started += 1;
        self.not_recorded[slot(r)] += 1;
    }

    pub fn not_recorded(&self, r: NotRecorded) -> u64 {
        self.not_recorded[slot(r)]
    }

    /// A recorded copy of a call wasn't kept, for `why`.
    pub fn not_saved(&mut self, why: NotSaved) {
        self.not_saved[NotSaved::ALL.iter().position(|&x| x == why).unwrap_or(0)] += 1;
    }

    pub fn voice(&self, c: Codec) -> FrameCount {
        self.voice[codec_slot(c)]
    }

    /// The radios its copies were recorded on since recording started, in order: a site's voice
    /// channels may be on others than its control channel's.
    pub fn radios(&self) -> Vec<usize> {
        self.radios.iter().copied().collect()
    }

    /// As series: `calls/{started,recorded,skipped}`, `calls/why/<reason>` ([`NotRecorded::key`]),
    /// `notSaved/why/<why>` ([`NotSaved::key`]), `voice/<imbe|ambe|acelp>/{frames,bad,errors}`. A count is reported once it has counted
    /// something (a series that appears counts from 0).
    pub fn report(&self, sink: &mut dyn Sink) {
        let mut calls = Scoped::new(sink, "calls");
        calls.counter("started", self.started);
        calls.counter("recorded", self.recorded);
        if self.skipped > 0 {
            calls.counter("skipped", self.skipped);
        }
        let mut why = Scoped::new(&mut calls, "why");
        for r in NotRecorded::ALL {
            if self.not_recorded(r) > 0 {
                why.counter(r.key(), self.not_recorded(r));
            }
        }
        report_not_saved(std::iter::once(self), sink);
        for codec in Codec::ALL {
            let n = self.voice(codec);
            if n.frames > 0 {
                let mut v = Scoped::new(sink, format!("voice/{}", codec.key()));
                v.counter("frames", n.frames);
                v.counter("bad", n.bad);
                v.counter("errors", n.errors);
            }
        }
    }
}

/// What `tallies` didn't keep, together, as series: `notSaved` and `notSaved/why/<why>`
/// ([`NotSaved::key`]), each once it has counted something. A site's or channel's own, or (all
/// of a system's) the system's, which is their sum.
pub fn report_not_saved<'a>(tallies: impl Iterator<Item = &'a CopyTally>, sink: &mut dyn Sink) {
    let mut by_why = [0u64; NotSaved::ALL.len()];
    for t in tallies {
        for (n, m) in by_why.iter_mut().zip(&t.not_saved) {
            *n += m;
        }
    }
    let total: u64 = by_why.iter().sum();
    if total == 0 {
        return;
    }
    sink.counter("notSaved", total);
    let mut why = Scoped::new(sink, "notSaved/why");
    for (w, &n) in NotSaved::ALL.iter().zip(&by_why) {
        if n > 0 {
            why.counter(w.key(), n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trunk::calls::Voice;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Counters(BTreeMap<String, u64>);
    impl Sink for Counters {
        fn counter(&mut self, name: &str, total: u64) {
            self.0.insert(name.to_string(), total);
        }
        fn gauge(&mut self, _: &str, _: f64) {}
    }

    #[test]
    fn each_copy_counts_once_by_what_finally_became_of_it_with_its_frames() {
        let mut t = CopyTally::default();
        let frames = FrameCount { frames: 50, bad: 2, errors: 30 };
        // Refused as unknown, then patched to a known talkgroup and recorded.
        t.copy_end(&Call { recording: true, reason: None, voice: Voice::P25, ..Default::default() }, frames, Some(1));
        t.copy_end(&Call { reason: Some(NotRecorded::NoRecorder), voice: Voice::P25Tdma { slot: 0 }, ..Default::default() }, FrameCount::default(), None);
        t.copy_end(&Call { recording: true, voice: Voice::P25Tdma { slot: 1 }, ..Default::default() }, frames, Some(0));
        assert_eq!(t.radios(), [0, 1], "the radios its copies were recorded on, in order");
        t.missed(NotRecorded::NoFrequency);
        t.not_saved(NotSaved::Silent);
        t.not_saved(NotSaved::Silent);
        t.not_saved(NotSaved::Short);
        let mut c = Counters::default();
        t.report(&mut c);
        let get = |k: &str| c.0.get(k).copied();
        assert_eq!((get("calls/started"), get("calls/recorded")), (Some(4), Some(2)));
        assert_eq!((get("calls/why/noRecorder"), get("calls/why/noFrequency"), get("calls/why/unknownTg")), (Some(1), Some(1), None));
        assert_eq!((get("voice/imbe/frames"), get("voice/ambe/frames"), get("voice/ambe/errors")), (Some(50), Some(50), Some(30)));
        assert_eq!(get("calls/skipped"), None, "trunked: none");
        assert_eq!((get("notSaved/why/silent"), get("notSaved/why/short"), get("notSaved/why/encrypted")), (Some(2), Some(1), None), "a reason once it counts");
        assert_eq!(get("notSaved"), Some(3), "and the total");
    }

    /// A system's calls not kept are its sites' and channels' together, once each.
    #[test]
    fn a_systems_not_saved_is_the_sum_of_its_sites() {
        let (mut north, mut south) = (CopyTally::default(), CopyTally::default());
        north.not_saved(NotSaved::Silent);
        north.not_saved(NotSaved::WriteFailed);
        south.not_saved(NotSaved::Silent);
        let mut c = Counters::default();
        report_not_saved([&north, &south].into_iter(), &mut c);
        let get = |k: &str| c.0.get(k).copied();
        assert_eq!((get("notSaved"), get("notSaved/why/silent"), get("notSaved/why/writeFailed"), get("notSaved/why/short")), (Some(3), Some(2), Some(1), None));
        let mut none = Counters::default();
        report_not_saved([&CopyTally::default()].into_iter(), &mut none);
        assert!(none.0.is_empty(), "nothing until something is not saved");
    }
}

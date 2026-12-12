//! A source's samples as they arrive: how close to full scale they come
//! (headroom), how many hit it (clipping — gain too high, a strong signal
//! nearby), whether they stay so small the ADC hardly moves (quiet — gain too
//! low), plus the counts the session already keeps. Looks at one sample in
//! [`EVERY`], so it costs next to nothing on the sample path.

use trunk_core::dsp::iq16::I16Scale;
use std::collections::VecDeque;

use trunk_core::metrics::Sink;
use trunk_core::Complex32;

/// One sample in this many is looked at.
pub const EVERY: usize = 16;

/// An 8-bit radio (RTL-SDR, HackRF) whose peaks average under this, dBFS,
/// over [`QUIET_S`] is too quiet: its samples stay within ±3 of 127 counts, a
/// few of its 256 levels, and what it hears is mostly its own rounding. A
/// quiet band at a working gain still swings tens of counts (−20 to −10 dBFS).
pub const QUIET_DB_8BIT: f64 = -30.0;
/// The same for a float source (12–16-bit ADCs, scaled by their drivers, the
/// bits unknown here): only the clearly under-driven, ±6 counts of 12 bits.
pub const QUIET_DB: f64 = -50.0;
/// Seconds of peaks averaged: a fade or a lull doesn't make it, nor a burst end it.
pub const QUIET_S: usize = 60;
/// Quiet ends only this far, dB, over where it began (no flapping on the line).
const QUIET_HYST_DB: f64 = 3.0;
/// A source that carried a call within this long, s, isn't quiet: its gain
/// was enough for that call. (A source on a few rarely used voice channels
/// hears nothing for hours, and its samples stay small at a working gain.)
pub const VOICE_VOUCHES_S: f64 = 24.0 * 3600.0;

#[derive(Default, Clone)]
pub struct SampleMeter {
    /// Since the last report: the largest |I| or |Q| (full scale 1), samples looked at, and clipped.
    peak: f32,
    looked: u64,
    clipped: u64,
    /// Running totals.
    pub samples: u64,
    /// Samples lost, by where.
    pub lost: crate::protocol::Lost,
    pub errors: u64,
    /// Fed 8-bit samples ([`Self::u8`]).
    eight_bit: bool,
    /// The last [`QUIET_S`] reports' peaks, dBFS, and whether it's quiet now.
    peaks: VecDeque<f64>,
    quiet: bool,
    /// Since the last report, the latest its samples came against its sample clock, ms ([`Self::late`]).
    late_ms: Option<f64>,
}

impl SampleMeter {
    /// Samples that came `ms` later than its sample clock expects them, from the link's best
    /// (a source over the network: the session's `ClockFit`).
    pub fn late(&mut self, ms: f64) {
        self.late_ms = Some(self.late_ms.map_or(ms, |m| m.max(ms)));
    }

    /// RTL-SDR u8 IQ (127.5 is zero; 0 and 255 are the rails).
    pub fn u8(&mut self, bytes: &[u8]) {
        self.samples += bytes.len() as u64 / 2;
        self.eight_bit = true;
        let mut peak = 0u8;
        let mut clipped = 0u64;
        let mut looked = 0u64;
        for iq in bytes.chunks_exact(2).step_by(EVERY) {
            let mut rail = false;
            for &b in iq {
                let d = if b >= 128 { b - 128 } else { 127 - b };
                peak = peak.max(d);
                rail |= b == 0 || b == 255;
            }
            clipped += rail as u64;
            looked += 1;
        }
        self.peak = self.peak.max((peak as f32 + 0.5) / 127.5);
        self.clipped += clipped;
        self.looked += looked;
    }

    /// 16-bit IQ, interleaved, read as `scale` says: its peak as [`Self::iq`]'s at its full scale,
    /// clipping at the rails of the bits held ([`I16Scale::clips`]).
    pub fn i16(&mut self, v: &[i16], scale: I16Scale) {
        self.samples += v.len() as u64 / 2;
        let full = scale.full();
        let mut peak = 0u16;
        let mut clipped = 0u64;
        let mut looked = 0u64;
        for iq in v.chunks_exact(2).step_by(EVERY) {
            let m = iq[0].unsigned_abs().max(iq[1].unsigned_abs());
            peak = peak.max(m);
            clipped += (scale.clips(iq[0]) || scale.clips(iq[1])) as u64;
            looked += 1;
        }
        self.peak = self.peak.max(peak as f32 / full);
        self.clipped += clipped;
        self.looked += looked;
    }

    /// Float IQ (full scale 1).
    pub fn iq(&mut self, iq: &[Complex32]) {
        self.samples += iq.len() as u64;
        let mut peak = 0f32;
        let mut clipped = 0u64;
        let mut looked = 0u64;
        for s in iq.iter().step_by(EVERY) {
            let m = s.re.abs().max(s.im.abs());
            peak = peak.max(m);
            clipped += (m >= 0.99) as u64;
            looked += 1;
        }
        self.peak = self.peak.max(peak);
        self.clipped += clipped;
        self.looked += looked;
    }

    /// Report under the source's scope and start the next window: `peak`
    /// (dBFS), `clipPct` (% of samples at the rails), `quiet` (1 while it is,
    /// [`Self::quiet`]), `lateMs` (the latest its samples came, a source over the network:
    /// [`Self::late`]; absent when none came), and the totals `samples` (→ the measured rate),
    /// `dropped` (and by where, `dropped/driver`, `dropped/queue`, `dropped/unreported`), `errors`. `voiced`: it carried a call within
    /// [`VOICE_VOUCHES_S`], so it isn't quiet.
    pub fn report(&mut self, sink: &mut dyn Sink, voiced: bool) {
        sink.counter("samples", self.samples);
        sink.counter("dropped", self.lost.total());
        for k in crate::protocol::LossKind::ALL {
            sink.counter(&format!("dropped/{}", k.key()), self.lost.get(k));
        }
        sink.counter("errors", self.errors);
        if self.looked > 0 {
            let peak = 20.0 * (self.peak.max(1e-6) as f64).log10();
            sink.gauge("peak", peak);
            sink.gauge("clipPct", 100.0 * self.clipped as f64 / self.looked as f64);
            self.peaks.push_back(peak);
            if self.peaks.len() > QUIET_S {
                self.peaks.pop_front();
            }
        } else {
            // Nothing came: not running, so not quiet either.
            self.peaks.clear();
        }
        let line = if self.eight_bit { QUIET_DB_8BIT } else { QUIET_DB };
        self.quiet = !voiced && self.peaks.len() == QUIET_S && self.peak_avg() < line + if self.quiet { QUIET_HYST_DB } else { 0.0 };
        if self.quiet {
            sink.gauge("quiet", 1.0);
        }
        if let Some(ms) = self.late_ms.take() {
            sink.gauge("lateMs", ms.round());
        }
        self.peak = 0.0;
        self.looked = 0;
        self.clipped = 0;
    }

    /// Too quiet (gain too low): the last minute's peaks averaged under the
    /// line for its kind ([`QUIET_DB_8BIT`], [`QUIET_DB`]). That average, dBFS.
    pub fn quiet(&self) -> Option<f64> {
        self.quiet.then(|| self.peak_avg())
    }

    fn peak_avg(&self) -> f64 {
        self.peaks.iter().sum::<f64>() / self.peaks.len().max(1) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct G(Vec<(String, f64)>);
    impl Sink for G {
        fn counter(&mut self, n: &str, t: u64) {
            self.0.push((n.into(), t as f64));
        }
        fn gauge(&mut self, n: &str, v: f64) {
            self.0.push((n.into(), v));
        }
    }

    #[test]
    fn headroom_and_clipping() {
        let mut m = SampleMeter::default();
        // Quiet: ±10 counts. Then rails.
        let quiet: Vec<u8> = (0..4096).map(|i| if i % 2 == 0 { 137 } else { 118 }).collect();
        m.u8(&quiet);
        let mut g = G::default();
        m.report(&mut g, false);
        let peak = g.0.iter().find(|(n, _)| n == "peak").unwrap().1;
        assert!((-23.0..-21.0).contains(&peak), "{peak}");
        assert_eq!(g.0.iter().find(|(n, _)| n == "clipPct").unwrap().1, 0.0);
        m.u8(&[255u8; 4096]);
        let mut g = G::default();
        m.report(&mut g, false);
        assert_eq!(g.0.iter().find(|(n, _)| n == "clipPct").unwrap().1, 100.0);
        assert_eq!(g.0.iter().find(|(n, _)| n == "samples").unwrap().1, 4096.0);
    }

    /// How late a network source's samples came: the latest in each second, absent in a second
    /// that said nothing of it (a radio on USB, or nothing came).
    #[test]
    fn the_latest_samples_of_a_second() {
        let mut m = SampleMeter::default();
        let late = |m: &mut SampleMeter| {
            let mut g = G::default();
            m.report(&mut g, false);
            g.0.iter().find(|(n, _)| n == "lateMs").map(|g| g.1)
        };
        for ms in [3.2, 140.6, 12.0] {
            m.late(ms);
        }
        assert_eq!(late(&mut m), Some(141.0));
        assert_eq!(late(&mut m), None);
    }

    /// `seconds` of RTL samples ±`counts` from the middle, reported each second; whether it's quiet after.
    fn rtl(m: &mut SampleMeter, counts: u8, seconds: usize) -> Option<f64> {
        let iq: Vec<u8> = (0..4096).map(|i| if i % 2 == 0 { 128 + counts } else { 127 - counts }).collect();
        for _ in 0..seconds {
            m.u8(&iq);
            m.report(&mut G::default(), false);
        }
        m.quiet()
    }

    #[test]
    fn an_rtl_that_hardly_moves_is_quiet_after_a_minute() {
        // The corpus capture: peaks of ±3 counts (−31 dBFS).
        let mut m = SampleMeter::default();
        assert_eq!(rtl(&mut m, 3, QUIET_S - 1), None, "not before a minute");
        let db = rtl(&mut m, 3, 1).expect("quiet");
        assert!((-32.0..-30.5).contains(&db), "{db}");
        let mut g = G::default();
        m.u8(&[130u8; 64]);
        m.report(&mut g, false);
        assert!(g.0.iter().any(|(n, v)| n == "quiet" && *v == 1.0), "its gauge");
        // A working gain in a quiet band (±20 counts): never.
        assert_eq!(rtl(&mut SampleMeter::default(), 20, 2 * QUIET_S), None);
        // Turned up, it ends once the minute's average is over the line and then some.
        assert!(rtl(&mut m, 20, 5).is_some(), "not at once");
        assert_eq!(rtl(&mut m, 20, 30), None);
        // Stopped (nothing comes): not quiet.
        rtl(&mut m, 3, QUIET_S);
        assert!(m.quiet().is_some());
        m.report(&mut G::default(), false);
        assert_eq!(m.quiet(), None, "stopped");
    }

    /// 16-bit samples read as the float ones they stand for, at 12 bits and at 16.
    #[test]
    fn sixteen_bit_as_float() {
        let report = |feed: &dyn Fn(&mut SampleMeter)| {
            let mut m = SampleMeter::default();
            feed(&mut m);
            let mut g = G::default();
            m.report(&mut g, false);
            ["peak", "clipPct", "samples"].map(|k| g.0.iter().find(|(n, _)| n == k).unwrap().1)
        };
        for (scale, full) in [(I16Scale::BITS12, 2048.0f32), (I16Scale::BITS16, 32768.0)] {
            let v: Vec<i16> = (0..4096).map(|i| [(full * 0.1) as i16, -full as i16][(i / 32) % 2]).collect();
            let iq: Vec<Complex32> = v.chunks_exact(2).map(|p| Complex32::new(p[0] as f32 / full, p[1] as f32 / full)).collect();
            let (a, b) = (report(&|m| m.i16(&v, scale)), report(&|m| m.iq(&iq)));
            assert!((a[0] - b[0]).abs() < 1e-9 && a[1..] == b[1..], "{scale:?}: {a:?} {b:?}");
            assert!(a[1] > 0.0, "{scale:?}: the samples at the rail clip");
            // Short of the rail, no clipping: the bits held say, not a share of full scale.
            let short: Vec<i16> = v.iter().map(|&x| if x == -full as i16 { x + 2 } else { x }).collect();
            assert_eq!(report(&|m| m.i16(&short, scale))[1], 0.0, "{scale:?}");
        }
        // A SpyServer's stream with its digital gain over 1: full scale is past what an i16 holds,
        // and samples at the rail still clip.
        let v = vec![i16::MIN, 100, 32767, -100];
        assert!(report(&|m| m.i16(&v, I16Scale::BITS16.with_gain(3.98)))[1] > 0.0, "clipping at the rail, whatever the gain");
    }

    #[test]
    fn a_float_source_is_quiet_only_far_lower() {
        let mut m = SampleMeter::default();
        let iq = |a: f32| vec![Complex32::new(a, -a); 1024];
        for _ in 0..QUIET_S {
            m.iq(&iq(0.025));
            m.report(&mut G::default(), false);
        }
        assert_eq!(m.quiet(), None, "−32 dBFS from a 12-bit radio is fine");
        for _ in 0..QUIET_S {
            m.iq(&iq(0.002));
            m.report(&mut G::default(), false);
        }
        assert!(m.quiet().is_some_and(|db| db < QUIET_DB));
        // It carried a call lately: its gain was enough for that.
        m.iq(&iq(0.002));
        m.report(&mut G::default(), true);
        assert_eq!(m.quiet(), None, "voiced");
    }
}

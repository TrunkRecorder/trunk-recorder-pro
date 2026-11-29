//! A conventional channel's squelch, learned from what its openings carried.
//!
//! Each time the channel opens, how strong the opening got (its peak, dB
//! over the noise floor, as the squelch measures it) and whether it carried
//! anything are noted: analog, speech or one steady sound
//! ([`crate::dsp::content`]: hiss, a whistle); digital, frames decoded or
//! none (a carrier with no sync, a rise of the band). "Speech" below is
//! either kind of traffic. The squelch is then the level that would have let in the
//! fewest steady openings for the fewest speech ones lost, a speech opening
//! lost counting [`MISS_COST`] times a steady one let in: between the
//! strongest of the noise and the weakest of the speech when they're apart,
//! and on the side of the speech when they mix. A channel opens when its
//! peak reaches the squelch, so the openings it would have let in are
//! exactly those whose peak is at or above it.
//!
//! What a channel hears changes (an aircraft climbing away fades, another
//! comes in close; at night the band is quiet), so only the last
//! [`WINDOW_S`] count, the older ever less. And a squelch over the configured
//! one is tried now and then ([`AutoSquelch::probe_due`]): an opening under it
//! is let in, at most once every [`PROBE_EVERY_S`], so the evidence on both
//! sides stays fresh. A steady one costs nothing (it isn't kept:
//! [`super::NotSaved::Noise`]); speech under the squelch brings it down.
//!
//! Nothing moves until the channel has heard [`MIN_SPEECH`] speech
//! openings: with nothing to keep, it stays at the configured squelch, which
//! is also as low as it goes.

use std::collections::VecDeque;

/// Losing a speech opening costs this many steady ones let in.
pub const MISS_COST: f64 = 5.0;
/// What's older than this no longer counts, s; its weight halves every half of it.
pub const WINDOW_S: f64 = 3600.0;
/// Speech openings in the window before the squelch moves.
pub const MIN_SPEECH: usize = 3;
/// At most this far over the configured squelch, dB.
pub const MAX_OVER_DB: f64 = 30.0;
/// An opening under the learned squelch is let in at most this often, s.
pub const PROBE_EVERY_S: f64 = 30.0;
/// The squelch is tried in steps of this, dB.
const STEP_DB: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    at_s: f64,
    peak_db: f64,
    speech: bool,
}

#[derive(Clone, Debug)]
pub struct AutoSquelch {
    seen: VecDeque<Seen>,
    /// Over the configured squelch, dB (0: there).
    over_db: f64,
    probed_s: f64,
}

impl Default for AutoSquelch {
    fn default() -> Self {
        AutoSquelch { seen: VecDeque::new(), over_db: 0.0, probed_s: f64::NEG_INFINITY }
    }
}

impl AutoSquelch {
    /// The squelch now, for a channel configured at `floor_db`.
    pub fn bar_db(&self, floor_db: f64) -> f64 {
        floor_db + self.over_db
    }

    /// How far it has learned to sit over the configured squelch, dB.
    pub fn over_db(&self) -> f64 {
        self.over_db
    }

    /// An opening at `now_s` under the learned squelch (but over the configured one) may be let in: one
    /// is due, and it's taken.
    pub fn probe_due(&mut self, now_s: f64) -> bool {
        if self.over_db <= 0.0 || now_s - self.probed_s < PROBE_EVERY_S {
            return false;
        }
        self.probed_s = now_s;
        true
    }

    /// An opening that ended at `now_s`: its peak, dB over the noise floor, and whether its calls were
    /// speech (false: one steady sound). The squelch is set again.
    pub fn seen(&mut self, now_s: f64, peak_db: f64, speech: bool, floor_db: f64) {
        self.seen.push_back(Seen { at_s: now_s, peak_db, speech });
        while self.seen.front().is_some_and(|s| now_s - s.at_s > WINDOW_S) {
            self.seen.pop_front();
        }
        self.over_db = self.learn(now_s, floor_db);
    }

    fn learn(&self, now_s: f64, floor_db: f64) -> f64 {
        if self.seen.iter().filter(|s| s.speech).count() < MIN_SPEECH {
            return 0.0;
        }
        let weight = |s: &Seen| 0.5f64.powf((now_s - s.at_s) / (WINDOW_S / 2.0));
        let cost = |bar: f64| -> f64 {
            self.seen
                .iter()
                .map(|s| match (s.speech, s.peak_db >= bar) {
                    (true, false) => MISS_COST * weight(s),
                    (false, true) => weight(s),
                    _ => 0.0,
                })
                .sum()
        };
        // The lowest of the cheapest (the most it hears, for the same cost).
        let mut best = (cost(floor_db), 0.0);
        let mut over = STEP_DB;
        while over <= MAX_OVER_DB {
            let c = cost(floor_db + over);
            if c < best.0 - 1e-9 {
                best = (c, over);
            }
            over += STEP_DB;
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` openings at peaks `from..to`, a second apart from `t0`.
    fn feed(a: &mut AutoSquelch, t0: f64, peaks: &[f64], speech: bool) {
        for (i, p) in peaks.iter().enumerate() {
            a.seen(t0 + i as f64, *p, speech, 8.0);
        }
    }

    /// Departures near DCA: hiss peaked 12–20 dB, speech 21–35 dB. The squelch goes between them.
    #[test]
    fn the_squelch_goes_between_the_noise_and_the_speech() {
        let mut a = AutoSquelch::default();
        feed(&mut a, 0.0, &[12.0, 14.9, 13.7, 19.8, 18.2, 11.8, 14.5, 16.9], false);
        assert_eq!(a.over_db(), 0.0, "no speech heard yet: the configured squelch");
        feed(&mut a, 10.0, &[25.1, 27.5, 21.4, 35.0, 30.5], true);
        let bar = a.bar_db(8.0);
        assert!(bar > 19.8 && bar <= 21.4, "{bar}");
    }

    /// Speech among the noise (an aircraft far off): the squelch errs low, losing no speech for a few
    /// steady openings more.
    #[test]
    fn speech_among_the_noise_keeps_it_low() {
        let mut a = AutoSquelch::default();
        feed(&mut a, 0.0, &[12.0, 13.0, 14.0, 15.0, 16.0, 17.0], false);
        feed(&mut a, 10.0, &[25.0, 28.0, 30.0], true);
        assert!(a.bar_db(8.0) > 17.0);
        // A weak one comes in at 13 dB.
        a.seen(20.0, 13.0, true, 8.0);
        assert!(a.bar_db(8.0) <= 13.0, "{}", a.bar_db(8.0));
    }

    /// What's heard is weighed by its age, and forgotten after the window: the squelch follows the band.
    #[test]
    fn old_openings_fade() {
        let mut a = AutoSquelch::default();
        feed(&mut a, 0.0, &[18.0, 19.0, 19.5], false);
        feed(&mut a, 10.0, &[26.0, 27.0, 28.0], true);
        assert!(a.bar_db(8.0) > 19.5);
        // Over an hour later only these count: too little speech to move.
        feed(&mut a, WINDOW_S + 100.0, &[20.0], true);
        assert_eq!(a.over_db(), 0.0);
    }

    /// Under a learned squelch, an opening is let in now and then, no more than once each PROBE_EVERY_S.
    #[test]
    fn probes_now_and_then() {
        let mut a = AutoSquelch::default();
        assert!(!a.probe_due(0.0), "at the configured squelch: nothing to probe");
        feed(&mut a, 0.0, &[15.0, 16.0], false);
        feed(&mut a, 5.0, &[28.0, 29.0, 30.0], true);
        assert!(a.probe_due(10.0));
        assert!(!a.probe_due(10.0 + PROBE_EVERY_S / 2.0));
        assert!(a.probe_due(10.0 + PROBE_EVERY_S));
    }

    /// Never under the configured squelch, nor more than MAX_OVER_DB over it (keeping out what it can
    /// there); and not moved at all when no squelch in reach keeps any noise out.
    #[test]
    fn within_bounds() {
        let mut a = AutoSquelch::default();
        feed(&mut a, 0.0, &[36.0, 37.0, 37.8, 38.2], false);
        feed(&mut a, 5.0, &[70.0, 71.0, 72.0], true);
        assert_eq!(a.over_db(), MAX_OVER_DB);
        let mut far = AutoSquelch::default();
        feed(&mut far, 0.0, &[60.0, 61.0, 62.0], false);
        feed(&mut far, 5.0, &[70.0, 71.0, 72.0], true);
        assert_eq!(far.over_db(), 0.0, "nothing to gain within reach");
        let mut b = AutoSquelch::default();
        feed(&mut b, 0.0, &[9.0, 10.0, 11.0], true);
        assert_eq!(b.over_db(), 0.0);
    }
}

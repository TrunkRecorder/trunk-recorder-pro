//! Waiting before what failed is tried again: a source opened ([`crate::sdr::run_with`]), a plugin
//! restarted ([`crate::plugins`]).

use std::time::{Duration, Instant};

/// A run longer than this worked: a failure after it is the first in a row.
const WORKED: Duration = Duration::from_secs(60);

/// How long to wait before each try: `first`, then twice as long each time it fails in a row, up to `most`.
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    first: Duration,
    most: Duration,
    /// The wait after the next failure.
    next: Duration,
}

impl Backoff {
    /// The same wait every time.
    pub const fn fixed(wait: Duration) -> Backoff {
        Backoff::doubling(wait, wait)
    }
    /// `first`, doubling up to `most`.
    pub const fn doubling(first: Duration, most: Duration) -> Backoff {
        Backoff { first, most, next: first }
    }
    /// Whether its waits get longer (worth saying how long each is).
    pub fn grows(&self) -> bool {
        self.most > self.first
    }
    /// It failed after working for `ran`: how long to wait before the next try.
    pub fn failed(&mut self, ran: Duration) -> Duration {
        if ran > WORKED {
            self.reset();
        }
        let wait = self.next;
        self.next = (wait * 2).min(self.most);
        wait
    }
    /// Started afresh (someone asked for it): the next failure is the first.
    pub fn reset(&mut self) {
        self.next = self.first;
    }
}

/// Wait for `wait`, or until `ended`.
pub fn pause(wait: Duration, ended: impl Fn() -> bool) {
    let until = Instant::now() + wait;
    while !ended() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each failure in a row waits twice as long, up to the most; a run that worked for a while, or a
    /// fresh start, begins again. One that worked only briefly doesn't: it keeps failing.
    #[test]
    fn waits_double_until_it_works() {
        let s = Duration::from_secs;
        let mut r = Backoff::doubling(s(2), s(30));
        assert_eq!([0, 0, 5, 60, 0, 0].map(|ran| r.failed(s(ran)).as_secs()), [2, 4, 8, 16, 30, 30]);
        assert_eq!([61, 0].map(|ran| r.failed(s(ran)).as_secs()), [2, 4], "it had worked");
        r.reset();
        assert_eq!(r.failed(s(0)), s(2), "started afresh");
        let mut r = Backoff::fixed(s(3));
        assert_eq!([0, 0, 90].map(|ran| r.failed(s(ran)).as_secs()), [3, 3, 3]);
    }

    /// A long wait ends when it's told to, not at its end.
    #[test]
    fn a_wait_is_cut_short() {
        let t = Instant::now();
        pause(Duration::from_secs(30), || t.elapsed() > Duration::from_millis(100));
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        let t = Instant::now();
        pause(Duration::from_millis(120), || false);
        assert!(t.elapsed() >= Duration::from_millis(120));
    }
}

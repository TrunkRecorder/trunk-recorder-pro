//! Waiting before what failed is tried again: a source reopened (trunk-pro's `sdr::run_with`), a
//! plugin restarted (its host), a system shared with the directory ([`crate::share`]). And before
//! what's asked again and again is asked again ([`Every`]). Only the waits: each caller keeps its
//! own clock, and its way of waiting.

use std::time::Duration;

/// A run longer than this worked: a failure after it is the first in a row.
const WORKED: Duration = Duration::from_secs(60);

/// How long to wait before each try: `first`, then twice as long each time it fails in a row, up to `most`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backoff {
    first: Duration,
    most: Duration,
    /// The wait after the next failure.
    next: Duration,
    /// How many times it has failed in a row.
    failures: u32,
}

impl Backoff {
    /// The same wait every time.
    pub const fn fixed(wait: Duration) -> Backoff {
        Backoff::doubling(wait, wait)
    }
    /// `first`, doubling up to `most`.
    pub const fn doubling(first: Duration, most: Duration) -> Backoff {
        Backoff { first, most, next: first, failures: 0 }
    }
    /// Reopening a source after an error. A radio on this computer: its driver's wait (`local`), each
    /// time, as one unplugged comes back when it's plugged in. One on the network (an internet stream,
    /// rtl_tcp, SpyServer, SoapyRemote: [`Source::on_network`](crate::config::Source::on_network)) is
    /// someone else's server, maybe down or limiting its clients: asked less often the longer it
    /// fails, and back within half a minute of its being there again.
    pub const fn reopening(local: Duration, on_network: bool) -> Backoff {
        if on_network { Backoff::doubling(Duration::from_secs(2), Duration::from_secs(30)) } else { Backoff::fixed(local) }
    }
    /// It failed after working for `ran`: how long to wait before the next try.
    pub fn failed(&mut self, ran: Duration) -> Duration {
        if ran > WORKED {
            self.reset();
        }
        let wait = self.next;
        self.next = wait.saturating_mul(2).min(self.most);
        self.failures += 1;
        wait
    }
    /// How many times it has failed in a row.
    pub fn failures(&self) -> u32 {
        self.failures
    }
    /// Started afresh (someone asked for it): the next failure is the first.
    pub fn reset(&mut self) {
        (self.next, self.failures) = (self.first, 0);
    }
}

/// Something asked again and again (the latest release, the time, the registry's list, what
/// RadioReference has): `every` so often while it's answered, and sooner after no answer (`retry`).
/// A failure so never waits as long as a success does, nor counts as one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Every {
    pub every: Duration,
    retry: Backoff,
}

impl Every {
    pub const fn new(every: Duration, retry: Backoff) -> Every {
        Every { every, retry }
    }
    /// It was asked, and `answered` or not: how long until it's asked again.
    pub fn asked(&mut self, answered: bool) -> Duration {
        if answered {
            self.retry.reset();
            return self.every;
        }
        self.retry.failed(Duration::ZERO)
    }
    /// How many times in a row it hasn't been answered.
    pub fn failures(&self) -> u32 {
        self.retry.failures()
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

    /// Answered, it's asked again after its period; not answered, sooner, longer each time; an answer
    /// starts that over.
    #[test]
    fn asked_sooner_after_no_answer() {
        let s = Duration::from_secs;
        let mut e = Every::new(s(86_400), Backoff::doubling(s(300), s(1000)));
        assert_eq!([true, false, false, false].map(|a| e.asked(a).as_secs()), [86_400, 300, 600, 1000]);
        assert_eq!(e.failures(), 3);
        assert_eq!((e.asked(true).as_secs(), e.failures()), (86_400, 0));
        assert_eq!(e.asked(false), s(300), "the first in a row again");
    }

    /// A radio here waits its driver's time every time; one on the network waits longer each time.
    #[test]
    fn a_source_on_the_network_is_asked_less_often() {
        let s = Duration::from_secs;
        let mut here = Backoff::reopening(s(3), false);
        let mut there = Backoff::reopening(s(3), true);
        assert_eq!([0; 6].map(|ran| here.failed(s(ran)).as_secs()), [3; 6]);
        assert_eq!([0; 6].map(|ran| there.failed(s(ran)).as_secs()), [2, 4, 8, 16, 30, 30]);
    }
}

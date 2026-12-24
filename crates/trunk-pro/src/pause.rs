//! A wait that ends early when told to: a Stop isn't kept waiting for a retry's back-off
//! ([`trunk_app::backoff`]: a source reopened, a plugin restarted).

use std::time::{Duration, Instant};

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

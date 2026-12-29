//! Work done aside (on a thread of its own, as it can take minutes: a network share that hangs, a program
//! asked) whose answer is only of use while nothing newer was begun: the folder it's about may be another
//! by the time it's done. Each begun is a [`Turn`]; one that isn't the newest any more keeps its answer to
//! itself, and stops early if it can.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Newest(Arc<AtomicU64>);

/// One of a [`Newest`]'s, begun.
#[derive(Clone)]
pub struct Turn {
    of: Newest,
    n: u64,
}

impl Newest {
    /// A new one begins: those before it aren't the newest any more.
    pub fn begin(&self) -> Turn {
        Turn { of: self.clone(), n: self.0.fetch_add(1, Ordering::SeqCst) + 1 }
    }

    /// The newest there is.
    pub fn now(&self) -> Turn {
        Turn { of: self.clone(), n: self.0.load(Ordering::SeqCst) }
    }
}

impl Turn {
    pub fn is_newest(&self) -> bool {
        self.of.0.load(Ordering::SeqCst) == self.n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_begun_is_the_newest() {
        let of = Newest::default();
        let first = of.begin();
        assert!(first.is_newest() && of.now().is_newest());
        let second = of.begin();
        assert!(!first.is_newest() && second.is_newest());
        assert!(Newest::default().begin().is_newest() && second.is_newest(), "each its own");
    }
}

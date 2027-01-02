//! Panics caught where live data is decoded: what one said and where, so the part that
//! panicked is reset and recording goes on (#358: a tone detector's index out of bounds
//! stopped every source until a restart).

use std::any::Any;
use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};

thread_local! {
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
    static DONE: RefCell<Vec<Reset>> = const { RefCell::new(Vec::new()) };
}

/// How many times a part is reset after a panic before it's left off (a voice channel closed,
/// a call's tone detection or a site stopped): a bug that every block's air sets off would
/// otherwise be told every block.
const RESETS: u32 = 3;

/// A part reset after it panicked: of which system and site, when it knows.
#[derive(Clone, Debug, PartialEq)]
pub struct Reset {
    pub system: Option<u16>,
    pub site: Option<u16>,
    /// What was reset, and the panic ("P25 voice on 851.0125 MHz reset after a panic: …").
    pub text: String,
}

/// How many times one part panicked: made afresh each time until the [`RESETS`]th, then left
/// off until recording starts again. The one count every part that catches its panics keeps (a
/// site's control channel, a voice channel's frequency, a conventional channel, a call's tone
/// detectors).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Resets(u32);

impl Resets {
    /// It panicked [`RESETS`] times: left off.
    pub fn left_off(self) -> bool {
        self.0 >= RESETS
    }

    /// `what` (of `system` and `site`) panicked with `why`: counted, and told on the thread it
    /// happened on ([`take_resets`]). Whether it may be made afresh (false: it's left off now).
    pub fn panicked(&mut self, system: Option<u16>, site: Option<u16>, what: &str, why: &str) -> bool {
        self.0 += 1;
        let text = if self.left_off() { format!("{what} left off after {} panics, till recording starts again: {why}", self.0) } else { format!("{what} reset after a panic: {why}") };
        DONE.with(|r| r.borrow_mut().push(Reset { system, site, text }));
        !self.left_off()
    }

    /// One panic short of left off.
    #[cfg(test)]
    pub(crate) fn last_chance() -> Resets {
        Resets(RESETS - 1)
    }
}

/// What a channel on `hz` is called where its panics are told.
pub fn channel(hz: f64) -> String {
    format!("Channel {:.5} MHz", hz / 1e6)
}

/// The resets on this thread since the last time.
pub fn take_resets() -> Vec<Reset> {
    DONE.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// For the process's panic hook: what a panic said and where (kept for [`caught`] on its thread).
pub fn note(info: &PanicHookInfo) -> String {
    let at = info.location().map_or_else(|| "?".to_string(), |l| l.to_string());
    let text = format!("{} at {at}", message(info.payload()));
    LAST.with(|l| *l.borrow_mut() = Some(text.clone()));
    text
}

fn message(p: &(dyn Any + Send)) -> &str {
    p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(String::as_str)).unwrap_or("panic")
}

/// `f`, or what its panic said (and where, when the hook called [`note`]). What `f` changed is
/// left as the panic left it: the caller resets it.
pub fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(f)).map_err(|p| LAST.with(|l| l.borrow_mut().take()).unwrap_or_else(|| message(&*p).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_caught_with_what_it_said() {
        assert_eq!(caught(|| 2), Ok(2));
        let v: Vec<u8> = Vec::new();
        let e = caught(|| v[3]).unwrap_err();
        assert!(e.contains("index out of bounds"), "{e}");
    }

    /// A part is made afresh after each panic, then left off at the third, and each is told.
    #[test]
    fn a_part_is_left_off_at_its_third_panic() {
        take_resets();
        let mut r = Resets::default();
        assert_eq!([r.panicked(None, Some(1), "Thing", "a"), r.panicked(None, Some(1), "Thing", "b")], [true, true]);
        assert!(!r.left_off());
        assert!(!r.panicked(None, Some(1), "Thing", "c"));
        assert!(r.left_off());
        let told: Vec<String> = take_resets().into_iter().map(|r| r.text).collect();
        assert_eq!(told, ["Thing reset after a panic: a", "Thing reset after a panic: b", "Thing left off after 3 panics, till recording starts again: c"]);
    }
}

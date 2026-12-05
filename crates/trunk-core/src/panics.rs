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
pub const RESETS: u32 = 3;

/// A part reset after it panicked: of which system and site, when it knows.
#[derive(Clone, Debug, PartialEq)]
pub struct Reset {
    pub system: Option<u16>,
    pub site: Option<u16>,
    /// What was reset, and the panic ("P25 voice on 851.0125 MHz reset after a panic: …").
    pub text: String,
}

/// `what` (of `system` and `site`) panicked with `why` and was reset: told by the engine on the
/// thread it happened on ([`take_resets`]).
pub fn reset(system: Option<u16>, site: Option<u16>, what: &str, why: &str) {
    DONE.with(|r| r.borrow_mut().push(Reset { system, site, text: format!("{what} reset after a panic: {why}") }));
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
}

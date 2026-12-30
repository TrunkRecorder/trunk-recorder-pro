//! A new version that crashes outright (a bad instruction, memory it may not touch, an abort) before it's well, where it
//! runs in the old one's process ([`super::platform::Restart::InPlace`]) and perhaps nothing starts it again: the old
//! version is put back and becomes this process there and then. Only while it's on trial ([`arm`] to [`disarm`]).
//!
//! What a signal's handler may do is little: here a few system calls and an exec, on text made ready before. The note and
//! the store's copy are the old version's to see to as it starts ([`super::back::begin`]). What nothing can catch
//! (SIGKILL: the system out of memory) isn't: the next start goes back.

use std::ffi::{c_char, c_int, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::Mutex;

/// The ways a program ends by its own doing.
const SIGNALS: [c_int; 7] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT, libc::SIGTRAP, libc::SIGSYS];

/// What the handler goes by: made once, and never freed.
struct Back {
    /// [`super::Platform::put_back_crashed`]'s.
    put_back: Box<dyn Fn() + Send + Sync>,
    program: CString,
    /// `program` and its arguments, 0-ended.
    argv: Vec<*const c_char>,
    _args: Vec<CString>,
}

static BACK: AtomicPtr<Back> = AtomicPtr::new(ptr::null_mut());
static GOING: AtomicBool = AtomicBool::new(false);
/// What each of [`SIGNALS`] did before.
static BEFORE: Mutex<Vec<(c_int, libc::sigaction)>> = Mutex::new(Vec::new());

/// `path` as a system call takes it.
pub fn text(path: impl AsRef<OsStr>) -> Option<CString> {
    CString::new(path.as_ref().as_bytes()).ok()
}

/// From now on, a crash puts the old version back (`put_back`: [`super::Platform::put_back_crashed`]) and starts `program` with `args`.
pub fn arm(put_back: Box<dyn Fn() + Send + Sync>, program: &Path, args: &[String]) {
    let (Some(p), Some(args)) = (text(program), args.iter().map(text).collect::<Option<Vec<_>>>()) else { return };
    let argv = std::iter::once(p.as_ptr()).chain(args.iter().map(|a| a.as_ptr())).chain([ptr::null()]).collect();
    let back = Box::into_raw(Box::new(Back { put_back, program: p, argv, _args: args }));
    if !BACK.swap(back, Ordering::SeqCst).is_null() {
        return;
    }
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    for s in SIGNALS {
        // SAFETY: both are plain structures, zeroed as C has them; the handler is a function for as long as the program runs.
        unsafe {
            let (mut new, mut was): (libc::sigaction, libc::sigaction) = (std::mem::zeroed(), std::mem::zeroed());
            new.sa_sigaction = crashed as extern "C" fn(c_int) as libc::sighandler_t;
            // (On the stack kept for signals: the thread's own may be what ran out.)
            new.sa_flags = libc::SA_ONSTACK;
            libc::sigemptyset(&mut new.sa_mask);
            if libc::sigaction(s, &new, &mut was) == 0 {
                before.push((s, was));
            }
        }
    }
}

/// A crash is a crash again.
pub fn disarm() {
    for (s, was) in BEFORE.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
        // SAFETY: what sigaction gave for this signal.
        unsafe { libc::sigaction(s, &was, ptr::null_mut()) };
    }
    BACK.store(ptr::null_mut(), Ordering::SeqCst);
}

extern "C" fn crashed(signal: c_int) {
    let back = BACK.load(Ordering::SeqCst);
    // SAFETY: only calls that may be made in a signal's handler, on what `arm` made ready and never frees.
    unsafe {
        if GOING.swap(true, Ordering::SeqCst) {
            // (Another thread is at it: this one waits for the exec to end it.)
            loop {
                libc::pause();
            }
        }
        if !back.is_null() {
            let said = b"The new version crashed: going back to the one before.\n";
            libc::write(2, said.as_ptr().cast(), said.len());
            ((*back).put_back)();
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            // (The one that takes over would inherit this signal held back.)
            libc::pthread_sigmask(libc::SIG_SETMASK, &none, ptr::null_mut());
            libc::execv((*back).program.as_ptr(), (*back).argv.as_ptr());
        }
        // It couldn't be started: end as the crash would have.
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
        libc::_exit(1);
    }
}

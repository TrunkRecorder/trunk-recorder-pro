//! Starting the version that's in place now, once this one has ended in good order: its calls saved, its connections
//! closed, its port and its store let go of.
//!
//! - **In place** ([`in_place`], Unix): this process becomes that program. Its id stays, so systemd and launchd see
//!   nothing, and a terminal still has it.
//! - **Handed over** ([`hand_over`]: the Mac app, Windows): that program is started in a process of its own, with
//!   `--replaces <this one's id>` (it then waits for the port rather than taking the recorder on it for one that's already
//!   running), and this one stays until it's well. If it isn't, this one puts itself back and starts that. Where whoever
//!   started this one may be waiting for it, it stays longer: until the one that took its place ends ([`Platform::stays`]).
//!
//! What a new version that isn't well does about it is in [`super::back`].

use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

use super::install::{Install, REPLACES};
use super::note::Note;
use super::platform::Restart;
use super::{given, say, Platform};

/// How long a version started otherwise than as a child of this process ([`Platform::launch`]) may take to say in the note
/// that it's there, the first thing it does: until then nothing tells whether it runs.
const STARTING: Duration = Duration::from_secs(60);
/// How long a process that's on its way out is waited for.
const LEAVING: Duration = Duration::from_secs(30);

/// How long a new version may take to be well, or to be gone back on, before that's no longer waited for.
pub fn longest(note: &Note) -> Duration {
    Duration::from_secs(note.wait_s) + given::LONGER
}

/// Become `program`, started with `args`. Only returns when that can't be, with why: this process then goes on as it was
/// (its files open, its threads running). Nothing after this in the process runs otherwise, so all is saved before it.
#[cfg(unix)]
pub fn in_place(program: &Path, args: &[String]) -> String {
    use std::os::unix::process::CommandExt;
    close_the_rest();
    // (std's exec, not libc's: signals this program ignores or holds are as usual again for the one that takes over.)
    let e = std::process::Command::new(program).args(args).exec();
    format!("{} couldn't be started ({e})", program.display())
}

#[cfg(not(unix))]
pub fn in_place(program: &Path, _args: &[String]) -> String {
    format!("{} can't take this process over on this system", program.display())
}

/// Every file and connection but stdin, stdout and stderr closes as another program takes over. Rust opens its own so; what a
/// C library opened may not be, and a port still held would keep the new version off it.
#[cfg(unix)]
fn close_the_rest() {
    let open: Vec<i32> = std::fs::read_dir("/dev/fd").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    for fd in open.into_iter().filter(|fd| *fd > 2) {
        // SAFETY: only sets a flag; one closed meanwhile is an error that changes nothing.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

/// Start what's installed as this platform does: in place, or in a process of its own that takes this one's place without
/// being waited for. Only returns when it can't, with why. `done`: this process has nothing open any more, so it can stay
/// ([`Platform::stays`]); else it ends.
pub fn relaunch(install: &Install, done: bool) -> String {
    let platform: &dyn Platform = given::platform();
    match platform.restart() {
        Restart::InPlace => in_place(&install.program, &install.args),
        Restart::HandOver => match platform.launch(install, &replacing_this(&install.args)) {
            Ok(child) => {
                if done {
                    stay(child);
                }
                std::process::exit(0)
            }
            Err(e) => e,
        },
    }
}

/// Where whoever started this process may be waiting for it: stay until `child`, which took its place, ends, and end as that did.
fn stay(child: Option<Child>) {
    if let Some(mut child) = child.filter(|_| given::platform().stays()) {
        let code = child.wait().ok().and_then(|s| s.code());
        std::process::exit(code.unwrap_or(1));
    }
}

/// `args`, and which process the one started with them replaces: this one.
fn replacing_this(args: &[String]) -> Vec<String> {
    args.iter().cloned().chain([format!("--{REPLACES}"), std::process::id().to_string()]).collect()
}

/// What became of the version that was started.
enum Took {
    /// It's well, or was quit in good order before it was: this process has nothing more to do.
    Over,
    /// It isn't: why.
    Wrong(String),
}

/// Start the version put in place beside this process, and wait until it's well: then this one can end (or stays:
/// [`Platform::stays`]). If it isn't, put the old one back, start that, and the same. `file`: the note, where the new version
/// says how it is. (The store and the port are let go of before this.)
pub fn hand_over(install: &Install, file: &Path) {
    let platform: &dyn Platform = given::platform();
    let mut child = None;
    let took = match platform.launch(install, &replacing_this(&install.args)) {
        Ok(started) => {
            child = started;
            wait(&mut child, file)
        }
        Err(e) => Took::Wrong(format!("it couldn't be started: {e}")),
    };
    let Took::Wrong(why) = took else { return stay(child) };
    let Some(mut note) = Note::read(file) else { return };
    let why = note.failed.get_or_insert(why).clone();
    say(log::Level::Error, &format!("Trunk Recorder Pro {} isn't well: {why}. Going back to {}", note.to, note.from));
    if let Err(e) = note.write(file) {
        say(log::Level::Error, &format!("The update's note isn't written: {e}"));
    }
    super::back::put_back(install, &note, true);
}

/// Wait for the version that was started (`child`, when it's this process's) to be well.
fn wait(child: &mut Option<Child>, file: &Path) -> Took {
    let started = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        // (Looked at before the note: what it wrote last is then read.)
        let ended = match child.as_mut().map(Child::try_wait) {
            Some(Ok(s)) => s.map(|s| s.to_string()),
            Some(Err(_)) | None => None,
        };
        // (No note: it's well, and has cleared up.)
        let Some(note) = Note::read(file).filter(|n| !n.well) else { return Took::Over };
        let gone = ended.is_some() || (child.is_none() && note.pid.is_some_and(|p| !crate::platform::process_runs(p)));
        // (Not a child of this one: by its id. It ran a moment ago, so it's still its.)
        let stop = |child: &mut Option<Child>| match (child, note.pid) {
            (Some(c), _) => {
                let _ = c.kill();
                let _ = c.wait();
            }
            (None, Some(pid)) if !gone => {
                crate::platform::end_process(pid);
                waits_for(&mut None, Some(pid));
            }
            _ => {}
        };
        match note.failed {
            // (It has given up, and ends: its port and its store go with it.)
            Some(why) if gone || !waits_for(child, note.pid) => return Took::Wrong(why),
            Some(why) => {
                stop(child);
                return Took::Wrong(why);
            }
            None if gone && note.pid.is_some() && note.starts == 0 => return Took::Over,
            None if gone => return Took::Wrong(format!("it stopped before it was ready ({})", ended.unwrap_or_else(|| "its process is gone".into()))),
            None if child.is_none() && note.pid.is_none() && started.elapsed() > STARTING => return Took::Wrong("it didn't start".into()),
            None if started.elapsed() > longest(&note) => {
                stop(child);
                return Took::Wrong(format!("it wasn't ready in {} s", note.wait_s));
            }
            None => {}
        }
    }
}

/// Wait for a process that's ending ([`LEAVING`]): whether it's still there after that.
fn waits_for(child: &mut Option<Child>, pid: Option<u32>) -> bool {
    let by = Instant::now() + LEAVING;
    while Instant::now() < by {
        let runs = match child {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => pid.is_some_and(crate::platform::process_runs),
        };
        if !runs {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Wait for process `pid`, whose place this one takes, to be gone.
pub fn wait_gone(pid: u32) {
    if waits_for(&mut None, Some(pid)) {
        say(log::Level::Warn, &format!("The recorder this one replaces (process {pid}) is still there"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_one_is_told_whom_it_replaces() {
        let args = replacing_this(&["--config".to_string(), "/c.json".to_string()]);
        assert_eq!(args, ["--config".to_string(), "/c.json".into(), "--replaces".into(), std::process::id().to_string()]);
    }

    /// A program that can't be started leaves this process as it is, saying why.
    #[test]
    fn a_restart_that_can_t_be_says_why() {
        let e = in_place(Path::new("/not/there/trunk-pro"), &[]);
        assert!(e.contains("/not/there/trunk-pro"), "{e}");
    }

    /// Files a C library opened close as another program takes over.
    #[cfg(unix)]
    #[test]
    fn what_was_left_open_is_closed_with_a_restart() {
        // SAFETY: a file of our own, closed below.
        let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
        let flags = |fd| unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_eq!((fd > 2, flags(fd)), (true, 0));
        close_the_rest();
        assert_eq!(flags(fd), libc::FD_CLOEXEC);
        unsafe { libc::close(fd) };
    }
}

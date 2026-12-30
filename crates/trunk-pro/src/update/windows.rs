//! Windows: a folder with `trunk-pro.exe` and `trunk-pro-launcher.exe`, unpacked from the release's zip by whoever installed it.
//!
//! - **Replacing.** A program that's running can be given another name, but not replaced or removed. So the files are exchanged
//!   by renaming ([`super::exchange`]): the launcher first, `trunk-pro.exe` last, all or none. What was there is in the update's
//!   folder until the old process has ended.
//! - **The process that hands over** ends once the new version is well, if nobody waits for it: the launcher starts the
//!   recorder and ends. A command prompt, a script, the Task Scheduler and a service's wrapper (NSSM, WinSW) do wait: to them
//!   the recorder has ended when the process they started has, and they'd write a prompt in the middle of its log, or start a
//!   second one. So where whoever started it still runs, it stays, doing nothing, for as long as the recorder does.
//! - **Going back** is by that process always, as nothing in a program catches every way it can end. A new version installed
//!   while no recorder ran is started from a process that does nothing else ([`Platform::watches`]).
//! - **The power going** in the middle: with the launcher replaced and `trunk-pro.exe` not, the old version runs, and puts its
//!   launcher back. Between `trunk-pro.exe`'s two renames there's none for a moment: the launcher then takes the one that's kept.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use trunk_app::files::{self, Doing, Problem};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{GetHandleInformation, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Diagnostics::Debug::{GetErrorMode, SetErrorMode, SEM_NOGPFAULTERRORBOX};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

use super::exchange::{self, again, Exchange};
use super::install::{Cannot, Install};
use super::{say, Platform, Restart};

const PROGRAM: &str = "trunk-pro.exe";
const LAUNCHER: &str = "trunk-pro-launcher.exe";
/// What else a release has in it (packaging/package.sh). Each is replaced where it's there, and nothing depends on it.
const TEXTS: [&str; 3] = ["README.md", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt"];

pub struct Windows;

impl Platform for Windows {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        None
    }

    fn unwritable(&self, folder: &Path) -> String {
        format!(
            "The recorder can't write to {}, where it's installed. Quit it, move that folder to one of your own (not under Program Files), and start it from there: then it can update itself. Or put the new version's files in it by hand.",
            folder.display()
        )
    }

    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}-windows-x86_64.zip")
    }

    fn unpack(&self, data: &[u8], into: &Path) -> Result<PathBuf, String> {
        crate::store::unpack(data, true, into)?;
        Ok(crate::store::only_folder(into).unwrap_or_else(|| into.to_path_buf()))
    }

    fn program_in(&self, at: &Path) -> PathBuf {
        at.join(PROGRAM)
    }

    /// Both programs are there, and on the disk itself: a name may outlast a power cut that what's in the file doesn't.
    fn check(&self, new: &Path, _version: &str, _install: &Install) -> Result<(), String> {
        for name in [PROGRAM, LAUNCHER] {
            let p = new.join(name);
            again(|| std::fs::OpenOptions::new().write(true).open(&p)?.sync_all()).map_err(|e| match e.kind() {
                ErrorKind::NotFound => format!("The release has no {name} in it."),
                _ => Problem::of(Doing::Write, &p, &e).to_string(),
            })?;
        }
        Ok(())
    }

    fn replace(&self, install: &Install, new: &Path, old: &Path) -> Result<(), String> {
        files::make_dir(old)?;
        let one = |name: &str| Exchange { at: install.folder().join(name), new: new.join(name), kept: old.join(name) };
        let mut programs = vec![Exchange { at: install.program.clone(), ..one(PROGRAM) }];
        // (Somebody may have only the one.)
        if one(LAUNCHER).at.is_file() {
            programs.insert(0, one(LAUNCHER));
        }
        exchange::all(&programs)?;
        for text in TEXTS.map(one).iter().filter(|t| alike(&t.at, &t.new)) {
            if let Err(e) = text.once() {
                log::info!("{} is the old version's still ({e})", text.at.display());
            }
        }
        Ok(())
    }

    fn put_back(&self, install: &Install, old: &Path) -> Result<(), String> {
        back(old, PROGRAM, &install.program)?.done()?;
        self.put_back_rest(install, old);
        Ok(())
    }

    fn put_back_rest(&self, install: &Install, old: &Path) {
        for name in [LAUNCHER].iter().chain(&TEXTS).filter(|name| old.join(name).is_file()) {
            let done = back(old, name, &install.folder().join(name)).and_then(|b| b.done());
            if let Err(p) = done {
                say(log::Level::Warn, &format!("{name} is the new version's still. {p}"));
            }
        }
    }

    /// A crash ends it at once then, for what watches it to go back. Else Windows Error Reporting has it first, 20 s and more, or
    /// until somebody answers a window.
    fn on_trial(&self, is: bool) {
        // SAFETY: sets a mode of this process.
        unsafe { SetErrorMode(if is { GetErrorMode() | SEM_NOGPFAULTERRORBOX } else { GetErrorMode() & !SEM_NOGPFAULTERRORBOX }) };
    }

    fn restart(&self) -> Restart {
        Restart::HandOver
    }

    fn stays(&self) -> bool {
        crate::platform::starter_runs()
    }

    fn watches(&self) -> bool {
        true
    }

    /// (On this one's console, a hidden one too: it's there as long as any program on it runs. Ctrl-C there is for the one that's
    /// started, and this one ends with it.)
    fn launch(&self, install: &Install, args: &[String]) -> Result<Option<Child>, String> {
        keep_to_this_process();
        // SAFETY: a handler that only answers.
        unsafe { SetConsoleCtrlHandler(Some(not_for_this_one), 1) };
        again(|| Command::new(&install.program).args(args).spawn()).map(Some).map_err(|e| format!("{}: {e}", install.program.display()))
    }
}

/// What puts `name` in `old` back at `at`. What's there goes beside `old`: it may be running.
fn back(old: &Path, name: &str, at: &Path) -> Result<Exchange, Problem> {
    let kept = old.with_file_name("failed").join(name);
    files::make_parent(&kept)?;
    Ok(Exchange { at: at.into(), new: old.join(name), kept })
}

/// Whether `at` is there, and the same kind of text as `new`: a README.md of somebody's own, say, isn't.
fn alike(at: &Path, new: &Path) -> bool {
    let first = |p: &Path| std::fs::read_to_string(p).ok().and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()).map(String::from));
    first(at).is_some_and(|line| Some(line) == first(new))
}

/// Ctrl-C and the like: seen to.
unsafe extern "system" fn not_for_this_one(_kind: u32) -> BOOL {
    1
}

/// Nothing that's open here (a file, a connection, a port) is open in what's started from here on, but stdin, stdout and
/// stderr, which `Command` sees to. Rust opens its own so; what a C library or whoever started this process opened may not be.
fn keep_to_this_process() {
    let (mut left, mut handle) = (0, 0usize);
    // SAFETY: asks about, and clears a flag of, handles by their number; one that isn't there is an error that changes nothing.
    unsafe {
        GetProcessHandleCount(GetCurrentProcess(), &mut left);
        // (They're multiples of 4, given out from the lowest that's free.)
        while left > 0 && handle < 1 << 24 {
            handle += 4;
            let mut flags = 0;
            if GetHandleInformation(handle as HANDLE, &mut flags) != 0 {
                left -= 1;
                if flags & HANDLE_FLAG_INHERIT != 0 {
                    SetHandleInformation(handle as HANDLE, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TestDir;
    use std::os::windows::io::AsRawHandle;

    /// An install in `dir` and a new version of it, each file with which it is in it.
    fn made(dir: &Path, names: &[&str]) -> (Install, PathBuf, PathBuf) {
        let new = dir.join(".trunk-pro-update-1/new");
        files::make_dir(&new).unwrap();
        for name in [PROGRAM, LAUNCHER].iter().chain(&TEXTS) {
            std::fs::write(new.join(name), format!("{name}\nnew")).unwrap();
        }
        for name in names {
            std::fs::write(dir.join(name), format!("{name}\nold")).unwrap();
        }
        (Install::of(&dir.join(names[0]), &[]).unwrap(), new, dir.join(".trunk-pro-update-1/old"))
    }

    fn is(p: &Path) -> String {
        std::fs::read_to_string(p).map_or_else(|_| "nothing".into(), |t| t.lines().last().unwrap_or_default().into())
    }

    /// Everything of TRP's is replaced, and goes back; nothing else in the folder is touched.
    #[test]
    fn all_of_an_install_is_replaced_and_goes_back() {
        let dir = TestDir::new("windows é ü 録音");
        let all = [PROGRAM, LAUNCHER, TEXTS[0], TEXTS[1], TEXTS[2]];
        let (install, new, old) = made(&dir, &all);
        std::fs::write(dir.join("config.json"), "mine").unwrap();
        Windows.check(&new, "2.0.0", &install).unwrap();
        Windows.replace(&install, &new, &old).unwrap();
        assert_eq!(all.map(|n| is(&dir.join(n))), ["new"; 5]);
        assert_eq!(all.map(|n| is(&old.join(n))), ["old"; 5]);
        Windows.put_back(&install, &old).unwrap();
        assert_eq!(all.map(|n| is(&dir.join(n))), ["old"; 5]);
        assert_eq!(is(&dir.join("config.json")), "mine");
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 7);
        // (Again: there's nothing to go back to, and it says so rather than start what's there.)
        Windows.put_back(&install, &old).unwrap_err();
        assert_eq!(all.map(|n| is(&dir.join(n))), ["old"; 5]);
    }

    /// Only what's there is replaced, whatever the program is called; a text of somebody's own by one of the names isn't.
    #[test]
    fn only_what_is_there_is_replaced() {
        let dir = TestDir::new("windows-some");
        let (install, new, old) = made(&dir, &["recorder.exe"]);
        std::fs::write(dir.join(TEXTS[0]), "My radios\nmine").unwrap();
        Windows.replace(&install, &new, &old).unwrap();
        assert_eq!([is(&dir.join("recorder.exe")), is(&dir.join(TEXTS[0])), is(&dir.join(LAUNCHER)), is(&dir.join(TEXTS[1]))], ["new", "mine", "nothing", "nothing"]);
        Windows.put_back(&install, &old).unwrap();
        assert_eq!([is(&dir.join("recorder.exe")), is(&dir.join(TEXTS[0]))], ["old", "mine"]);
        std::fs::write(new.join(PROGRAM), "again").unwrap();
        std::fs::remove_file(new.join(LAUNCHER)).unwrap();
        assert!(Windows.check(&new, "2.0.0", &install).unwrap_err().contains(LAUNCHER));
    }

    /// The names a release's files have are the ones that are replaced.
    #[test]
    fn a_release_has_these_files() {
        let sh = include_str!("../../../../packaging/package.sh");
        assert!([PROGRAM, LAUNCHER].iter().all(|n| sh.contains(&format!("\"$d/{n}\""))) && TEXTS.iter().all(|n| sh.contains(n)));
    }

    /// Something a C library opened stays here.
    #[test]
    fn what_is_open_is_not_open_in_what_is_started() {
        let dir = TestDir::new("windows-handles");
        let f = std::fs::File::create(dir.join("f")).unwrap();
        let h = f.as_raw_handle() as HANDLE;
        let flags = || {
            let mut flags = 0;
            // SAFETY: an open file of this test's.
            unsafe { GetHandleInformation(h, &mut flags) };
            flags & HANDLE_FLAG_INHERIT
        };
        // SAFETY: the same.
        unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        assert_eq!(flags(), HANDLE_FLAG_INHERIT);
        keep_to_this_process();
        assert_eq!(flags(), 0);
    }
}

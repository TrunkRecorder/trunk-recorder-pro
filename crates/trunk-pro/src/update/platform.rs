//! What updating the recorder takes of each platform: the few things that differ between a program on Linux, an app on a
//! Mac and two programs on Windows. `linux.rs`, `macos.rs` and `windows.rs` have them; everything else of an update is the
//! same everywhere, and tested with a platform made for it (`stand_in.rs`).
//!
//! `new` and `old` below are folders or files in the update's own folder beside the install (so on the same disk): what
//! [`Platform::unpack`] made of the download, and where [`Platform::replace`] keeps what was installed. Both have the same
//! shape: [`Platform::program_in`] finds the program in either.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use trunk_app::files;

use super::install::{Cannot, Install};

/// How the version in place now is started. (Each platform has one of them; the tests, both.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(any(windows, not(test)), allow(dead_code))]
pub enum Restart {
    /// In this process ([`super::restart::in_place`]; Unix): what watches it (systemd, launchd, a terminal) sees nothing.
    InPlace,
    /// In a process of its own, while this one waits until it's well ([`super::restart::hand_over`]).
    HandOver,
}

pub trait Platform: Sync {
    /// Why this copy can't be replaced, as far as this platform sees by where its program is. (A container, a build that
    /// isn't a release's and a folder that can't be written are seen to for every platform: [`super::install::how`].)
    fn cannot(&self, program: &Path) -> Option<Cannot>;

    /// What an update replaces: the program itself; a Mac's app, the whole of it.
    fn replaces(&self, program: &Path) -> PathBuf {
        program.to_path_buf()
    }

    /// The command that updates it where the recorder can't, its folder being someone else's (`sudo … update`).
    fn by_hand(&self, _install: &Install) -> Option<String> {
        None
    }

    /// Why it can't be updated in `folder`, which the recorder may not write to, and what to do where that isn't a command.
    fn unwritable(&self, folder: &Path) -> String {
        format!("The recorder can't write to {}, where it's installed.", folder.display())
    }

    /// The name of the release's file for this computer.
    fn asset(&self, version: &str) -> String;

    /// Unpack the release's file `data` (its checksum matched) into the empty folder `into`: `new`.
    fn unpack(&self, data: &[u8], into: &Path) -> Result<PathBuf, String> {
        crate::store::unpack(data, false, into)?;
        Ok(crate::store::only_folder(into).unwrap_or_else(|| into.to_path_buf()))
    }

    /// The recorder's program in `new` or `old`.
    fn program_in(&self, at: &Path) -> PathBuf {
        at.join("trunk-pro")
    }

    /// What the program has that a new one put in its place won't, in words: to be known first.
    fn loses(&self, _install: &Install) -> Option<String> {
        None
    }

    /// This platform's own checks of `new`, the release's `version`, before anything in it is run: whose signature it has, say.
    fn check(&self, _new: &Path, _version: &str, _install: &Install) -> Result<(), String> {
        Ok(())
    }

    /// Put `new` where the install is, keeping what's there at `old` (nothing is there yet). Err: the install is as it was.
    /// Here: the program's file kept by a second name, then the new one renamed over it, so there's one at its path always.
    fn replace(&self, install: &Install, new: &Path, old: &Path) -> Result<(), String> {
        replace(install, &self.program_in(new), &self.program_in(old))
    }

    /// Put `old` back where the install is. Run by the new version as it gives up, so its own program is the one replaced.
    fn put_back(&self, install: &Install, old: &Path) -> Result<(), String> {
        Ok(files::rename(&self.program_in(old), &install.program)?)
    }

    /// The same for a new version that crashes ([`super::crash`]), made ready before: what's run in a signal's handler, so
    /// system calls alone, on what's made here.
    #[cfg(unix)]
    fn put_back_crashed(&self, install: &Install, old: &Path) -> Option<Box<dyn Fn() + Send + Sync>> {
        let (old, program) = (super::crash::text(&self.program_in(old))?, super::crash::text(&install.program)?);
        Some(Box::new(move || {
            // SAFETY: two 0-ended strings of its own. (If it's no longer there, the program is tried as it is.)
            unsafe { libc::rename(old.as_ptr(), program.as_ptr()) };
        }))
    }

    /// This version is on trial (what watches it has to see at once that it ended, say), or no longer is.
    fn on_trial(&self, _is: bool) {}

    /// The old version runs again, back in its place: put back what else of it is in `old` still (the power went in the middle,
    /// or another program had it).
    fn put_back_rest(&self, _install: &Install, _old: &Path) {}

    /// The new version is well, as far as it can tell itself; what it replaced goes after this. Err: it's to go back all the
    /// same, and why. (It may take its time.)
    fn settled(&self) -> Result<(), String> {
        Ok(())
    }

    /// The new version was quit, or stopped as a service is, before it was known to be well.
    fn stopped(&self) {}

    fn restart(&self) -> Restart;

    /// With [`Restart::HandOver`]: whether whoever started this process may be waiting for it to end (a command prompt, a script,
    /// what runs it as a service). It then stays when another has taken its place, doing nothing, and ends as that one does.
    fn stays(&self) -> bool {
        false
    }

    /// With [`Restart::HandOver`]: whether a new version's first start with no old one beside it (it was installed while none
    /// ran) runs it in another process and watches that, as the old one would have. For a system where a crash can't be
    /// caught in the process itself.
    fn watches(&self) -> bool {
        false
    }

    /// Start what's installed now with `args`, in a process that goes on when this one ends ([`Restart::HandOver`]). Its
    /// process, where it's this one's child (none: started another way; it's then known by what it writes in the note).
    fn launch(&self, install: &Install, args: &[String]) -> Result<Option<Child>, String> {
        Command::new(&install.program).args(args).spawn().map(Some).map_err(|e| format!("{}: {e}", install.program.display()))
    }
}

/// The program kept as `old` too, by a second name.
pub fn keep(install: &Install, old: &Path) -> Result<(), String> {
    files::make_parent(old)?;
    // (Where the disk has no second names, a copy.)
    if std::fs::hard_link(&install.program, old).is_err() {
        files::copy(&install.program, old)?;
    }
    Ok(())
}

/// [`Platform::replace`], as it is for a program that's one file: `new` renamed over it, and it kept as `old`.
pub fn replace(install: &Install, new: &Path, old: &Path) -> Result<(), String> {
    keep(install, old)?;
    // (Runnable by whom the one before was.)
    let as_it_was = std::fs::metadata(&install.program).and_then(|m| std::fs::set_permissions(new, m.permissions()));
    as_it_was.map_err(|e| format!("{}: its permissions couldn't be set ({e})", new.display()))?;
    Ok(files::rename(new, &install.program)?)
}

/// A platform no release is made for.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub struct Elsewhere;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl Platform for Elsewhere {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        Some(Cannot::not_yet("this system"))
    }
    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}")
    }
    fn restart(&self) -> Restart {
        Restart::InPlace
    }
}

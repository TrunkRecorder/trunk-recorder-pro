//! This copy of the recorder: where its program is, what it was started with, and how it gets a newer version. By where the
//! program's file is, never by how it was started: the Mac app's program run by launchd is still inside the app.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use serde::Serialize;

use super::given;

/// This copy, as it was when it started: once its file is replaced, the system no longer says where it was (Linux's
/// `/proc/self/exe` says "(deleted)").
#[derive(Clone, Debug)]
pub struct Install {
    /// The program's file, links followed.
    pub program: PathBuf,
    /// What an update replaces ([`super::Platform::replaces`]): the program, or the app it's in.
    pub replaces: PathBuf,
    /// What it was started with, for the version that takes its place (without [`REPLACES`]).
    pub args: Vec<String>,
    /// The program's size and time when it started.
    stamp: Option<(u64, SystemTime)>,
}

/// `--replaces N`: the process this one takes the place of, which waits until this one is well ([`super::restart`]).
pub const REPLACES: &str = "replaces";

static THIS: OnceLock<Option<Install>> = OnceLock::new();

/// Remember this copy, started with `args`: as the first thing the program does.
pub fn remember(args: &[String]) {
    THIS.get_or_init(|| given::program().ok().and_then(|p| Install::of(&p, args)));
}

/// This copy. None: its program's file couldn't be found.
pub fn this() -> Option<&'static Install> {
    THIS.get()?.as_ref()
}

impl Install {
    pub fn of(program: &Path, args: &[String]) -> Option<Install> {
        // (Windows' own form of a followed path, `\\?\C:\…`, isn't one every program takes: it's left as it is there.)
        let program = if cfg!(windows) { std::path::absolute(program).ok()? } else { program.canonicalize().ok()? };
        let stamp = stamp(&program);
        stamp?;
        Some(Install { replaces: given::platform().replaces(&program), args: without_replaces(args), stamp, program })
    }

    /// The same one, started the same way, run from where an update keeps it ([`super::Platform::replace`]'s `old`).
    pub fn kept_at(&self, program: PathBuf, at: PathBuf) -> Install {
        Install { program, replaces: at, ..self.clone() }
    }

    /// Whether the program's file is no longer the one that's running: an installer, or an update by another recorder
    /// run from it, replaced it since.
    pub fn replaced_since(&self) -> bool {
        stamp(&self.program) != self.stamp
    }

    /// The folder what an update replaces is in: where the new version is unpacked, and what must be writable.
    pub fn folder(&self) -> &Path {
        self.replaces.parent().unwrap_or(Path::new("."))
    }
}

fn stamp(program: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(program).ok().filter(|m| m.is_file())?;
    Some((m.len(), m.modified().ok()?))
}

/// `args` without `--replaces N`: that was for one start.
fn without_replaces(args: &[String]) -> Vec<String> {
    let (mut out, mut skip) = (Vec::new(), false);
    for a in args {
        match a.strip_prefix("--").and_then(|a| a.strip_prefix(REPLACES)) {
            _ if std::mem::take(&mut skip) => {}
            Some("") => skip = true,
            Some(v) if v.starts_with('=') => {}
            _ => out.push(a.clone()),
        }
    }
    out
}

/// How this copy gets a newer version (`host.platform.update.install`, protocol.ts's `UpdateInstall`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct How {
    pub kind: Kind,
    /// Why it can't install one itself, in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What updates it instead, run on its computer, where one command does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Kind {
    /// It can: `installUpdate`.
    Here,
    Container,
    /// Not made by a release's workflow.
    Unofficial,
    /// The folder it's in isn't the recorder's user's to write.
    Folder,
    /// A Mac's program by itself, not in its app.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    OutsideApp,
    /// A Mac app macOS runs from a copy put aside, as it was opened from where it was downloaded to.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Translocated,
    Unsupported,
}

/// Why a copy can't be replaced, as a platform sees it ([`super::Platform::cannot`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Cannot {
    pub kind: Kind,
    pub why: String,
}

impl Cannot {
    /// `system` has no updating yet.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn not_yet(system: &str) -> Cannot {
        Cannot { kind: Kind::Unsupported, why: format!("This version can't update itself on {system} yet: install the new one as you did this one.") }
    }
}

/// What updates a container: its image, by Docker Compose (as docs/getting-started says to run it).
const CONTAINER_UPDATE: &str = "docker compose pull && docker compose up -d";

/// How `install` gets a newer version.
pub fn how(install: Option<&Install>) -> How {
    let not = |kind, why: String, command| How { kind, why: Some(why), command };
    // (An LXC container is a whole system of its own, installed on as on any computer: only an image's is replaced from outside.)
    if let Some(c) = given::container().filter(|c| *c != "lxc") {
        let command = (c == "docker").then(|| CONTAINER_UPDATE.into());
        return not(Kind::Container, "It runs in a container: update its image, and start it again on that.".into(), command);
    }
    if given::from().is_none() {
        return not(Kind::Unofficial, "This copy isn't from a release (it was built from source, or is a development build), so it isn't replaced: update it as you made it.".into(), None);
    }
    let Some(install) = install else {
        return not(Kind::Unsupported, "The recorder couldn't tell where its own program is.".into(), None);
    };
    if let Some(c) = given::platform().cannot(&install.program) {
        return not(c.kind, c.why, None);
    }
    if !writable(install.folder()) {
        return not(Kind::Folder, given::platform().unwritable(install.folder()), given::platform().by_hand(install));
    }
    How { kind: Kind::Here, why: None, command: None }
}

/// Whether files can be made, moved and deleted in `dir`.
#[cfg(unix)]
pub fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a 0-ended string that outlives the call.
    std::ffi::CString::new(dir.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) } == 0)
}

/// (Windows says so only by letting one be made.)
#[cfg(not(unix))]
pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".trunk-pro-{}.tmp", trunk_app::files::unique()));
    let made = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_was_started_with_goes_on_without_whom_it_replaced() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(without_replaces(&args(&["serve", "--replaces", "12", "--config", "/a b/c.json"])), args(&["serve", "--config", "/a b/c.json"]));
        assert_eq!(without_replaces(&args(&["--replaces=12", "--start", "--replaces", "3"])), args(&["--start"]));
        assert_eq!(without_replaces(&args(&["--port", "8080"])), args(&["--port", "8080"]));
    }

    /// The program's file is found through a link, and known to have been replaced (by an installer, say).
    #[cfg(unix)]
    #[test]
    fn a_program_replaced_since_it_started_is_known() {
        let dir = crate::db::TestDir::new("update-install");
        let (program, link) = (dir.join("trunk-pro"), dir.join("link"));
        std::fs::write(&program, "one").unwrap();
        std::os::unix::fs::symlink(&program, &link).unwrap();
        let i = Install::of(&link, &[]).unwrap();
        assert_eq!((i.program.file_name(), i.folder()), (program.file_name(), dir.canonicalize().unwrap().as_path()));
        assert!(!i.replaced_since());
        std::fs::write(dir.join("new"), "another").unwrap();
        std::fs::rename(dir.join("new"), &program).unwrap();
        assert!(i.replaced_since());
        assert!(Install::of(&dir.join("not-there"), &[]).is_none() && Install::of(&dir, &[]).is_none());
    }

    #[test]
    fn a_folder_is_writable_or_not() {
        let dir = crate::db::TestDir::new("update-writable");
        assert!(writable(&dir) && !writable(&dir.join("not-there")));
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0, "nothing left behind");
    }

    /// A copy that isn't from a release is never offered an install, whatever else is so.
    #[test]
    fn a_copy_that_isn_t_a_release_s_isn_t_replaced() {
        let how = how(None);
        assert_ne!(how.kind, Kind::Here);
        assert!(how.why.is_some());
        let v = serde_json::to_value(How { kind: Kind::OutsideApp, why: Some("a".into()), command: None }).unwrap();
        assert_eq!(v, serde_json::json!({ "kind": "outsideApp", "why": "a" }));
    }
}

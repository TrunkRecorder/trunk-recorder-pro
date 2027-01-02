//! The folders calls are written to — the recordings folder, and the RAM
//! spool while it's on — each a [`Folder`]. Every file goes into one through
//! it ([`Folder::write`], [`Folder::move_in`]), and it's checked with a file
//! of its own ([`Folder::check`]) at startup and whenever its path (or the
//! folders in it calls go to: [`call_folders`]) changes; after that, the
//! calls' own files are the check (nothing is written to it just to see). Both say how writing to it goes, in one place: the first failure is logged with why and what to do about it, and
//! is an event; while it lasts, the files not written are counted (logged at
//! most once a minute); and the folder taking files again is said once. The
//! platform message's `folders` ([`Folders::report`]) has it for the
//! dashboard's light and the folder's field in Setup.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
pub use trunk_app::files::Problem;
use trunk_app::files::{self, Doing};

use crate::newest::{Newest, Turn};

/// Files not written, said at most this often while a folder fails.
const LOG_EVERY: Duration = Duration::from_secs(60);

/// Where drives are mounted: a folder right under one of these that isn't
/// there is a drive that isn't (and making it would put the calls on the
/// system disk instead).
const MOUNTS: &[&str] = &["/Volumes", "/media", "/run/media", "/mnt"];

/// The drive `dir` is on, when that's one of [`MOUNTS`]'s and it isn't
/// mounted ("/Volumes/Calls"; for /media and /run/media, a user's folder first).
fn unmounted_drive(dir: &Path) -> Option<PathBuf> {
    let parts: Vec<Component> = dir.components().collect();
    MOUNTS.iter().find_map(|m| {
        let base: Vec<Component> = Path::new(m).components().collect();
        if parts.len() <= base.len() || parts[..base.len()] != base[..] {
            return None;
        }
        // (/media/<user>/<drive>, /run/media/<user>/<drive>: either may be the mount.)
        let depth = if *m == "/media" || *m == "/run/media" { 2 } else { 1 };
        let drive: PathBuf = parts[..(base.len() + depth).min(parts.len())].iter().collect();
        (!drive.exists()).then_some(drive)
    })
}

/// The folders in the recordings folder every call goes to, each system's
/// and conventional system's ([`trunk_app::filename::fixed_folder`] of its
/// file name format): "" for the recordings folder itself. The check writes
/// in these, not in the recordings folder when no call does (#447: shares
/// mounted in a folder locked against writes, so that a share not mounted
/// can't fill the disk beneath).
pub fn call_folders(cfg: &trunk_app::config::Config) -> Vec<String> {
    let format = |o: &trunk_app::config::RecordingOverride| trunk_app::filename::fixed_folder(&cfg.recording.with(o).filename_format);
    let mut out: Vec<String> = cfg.systems.iter().map(|s| format(&s.recording)).chain(cfg.conventional.iter().map(|v| format(&v.recording))).collect();
    out.sort();
    out.dedup();
    out
}

/// Whether folder `dir` is there, made when it isn't and `make`; if not, why
/// (a drive not mounted is never made: the calls would go on the disk beneath).
fn present(dir: &Path, make: bool) -> Result<(), Problem> {
    if dir.as_os_str().is_empty() {
        return Err(Problem::new("No folder set", "the recordings folder is empty in the settings".into(), Some("Choose one in Setup → Recording".into())));
    }
    if !dir.is_dir() {
        if let Some(drive) = unmounted_drive(dir) {
            let detail = format!("{} isn't there, so neither is {}", drive.display(), dir.display());
            return Err(Problem::new("Drive not mounted", detail, Some("Connect (or mount) the drive: the next call after that is saved".into())));
        }
        if !make {
            let detail = format!("{} was there, and isn't now", dir.display());
            return Err(Problem::new("Folder is gone", detail, Some("Its drive was disconnected, or the folder deleted: reconnect or make it again, and the next call is saved".into())));
        }
        files::make_dir(dir)?;
    }
    Ok(())
}

/// Write a file of our own into `dir` (made first when `make`), make sure it
/// reached the disk, and delete it: whether files can be written there, and
/// if not, why.
pub fn probe(dir: &Path, make: bool) -> Result<(), Problem> {
    present(dir, make)?;
    let file = dir.join(format!(".trunk-pro-write-check-{}", files::unique()));
    let mut f = files::create(&file)?;
    let written = f.write_all(b"Trunk Recorder Pro checks it can write here. Safe to delete.\n").and_then(|_| f.sync_all());
    if let Err(e) = written {
        let _ = fs::remove_file(&file);
        return Err(Problem::of(Doing::Write, &file, &e));
    }
    // (Calls not kept are deleted once the plugins are done: that has to work too.)
    files::remove_file(&file)
}

/// A folder failing: since when (Unix s), why, the files not written since,
/// and those not yet logged.
struct Failing {
    problem: Problem,
    since: f64,
    lost: u64,
    unlogged: u64,
    logged: Instant,
}

#[derive(Default)]
struct State {
    /// Where it is (empty: none, as the spool when it's off).
    path: PathBuf,
    /// The folders in it calls go to ([`call_folders`]), checked in its stead
    /// (none: itself).
    within: Vec<String>,
    /// Checked with [`probe`] at this path (none: not yet).
    checked: Option<Instant>,
    /// It was there (or made) at this path: should it go, it isn't made again.
    seen: bool,
    /// A check is running (on a thread of its own: a network share can hang).
    checking: bool,
    failing: Option<Failing>,
}

/// A folder the app writes calls to ([`Folders`]): every write into it goes
/// through here, and how they go is kept, said and reported.
pub struct Folder {
    /// The platform message's name for it ("recordings", "spool").
    pub name: &'static str,
    /// What the log calls it ("recordings folder").
    what: &'static str,
    /// Checked and reported with no path too (the recordings folder: calls
    /// need one); else a folder with none is off (the spool).
    needed: bool,
    state: Mutex<State>,
    /// A new one for each place it's put (its path, the folders in it): what a check finds of the
    /// place before isn't said of this one. (Changed with `state` locked.)
    place: Newest,
}

impl Folder {
    fn new(name: &'static str, what: &'static str, needed: bool) -> Folder {
        Folder { name, what, needed, state: Default::default(), place: Default::default() }
    }

    pub fn path(&self) -> PathBuf {
        self.state.lock().unwrap().path.clone()
    }

    /// It's at `path` now (empty: none), not yet checked there; true when
    /// that's new. (What failed at the old place doesn't follow it.)
    pub fn set_path(&self, path: &Path) -> bool {
        let mut s = self.state.lock().unwrap();
        if s.path == path {
            return false;
        }
        *s = State { path: path.to_path_buf(), within: std::mem::take(&mut s.within), ..Default::default() };
        self.place.begin();
        true
    }

    /// Calls go to these folders in it now ([`call_folders`]), not yet
    /// checked; true when that's new.
    pub fn set_within(&self, within: Vec<String>) -> bool {
        let mut s = self.state.lock().unwrap();
        if s.within == within {
            return false;
        }
        (s.within, s.checked, s.checking) = (within, None, false);
        self.place.begin();
        true
    }

    /// It's at `path` now, calls going to `within` in it: a new place
    /// checked at once, in the background ([`Folder::check_new`]).
    pub fn follow(self: &Arc<Self>, path: &Path, within: Vec<String>) {
        if self.set_path(path) | self.set_within(within) {
            self.check_new();
        }
    }

    /// Check it now: there (made when it hasn't been at this path), and a
    /// file written ([`probe`]) in each folder calls go to. Gives what was found.
    pub fn check(&self) -> Result<(), Problem> {
        let (path, seen, within, place) = {
            let s = self.state.lock().unwrap();
            (s.path.clone(), s.seen, s.within.clone(), self.place.now())
        };
        if path.as_os_str().is_empty() && !self.needed {
            return Ok(());
        }
        let dirs: Vec<PathBuf> = if within.is_empty() { vec![path.clone()] } else { within.iter().map(|w| if w.is_empty() { path.clone() } else { path.join(w) }).collect() };
        // (Its folders are made as a call's would be.)
        let r = present(&path, !seen).and_then(|_| dirs.iter().try_for_each(|d| probe(d, true)));
        self.checked(&place, &r);
        r
    }

    /// A check of `place` found `r`: said, if that's where it still is.
    fn checked(&self, place: &Turn, r: &Result<(), Problem>) {
        let mut s = self.state.lock().unwrap();
        if place.is_newest() {
            s.checked = Some(Instant::now());
            self.note_in(&mut s, r, false);
        }
    }

    /// Checked on a thread of its own (a network share can hang), when it
    /// hasn't been at this path; one check of a place at a time. (One of the place before may still
    /// be going on, hung: this doesn't wait for it.)
    fn check_new(self: &Arc<Self>) {
        let place = {
            let mut s = self.state.lock().unwrap();
            let due = (self.needed || !s.path.as_os_str().is_empty()) && s.checked.is_none();
            if !due || s.checking {
                return;
            }
            s.checking = true;
            self.place.now()
        };
        let me = self.clone();
        let started = std::thread::Builder::new().name(format!("check-{}", self.name)).spawn(move || {
            let _ = me.check();
            let mut s = me.state.lock().unwrap();
            if place.is_newest() {
                s.checking = false;
            }
        });
        if started.is_err() {
            self.state.lock().unwrap().checking = false;
        }
    }

    /// Write `bytes` to `file` (in this folder; its own folders made as needed).
    pub fn write(&self, file: &Path, bytes: &[u8]) -> Result<(), Problem> {
        let r = self.make_parent(file).and_then(|_| files::write(file, bytes));
        self.note(&r, true);
        r
    }

    /// Add `bytes` to the end of `file` (in this folder; it and its own folders made as needed).
    pub fn append(&self, file: &Path, bytes: &[u8]) -> Result<(), Problem> {
        let r = self.make_parent(file).and_then(|_| files::append(file)).and_then(|mut f| f.write_all(bytes).map_err(|e| Problem::of(Doing::Write, file, &e)));
        self.note(&r, true);
        r
    }

    /// The folders `file` goes in, made, so something else can write it there
    /// (an encoder); said as a write is when they can't be.
    pub fn prepare(&self, file: &Path) -> Result<(), Problem> {
        let r = self.make_parent(file);
        if r.is_err() {
            self.note(&r, true);
        }
        r
    }

    /// Move `from` (elsewhere: the spool) to `to`, in this folder.
    pub fn move_in(&self, from: &Path, to: &Path) -> Result<(), Problem> {
        let r = self.make_parent(to).and_then(|_| crate::spool::move_file(from, to));
        self.note(&r, true);
        r
    }

    /// The folders of `file` made, beneath this folder — never the folder
    /// itself: one that went (a drive disconnected) isn't made again on
    /// the disk beneath, only said.
    fn make_parent(&self, file: &Path) -> Result<(), Problem> {
        let (root, seen) = {
            let s = self.state.lock().unwrap();
            (s.path.clone(), s.seen)
        };
        if !root.as_os_str().is_empty() && !root.is_dir() {
            present(&root, !seen)?;
        }
        match file.parent() {
            Some(d) => files::make_dir(d),
            None => Ok(()),
        }
    }

    /// How a write (`file`: of a call's file; else a check) went: the edges
    /// logged, the failures between counted (its row of [`Folders::report`],
    /// whence the computer's `unwritable` problem and its events).
    fn note(&self, r: &Result<(), Problem>, file: bool) {
        self.note_in(&mut self.state.lock().unwrap(), r, file);
    }

    fn note_in(&self, s: &mut State, r: &Result<(), Problem>, file: bool) {
        s.seen |= r.is_ok();
        let path = s.path.display().to_string();
        match (r, s.failing.as_mut()) {
            (Ok(()), None) => {}
            (Ok(()), Some(_)) => {
                let f = s.failing.take().unwrap();
                let lost = if f.lost > 0 { format!(" ({} not written meanwhile)", files(f.lost)) } else { String::new() };
                log::info!("The {} takes files again: {path}{lost}", self.what);
            }
            (Err(p), None) => {
                log::error!("Can't write to the {} {path}: {p}", self.what);
                let lost = file as u64;
                s.failing = Some(Failing { problem: p.clone(), since: crate::clock::unix_s(), lost, unlogged: 0, logged: Instant::now() });
            }
            (Err(p), Some(f)) => {
                f.lost += file as u64;
                f.unlogged += file as u64;
                // (Another reason now: its own line at once.)
                if f.problem.why != p.why || (f.unlogged > 0 && f.logged.elapsed() >= LOG_EVERY) {
                    log::error!("Can't write to the {} {path}: {p} ({} not written since {})", self.what, files(f.lost), since(f.since));
                    (f.unlogged, f.logged, f.problem) = (0, Instant::now(), p.clone());
                }
            }
        }
    }

    /// Its row of the platform message's `folders` (none: it has no path).
    fn report(&self) -> Option<Value> {
        let s = self.state.lock().unwrap();
        if s.path.as_os_str().is_empty() && !self.needed {
            return None;
        }
        // (Known once checked, or written to.)
        let known = s.checked.is_some() || s.seen;
        let mut v = json!({ "name": self.name, "path": s.path.display().to_string(), "ok": if known { json!(true) } else { Value::Null } });
        if let Some(f) = &s.failing {
            v["ok"] = json!(false);
            v["why"] = json!(f.problem.why);
            v["detail"] = json!(f.problem.detail);
            v["fix"] = json!(f.problem.fix);
            v["since"] = json!(f.since.round());
            v["lost"] = json!(f.lost);
        }
        Some(v)
    }
}

fn files(n: u64) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

fn since(t: f64) -> String {
    chrono::DateTime::from_timestamp(t as i64, 0).map_or_else(String::new, |d| d.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
}

/// The folders calls are written to.
pub struct Folders {
    pub recordings: Arc<Folder>,
    /// The RAM spool's, while it's on.
    pub spool: Arc<Folder>,
}

impl Default for Folders {
    fn default() -> Self {
        Folders { recordings: Arc::new(Folder::new("recordings", "recordings folder", true)), spool: Arc::new(Folder::new("spool", "RAM spool", false)) }
    }
}

impl Folders {
    /// The recordings folder where the config has it now, and the folders
    /// in it calls go to (checked, should either be new): at startup, and
    /// each tick of the monitor.
    pub fn follow(&self, cfg: &trunk_app::config::Config) {
        self.recordings.follow(Path::new(&cfg.recording.capture_dir), call_folders(cfg));
    }

    /// The platform message's `folders`: each `{name, path, ok}` (ok: null
    /// while not yet checked), and while one fails, `why`, `detail`, `fix`,
    /// `since` (Unix s) and `lost` (files not written since).
    pub fn report(&self) -> Value {
        Value::Array([&self.recordings, &self.spool].iter().filter_map(|f| f.report()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trunk-pro-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    /// A folder that isn't there is made at the first check, and nothing of the check is left in it.
    #[test]
    fn a_new_folder_is_made_and_checked() {
        let d = dir("new").join("calls");
        let f = Folders::default();
        assert!(f.recordings.set_path(&d));
        f.recordings.check().unwrap();
        assert!(d.is_dir());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0, "the check's file is deleted");
        assert_eq!(f.report()[0]["ok"], true);
        assert!(!f.recordings.set_path(&d), "the same path: nothing new");
        let _ = fs::remove_dir_all(d.parent().unwrap());
    }

    /// The folder changed while the one before was still being checked (a network share can hang for
    /// minutes): the new one is checked all the same, and so are other folders in it.
    #[test]
    fn a_folder_changed_during_a_check_is_checked() {
        let root = dir("changed");
        fs::create_dir_all(root.join("b")).unwrap();
        fs::write(root.join("b/blocked"), b"in the way").unwrap();
        let f = Folders::default();
        let becomes = |ok: bool| {
            let t0 = Instant::now();
            while f.report()[0]["ok"] != ok && t0.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(f.report()[0]["ok"], ok, "{}", f.report());
        };
        f.recordings.set_path(&root.join("a"));
        f.recordings.state.lock().unwrap().checking = true;
        f.recordings.follow(&root.join("b"), vec![]);
        becomes(true);
        f.recordings.state.lock().unwrap().checking = true;
        f.recordings.follow(&root.join("b"), vec!["blocked".into()]);
        becomes(false);
        // What a check of the place before finds, late, isn't said of this one.
        let late = f.recordings.place.now();
        f.recordings.follow(&root.join("b"), vec![]);
        becomes(true);
        f.recordings.checked(&late, &Err(Problem::new("Folder is gone", String::new(), None)));
        assert_eq!(f.report()[0]["ok"], true);
        let _ = fs::remove_dir_all(&root);
    }

    /// A file where the folder should be: said (logged, the report), its writes
    /// counted, and the folder taking files again said.
    #[test]
    fn failing_and_back_are_said_once_and_the_files_between_counted() {
        let root = dir("blocked");
        fs::create_dir_all(&root).unwrap();
        let d = root.join("calls");
        fs::write(&d, b"in the way").unwrap();
        let f = Folders::default();
        f.recordings.set_path(&d);
        assert!(f.recordings.check().is_err());
        let r = f.report();
        assert_eq!((r[0]["ok"].as_bool(), r[0]["why"].as_str()), (Some(false), Some("Not a folder")));
        for _ in 0..3 {
            assert!(f.recordings.write(&d.join("2026/11/22/1-2.wav"), b"RIFF").is_err());
        }
        assert_eq!(f.report()[0]["lost"], 3);
        fs::remove_file(&d).unwrap();
        fs::create_dir(&d).unwrap();
        f.recordings.write(&d.join("2026/11/22/1-3.wav"), b"RIFF").unwrap();
        assert_eq!(f.report()[0]["ok"], true);
        let _ = fs::remove_dir_all(&root);
    }

    /// #447: calls go to shares mounted in a folder that's locked against
    /// writes. The check writes where the calls go, not in the folder itself;
    /// and a folder calls go to that can't be written to is said.
    #[cfg(unix)]
    #[test]
    fn the_check_writes_where_calls_go() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // (root writes anywhere)
        }
        let d = dir("within");
        fs::create_dir_all(d.join("p25")).unwrap();
        fs::create_dir_all(d.join("dmr")).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        let f = Folders::default();
        f.recordings.set_path(&d);
        f.recordings.set_within(vec!["dmr".into(), "p25".into()]);
        let ok = f.recordings.check();
        assert!(f.recordings.write(&d.join("p25/2026/12/22/1-2.wav"), b"RIFF").is_ok(), "a call's folders made in its share");
        f.recordings.set_within(vec!["".into(), "p25".into()]);
        let root = f.recordings.check();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(d.join("dmr"), fs::Permissions::from_mode(0o555)).unwrap();
        f.recordings.set_within(vec!["dmr".into(), "p25".into()]);
        let dmr = f.recordings.check();
        fs::set_permissions(d.join("dmr"), fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&d);
        ok.unwrap();
        assert_eq!(root.unwrap_err().why, "Permission denied", "a system writing in the folder itself needs it");
        let e = dmr.unwrap_err();
        assert!(e.detail.contains("dmr"), "{}", e.detail);
    }

    /// The folders calls go to, by the systems' formats: "" for the recordings folder itself.
    #[test]
    fn call_folders_are_each_formats_fixed_folder() {
        let cfg: trunk_app::config::Config = serde_json::from_value(json!({
            "recording": { "captureDir": "/mnt/audio", "filenameFormat": "p25/{short_name}/{time:%F}/{talkgroup}" },
            "systems": [
                { "shortName": "a", "type": "p25", "controlChannels": [851e6] },
                { "shortName": "b", "type": "p25", "controlChannels": [852e6] },
                { "shortName": "c", "type": "dmr", "controlChannels": [853e6], "recording": { "filenameFormat": "dmr/{talkgroup}" } },
            ],
            "conventional": [{ "shortName": "d", "type": "conventional", "channels": [{ "frequency": 154e6 }], "recording": { "filenameFormat": "" } }],
        }))
        .unwrap();
        assert_eq!(call_folders(&cfg), ["", "dmr", "p25"]);
    }

    /// A folder that went while the app ran isn't made again (it would be on
    /// the disk beneath a drive that's gone): its writes say so instead.
    #[test]
    fn a_folder_that_went_is_not_made_again() {
        let d = dir("went");
        let f = Folders::default();
        f.recordings.set_path(&d);
        f.recordings.check().unwrap();
        fs::remove_dir_all(&d).unwrap();
        let e = f.recordings.write(&d.join("a/b.json"), b"{}").unwrap_err();
        assert_eq!(e.why, "Folder is gone");
        assert!(!d.exists());
        assert_eq!(f.recordings.check().unwrap_err().why, "Folder is gone");
        assert!(!d.exists());
    }

    /// A folder on a drive that isn't mounted is said to be that, and not made.
    #[test]
    fn a_drive_not_mounted_is_said_and_not_made() {
        assert_eq!(unmounted_drive(Path::new("/Volumes/NoSuchDrive-trp/calls")), Some(PathBuf::from("/Volumes/NoSuchDrive-trp")));
        assert_eq!(unmounted_drive(Path::new("/media/luke/usb/calls")).is_some(), !Path::new("/media/luke/usb").exists());
        assert_eq!(unmounted_drive(Path::new("/home/luke/calls")), None);
        assert_eq!(unmounted_drive(Path::new("/mnt")), None, "the mounts' own folder is no drive");
        let e = probe(Path::new("/Volumes/NoSuchDrive-trp/calls"), true).unwrap_err();
        assert_eq!(e.why, "Drive not mounted");
    }

    /// A folder this account can't write to: said so, with who owns it.
    #[cfg(unix)]
    #[test]
    fn permission_denied_says_who_owns_it() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // (root writes anywhere)
        }
        let d = dir("denied");
        fs::create_dir_all(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        let e = probe(&d, true).unwrap_err();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(e.why, "Permission denied");
        assert!(e.detail.contains("555") && e.detail.contains("the app runs as"), "{}", e.detail);
        assert!(e.fix.as_deref().is_some_and(|f| f.contains("chmod u+w")), "its own: made writable, not given away");
        let _ = fs::remove_dir_all(&d);
    }

    /// The spool has no row while it's off; the recordings folder always has one.
    #[test]
    fn the_spool_is_reported_only_while_on() {
        let f = Folders::default();
        assert_eq!(f.report().as_array().unwrap().len(), 1);
        assert_eq!(f.report()[0]["ok"], Value::Null, "not checked yet");
        let d = dir("spool");
        f.spool.set_path(&d);
        assert_eq!(f.report()[1]["name"], "spool");
        f.spool.set_path(Path::new(""));
        assert_eq!(f.report().as_array().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&d);
    }
}

//! Writing files, and why it didn't work. Every file the app writes, and
//! every folder it makes, moves or deletes, goes through one of these: a
//! failure comes back as a [`Problem`], which says in words what happened,
//! to which path, and what to do about it — whose folder it is and who the
//! app runs as, macOS's privacy protection, a read-only or full disk — not
//! the bare "Permission denied (os error 13)".

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Why a file or folder couldn't be written: `why`, in a few words;
/// `detail`, what was being done and what the system said; `fix`, what to
/// do, when known.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub why: String,
    pub detail: String,
    pub fix: Option<String>,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}: {}", self.why, self.detail)?;
        if let Some(fix) = &self.fix {
            write!(f, ". {fix}")?;
        }
        Ok(())
    }
}

impl From<Problem> for String {
    fn from(p: Problem) -> String {
        p.to_string()
    }
}

/// What was being done when it failed.
#[derive(Clone, Copy, Debug)]
pub enum Doing {
    Make,
    Write,
    Delete,
    Move,
}

impl Doing {
    fn verb(self) -> &'static str {
        match self {
            Doing::Make => "making",
            Doing::Write => "writing",
            Doing::Delete => "deleting",
            Doing::Move => "moving a file to",
        }
    }
}

impl Problem {
    pub fn new(why: &str, detail: String, fix: Option<String>) -> Problem {
        Problem { why: why.into(), detail, fix }
    }

    /// `e`, from `doing` `path`, in words: the kinds of failure told apart,
    /// each with what to do about it.
    pub fn of(doing: Doing, path: &Path, e: &std::io::Error) -> Problem {
        let detail = format!("{} {}: {e}", doing.verb(), path.display());
        // (macOS's privacy protection: "Operation not permitted", not "Permission denied".)
        #[cfg(target_os = "macos")]
        if e.raw_os_error() == Some(libc::EPERM) {
            let fix = "Allow trunk-pro in System Settings → Privacy & Security → Files and Folders (or Full Disk Access), or choose a folder outside Documents, Desktop and Downloads";
            return Problem::new("Blocked by macOS privacy", detail, Some(fix.into()));
        }
        // (Linux: not who owns it, but a lock on the folder, a network share's mapping, an ACL or a security policy.)
        #[cfg(all(unix, not(target_os = "macos")))]
        if e.raw_os_error() == Some(libc::EPERM) {
            let at = nearest_dir(path).map_or_else(|| path.display().to_string(), |(at, _)| at.display().to_string());
            let fix = format!("Owning it isn't enough here: the folder is locked (immutable: see lsattr -d \"{at}\"), or a network share, ACL or security policy (SELinux, AppArmor) refuses this account. Lift that, or choose another folder");
            return Problem::new("Operation not permitted", detail, Some(fix));
        }
        match e.kind() {
            ErrorKind::PermissionDenied => {
                let (owner, fix) = owner_of(path);
                Problem::new("Permission denied", format!("{detail}{owner}"), fix)
            }
            ErrorKind::ReadOnlyFilesystem => Problem::new("Disk is read-only", detail, Some("It's mounted read-only (a Docker volume with :ro?), or the system made it so after errors (a failing SD card or drive)".into())),
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Problem::new("Disk is full", detail, Some("Free some room, or choose a folder on another disk".into())),
            ErrorKind::NotADirectory | ErrorKind::AlreadyExists => Problem::new("Not a folder", detail, Some("Something in its path is a file: choose another folder".into())),
            ErrorKind::NotFound => Problem::new("Folder is gone", detail, Some("Its drive was disconnected, or the folder was deleted".into())),
            _ => Problem::new("Can't write", detail, None),
        }
    }
}

/// Who owns the nearest folder of `path` there is, and who the app runs as
/// (", owned by root (755); the app runs as luke"), and what to do.
#[cfg(unix)]
fn owner_of(path: &Path) -> (String, Option<String>) {
    use std::os::unix::fs::MetadataExt;
    let Some((at, m)) = nearest_dir(path) else {
        return (String::new(), None);
    };
    let uid = unsafe { libc::geteuid() };
    let (me, owner, mode) = (user_name(uid), user_name(m.uid()), m.mode() & 0o777);
    let said = format!(" — {} is owned by {owner} ({mode:o}); the app runs as {me}", at.display());
    let fix = if m.uid() == uid {
        format!("Let its owner write to it (chmod u+w \"{}\"), or choose another folder", at.display())
    } else if mounts_in(at, m.dev()) {
        // (-R would walk into the drives and shares mounted in it, and change every file on them.)
        format!("Give {me} the folder itself (sudo chown {me} \"{}\", not -R: drives or shares are mounted in it), or choose one {me} can write to", at.display())
    } else {
        format!("Give {me} the folder (sudo chown -R {me} \"{}\"), or choose one {me} can write to", at.display())
    };
    (said, Some(fix))
}

/// The nearest folder of `path` there is (itself, when it is one), and what it is.
#[cfg(unix)]
fn nearest_dir(path: &Path) -> Option<(&Path, fs::Metadata)> {
    path.ancestors().find_map(|a| fs::metadata(a).ok().filter(|m| m.is_dir()).map(|m| (a, m)))
}

/// Whether another file system (a drive, a network share) is mounted in
/// folder `dir`, on device `dev`: one of its folders is on another device.
#[cfg(unix)]
fn mounts_in(dir: &Path, dev: u64) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    // (A mount is a folder: no need to look at every file of a big folder.)
    entries.flatten().take(1000).any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && fs::metadata(e.path()).is_ok_and(|m| m.dev() != dev))
}

/// Windows: what to do (a folder under Program Files needs administrator
/// rights, and the config is often left there by an installer).
#[cfg(not(unix))]
fn owner_of(path: &Path) -> (String, Option<String>) {
    let program_files = path.components().any(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase().starts_with("program files"));
    let fix = if program_files {
        "Folders under Program Files can't be written without administrator rights: keep the config and recordings in a folder of your own (start Trunk Recorder Pro with --config there)"
    } else {
        "Choose a folder this account can write to, or give it write access to this one"
    };
    (String::new(), Some(fix.into()))
}

#[cfg(unix)]
fn user_name(uid: u32) -> String {
    let mut buf = vec![0u8; 1024];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out = std::ptr::null_mut();
    let found = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr().cast(), buf.len(), &mut out) } == 0 && !out.is_null();
    if found {
        unsafe { std::ffi::CStr::from_ptr(pw.pw_name) }.to_string_lossy().into_owned()
    } else {
        format!("uid {uid}")
    }
}

/// Make folder `dir`, and those it's in.
pub fn make_dir(dir: &Path) -> Result<(), Problem> {
    fs::create_dir_all(dir).map_err(|e| Problem::of(Doing::Make, dir, &e))
}

/// Make the folder `file` goes in.
pub fn make_parent(file: &Path) -> Result<(), Problem> {
    match file.parent() {
        Some(d) if !d.as_os_str().is_empty() => make_dir(d),
        _ => Ok(()),
    }
}

/// Write `data` to `path`.
pub fn write(path: &Path, data: impl AsRef<[u8]>) -> Result<(), Problem> {
    fs::write(path, data).map_err(|e| Problem::of(Doing::Write, path, &e))
}

/// A name part no other file being made (by this process or another) has: two making one thing at once
/// mustn't share a temporary file or folder.
pub fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Write `data` to `path` so that a crash or power cut leaves the old file
/// or the new one, never part of either: into a temporary file beside it
/// (its own: another may be writing `path` too), flushed to disk, then renamed over it.
pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> Result<(), Problem> {
    replace(path, written(data.as_ref(), |tmp| File::create(tmp)))
}

/// [`write_atomic`], readable by this user only (a secret: a key, sessions).
pub fn write_private(path: &Path, data: impl AsRef<[u8]>) -> Result<(), Problem> {
    replace(path, written(data.as_ref(), private))
}

/// Make `to` a second name for file `from` (a hard link), or a copy where the disk can't do that. What `to` was is
/// replaced, never written into: it may itself be a name of `from`, or of a file kept elsewhere.
pub fn link(from: &Path, to: &Path) -> Result<(), Problem> {
    replace(to, |tmp| fs::hard_link(from, tmp).or_else(|_| fs::copy(from, tmp).map(|_| ())))
}

/// A new file holding `data`, on disk.
fn written(data: &[u8], create: impl Fn(&Path) -> std::io::Result<File>) -> impl Fn(&Path) -> std::io::Result<()> {
    move |tmp| {
        let mut f = create(tmp)?;
        f.write_all(data)?;
        f.sync_all()
    }
}

/// `path` becomes the file `make` makes, all at once: made beside it, then renamed over it.
fn replace(path: &Path, make: impl Fn(&Path) -> std::io::Result<()>) -> Result<(), Problem> {
    let name = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", unique()));
    let done = make(&tmp).map_err(|e| Problem::of(Doing::Write, &tmp, &e)).and_then(|()| rename(&tmp, path));
    // (Renaming one name of a file over another of its names does nothing, and leaves both.)
    let _ = fs::remove_file(&tmp);
    done
}

fn private(path: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// A new (or emptied) file at `path`, to write as it goes.
pub fn create(path: &Path) -> Result<File, Problem> {
    File::create(path).map_err(|e| Problem::of(Doing::Write, path, &e))
}

/// The file at `path` to add to (made when it isn't there).
pub fn append(path: &Path) -> Result<File, Problem> {
    OpenOptions::new().create(true).append(true).open(path).map_err(|e| Problem::of(Doing::Write, path, &e))
}

/// Rename `from` to `to` (on one disk).
pub fn rename(from: &Path, to: &Path) -> Result<(), Problem> {
    fs::rename(from, to).map_err(|e| Problem::of(Doing::Move, to, &e))
}

/// Copy `from` to `to`.
pub fn copy(from: &Path, to: &Path) -> Result<u64, Problem> {
    fs::copy(from, to).map_err(|e| Problem::of(Doing::Write, to, &e))
}

/// Delete file `path` (it not being there is fine).
pub fn remove_file(path: &Path) -> Result<(), Problem> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(Problem::of(Doing::Delete, path, &e)),
        _ => Ok(()),
    }
}

/// Delete folder `dir` and all in it (it not being there is fine).
pub fn remove_dir_all(dir: &Path) -> Result<(), Problem> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(Problem::of(Doing::Delete, dir, &e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("trunk-app-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    /// #447: a folder with drives or shares mounted in it isn't given away with -R
    /// (`/` has /dev on a device of its own, on Linux and macOS alike).
    #[cfg(unix)]
    #[test]
    fn mounts_in_a_folder_are_seen() {
        use std::os::unix::fs::MetadataExt;
        let root = Path::new("/");
        assert!(mounts_in(root, fs::metadata(root).unwrap().dev()));
        let d = dir("mounts");
        make_dir(&d.join("a/b")).unwrap();
        assert!(!mounts_in(&d, fs::metadata(&d).unwrap().dev()));
        let _ = fs::remove_dir_all(&d);
    }

    /// #447: Linux's EPERM (an immutable folder, a share's mapping) isn't said to be about who owns it.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn operation_not_permitted_is_not_an_owner_problem() {
        let e = std::io::Error::from_raw_os_error(libc::EPERM);
        let p = Problem::of(Doing::Write, Path::new("/mnt/audio/.check"), &e);
        assert_eq!(p.why, "Operation not permitted");
        let fix = p.fix.unwrap();
        assert!(fix.contains("immutable") && !fix.contains("chown"), "{fix}");
    }

    #[test]
    fn writes_go_in_and_atomic_ones_leave_nothing_behind() {
        let d = dir("write");
        make_dir(&d.join("a/b")).unwrap();
        write_atomic(&d.join("a/b/c.json"), "{}").unwrap();
        write_private(&d.join("a/key"), "secret").unwrap();
        assert_eq!(fs::read_to_string(d.join("a/b/c.json")).unwrap(), "{}");
        assert_eq!(fs::read_dir(d.join("a/b")).unwrap().count(), 1, "no temporary file left");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(d.join("a/key")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        remove_file(&d.join("not-there")).unwrap();
        remove_dir_all(&d).unwrap();
        remove_dir_all(&d).unwrap();
    }

    /// Two writing one file at once: each write works, and the file is always one of them, whole.
    #[test]
    fn atomic_writes_of_one_file_at_once_keep_apart() {
        let d = dir("at-once");
        make_dir(&d).unwrap();
        for write in [|p: &Path, b: Vec<u8>| write_atomic(p, b), |p: &Path, b: Vec<u8>| write_private(p, b)] {
            let file = d.join("state.json");
            std::thread::scope(|s| {
                for by in [b'a', b'b', b'c'] {
                    let file = &file;
                    s.spawn(move || {
                        for _ in 0..20 {
                            write(file, vec![by; 50_000]).unwrap();
                            let got = fs::read(file).unwrap();
                            assert!(got.len() == 50_000 && got.iter().all(|x| *x == got[0]), "part of one");
                        }
                    });
                }
            });
        }
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "no temporary file left");
        remove_dir_all(&d).unwrap();
    }

    /// A second name for a file, over whatever has that name, itself included: the file is never emptied,
    /// nor is one kept elsewhere that the name was of.
    #[test]
    fn a_link_replaces_the_name_and_never_writes_into_its_file() {
        let d = dir("link");
        make_dir(&d).unwrap();
        let (kept, other, name) = (d.join("kept"), d.join("other"), d.join("name"));
        write(&kept, "samples").unwrap();
        write(&other, "another's").unwrap();
        fs::hard_link(&other, &name).unwrap();
        for _ in 0..2 {
            link(&kept, &name).unwrap();
            assert_eq!([&kept, &name, &other].map(|p| fs::read_to_string(p).unwrap()), ["samples", "samples", "another's"]);
        }
        assert!(link(&d.join("not-there"), &name).is_err());
        assert_eq!(fs::read_to_string(&name).unwrap(), "samples");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 3, "no temporary file left");
        remove_dir_all(&d).unwrap();
    }

    /// Without permission, the folder is named with whose it is, who the
    /// app runs as and what to do — not the bare OS error.
    #[cfg(unix)]
    #[test]
    fn permission_denied_says_whose_folder_and_what_to_do() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("denied");
        make_dir(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        let r = write_atomic(&d.join("config.json"), "{}");
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&d);
        let Err(p) = r else { return }; // root writes anywhere
        assert_eq!(p.why, "Permission denied");
        assert!(p.detail.contains(&d.display().to_string()) && p.detail.contains("the app runs as"), "{p}");
        assert!(p.fix.as_deref().is_some_and(|f| f.contains("chmod u+w")), "{p}");
    }

    #[test]
    fn a_file_in_the_way_is_not_a_folder() {
        let d = dir("in-the-way");
        make_dir(&d).unwrap();
        write(&d.join("f"), "x").unwrap();
        let p = make_dir(&d.join("f/sub")).unwrap_err();
        let _ = fs::remove_dir_all(&d);
        assert_eq!(p.why, "Not a folder", "{p}");
    }
}

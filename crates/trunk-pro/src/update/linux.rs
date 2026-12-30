//! Linux: the program is one file. `install.sh` puts it in `<PREFIX>/bin` (/usr/local/bin), which is root's, so there
//! `sudo trunk-pro update` replaces it ([`super::by_root`]); unpacked in a folder of the recorder's user's, the recorder does.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::install::{Cannot, Install, Kind};
use super::{by_root, given, Platform, Restart};

pub struct Linux;

/// Where a system keeps what its package manager installs: not for anything else to change.
const SYSTEMS: [&str; 9] = ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/nix", "/gnu", "/snap", "/app"];
/// How long `install.sh` may take: a slow card, 70 MB written.
const INSTALLING: Duration = Duration::from_secs(5 * 60);

impl Platform for Linux {
    fn cannot(&self, program: &Path) -> Option<Cannot> {
        let systems = SYSTEMS.iter().any(|s| program.starts_with(s)) && !program.starts_with("/usr/local");
        systems.then(|| Cannot { kind: Kind::Unsupported, why: format!("It's in {}, which is the system's package manager's to change: update it with that, or as you installed it.", program.parent().unwrap_or(program).display()) })
    }

    /// (Root's folder: root can. Another user's isn't one to write in as root.)
    fn by_hand(&self, install: &Install) -> Option<String> {
        let roots = std::fs::metadata(install.folder()).is_ok_and(|m| given::is_root(m.uid()));
        roots.then(|| format!("sudo {} update", quoted(&install.program.to_string_lossy())))
    }

    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}-linux-{}.tar.gz", std::env::consts::ARCH)
    }

    /// (What it was given by `setcap` is kept by root alone, which may give it.)
    fn loses(&self, install: &Install) -> Option<String> {
        (!given::root() && beside::of(&install.program, beside::CAPABILITIES).is_some()).then(|| {
            let program = quoted(&install.program.to_string_lossy());
            format!("This program was given capabilities (with setcap, to read the radios at real-time priority). The new one won't have them until you give them again and restart it: sudo setcap cap_sys_nice+ep {program}")
        })
    }

    /// Where nothing may be run, the trial would only say "Permission denied".
    fn check(&self, new: &Path, _version: &str, _install: &Install) -> Result<(), String> {
        match beside::may_run(new) {
            true => Ok(()),
            false => Err(format!("Programs can't be run from {}: its disk is mounted noexec.", new.display())),
        }
    }

    /// Root, where `install.sh` puts it: the new package's own does, so that the udev rule and the menu entry are the new
    /// version's too. Else the program alone. What the system keeps beside its file stays with it.
    fn replace(&self, install: &Install, new: &Path, old: &Path) -> Result<(), String> {
        let (program, kept) = (self.program_in(new), self.program_in(old));
        let Some(prefix) = prefix(&install.program).filter(|_| given::root() && new.join(INSTALL).is_file()) else {
            beside::take_on(&install.program, &program)?;
            return super::platform::replace(install, &program, &kept);
        };
        super::platform::keep(install, &kept)?;
        let ran = crate::child::run(Command::new("/bin/sh").arg(new.join(INSTALL)).env("PREFIX", prefix), INSTALLING);
        let done = match ran {
            Ok(r) if r.status.is_some_and(|s| s.success()) => beside::take_on(&kept, &install.program),
            Ok(r) => Err(format!("its {INSTALL} {}: {}", r.status.map_or_else(|| format!("didn't finish in {} s", INSTALLING.as_secs()), |s| format!("failed ({s})")), r.err.trim())),
            Err(e) => Err(format!("its {INSTALL} couldn't be run ({e})")),
        };
        done.map_err(|why| match trunk_app::files::rename(&kept, &install.program) {
            Ok(()) => why,
            Err(p) => format!("{why}. The version before it isn't back either ({p}): it's {}", kept.display()),
        })
    }

    /// Where root replaced it, root puts it back too; when its command has gone, nobody but root can.
    fn put_back(&self, install: &Install, old: &Path) -> Result<(), String> {
        if by_root::put_back() {
            return Ok(());
        }
        let kept = self.program_in(old);
        if !super::install::writable(install.folder()) {
            let (kept, program) = (quoted(&kept.to_string_lossy()), quoted(&install.program.to_string_lossy()));
            return Err(format!("the recorder can't write to {}, and the command that installed the update has ended. To put it back: sudo mv {kept} {program}", install.folder().display()));
        }
        Ok(trunk_app::files::rename(&kept, &install.program)?)
    }

    fn settled(&self) -> Result<(), String> {
        by_root::settled()
    }

    fn stopped(&self) {
        by_root::stopped()
    }

    fn restart(&self) -> Restart {
        Restart::InPlace
    }
}

/// What puts the package in place, in it.
const INSTALL: &str = "install.sh";

/// The `PREFIX` that `install.sh` put `program` in, if it's where that puts one.
fn prefix(program: &Path) -> Option<&Path> {
    let bin = program.parent()?;
    (program.file_name()? == "trunk-pro" && bin.file_name()? == "bin").then(|| bin.parent())?
}

/// `text` as one word of a shell's command.
fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if text.chars().all(plain) { text.into() } else { format!("'{}'", text.replace('\'', r"'\''")) }
}

/// What the system keeps with a file, beside what's in it, and of the disk it's on.
#[cfg(target_os = "linux")]
mod beside {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// What `setcap` gave a program.
    pub const CAPABILITIES: &CStr = c"security.capability";
    /// What SELinux goes by: a program in a folder of a user's that a system service runs was given one that lets it.
    const LABEL: &CStr = c"security.selinux";

    fn c(path: &Path) -> Option<CString> {
        CString::new(path.as_os_str().as_bytes()).ok()
    }

    /// `path`'s attribute `name`. None: it has none.
    pub fn of(path: &Path, name: &CStr) -> Option<Vec<u8>> {
        let (path, mut value) = (c(path)?, vec![0u8; 1024]);
        // SAFETY: 0-ended strings and a buffer that outlive the call, its length given.
        let n = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
        value.truncate(usize::try_from(n).ok()?);
        Some(value)
    }

    fn set(path: &Path, name: &CStr, value: &[u8]) -> std::io::Result<()> {
        let path = c(path).ok_or(std::io::ErrorKind::InvalidInput)?;
        // SAFETY: as above.
        match unsafe { libc::setxattr(path.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    }

    /// Give `to`, which takes `from`'s place, what `from` has. Err: SELinux would no longer let it be run as it was. (The
    /// capabilities are only root's to give: who goes on without is told before, [`super::Linux::loses`].)
    pub fn take_on(from: &Path, to: &Path) -> Result<(), String> {
        if let Some(label) = of(from, LABEL).filter(|l| of(to, LABEL).as_ref() != Some(l)) {
            set(to, LABEL, &label).map_err(|e| format!("SELinux doesn't let the new version have the label {} has ({e})", from.display()))?;
        }
        if let Some(caps) = of(from, CAPABILITIES) {
            if let Err(e) = set(to, CAPABILITIES, &caps) {
                super::super::say(log::Level::Info, &format!("The capabilities {} had aren't the new version's ({e})", from.display()));
            }
        }
        Ok(())
    }

    /// Whether programs can be run from the disk `path` is on.
    pub fn may_run(path: &Path) -> bool {
        // SAFETY: a plain structure, and a 0-ended string that outlives the call.
        c(path).is_none_or(|p| unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            libc::statvfs(p.as_ptr(), &mut s) != 0 || s.f_flag & libc::ST_NOEXEC == 0
        })
    }
}

/// (For the tests on a Mac.)
#[cfg(not(target_os = "linux"))]
mod beside {
    use std::path::Path;

    pub const CAPABILITIES: () = ();
    pub fn of(_: &Path, _: ()) -> Option<Vec<u8>> {
        None
    }
    pub fn take_on(_: &Path, _: &Path) -> Result<(), String> {
        Ok(())
    }
    pub fn may_run(_: &Path) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a package manager installed isn't replaced; /usr/local and a user's own folder are nobody else's.
    #[test]
    fn a_package_manager_s_program_is_left_to_it() {
        for p in ["/usr/bin/trunk-pro", "/nix/store/abc-trunk-pro/bin/trunk-pro", "/lib64/ld-linux-x86-64.so.2", "/snap/trunk-pro/1/trunk-pro"] {
            let c = Linux.cannot(Path::new(p)).unwrap();
            assert!(c.kind == Kind::Unsupported && c.why.contains("package manager") && c.why.contains(Path::new(p).parent().unwrap().to_str().unwrap()), "{c:?}");
        }
        for p in ["/usr/local/bin/trunk-pro", "/opt/trunk-pro/trunk-pro", "/home/me/trunk-pro/trunk-pro", "/root/trunk-pro"] {
            assert_eq!(Linux.cannot(Path::new(p)), None);
        }
    }

    #[test]
    fn where_install_sh_put_it_is_known() {
        assert_eq!(prefix(Path::new("/usr/local/bin/trunk-pro")), Some(Path::new("/usr/local")));
        assert_eq!(prefix(Path::new("/opt/trunk-pro/bin/trunk-pro")), Some(Path::new("/opt/trunk-pro")));
        for p in ["/opt/trunk-pro/trunk-pro", "/usr/local/bin/trunk-pro-beta", "/trunk-pro"] {
            assert_eq!(prefix(Path::new(p)), None);
        }
    }

    /// The command to copy, a word at a time whatever is in the path, and only where root is who can.
    #[test]
    fn the_command_for_root() {
        let dir = crate::db::TestDir::new("update-by-hand");
        let bin = dir.canonicalize().unwrap().join("it's here/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("trunk-pro"), "").unwrap();
        let install = Install::of(&bin.join("trunk-pro"), &[]).unwrap();
        // (Who runs the tests is root to them.)
        assert_eq!(Linux.by_hand(&install), Some(format!("sudo '{}' update", install.program.display().to_string().replace('\'', r"'\''"))));
        assert_eq!(quoted("/usr/local/bin/trunk-pro"), "/usr/local/bin/trunk-pro");
        assert_eq!(quoted("/a b/$x"), "'/a b/$x'");
        assert_eq!(Linux.asset("1.2.3"), format!("trunk-pro-1.2.3-linux-{}.tar.gz", std::env::consts::ARCH));
    }

    /// Replaced by a user's recorder: the new program, as runnable as the old, which is kept, and put back whole.
    #[test]
    fn the_program_is_replaced_and_put_back() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::db::TestDir::new("update-linux-replace");
        let program = dir.join("trunk-pro");
        std::fs::write(&program, "old").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o750)).unwrap();
        let install = Install::of(&program, &[]).unwrap();
        let (new, old) = (dir.join("u/new/trunk-pro-2"), dir.join("u/old"));
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("trunk-pro"), "new").unwrap();
        std::fs::write(new.join(INSTALL), "exit 1").unwrap();
        Linux.check(&new, "2.0.0", &install).unwrap();
        assert_eq!(Linux.loses(&install), None);
        Linux.replace(&install, &new, &old).unwrap();
        let is = |p: &Path| (std::fs::read_to_string(p).unwrap(), std::fs::metadata(p).unwrap().permissions().mode() & 0o777);
        assert_eq!((is(&program), is(&old.join("trunk-pro"))), (("new".into(), 0o750), ("old".into(), 0o750)));
        Linux.put_back(&install, &old).unwrap();
        assert_eq!(is(&program), ("old".into(), 0o750));
        // What can't be put in place leaves the old one there.
        std::fs::remove_dir_all(&new).unwrap();
        assert!(Linux.replace(&install, &new, &old).is_err());
        assert_eq!(is(&program).0, "old");
    }
}

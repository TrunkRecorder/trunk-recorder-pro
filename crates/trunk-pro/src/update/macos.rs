//! A Mac: the program is inside `Trunk Recorder Pro.app`, which the release's disk image holds. What's replaced is the whole
//! app, at the same path: what macOS lets it do (the local network, say) goes by its path and whose signature it has.
//!
//! - **Which copy**: by where the program's file is, so the app's own program run by launchd or in a terminal is the app too.
//!   By itself (the release's .tar.gz) it isn't, and an app macOS runs from a temporary copy is nowhere to replace.
//! - **Whose**: signed by the team that signed the app that's here, and notarized. An app without a team (signed ad hoc, as
//!   where a release is built without a Developer ID) has nothing to hold a new one to, so it isn't replaced.
//! - **The swap** ([`Exchange`]): the two apps change places in one step, where the disk can.
//! - **The restart**: opened as an app, the new one has to be opened by macOS and this one waits until it's well; run by
//!   launchd or in a terminal, it goes on in the same process, so what started it still has it.
//!
//! macOS's own tools do the work (hdiutil, ditto, codesign, spctl, PlistBuddy, open): every Mac has them, without Xcode.

use std::ffi::{c_int, CStr, CString, OsStr};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, SystemTime};

use trunk_app::config::MacIcon;
use trunk_app::files::{self, Doing, Problem};

use super::install::{writable, Cannot, Install, Kind};
use super::{crash, Platform, Restart};
use crate::child;
use crate::desktop::{self, BUNDLE_ID};

/// How long a tool may take that looks at an app or opens it (spctl asks Apple whether it's notarized).
const LOOKS: Duration = Duration::from_secs(120);
/// And one that reads all of a disk image, or copies an app.
const COPIES: Duration = Duration::from_secs(10 * 60);
const CODESIGN: &str = "/usr/bin/codesign";
const HDIUTIL: &str = "/usr/bin/hdiutil";

pub struct MacOs(pub Signed);

/// How an app has to be signed to take this one's place.
#[derive(Clone, Copy, PartialEq)]
pub enum Signed {
    /// By the team that signed this one, and notarized.
    SameTeam,
    /// Whole, by whomever: the apps the tests make are signed ad hoc.
    #[cfg(test)]
    Anyhow,
}

impl Platform for MacOs {
    fn cannot(&self, program: &Path) -> Option<Cannot> {
        let not = |kind, why: String| Some(Cannot { kind, why });
        let Some(app) = app_of(program) else {
            return not(Kind::OutsideApp, "This is the program by itself, not the Mac app, and an update replaces the app. Get the new version's trunk-pro-<version>-macos-universal.tar.gz and put its trunk-pro where this one is, or use the app instead.".into());
        };
        if program.components().any(|c| c.as_os_str() == "AppTranslocation") {
            return not(Kind::Translocated, "macOS is running the app from a temporary copy, as it does with one opened from where it was downloaded to. Quit it, drag Trunk Recorder Pro to Applications in Finder, and open it from there.".into());
        }
        // (Its folder is looked at for every platform. The app itself has to be ours too, to be moved out of that.)
        if app.parent().is_some_and(writable) && !writable(app) {
            return not(Kind::Folder, format!("The recorder can't write to {}: another user of this Mac put it there. That user can update it, or delete it so you can install the new version yourself.", app.display()));
        }
        if self.0 == Signed::SameTeam && team(app).is_err() {
            return not(Kind::Unofficial, "This copy of the app isn't signed with a Developer ID, so the recorder can't tell whether a new version is from the same makers: install the new one as you did this one.".into());
        }
        None
    }

    fn replaces(&self, program: &Path) -> PathBuf {
        app_of(program).unwrap_or(program).to_path_buf()
    }

    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}-macos.dmg")
    }

    /// The image's app, copied into `into` as it is (its signature, permissions and extended attributes with it).
    fn unpack(&self, data: &[u8], into: &Path) -> Result<PathBuf, String> {
        let (image, at) = (into.join("image.dmg"), into.join("image"));
        files::write(&image, data)?;
        files::make_dir(&at)?;
        let app = {
            let _mounted = Mounted::new(&image, &at)?;
            // (Beside it: the link to Applications, and how its window looks.)
            let from = app_in(&at).ok_or("The release's disk image doesn't have one app in it")?;
            let to = into.join(from.file_name().unwrap_or_default());
            tool("/usr/bin/ditto", &[&from, &to], COPIES).map_err(|e| format!("The app couldn't be copied from the release's disk image: {e}"))?;
            to
        };
        files::remove_file(&image)?;
        // (An error if it's mounted there still.)
        files::remove_dir_all(&at)?;
        keeps_to_itself(&app)?;
        Ok(into.to_path_buf())
    }

    fn program_in(&self, at: &Path) -> PathBuf {
        app_in(at).unwrap_or_else(|| at.join("Trunk Recorder Pro.app")).join("Contents/MacOS/trunk-pro")
    }

    fn check(&self, new: &Path, version: &str, install: &Install) -> Result<(), String> {
        let app = app_in(new).ok_or("The release's app isn't there")?;
        match self.0 {
            Signed::SameTeam => same_makers(&app, &install.replaces)?,
            #[cfg(test)]
            Signed::Anyhow => whole(&app)?,
        }
        let is = says(&app, "CFBundleShortVersionString")?;
        if is != version {
            return Err(format!("The release is {version}, but the app in it says it's {is}"));
        }
        // (Its program may well run all the same, but macOS wouldn't open the app again.)
        let (needs, has) = (says(&app, "LSMinimumSystemVersion").unwrap_or_default(), sysinfo::System::os_version().unwrap_or_default());
        if older(&has, &needs) {
            return Err(format!("{version} needs macOS {needs} or newer, and this Mac has {has}"));
        }
        Ok(())
    }

    fn replace(&self, install: &Install, new: &Path, old: &Path) -> Result<(), String> {
        let app = app_in(new).ok_or("The new app isn't there any more")?;
        let kept = old.join(install.replaces.file_name().unwrap_or_default());
        // (First to where the old one is to be kept, so that one step puts both where they belong.)
        files::make_dir(old)?;
        files::rename(&app, &kept)?;
        // (New as of now: by its time macOS sees that it isn't the app it knows at that path.)
        let _ = std::fs::File::open(&kept).and_then(|f| f.set_modified(SystemTime::now()));
        exchange(&kept, install, old)
    }

    fn put_back(&self, install: &Install, old: &Path) -> Result<(), String> {
        exchange(&app_in(old).ok_or("It isn't there any more")?, install, old)?;
        // (What's in `old` now is the one that didn't do: not to be put back, or run from there.)
        let _ = files::rename(old, &old.with_file_name("failed"));
        Ok(())
    }

    fn put_back_crashed(&self, install: &Install, old: &Path) -> Option<Box<dyn Fn() + Send + Sync>> {
        let e = Exchange::of(&app_in(old)?, &install.replaces, old)?;
        // (If it can't be, the program is tried as it is.)
        Some(Box::new(move || {
            let _ = e.make();
        }))
    }

    fn restart(&self) -> Restart {
        if desktop::in_app() { Restart::HandOver } else { Restart::InPlace }
    }

    /// Opened by macOS, as from Finder: an app of its own, not a part of this one that ends with it. A new one (`-n`), as
    /// this one still runs, and without coming to the front (`-g`).
    fn launch(&self, install: &Install, args: &[String]) -> Result<Option<Child>, String> {
        let app = app_of(&install.program).ok_or("Its program isn't in an app")?;
        let mut all: Vec<&dyn AsRef<OsStr>> = vec![&"-n", &"-g", &app, &"--args"];
        all.extend(args.iter().map(|a| a as &dyn AsRef<OsStr>));
        tool("/usr/bin/open", &all, LOOKS).map_err(|e| format!("macOS didn't open it: {e}"))?;
        // (The recorder's icon is the new one's now.)
        desktop::show(MacIcon::None);
        Ok(None)
    }
}

/// The app `program` is in, as the package has it: `<name>.app/Contents/MacOS/<program>`.
fn app_of(program: &Path) -> Option<&Path> {
    let (dir, app) = (program.parent()?, program.ancestors().nth(3)?);
    (dir.ends_with("Contents/MacOS") && is_app(app)).then_some(app)
}

fn is_app(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

/// The one app in folder `at` (a folder itself, not a link to one).
fn app_in(at: &Path) -> Option<PathBuf> {
    let mut apps = std::fs::read_dir(at).ok()?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).filter(|p| is_app(p));
    apps.next().filter(|_| apps.next().is_none())
}

/// Err: `app` has something in it that isn't its own: a link that leads out of it, or nowhere, or a device.
fn keeps_to_itself(app: &Path) -> Result<(), String> {
    let cant = |e: std::io::Error| format!("The release's app can't be read: {e}");
    let mut folders = vec![app.to_path_buf()];
    while let Some(dir) = folders.pop() {
        for e in std::fs::read_dir(&dir).map_err(cant)? {
            let e = e.map_err(cant)?;
            let (path, kind) = (e.path(), e.file_type().map_err(cant)?);
            let within = path.strip_prefix(app).unwrap_or(&path);
            if kind.is_dir() {
                folders.push(path);
            } else if !kind.is_file() && !(kind.is_symlink() && crate::paths::confined(app, within).is_some()) {
                return Err(format!("The release's app has a link out of it or a special file ({}), which isn't allowed", within.display()));
            }
        }
    }
    Ok(())
}

/// The release's disk image, mounted for reading at a folder of our own, where Finder doesn't show it. Let go of when dropped.
struct Mounted<'a>(&'a Path);

impl Mounted<'_> {
    fn new<'a>(image: &Path, at: &'a Path) -> Result<Mounted<'a>, String> {
        // (Ours before it is: an attach that's given up on may have got as far as to mount it.)
        let m = Mounted(at);
        tool(HDIUTIL, &[&"attach", &"-readonly", &"-nobrowse", &"-noautoopen", &"-mountpoint", &at, &image], COPIES).map_err(|e| format!("The release's disk image can't be opened: {e}"))?;
        Ok(m)
    }

    fn is(&self) -> bool {
        let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        dev(self.0) != self.0.parent().and_then(dev)
    }
}

impl Drop for Mounted<'_> {
    fn drop(&mut self) {
        // (Something may still be looking at it, Spotlight say: asked nicely first.)
        for force in [false, false, true] {
            if !self.is() {
                return;
            }
            let detach: &[&dyn AsRef<OsStr>] = if force { &[&"detach", &"-force", &self.0] } else { &[&"detach", &self.0] };
            if let Err(e) = tool(HDIUTIL, detach, LOOKS) {
                log::info!("Update: the release's disk image is still mounted: {e}");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// Err: `app` isn't whole and signed by the team that signed `ours`, or Apple hasn't notarized it.
fn same_makers(app: &Path, ours: &Path) -> Result<(), String> {
    let team = team(ours).map_err(|e| format!("This app's own signature doesn't say whose it is: {e}"))?;
    whole(app)?;
    // (An `anchor` of Apple's: anybody can write a team's name in a certificate they made.)
    let whose = format!("-R=anchor apple generic and identifier \"{BUNDLE_ID}\" and certificate leaf[subject.OU] = \"{team}\"");
    tool(CODESIGN, &[&"--verify", &whose, &app], LOOKS).map_err(|e| format!("The new app isn't signed by the makers of this one (team {team}): {e}"))?;
    let accepted = tool("/usr/sbin/spctl", &[&"--assess", &"--type", &"execute", &"-vv", &app], LOOKS);
    accepted.map(|_| ()).map_err(|e| format!("macOS doesn't accept the new app: {e}. (It asks Apple whether the app was notarized, so this Mac has to be able to reach Apple.)"))
}

/// Err: `app` isn't as it was signed, or isn't signed.
fn whole(app: &Path) -> Result<(), String> {
    tool(CODESIGN, &[&"--verify", &"--strict", &"--deep", &app], LOOKS).map(|_| ()).map_err(|e| format!("The new app isn't as its makers signed it: {e}"))
}

/// The team that signed `app`, as Apple calls it. Err: it has none (signed ad hoc, or not at all), or that can't be told.
fn team(app: &Path) -> Result<String, String> {
    let said = tool(CODESIGN, &[&"-dv", &app], LOOKS)?.err;
    let team = said.lines().find_map(|l| l.strip_prefix("TeamIdentifier=")).filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric()));
    team.map(String::from).ok_or_else(|| "it isn't signed with a Developer ID".into())
}

/// `key` of `app`'s Info.plist.
fn says(app: &Path, key: &str) -> Result<String, String> {
    let said = tool("/usr/libexec/PlistBuddy", &[&"-c", &format!("Print :{key}"), &app.join("Contents/Info.plist")], LOOKS);
    said.map(|r| r.out.trim().to_string()).map_err(|e| format!("The new app doesn't say its {key}: {e}"))
}

/// Whether macOS `has` is older than `needs` ("11.0", "15.6.1").
fn older(has: &str, needs: &str) -> bool {
    let numbers = |v: &str| v.split('.').map_while(|n| n.parse().ok()).collect::<Vec<u32>>();
    let has = numbers(has);
    !has.is_empty() && has < numbers(needs)
}

/// Run one of macOS's own tools. Err: it couldn't be, or it failed, and what it said of that.
fn tool(program: &str, args: &[&dyn AsRef<OsStr>], limit: Duration) -> Result<child::Ran, String> {
    let name = program.rsplit('/').next().unwrap_or(program);
    let ran = child::run(Command::new(program).args(args), limit).map_err(|e| format!("{name} can't be run ({e})"))?;
    match ran.status {
        Some(s) if s.success() => Ok(ran),
        None => Err(format!("{name} didn't finish in {} s", limit.as_secs())),
        Some(s) => {
            // (macOS 27's hdiutil warns that it's on its way out before it says what's wrong.)
            let said = [&ran.err, &ran.out].iter().flat_map(|t| t.lines()).filter(|l| !l.contains("WARNING")).flat_map(str::split_whitespace).collect::<Vec<_>>().join(" ");
            Err(if said.is_empty() { format!("{name} failed ({s})") } else { said.chars().take(400).collect() })
        }
    }
}

/// `kept`, in the update's folder `old`, and the app that's installed change places. Err: neither has moved, and why.
fn exchange(kept: &Path, install: &Install, old: &Path) -> Result<(), String> {
    let app = &install.replaces;
    let Err(e) = Exchange::of(kept, app, old).ok_or("Its path can't be used")?.make() else { return Ok(()) };
    let e = std::io::Error::from_raw_os_error(e);
    if e.raw_os_error() == Some(libc::EPERM) {
        return Err(format!("macOS didn't let the recorder replace {} ({e}). Allow Trunk Recorder Pro, or the program it was started from, in System Settings → Privacy & Security → App Management. If the app is locked (Finder → Get Info), unlock it. Or install the new version as you did this one", app.display()));
    }
    Err(Problem::of(Doing::Move, app, &e).into())
}

/// Two folders that are to change places, with all in them.
struct Exchange {
    a: CString,
    b: CString,
    /// Where one of them can be meanwhile: on the same disk, and nothing is there.
    aside: CString,
}

impl Exchange {
    /// `a` and `b`, by way of a place beside `old`, the update's own.
    fn of(a: &Path, b: &Path, old: &Path) -> Option<Exchange> {
        Some(Exchange { a: crash::text(a)?, b: crash::text(b)?, aside: crash::text(old.with_file_name("aside"))? })
    }

    /// In one step, as the Mac's own disk (APFS) can: whatever happens, there's an app at its path. On one that can't (HFS+,
    /// exFAT), in three. Err: the system's error, and both are where they were. (System calls alone: a signal's handler
    /// makes it too.)
    fn make(&self) -> Result<(), c_int> {
        // SAFETY: 0-ended strings of our own.
        match done(unsafe { libc::renamex_np(self.a.as_ptr(), self.b.as_ptr(), libc::RENAME_SWAP) }) {
            Err(libc::ENOTSUP | libc::EINVAL) => self.in_three(),
            done => done,
        }
    }

    fn in_three(&self) -> Result<(), c_int> {
        // SAFETY: 0-ended strings of our own.
        let rename = |from: &CStr, to: &CStr| done(unsafe { libc::rename(from.as_ptr(), to.as_ptr()) });
        rename(&self.b, &self.aside)?;
        if let Err(e) = rename(&self.a, &self.b) {
            let _ = rename(&self.aside, &self.b);
            return Err(e);
        }
        if let Err(e) = rename(&self.aside, &self.a) {
            let _ = rename(&self.b, &self.a).and_then(|()| rename(&self.aside, &self.b));
            return Err(e);
        }
        Ok(())
    }
}

/// What a system call came to.
fn done(r: c_int) -> Result<(), c_int> {
    // SAFETY: this thread's own errno.
    if r == 0 { Ok(()) } else { Err(unsafe { *libc::__error() }) }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::db::TestDir;

    /// A tool the tests make apps with, which has to do.
    fn made(program: &str, args: &[&dyn AsRef<OsStr>]) {
        tool(program, args, COPIES).unwrap_or_else(|e| panic!("{program}: {e}"));
    }

    /// An app at `at` that's `version`, whose program is the script `program`, signed ad hoc: as `packaging/package.sh` makes one.
    pub fn app(at: &Path, version: &str, program: &str) {
        std::fs::create_dir_all(at.join("Contents/Resources")).unwrap();
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        std::fs::write(at.join("Contents/Info.plist"), include_str!("../../../../packaging/macos/Info.plist").replace("@VERSION@", version)).unwrap();
        std::fs::write(at.join("Contents/Resources/README.md"), "hi").unwrap();
        std::fs::write(at.join("Contents/MacOS/trunk-pro"), program).unwrap();
        std::fs::set_permissions(at.join("Contents/MacOS/trunk-pro"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        sign(at);
    }

    fn sign(app: &Path) {
        made(CODESIGN, &[&"--force", &"--identifier", &BUNDLE_ID, &"--sign", &"-", &app]);
    }

    /// The disk image of what's in folder `of`, as the package makes a release's, with the link to Applications beside it.
    pub fn image(of: &Path) -> Vec<u8> {
        std::os::unix::fs::symlink("/Applications", of.join("Applications")).unwrap();
        let to = of.with_extension("dmg");
        let create = || tool(HDIUTIL, &[&"create", &"-volname", &"Trunk Recorder Pro", &"-srcfolder", &of, &"-fs", &"HFS+", &"-format", &"UDZO", &"-ov", &to], Duration::from_secs(60));
        // (Now and then it's busy, or never ends, and works when asked again.)
        (0..5).find_map(|n| create().inspect_err(|e| eprintln!("{e}")).or_else(|_| Err(std::thread::sleep(Duration::from_secs(n)))).ok()).expect("an image");
        std::fs::read(&to).unwrap()
    }

    const NAME: &str = "Trunk Recorder Pro.app";
    const PROGRAM: &str = "Contents/MacOS/trunk-pro";
    const ANYHOW: MacOs = MacOs(Signed::Anyhow);

    /// 1.0.0 installed in `dir`, and 2.0.0 unpacked beside it: the install, `new` and `old`.
    fn both(dir: &Path) -> (Install, PathBuf, PathBuf) {
        let (installed, folder) = (dir.join("My Recorder.app"), dir.join(".trunk-pro-update-1"));
        app(&installed, "1.0.0", "one");
        app(&folder.join("new").join(NAME), "2.0.0", "two");
        (install(&installed.join(PROGRAM)), folder.join("new"), folder.join("old"))
    }

    /// The copy whose program is `program`, as a build on a Mac sees it (the tests' own platform is another).
    fn install(program: &Path) -> Install {
        let i = Install::of(program, &[]).unwrap();
        i.kept_at(i.program.clone(), ANYHOW.replaces(&i.program))
    }

    fn is(app: &Path) -> (String, String) {
        whole(app).unwrap();
        (std::fs::read_to_string(app.join(PROGRAM)).unwrap(), says(app, "CFBundleShortVersionString").unwrap())
    }

    fn one() -> (String, String) {
        ("one".into(), "1.0.0".into())
    }

    fn two() -> (String, String) {
        ("two".into(), "2.0.0".into())
    }

    /// Which copy it is goes by where its program is, however it was started; and one that can't be replaced says what to do.
    #[test]
    fn a_copy_is_known_by_its_path() {
        assert_eq!(app_of(Path::new("/Applications/Trunk Recorder Pro.app/Contents/MacOS/trunk-pro")), Some(Path::new("/Applications/Trunk Recorder Pro.app")));
        for p in ["/usr/local/bin/trunk-pro", "/trunk-pro", "/a.app/trunk-pro", "/a.app/Contents/Resources/trunk-pro", "/a/Contents/MacOS/trunk-pro"] {
            assert_eq!(app_of(Path::new(p)), None, "{p}");
            let c = ANYHOW.cannot(Path::new(p)).unwrap();
            assert!(c.kind == Kind::OutsideApp && c.why.contains("macos-universal.tar.gz"), "{c:?}");
            assert_eq!(ANYHOW.replaces(Path::new(p)), Path::new(p));
        }
        let c = ANYHOW.cannot(Path::new("/private/var/folders/x/T/AppTranslocation/0A-1B/d/Trunk Recorder Pro.app/Contents/MacOS/trunk-pro")).unwrap();
        assert!(c.kind == Kind::Translocated && c.why.contains("drag Trunk Recorder Pro to Applications"), "{c:?}");
        let dir = TestDir::new("mac-which");
        let (i, ..) = both(&dir);
        assert_eq!((i.folder(), i.replaces.file_name()), (dir.canonicalize().unwrap().as_path(), Some(OsStr::new("My Recorder.app"))));
        assert_eq!(ANYHOW.cannot(&i.program), None);
        // A build signed by nobody has nothing to hold a new version to.
        let c = MacOs(Signed::SameTeam).cannot(&i.program).unwrap();
        assert!(c.kind == Kind::Unofficial && c.why.contains("isn't signed with a Developer ID"), "{c:?}");
        // Another user's, in a folder everybody may write to: it can't be moved out of that. (Root may write anywhere.)
        let mode = |m| std::fs::set_permissions(&i.replaces, std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
        mode(0o555);
        let c = ANYHOW.cannot(&i.program);
        mode(0o755);
        assert!(unsafe { libc::geteuid() } == 0 || c.is_some_and(|c| c.kind == Kind::Folder && c.why.contains("My Recorder.app")));
    }

    /// The two apps change places whole, and back: by the update, and by a crash.
    #[test]
    fn the_apps_change_places() {
        for crashed in [false, true] {
            let dir = TestDir::new(&format!("mac-swap-{crashed}"));
            let (i, new, old) = both(&dir);
            made("/usr/bin/xattr", &[&"-w", &"org.test", &"kept", &new.join(NAME)]);
            let before = std::fs::metadata(new.join(NAME)).unwrap().modified().unwrap();
            ANYHOW.replace(&i, &new, &old).unwrap();
            assert_eq!((is(&i.replaces), is(&old.join("My Recorder.app"))), (two(), one()));
            assert_eq!(std::fs::read_to_string(ANYHOW.program_in(&old)).unwrap(), "one");
            assert!(std::fs::metadata(&i.replaces).unwrap().modified().unwrap() > before);
            made("/usr/bin/xattr", &[&"-p", &"org.test", &i.replaces]);
            if crashed {
                ANYHOW.put_back_crashed(&i, &old).unwrap()();
            } else {
                ANYHOW.put_back(&i, &old).unwrap();
                // The one that didn't do isn't there to be run, or put back by asking again.
                assert!(!ANYHOW.program_in(&old).exists() && ANYHOW.put_back(&i, &old).is_err());
            }
            assert_eq!(is(&i.replaces), one());
        }
    }

    /// Where macOS doesn't let the app be replaced, it's as it was, and what to do is said.
    #[test]
    fn an_app_that_can_t_be_replaced_stays() {
        let dir = TestDir::new("mac-refused");
        let (i, new, old) = both(&dir);
        // (Locked, as Finder has it: "Operation not permitted", as App Management says it.)
        made("/usr/bin/chflags", &[&"uchg", &i.replaces]);
        let e = ANYHOW.replace(&i, &new, &old);
        made("/usr/bin/chflags", &[&"nouchg", &i.replaces]);
        assert!(e.as_ref().is_err_and(|e| e.contains("App Management") && e.contains("My Recorder.app")), "{e:?}");
        assert_eq!(is(&i.replaces), one());
    }

    /// On a disk that can't exchange two folders in one step it's done in three, and undone when it can't be finished.
    #[test]
    fn without_a_swap_it_goes_in_three_steps_or_not_at_all() {
        let dir = TestDir::new("mac-three");
        let (i, new, old) = both(&dir);
        let e = Exchange::of(&new.join(NAME), &i.replaces, &old).unwrap();
        e.in_three().unwrap();
        assert_eq!((is(&i.replaces), is(&new.join(NAME))), (two(), one()));
        e.in_three().unwrap();
        assert_eq!((is(&i.replaces), is(&new.join(NAME))), (one(), two()));
        // The new one can't go in: the old one is back.
        std::fs::rename(new.join(NAME), dir.join("gone")).unwrap();
        assert_eq!(e.in_three(), Err(libc::ENOENT));
        assert_eq!(is(&i.replaces), one());
        assert!(!old.with_file_name("aside").exists());
    }

    /// What's unpacked of a release's image is its app as it is; what isn't one app, or leads out of it, is refused. Nothing
    /// stays mounted.
    #[test]
    fn the_app_comes_out_of_the_image() {
        let dir = TestDir::new("mac-image");
        let unpacked = &|name: &str, data: &[u8]| {
            let into = dir.canonicalize().unwrap().join(name).join("into");
            std::fs::create_dir_all(&into).unwrap();
            let r = ANYHOW.unpack(data, &into);
            let mounts = tool("/sbin/mount", &[], LOOKS).unwrap().out;
            assert!(!mounts.contains(&*into.to_string_lossy()), "{mounts}");
            r
        };
        let of = &|name: &str, make: &dyn Fn(&Path)| {
            let of = dir.join(name).join("dmg");
            std::fs::create_dir_all(&of).unwrap();
            make(&of);
            image(&of)
        };
        let link = |to: &str, at: PathBuf| std::os::unix::fs::symlink(to, at).unwrap();
        // (A link that stays in it is a bundle's right, though a release's has none.)
        let good = of("good", &|d| {
            app(&d.join(NAME), "2.0.0", "two");
            link("Resources/README.md", d.join(NAME).join("Contents/README"));
            sign(&d.join(NAME));
        });
        let new = unpacked("good", &good).unwrap();
        assert_eq!(is(&new.join(NAME)), two());
        assert_eq!(std::fs::read_dir(&new).unwrap().count(), 1, "the image is gone");
        assert_eq!(std::fs::metadata(ANYHOW.program_in(&new)).unwrap().mode() & 0o777, 0o755);
        // (Making an image takes a few seconds: all of them at once.)
        std::thread::scope(|s| {
            for (name, to) in [("absolute", "/etc/hosts"), ("up", "../../../../elsewhere"), ("nowhere", "not/there")] {
                s.spawn(move || {
                    let data = of(name, &|d| {
                        app(&d.join(NAME), "2.0.0", "two");
                        link(to, d.join(NAME).join("Contents/Resources/link"));
                    });
                    let e = unpacked(name, &data).unwrap_err();
                    assert!(e.contains("link out of it") && e.contains("Contents/Resources/link"), "{e}");
                });
            }
            s.spawn(|| {
                let e = unpacked("none", &of("none", &|d| std::fs::write(d.join("README.md"), "hi").unwrap())).unwrap_err();
                assert!(e.contains("doesn't have one app"), "{e}");
            });
            s.spawn(|| {
                let e = unpacked("linked", &of("linked", &|d| link("/Applications", d.join(NAME)))).unwrap_err();
                assert!(e.contains("doesn't have one app"), "{e}");
            });
        });
        let e = unpacked("broken", b"not an image").unwrap_err();
        assert!(e.contains("can't be opened: hdiutil: attach failed"), "{e}");
    }

    /// An app is checked before anything in it runs: that it's whole, and that it's the version the release says, for this macOS.
    #[test]
    fn an_app_is_checked() {
        let dir = TestDir::new("mac-check");
        let (i, new, _) = both(&dir);
        let its = new.join(NAME);
        let refused = |why: &str| {
            let e = ANYHOW.check(&new, "2.0.0", &i).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        assert_eq!(ANYHOW.check(&new, "2.0.0", &i), Ok(()));
        assert!(ANYHOW.check(&new, "2.0.1", &i).unwrap_err().contains("The release is 2.0.1, but the app in it says it's 2.0.0"));
        // One nobody signed isn't from the makers of this one, nor is this one from anybody.
        assert!(MacOs(Signed::SameTeam).check(&new, "2.0.0", &i).unwrap_err().contains("isn't signed with a Developer ID"));
        let plist = std::fs::read_to_string(its.join("Contents/Info.plist")).unwrap();
        std::fs::write(its.join("Contents/Info.plist"), plist.replace("<string>11.0</string>", "<string>99.1</string>")).unwrap();
        refused("isn't as its makers signed it");
        sign(&its);
        refused("needs macOS 99.1 or newer");
        app(&its, "2.0.0", "two");
        std::fs::write(its.join("Contents/Resources/README.md"), "ho").unwrap();
        refused("isn't as its makers signed it");
        app(&its, "2.0.0", "two");
        std::fs::write(its.join("Contents/Resources/more"), "ho").unwrap();
        refused("isn't as its makers signed it");
        std::fs::remove_file(its.join("Contents/Resources/more")).unwrap();
        std::fs::write(its.join(PROGRAM), "three").unwrap();
        refused("isn't as its makers signed it");
        std::fs::remove_dir_all(its.join("Contents/_CodeSignature")).unwrap();
        refused("isn't as its makers signed it");
        assert!(older("12.6.1", "13.0") && older("11.0", "11.0.1") && !older("13.0", "13.0") && !older("27.2.1", "11.0") && !older("", "11.0") && !older("13.0", ""));
    }

    /// Whose an app is, on the project's own releases, signed and notarized: `TRP_RELEASES` is a folder with one of each of two
    /// versions, `<version>/trunk-pro-<version>-macos.dmg` (docs/developer/testing.md). The older one's app is taken for the one
    /// that's installed; nothing in either is run.
    #[test]
    #[ignore]
    fn a_release_is_known_by_its_makers() {
        let releases = PathBuf::from(std::env::var("TRP_RELEASES").expect("TRP_RELEASES: the folder with the releases"));
        let mut versions: Vec<String> = std::fs::read_dir(&releases).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        versions.sort_by(|a, b| if crate::store::newer(a, b) { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less });
        let [was, version] = &versions[versions.len() - 2..] else { panic!("two versions: {versions:?}") };
        let dir = TestDir::new("mac-releases");
        let mac = MacOs(Signed::SameTeam);
        let unpacked = |v: &str| {
            let into = dir.canonicalize().unwrap().join(v);
            std::fs::create_dir_all(&into).unwrap();
            mac.unpack(&std::fs::read(releases.join(v).join(mac.asset(v))).unwrap(), &into).unwrap()
        };
        let i = install(&mac.program_in(&unpacked(was)));
        let new = unpacked(version);
        assert_eq!(mac.cannot(&i.program), None);
        assert_eq!(mac.check(&new, version, &i), Ok(()));
        println!("{version} may take the place of {was}: team {}", team(&i.replaces).unwrap());
        assert!(mac.check(&new, "99.0.0", &i).unwrap_err().contains("The release is 99.0.0"));
        // What was done to a copy, or whose it is instead, and why that won't do.
        let copy = dir.join("copy");
        let its = copy.join(NAME);
        let refused = |what: &str, why: &str| {
            let e = mac.check(&copy, version, &i).unwrap_err();
            println!("{what}: {e}");
            assert!(e.contains(why), "{what}: {e}");
        };
        let again = || {
            let _ = std::fs::remove_dir_all(&copy);
            std::fs::create_dir_all(&copy).unwrap();
            made("/usr/bin/ditto", &[&new.join(NAME), &its]);
        };
        again();
        assert_eq!(mac.check(&copy, version, &i), Ok(()), "a copy is as good");
        std::fs::write(its.join("Contents/Resources/README.md"), "ho").unwrap();
        refused("a changed file", "isn't as its makers signed it");
        again();
        let mut program = std::fs::read(its.join(PROGRAM)).unwrap();
        let middle = program.len() / 2;
        program[middle] ^= 1;
        std::fs::write(its.join(PROGRAM), program).unwrap();
        refused("a changed program", "isn't as its makers signed it");
        again();
        made(CODESIGN, &[&"--remove-signature", &its]);
        refused("no signature", "isn't as its makers signed it");
        again();
        sign(&its);
        refused("signed again by nobody", "isn't signed by the makers of this one");
        let _ = std::fs::remove_dir_all(&its);
        // (Another app of the same makers, or anybody's: signed right, and not this one.)
        if let Ok(other) = std::env::var("TRP_OTHER_APP") {
            made("/usr/bin/ditto", &[&other, &its]);
            refused("another app", "isn't signed by the makers of this one");
        }
    }
}

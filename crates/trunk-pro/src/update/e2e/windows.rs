//! Updates from end to end on Windows. What's installed there as `trunk-pro.exe` is a copy of this test program with what it's to
//! be at its end ([`said`]): it runs as [`start`] says, before the tests' own `main`. The launcher is the real one, from beside
//! this program's folder (cargo makes it with `--workspace`) or where `TRP_TEST_LAUNCHER` says.
//!
//! Run by hand (upstream's CI has no Windows to run tests on): on one thread, as each test has a program of 60 MB or so made,
//! and an antivirus reads each. Everything is on 127.0.0.1, in the folder for temporary files.

use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::sync::atomic::AtomicUsize;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};

use super::*;

const LAUNCHER: &str = OURS[1];
/// What's at the end of a program a test made: what it is (JSON), how long that is, and this.
const MARK: &[u8; 8] = b"TRPTEST\n";
/// `CREATE_NO_WINDOW`: as the launcher starts the recorder.
const HIDDEN_CONSOLE: u32 = 0x0800_0000;

/// Run before `main`.
#[used]
#[unsafe(link_section = ".CRT$XCU")]
static START: extern "C" fn() = start;

/// This program is one that a test installed: it's the recorder, and never gets to the tests.
extern "C" fn start() {
    if let Some(pid) = std::env::var("TRP_TEST_CTRL_C").ok().and_then(|p| p.parse().ok()) {
        std::process::exit(ctrl_c(pid));
    }
    let Ok(me) = std::env::current_exe() else { return };
    let Some(said) = said(&me).filter(|_| me.file_name() != Some(LAUNCHER.as_ref())) else { return };
    let is: Value = serde_json::from_str(&said).unwrap();
    let of = |key: &str| is[key].as_str().unwrap_or_default().to_string();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.starts_with(&["update".into(), "trial".into()]) && !of("trial").is_empty() {
        println!("{}", of("trial"));
        std::process::exit(0);
    }
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("TRP_TEST_PROGRAM", &me);
        std::env::set_var("TRP_TEST_VERSION", of("version"));
        std::env::set_var("TRP_TEST_FAULT", of("fault"));
        std::env::set_var("TRP_TEST_ARGV", args.join("\n"));
    }
    as_trunk_pro();
    std::process::exit(0);
}

/// What's at the end of `file`, if a test put it there.
fn said(file: &Path) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(file).ok()?;
    let mut end = [0; 16];
    f.seek(SeekFrom::End(-16)).ok()?;
    f.read_exact(&mut end).ok()?;
    let long = u64::from_le_bytes(end[..8].try_into().unwrap());
    if &end[8..] != MARK {
        return None;
    }
    f.seek(SeekFrom::End(-16 - long as i64)).ok()?;
    let mut text = vec![0; long as usize];
    f.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok()
}

fn saying(mut program: Vec<u8>, said: &str) -> Vec<u8> {
    program.extend_from_slice(said.as_bytes());
    program.extend_from_slice(&(said.len() as u64).to_le_bytes());
    program.extend_from_slice(MARK);
    program
}

/// The recorder's program that is `said`.
fn recorder(said: &str) -> Vec<u8> {
    saying(std::fs::read(std::env::current_exe().unwrap()).unwrap(), said)
}

/// The launcher of `version`: the real one, where there is one.
fn launcher(version: &str) -> Vec<u8> {
    saying(real_launcher().map(|p| std::fs::read(p).unwrap()).unwrap_or_default(), version)
}

fn real_launcher() -> Option<PathBuf> {
    let built = || std::env::current_exe().unwrap().ancestors().map(|a| a.join(LAUNCHER)).find(|p| p.is_file());
    std::env::var_os("TRP_TEST_LAUNCHER").map(PathBuf::from).or_else(built)
}

fn readme(version: &str) -> String {
    format!("# Trunk Recorder Pro\n\n{version}\n")
}

/// The release's file of `version`, whose program is `said`.
pub fn zip(version: &str, said: &str) -> Vec<u8> {
    zip_of(version, &[(PROGRAM, &recorder(said)), (LAUNCHER, &launcher(version)), ("README.md", readme(version).as_bytes()), ("LICENSE.txt", b"GPL")])
}

fn zip_of(version: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in files {
        let as_it_is = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        z.start_file(format!("trunk-pro-{version}-windows-x86_64/{name}"), as_it_is).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// End process `pid`, if it's still one that runs from `dir`.
pub fn end(pid: u32, dir: &Path) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let (pid, mut sys) = (Pid::from_u32(pid), System::new());
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    if let Some(p) = sys.process(pid).filter(|p| p.exe().is_some_and(|e| e.starts_with(dir))) {
        p.kill();
    }
}

/// `file` open so that nobody can move or replace it, as an antivirus has it while it reads.
fn hold(file: &Path) -> std::fs::File {
    std::fs::OpenOptions::new().read(true).share_mode(1).open(file).unwrap()
}

impl Bench {
    /// What `m` makes of `version`. (Its trial's answer is what `echo '…'` says there, for a shell's sake.)
    pub fn script(&self, version: &str, m: Made) -> String {
        let trial = m.trial.strip_prefix("echo '").and_then(|t| t.strip_suffix('\'')).unwrap_or(m.trial);
        json!({ "version": version, "fault": m.fault, "trial": trial }).to_string()
    }

    /// The whole folder, as `said` is; and a file of the user's own in it.
    pub fn install(&self, said: &str) {
        let version = serde_json::from_str::<Value>(said).unwrap()["version"].as_str().unwrap().to_string();
        std::fs::write(self.program(), recorder(said)).unwrap();
        std::fs::write(self.launcher(), launcher(&version)).unwrap();
        std::fs::write(self.of("README.md"), readme(&version)).unwrap();
        std::fs::write(self.of("mine.txt"), "mine").unwrap();
    }

    pub fn installed(&self) -> String {
        said(&self.program()).unwrap_or_else(|| "nothing".into())
    }

    fn of(&self, name: &str) -> PathBuf {
        self.dir.join("install").join(name)
    }

    fn launcher(&self) -> PathBuf {
        self.of(LAUNCHER)
    }

    /// Everything of TRP's that's installed is `version`'s, and what else is there is as it was.
    #[track_caller]
    fn is_all(&self, version: &str) {
        let program = serde_json::from_str::<Value>(&self.installed()).unwrap()["version"].as_str().unwrap().to_string();
        assert_eq!((program.as_str(), said(&self.launcher()).as_deref()), (version, Some(version)), "{}", self.log());
        assert_eq!((std::fs::read_to_string(self.of("README.md")).unwrap(), std::fs::read_to_string(self.of("mine.txt")).unwrap()), (readme(version), "mine".into()));
        assert!(!self.of("LICENSE.txt").exists(), "nothing that wasn't there");
    }

    /// What of an update can't go before the process that handed over ends: its own program (a text or two of the release's may
    /// be left with it), and the note that says so.
    #[track_caller]
    fn cleared_but_for_its_own(&self) {
        let left = |dir: &Path| walk(dir).into_iter().filter(|p| p.extension() == Some("exe".as_ref())).collect::<Vec<_>>();
        self.until("only the old program is left", || {
            let Some(n) = self.note().filter(|n| n.well) else { return None };
            (left(&n.folder) == [n.old.join(PROGRAM)]).then_some(())
        });
    }

    fn note(&self) -> Option<Note> {
        Note::read(&self.data().join("update.json"))
    }

    /// Quit, as in the page.
    fn quit(&self, version: &str) {
        self.greeted(version).0.quit();
    }

    /// Started as the launcher starts it, whatever that is: by a program that has ended since.
    fn launched(&self, more: &[&str]) {
        let c = self.recorder(more);
        let mut l = Command::new(self.launcher());
        for (k, v) in c.get_envs() {
            l.env(k, v.unwrap());
        }
        assert!(l.args(c.get_args()).stdin(Stdio::null()).creation_flags(HIDDEN_CONSOLE).status().unwrap().success());
    }
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    all.flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] }).collect()
}

fn runs(pid: u32) -> bool {
    crate::platform::process_runs(pid)
}

/// An update as it should go, in a folder with spaces and letters of every kind in its path: recording till the new version is
/// ready to take over, everything of TRP's replaced, and the new version recording by itself. Whoever started the recorder
/// (this test) still has the process it started, which ends as the recorder does; what's left goes at the next start.
#[test]
fn an_update_goes_on_recording() {
    let b = Bench::new("a b é ß 録音");
    let mut r = b.start(&[]);
    b.is_all("1.0.0");
    assert_eq!(stages(&updated(&b, Made::default())), ALL);
    assert!(b.greeted("2.0.0").1.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("calls")), "its store is open: {}", b.log());
    b.records("2.0.0");
    b.is_all("2.0.0");
    b.cleared_but_for_its_own();
    // (Nothing in it came with the mark of a download.)
    assert!(std::fs::File::open(format!("{}:Zone.Identifier", b.program().display())).is_err());
    let (first, second) = (b.starts()[0].1, b.starts()[1].1);
    assert!(first == r.child.as_ref().unwrap().id() && first != second && runs(first) && runs(second));
    // The next one from there.
    b.release("3.0.0", Made::default());
    assert_eq!(stages(&b.greeted("2.0.0").0.update()), ALL);
    b.records("3.0.0");
    b.is_all("3.0.0");
    b.cleared_but_for_its_own();
    assert!(runs(first) && runs(second));
    b.quit("3.0.0");
    assert!(r.ends(), "{}", b.log());
    b.until("all have ended", || b.starts().iter().all(|(_, p)| !runs(*p)).then_some(()));
    // (An older one's program, that the update after it found in use, is swept a day later.)
    let _r = b.start_as("3.0.0", &[]);
    b.until("the last one's folder is gone", || (b.left().len() == 1 && b.note().is_none()).then_some(()));
}

/// The one that's there as long as the recorder ends as it does: whoever runs it (NSSM, say) sees that it failed.
#[test]
fn the_process_that_stays_ends_as_the_recorder_does() {
    let b = Bench::new("stays");
    let mut r = b.start(&[]);
    updated(&b, Made::default());
    b.records("2.0.0");
    b.cleared_but_for_its_own();
    end(b.starts()[1].1, &b.dir);
    assert!(!r.ends());
    let mut r = b.start_as("2.0.0", &[]);
    b.cleared();
    b.quit("2.0.0");
    assert!(r.ends());
}

/// Ctrl-C to everything on the console `pid` has. By a process that does only this, as it has to be on that console itself.
fn ctrl_c(pid: u32) -> i32 {
    use windows_sys::Win32::System::Console::{AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler, CTRL_C_EVENT};
    // SAFETY: what console this process has, and what it does about Ctrl-C: nothing.
    let sent = unsafe {
        FreeConsole();
        AttachConsole(pid) != 0 && SetConsoleCtrlHandler(None, 1) != 0 && GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0
    };
    if sent { 0 } else { std::io::Error::last_os_error().raw_os_error().unwrap_or(1) }
}

/// Ctrl-C in the console the recorder was started in, which is how a service's wrapper stops it too (NSSM, WinSW), is for the
/// version that runs now. It ends in good order, and then the process that was waited for does.
#[test]
fn ctrl_c_ends_the_new_version_and_then_the_old_process() {
    // SAFETY: Ctrl-C isn't ignored, which programs inherit and an SSH server starts its own with.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
    let b = Bench::new("ctrl-c");
    let mut r = Running { child: Some(b.recorder(&[]).creation_flags(HIDDEN_CONSOLE).spawn().unwrap()), over: Arc::default() };
    updated(&b, Made::default());
    b.records("2.0.0");
    b.cleared_but_for_its_own();
    let (first, second) = (b.starts()[0].1, b.starts()[1].1);
    let sent = Command::new(std::env::current_exe().unwrap()).env("TRP_TEST_CTRL_C", first.to_string()).creation_flags(HIDDEN_CONSOLE).status().unwrap();
    assert_eq!(sent.code(), Some(0));
    b.until("the new version has ended", || (!runs(second)).then_some(()));
    assert!(r.ends(), "{}", b.log());
    assert_eq!(b.log().matches("Cleaning up & Exiting").count(), 2, "{}", b.log());
}

/// From the launcher, which has ended since: nobody waits for the process it started, so that ends too, and one is left after
/// each update, with the one window its icon needs.
#[test]
fn from_the_launcher_only_one_is_left() {
    if real_launcher().is_none() {
        return eprintln!("no launcher to test with");
    }
    let b = Bench::new("launcher é");
    // (This test's own only: another recorder may run here.)
    from_the_launcher(&b, || {
        let own = b.starts();
        with_windows(|_| true).into_iter().filter(|p| own.iter().any(|(_, s)| s == p)).collect()
    });
}

/// A file another program has open is waited for. One that stays so is an update that failed: both programs are as they were, and
/// it records again.
#[test]
fn a_file_in_use_is_waited_for_and_then_given_up_on() {
    let b = Bench::new("held");
    let _r = b.start(&[]);
    let (was, mut p) = (b.installed(), b.greeted("1.0.0").0);
    p.record();
    b.release("2.0.0", Made::default());
    // (The second to be replaced: the first is by then.)
    let held = hold(&b.program());
    let said = p.update();
    assert_eq!(stages(&said)[5..], ["installing", "failed"], "{said:?}");
    let message = said.last().unwrap()["message"].as_str().unwrap();
    assert!(message.contains("couldn't be put in place") && message.contains(PROGRAM), "{message}");
    drop(held);
    b.is_all("1.0.0");
    assert_eq!(b.installed(), was);
    b.records("1.0.0");
    b.cleared();
    for which in [b.launcher(), b.program()] {
        let (held, version) = (hold(&which), if which == b.launcher() { "2.0.0" } else { "3.0.0" });
        b.release(version, Made::default());
        let from = b.versions().last().unwrap().clone();
        let mut p = b.greeted(&from).0;
        std::thread::scope(|s| {
            s.spawn(|| {
                b.until("it's at the swap", || b.log().contains(&format!("installing {version}")).then_some(()));
                std::thread::sleep(Duration::from_secs(3));
                drop(held);
            });
            assert_eq!(stages(&p.update()), ALL, "{}", b.log());
        });
        b.records(version);
        b.is_all(version);
        b.cleared_but_for_its_own();
    }
}

/// A new version that ends however it may, or never gets well, is gone back on: both programs are the old ones, which records.
#[test]
fn a_new_version_that_fails_goes_back() {
    for (fault, why, wait) in [
        ("fatal", "made to fail", 180),
        ("exit", "it stopped before it was ready (exit code: 9)", 180),
        ("abort", "it stopped before it was ready (exit code: 0xc0000409)", 180),
        ("crash", "it stopped before it was ready (exit code: 0xc0000005)", 180),
        ("deaf", "it hasn't got as far", 3),
        ("store", "made to fail", 180),
        ("stuck", "it wasn't ready in 1 s", 1),
    ] {
        let mut b = Bench::new(&format!("back {fault}"));
        b.wait = wait;
        let (mut r, was) = (b.start(&[]), b.installed());
        let trial = if fault == "store" { trial_of_a_newer_store("") } else { String::new() };
        updated(&b, Made { fault, trial: &trial, ..Default::default() });
        let t = Instant::now();
        b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "1.0.0"]).then_some(()));
        println!("{fault}: back after {:.1} s", t.elapsed().as_secs_f64());
        assert!(wait < 180 || t.elapsed() < Duration::from_secs(15), "{fault}: Windows held it");
        b.is_back(&was, why);
        b.is_all("1.0.0");
        assert!(r.child.as_mut().unwrap().try_wait().unwrap().is_none(), "whoever started it still waits for it");
    }
}

/// What goes wrong before anything is replaced leaves all as it was, recording.
#[test]
fn a_failure_before_the_swap_changes_nothing() {
    let b = Bench::new("before");
    let _r = b.start(&[]);
    let mut p = b.greeted("1.0.0").0;
    p.record();
    let mut fails = |why: &str, last: &str| {
        let said = p.update();
        let s = stages(&said);
        assert!(s[s.len() - 2..] == [last, "failed"] && said.last().unwrap()["message"].as_str().unwrap().contains(why), "{why}: {said:?}");
        b.is_all("1.0.0");
        assert!(b.left().is_empty() && b.note().is_none(), "{why}: {:?} is left", b.left());
        assert_eq!(phase(&b.greeted("1.0.0").1), "running", "{why}");
    };
    let release = |files: &[(&str, &[u8])]| {
        let data = zip_of("2.0.0", files);
        b.releases.latest("2.0.0", data.clone(), &sha256_hex(&data));
    };
    b.releases.latest("2.0.0", b"not it".to_vec(), &sha256_hex(b"another"));
    fails("doesn't match the release's SHA256SUMS", "downloading");
    release(&[(LAUNCHER, b"MZ")]);
    fails("has no trunk-pro.exe in it", "checking");
    release(&[(PROGRAM, b"MZ")]);
    fails("has no trunk-pro-launcher.exe in it", "checking");
    release(&[(PROGRAM, b"MZ not really"), (LAUNCHER, b"MZ")]);
    fails("2.0.0", "trying");
    let answer = |more: &str| format!(r#"{{"version":"2.0.0","schema":{{"version":{SCHEMA_VERSION}}}{more}}}"#);
    for (trial, why) in [(answer(r#","start":"it has no such radio""#), "wouldn't record with this config: it has no such radio"), (answer("").replace("2.0.0", "1.9.9"), "says it's 1.9.9")] {
        b.release("2.0.0", Made { trial: &trial, ..Default::default() });
        fails(why, "trying");
    }
}

/// A folder the recorder may not write to: it says so, which it is and what to do, and has nothing to press.
#[test]
fn a_folder_it_can_t_write_to_is_refused() {
    let b = Bench::new("folder");
    b.release("2.0.0", Made::default());
    let install = b.dir.join("install");
    let allow = |how: &[&str]| assert!(Command::new("icacls").arg(&install).args(how).stdout(Stdio::null()).status().unwrap().success());
    // (Everybody, by a number that's the same in every language: no files, no folders made in it.)
    allow(&["/deny", "*S-1-1-0:(WD,AD)"]);
    let out = b.command(&["update", "--config", &b.config().display().to_string()]).output().unwrap();
    let r = b.start(&[]);
    let (mut p, m) = b.greeted("1.0.0");
    let said = p.update();
    allow(&["/remove:d", "*S-1-1-0"]);
    drop(r);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && err.contains(&format!("can't write to {}", install.display())) && err.contains("move that folder"), "{err}");
    assert!(!m.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("update")));
    assert!(said.len() == 1 && said[0]["message"].as_str().unwrap().contains("can't write to"), "{said:?}");
    b.is_all("1.0.0");
}

/// Installed while no recorder ran: the first start is watched from beside it, so one that crashes is gone back on there too.
#[test]
fn a_first_start_is_watched() {
    let b = Bench::new("first start");
    let (config, port) = (b.config().display().to_string(), b.port.to_string());
    for (fault, version) in [("exit", "1.0.0"), ("", "2.0.0")] {
        b.release("2.0.0", Made { fault, ..Default::default() });
        let out = b.command(&["update", "--config", &config, "--port", &port]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        b.is_all("2.0.0");
        let mut r = b.start_as(version, &[]);
        b.is_all(version);
        assert!(r.child.as_mut().unwrap().try_wait().unwrap().is_none());
        b.quit(version);
        assert!(r.ends(), "{}", b.log());
        // (What watched is the new version's program: gone back on, that's left until it has ended.)
        let _r = b.start_as(version, &[]);
        b.cleared();
        b.is_all(version);
    }
}

/// The recorder opened again while the new version is on trial waits, and finds it running.
#[test]
fn a_recorder_opened_again_meanwhile_leaves_the_update_alone() {
    let b = Bench::new("again");
    let _r = b.start(&[]);
    updated(&b, Made { fault: "late", ..Default::default() });
    b.until("2.0.0 is on trial", || b.note().filter(|n| n.starts == 1));
    let mut again = Running { child: Some(b.recorder(&[]).spawn().unwrap()), over: Arc::default() };
    assert!(again.ends() && b.log().contains("is already running"), "{}", b.log());
    b.records("2.0.0");
    b.is_all("2.0.0");
}

/// The power goes: at each step of the swap and of the trial after it, what's on the disk starts something that records.
#[test]
fn a_power_cut_leaves_something_that_works() {
    let b = Bench::new("power");
    let v1 = b.installed();
    let folder = b.of(".trunk-pro-update-1-1");
    let old = folder.join("old");
    let cut = |b: &Bench| {
        std::fs::create_dir_all(&old).unwrap();
        let note = Note { from: "1.0.0".into(), to: "2.0.0".into(), program: b.program(), folder: folder.clone(), old: old.clone(), recording: Some(true), wait_s: 180, ..Default::default() };
        note.write(&b.data().join("update.json")).unwrap();
        // (The launcher is the new one already.)
        std::fs::rename(b.launcher(), old.join(LAUNCHER)).unwrap();
        std::fs::write(b.launcher(), launcher("2.0.0")).unwrap();
    };
    let is_back = |b: &Bench| {
        b.answers("1.0.0");
        b.records("1.0.0");
        b.cleared();
        b.is_all("1.0.0");
        assert_eq!(b.installed(), v1);
    };
    // The launcher replaced, trunk-pro.exe not yet.
    cut(&b);
    let r = b.start(&[]);
    is_back(&b);
    drop(r);
    // trunk-pro.exe between its two names: the launcher finds it.
    if real_launcher().is_some() {
        cut(&b);
        std::fs::rename(b.program(), old.join(PROGRAM)).unwrap();
        b.launched(&[]);
        is_back(&b);
        end(b.starts().last().unwrap().1, &b.dir);
    }
    // The new version on trial, and the old one beside it.
    let _r = b.start(&[]);
    updated(&b, Made { fault: "deaf", ..Default::default() });
    b.until("2.0.0 is on trial", || b.note().filter(|n| n.starts == 1));
    b.starts().iter().for_each(|(_, pid)| end(*pid, &b.dir));
    b.until("the power is off", || b.starts().iter().all(|(_, p)| !runs(*p)).then_some(()));
    b.is_all("2.0.0");
    let _r = b.start(&[]);
    b.records("1.0.0");
    b.until("both are back", || (b.installed() == v1).then_some(()));
    b.is_all("1.0.0");
}

/// Whose windows for an icon by the clock there are, of those that are `like` that.
fn with_windows(like: impl Fn(HWND) -> bool) -> Vec<u32> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (class, title) = (wide("TrunkRecorderPro"), wide("Trunk Recorder Pro (tray)"));
    let (mut window, mut found) = (std::ptr::null_mut(), Vec::new());
    loop {
        // SAFETY: strings that are 0-ended and outlive the call.
        window = unsafe { FindWindowExW(std::ptr::null_mut(), window, class.as_ptr(), title.as_ptr()) };
        if window.is_null() {
            return found;
        }
        let mut pid = 0;
        // SAFETY: a number to be filled in.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if like(window) {
            found.push(pid);
        }
    }
}

/// Whether `window` has its icon there now.
fn has_icon(window: HWND) -> bool {
    let id = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: window, uID: 1, guidItem: GUID::from_u128(0) };
    let mut at = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: plain data that outlives the call.
    unsafe { Shell_NotifyIconGetRect(&id, &mut at) == 0 }
}

/// Started by the launcher, updated, gone back on in each way, updated again and quit: `shown` (whose icons, or windows, there
/// are) is the running version's alone, and at no time two.
fn from_the_launcher(b: &Bench, shown: impl Fn() -> Vec<u32> + Sync) {
    let only = |what: &str| {
        let of = b.until(what, || Some(shown()).filter(|w| w.len() == 1 && Some(&w[0]) == b.starts().last().map(|(_, p)| p)));
        println!("{what}: one icon, of process {}", of[0]);
    };
    b.launched(&[]);
    b.answers("1.0.0");
    b.greeted("1.0.0").0.record();
    only("1.0.0, from the launcher");
    for (version, fault, then) in [("2.0.0", "", "2.0.0"), ("3.0.0", "exit", "2.0.0"), ("3.0.0", "abort", "2.0.0"), ("3.0.0", "crash", "2.0.0"), ("3.0.0", "", "3.0.0")] {
        let (from, before) = (b.versions().last().unwrap().clone(), b.starts().len());
        b.release(version, Made { fault, ..Default::default() });
        let (most, done, began) = (AtomicUsize::new(0), AtomicBool::new(false), Instant::now());
        let took = std::thread::scope(|s| {
            s.spawn(|| {
                // (For so long at most: the test may have failed meanwhile.)
                while !done.load(Ordering::SeqCst) && began.elapsed() < LONG * 2 {
                    most.fetch_max(shown().len(), Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            b.greeted(&from).0.update();
            let t = Instant::now();
            b.until("the version that's to run does", || (b.starts().len() > before && b.versions().last().unwrap() == then && b.note().is_none()).then_some(()));
            b.answers(then);
            let took = t.elapsed();
            b.cleared();
            done.store(true, Ordering::SeqCst);
            took
        });
        assert_eq!(most.into_inner(), 1, "never two at once");
        only(&format!("{from} to {version} ({}), {then} after {:.1} s", if fault.is_empty() { "well" } else { fault }, took.as_secs_f64()));
        b.is_all(then);
        b.records(then);
        let last = b.starts().last().unwrap().1;
        b.until("only that one runs", || b.starts().iter().all(|(_, p)| runs(*p) == (*p == last)).then_some(()));
    }
    std::thread::sleep(Duration::from_secs(std::env::var("TRP_TEST_SHOW").ok().and_then(|s| s.parse().ok()).unwrap_or(0)));
    b.quit("3.0.0");
    b.until("none is left", || (shown().is_empty() && b.starts().iter().all(|(_, p)| !runs(*p))).then_some(()));
    println!("quit: no icon and no process left");
}

/// The same with the icon itself, for which somebody has to be signed in at the screen. (`TRP_TEST_SHOW`: how many seconds it
/// stays there at the end, to look at.)
#[test]
#[ignore]
fn on_the_desktop() {
    assert!(with_windows(has_icon).is_empty(), "a recorder with an icon runs here already");
    let b = Bench::new("desktop é");
    from_the_launcher(&b, || with_windows(has_icon));
}

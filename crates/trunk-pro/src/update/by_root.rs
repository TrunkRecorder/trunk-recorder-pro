//! An install that's root's, as `install.sh` makes one (/usr/local/bin): the recorder's user can't replace the program there,
//! so `sudo trunk-pro update` does, and every recorder running from it goes over to the new version.
//!
//! Each side does what's its own. Root's command ([`root`]) reads and writes nothing of a recorder's: not its config, its
//! note or its store, and no such thing of root's either. The recorder ([`recorder`]) changes nothing of the install. In turn:
//!
//! | Root's command | Each recorder |
//! |---|---|
//! | gets the release, checked and unpacked beside the install, and calls | comes to its socket ([`given::door`]) |
//! | `Try` | tries it, as its own user with its own config: `Can`, with what there is to know first, or `Cannot` |
//! | asks the person, if there's something to know; then `GoOn` | writes its note, stops recording, copies its store: `Stopped` |
//! | puts the new version in place once all have: `Restart` | starts again, in the same process |
//! | waits | on trial ([`super::back`]), then `Well`; or `NotWell`: it has to go back |
//! | all are: `Done`, and the old version goes. One isn't: it puts the old one back, `IsBack`, and tells the others, `GoBack` | goes on; or starts the old version |
//!
//! `Never` ends it before anything is replaced: they record on. If root's command dies, each recorder goes by what's there:
//! undone if the program wasn't replaced, on trial if it was; a new version that isn't well is then left for the old one
//! where that's kept ([`super::back::put_back`]).
//!
//! **Calling** is `SIGURG`, whose default is to be ignored, so it ends nothing. Root also calls only those that are
//! listening for it ([`running`]): a recorder from before this isn't called, and is said to need a restart by hand. A
//! signal comes from root or from the recorder's own user, no one else. It only has the recorder look at the socket, which is in a folder
//! where only root can put one, and it checks that root is who listens there. What it's then told to run is what
//! replaced its own program, and that's root's to choose anyway.
//!
//! What's said is a line of JSON each. The new version talks to the old one's command, so what's here stays readable to both.

mod recorder;
pub mod root;

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::given;

pub use recorder::{called, put_back, settled, stopped};

/// The signal root calls with.
pub const CALL: i32 = libc::SIGURG;
/// Most of a line.
const MOST: usize = 1 << 20;
/// How long the other side may take to read what it's told.
const TELLING: Duration = Duration::from_secs(10);

/// What a recorder says. `note`: where its note is ([`super::note::file`]), which is how it's known from one version to the next.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "says", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Says {
    Here { note: PathBuf, version: String },
    Can { findings: Vec<String>, wait_s: u64 },
    Cannot { why: String },
    Stopped,
    Well { note: PathBuf },
    NotWell { note: PathBuf, why: String },
    /// Quit, or stopped as a service is, before it was known to be well.
    Quit { note: PathBuf },
}

/// What root's command says.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "says", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Told {
    /// `version` is unpacked at `new`, in the update's `folder`, to take the place of `program`.
    Try { version: String, program: PathBuf, folder: PathBuf, new: PathBuf },
    GoOn,
    Restart,
    Never { why: String },
    Done,
    GoBack { why: String },
    IsBack,
}

/// Who's at the other end.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Peer {
    uid: u32,
    pid: u32,
}

/// A connection between the two.
struct Line {
    s: UnixStream,
    peer: Peer,
    had: Vec<u8>,
}

impl Line {
    fn of(s: UnixStream) -> Option<Line> {
        // (On a Mac one that's accepted is as the socket was: not to be waited on.)
        s.set_nonblocking(false).ok()?;
        s.set_write_timeout(Some(TELLING)).ok()?;
        Some(Line { peer: peer(&s)?, s, had: Vec::new() })
    }

    /// To root's command. None: there's none waiting, or it isn't root who does.
    fn to_root() -> Option<Line> {
        let line = Line::of(UnixStream::connect(given::door()).ok()?)?;
        given::is_root(line.peer.uid).then_some(line)
    }

    fn say(&mut self, what: &impl Serialize) -> Result<(), String> {
        let mut line = serde_json::to_vec(what).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.s.write_all(&line).map_err(|e| e.to_string())
    }

    /// The next thing said, `within` so long.
    fn hear<T: DeserializeOwned>(&mut self, within: Duration) -> Result<T, String> {
        let by = Instant::now() + within;
        loop {
            if let Some(end) = self.had.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.had.drain(..=end).collect();
                return serde_json::from_slice(&line).map_err(|e| format!("what it said isn't understood ({e})"));
            }
            let left = by.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("it didn't answer in time".into());
            }
            // (A Mac refuses it once the other end has gone: what that said last is still there to read, at once.)
            let _ = self.s.set_read_timeout(Some(left));
            let mut b = [0; 4096];
            match self.s.read(&mut b) {
                Ok(0) => return Err("it ended".into()),
                Ok(n) => self.had.extend_from_slice(&b[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(format!("it ended ({e})")),
            }
            if self.had.len() > MOST {
                return Err("it said more than can be".into());
            }
        }
    }
}

/// Root's socket, for as long as its command is at it.
struct Door {
    l: UnixListener,
    at: PathBuf,
}

impl Door {
    /// Err: another update is under way, or there can't be a socket.
    fn open() -> Result<Door, String> {
        let at = given::door();
        if UnixStream::connect(&at).is_ok() {
            return Err("Another update is under way: let that finish.".into());
        }
        // (One left by a command that was killed.)
        trunk_app::files::remove_file(&at)?;
        let open = || -> std::io::Result<UnixListener> {
            let l = UnixListener::bind(&at)?;
            l.set_nonblocking(true)?;
            // (For the recorders' users to come to. Who came is looked at.)
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o666))?;
            Ok(l)
        };
        match open() {
            Ok(l) => Ok(Door { l, at }),
            Err(e) => Err(format!("{}, where recorders are told of an update, can't be made ({}).", at.display(), e)),
        }
    }

    /// The next who comes, `within` so long.
    fn next(&self, within: Duration) -> Option<Line> {
        let by = Instant::now() + within;
        loop {
            if let Ok((s, _)) = self.l.accept() {
                return Line::of(s);
            }
            if Instant::now() >= by {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.at);
    }
}

#[cfg(target_os = "linux")]
fn peer(s: &UnixStream) -> Option<Peer> {
    let mut c = libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: a plain structure and its size, as the option takes.
    let got = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &mut len) } == 0;
    got.then(|| Peer { uid: c.uid, pid: c.pid as u32 })
}

/// (For the tests on a Mac.)
#[cfg(not(target_os = "linux"))]
fn peer(s: &UnixStream) -> Option<Peer> {
    let (mut uid, mut gid, mut pid, mut len) = (u32::MAX, u32::MAX, 0i32, size_of::<i32>() as libc::socklen_t);
    // SAFETY: plain numbers and their size, as both take.
    let got = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) == 0 && libc::getsockopt(s.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len) == 0 };
    got.then_some(Peer { uid, pid: pid as u32 })
}

/// A recorder running from a program.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub pid: u32,
    pub uid: u32,
    /// It listens for a call, and is the program that's there now. (Not: it's from before recorders did, or the program was
    /// replaced since it started.)
    pub knows: bool,
}

/// The recorders running from `program`, whoever's they are.
#[cfg_attr(test, allow(dead_code))]
#[cfg(target_os = "linux")]
pub fn running(program: &Path) -> Vec<Running> {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let (this, root) = (id(program), id(Path::new("/")));
    let one = |pid: u32| {
        let proc = Path::new("/proc").join(pid.to_string());
        let exe = std::fs::read_link(proc.join("exe")).ok()?;
        let exe = exe.to_str()?.trim_end_matches(" (deleted)");
        // (Also one that runs from where an update kept it. Another system's, in a container here, has the same path on another disk.)
        let kept = Path::new(exe).strip_prefix(program.parent()?).is_ok_and(|p| p.to_string_lossy().starts_with(super::ready::FOLDER));
        if Path::new(exe) != program && !kept || id(&proc.join("root")) != root {
            return None;
        }
        let args = std::fs::read(proc.join("cmdline")).ok()?;
        let status = std::fs::read_to_string(proc.join("status")).ok()?;
        let of = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).map(str::trim);
        records(&args).then_some(())?;
        Some(Running { pid, uid: of("Uid:")?.split_whitespace().nth(1)?.parse().ok()?, knows: id(&proc.join("exe")) == this && catches(of("SigCgt:")?, CALL) })
    };
    std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|pid| *pid != std::process::id()).filter_map(one).collect()
}

/// Whether a program started with `args` (each 0-ended, its own name first) is a recorder, not one of its other commands.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn records(args: &[u8]) -> bool {
    args.split(|b| *b == 0).nth(1).is_none_or(|a| a.is_empty() || a == b"serve" || a.starts_with(b"--"))
}

/// Whether `mask` (/proc's, in hex: the signals a process has a handler for) has `signal`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn catches(mask: &str, signal: i32) -> bool {
    u64::from_str_radix(mask, 16).is_ok_and(|m| m >> (signal - 1) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each side says is read by the other version's: these are as the first that had them wrote them, with something of
    /// a later one's in one.
    #[test]
    fn what_is_said_reads_as_it_did() {
        for t in [
            r#"{"says":"here","note":"/c/update.json","version":"0.9.2"}"#,
            r#"{"says":"can","findings":["a"],"waitS":180}"#,
            r#"{"says":"cannot","why":"a"}"#,
            r#"{"says":"stopped"}"#,
            r#"{"says":"well","note":"/c/update.json"}"#,
            r#"{"says":"notWell","note":"/c/update.json","why":"a"}"#,
            r#"{"says":"quit","note":"/c/update.json"}"#,
        ] {
            assert_eq!(serde_json::to_string(&serde_json::from_str::<Says>(t).unwrap()).unwrap(), t);
        }
        for t in [
            r#"{"says":"try","version":"0.9.3","program":"/b/trunk-pro","folder":"/b/.u","new":"/b/.u/new"}"#,
            r#"{"says":"goOn"}"#,
            r#"{"says":"restart"}"#,
            r#"{"says":"never","why":"a"}"#,
            r#"{"says":"done"}"#,
            r#"{"says":"goBack","why":"a"}"#,
            r#"{"says":"isBack"}"#,
        ] {
            assert_eq!(serde_json::to_string(&serde_json::from_str::<Told>(t).unwrap()).unwrap(), t);
        }
        assert!(matches!(serde_json::from_str(r#"{"says":"well","note":"/c/update.json","since":12}"#), Ok(Says::Well { .. })));
    }

    /// Two lines sent at once are heard one by one, what isn't one isn't waited on for long, and one that ends is known to have.
    #[test]
    fn a_line_is_heard_whole() {
        let (a, b) = UnixStream::pair().unwrap();
        let (mut a, mut b) = (Line::of(a).unwrap(), Line::of(b).unwrap());
        assert_eq!(a.peer, Peer { uid: unsafe { libc::geteuid() }, pid: std::process::id() });
        a.s.write_all(b"{\"says\":\"goOn\"}\n{\"says\":\"rest").unwrap();
        assert!(matches!(b.hear(TELLING), Ok(Told::GoOn)));
        assert_eq!(b.hear::<Told>(Duration::from_millis(50)).unwrap_err(), "it didn't answer in time");
        a.s.write_all(b"art\"}\nhello\n").unwrap();
        assert!(matches!(b.hear(TELLING), Ok(Told::Restart)));
        assert!(b.hear::<Told>(TELLING).unwrap_err().contains("isn't understood"));
        let long = std::thread::spawn(move || a.s.write_all(&vec![b'a'; MOST + 10_000]));
        assert_eq!(b.hear::<Told>(TELLING).unwrap_err(), "it said more than can be");
        drop(b);
        let _ = long.join();
        let (a, b) = UnixStream::pair().unwrap();
        drop(a);
        assert_eq!(Line { s: b, peer: Peer { uid: 0, pid: 0 }, had: Vec::new() }.hear::<Told>(TELLING).unwrap_err(), "it ended");
    }

    #[test]
    fn a_recorder_is_told_from_the_program_s_other_commands() {
        for args in ["trunk-pro\0", "trunk-pro\0serve\0--no-open\0", "/usr/local/bin/trunk-pro\0--config\0/c.json\0"] {
            assert!(records(args.as_bytes()), "{args:?}");
        }
        for args in ["trunk-pro\0update\0", "trunk-pro\0plugin\0run\0openmhz\0", "trunk-pro\0replay\0a.cu8\0--center\0"] {
            assert!(!records(args.as_bytes()), "{args:?}");
        }
        // (A recorder's, as /proc has it, with SIGURG, 23, and without.)
        assert!(catches("0000000100404002", 23) && !catches("0000000100004002", 23) && !catches("", 23));
    }

    /// A program that stands in for a recorder: this one, by the name it's given, listening for a call or not, till it's killed.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn as_a_recorder() {
        let Ok(listens) = std::env::var("TRP_TEST_LISTENS") else { return };
        extern "C" fn called(_: i32) {}
        if listens == "yes" {
            // SAFETY: a handler that does nothing.
            unsafe { libc::signal(CALL, called as extern "C" fn(i32) as libc::sighandler_t) };
        }
        println!("there");
        std::thread::sleep(Duration::from_secs(120));
    }

    /// The recorders of a program are found, whether they listen for a call, and none is ended by one.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_recorders_that_know_the_call_are_found() {
        use std::io::BufRead;
        use std::process::{Child, Command, Stdio};
        struct Ends(Child);
        impl Drop for Ends {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let dir = crate::db::TestDir::new("update-running");
        let program = dir.canonicalize().unwrap().join("trunk-pro");
        let this = std::env::current_exe().unwrap();
        // (By a program of its own, as `e2e.rs` makes its: one that was open here to be written may not run.)
        assert!(std::fs::hard_link(&this, &program).is_ok() || Command::new("cp").arg(&this).arg(&program).status().unwrap().success());
        let start = |listens: &str| {
            let mut c = Command::new(&program).args(["--exact", "update::by_root::tests::as_a_recorder", "--ignored", "--nocapture"]).env("TRP_TEST_LISTENS", listens).stdout(Stdio::piped()).spawn().unwrap();
            let there = std::io::BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok).any(|l| l.ends_with("there"));
            assert!(there);
            Ends(c)
        };
        let (mut one, mut two) = (start("yes"), start("no"));
        let found = || {
            let mut all: Vec<_> = running(&program).into_iter().map(|r| (r.pid, r.uid, r.knows)).collect();
            all.sort();
            all
        };
        let uid = unsafe { libc::geteuid() };
        let are = |knows: bool| {
            let mut all = vec![(one.0.id(), uid, knows), (two.0.id(), uid, false)];
            all.sort();
            all
        };
        assert_eq!(found(), are(true));
        assert!(running(&this).iter().all(|r| r.pid != one.0.id()), "another program's");
        // A call ends neither, listening or not.
        for c in [&one, &two] {
            assert_eq!(unsafe { libc::kill(c.0.id() as i32, CALL) }, 0);
        }
        std::thread::sleep(Duration::from_millis(200));
        // Once the program is replaced they run one that's gone: not to be told to start again as they are.
        std::fs::write(dir.join("new"), "another").unwrap();
        std::fs::rename(dir.join("new"), &program).unwrap();
        assert_eq!(found(), are(false));
        assert!(one.0.try_wait().unwrap().is_none() && two.0.try_wait().unwrap().is_none());
    }
}

//! Updates from end to end, with real processes: a recorder installed in a folder of the test's own, recording from a file,
//! is asked for an update over its WebSocket as a browser asks; the "release" comes from a web server of the test's; and
//! what's looked at is what a person would see: which version answers, whether it records, what's left on the disk.
//!
//! The programs are this test program itself. What's installed as `trunk-pro` is a script ([`Bench::script`]) that says in
//! the environment which version it is and what goes wrong with it, and becomes this program running [`as_trunk_pro`], which is
//! `main` from there on. So the code that's tested is what's built, but for `stand_in.rs` in `given.rs`'s place; and nothing
//! of a build can be told to go wrong.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use super::note::Note;
use super::stand_in::asset;
use crate::db::schema::SCHEMA_VERSION;
use crate::db::{sqlite, TestDir};
use crate::store::tests::tar_gz;
use crate::toolkit::sha256_hex;

/// How long anything here may take: far more than it does, on a computer busy with every other test.
const LONG: Duration = Duration::from_secs(120);

/// The recorder's program, run by a script of [`Bench::script`]: `main`, with the arguments the script was given. (By itself,
/// as `--ignored` runs it: nothing.)
#[test]
#[ignore]
fn as_trunk_pro() {
    let Ok(args) = std::env::var("TRP_TEST_ARGV") else { return };
    let args: Vec<String> = args.lines().map(String::from).collect();
    let recorder = args.first().is_none_or(|a| a.starts_with("--"));
    let mut held = Vec::new();
    if recorder {
        let starts = std::env::var("TRP_TEST_STARTS").unwrap();
        let first = !std::fs::read_to_string(&starts).unwrap_or_default().lines().any(|l| l.starts_with(&format!("{} ", super::version())));
        // (In one write: it's read meanwhile.)
        std::fs::OpenOptions::new().create(true).append(true).open(starts).unwrap().write_all(format!("{} {}\n", super::version(), std::process::id()).as_bytes()).unwrap();
        let config = PathBuf::from(args.iter().skip_while(|a| *a != "--config").nth(1).unwrap());
        let data = config.parent().unwrap();
        let later = |f: fn()| {
            std::thread::spawn(move || {
                while !super::trying() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(100));
                f()
            });
        };
        match std::env::var("TRP_TEST_FAULT").unwrap_or_default().as_str() {
            "" => {}
            "fatal" => later(|| crate::fatal("made to fail")),
            "exit" => later(|| std::process::exit(9)),
            "abort" => later(|| std::process::abort()),
            // (What nothing in it can catch.)
            "killed" => later(|| {
                // SAFETY: none: it's what's wanted.
                unsafe { libc::raise(libc::SIGKILL) };
            }),
            // (Nothing in it runs any more, so it can't give up by itself, and its port and its store stay held.)
            "frozen" => later(|| {
                // SAFETY: none: it's what's wanted.
                unsafe { libc::raise(libc::SIGSTOP) };
            }),
            "crash" => later(|| {
                // SAFETY: none: it's what's wanted.
                unsafe { std::ptr::null_mut::<u32>().add(4).write_volatile(1) }
            }),
            // (Once it has answered for a while.)
            "fatal later" => later(|| {
                answered();
                std::thread::sleep(Duration::from_secs(2));
                crate::fatal("made to fail")
            }),
            // (What it had open outlasts it for a moment, as on a Mac it may.)
            "holds its port" | "holds its store" => later(|| {
                let port = answered();
                keep_open(Some(port).filter(|_| std::env::var("TRP_TEST_FAULT").unwrap() == "holds its port"));
                Command::new("sleep").arg("2").spawn().unwrap();
                crate::fatal("made to fail")
            }),
            // (Its web server comes late, or never: something has its port.)
            "late" if !first => {}
            fault @ ("deaf" | "late") => {
                let port = args.iter().skip_while(|a| *a != "--port").nth(1).unwrap();
                let l = loop {
                    match TcpListener::bind(format!("127.0.0.1:{port}")) {
                        Ok(l) => break l,
                        Err(_) => std::thread::sleep(Duration::from_millis(20)),
                    }
                };
                if fault == "late" {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(3));
                        drop(l)
                    });
                } else {
                    held.push(l);
                }
            }
            // (It can't record: its keys are gone, till the old version's script puts them back.)
            "keys" => std::fs::rename(data.join("keys.json"), data.join("keys.json.gone")).unwrap(),
            // (It changes the store, as a version with a newer format does, and then something is wrong with it.)
            "store" => {
                newer_store(data);
                later(|| crate::fatal("made to fail"));
            }
            "store, and well" => newer_store(data),
            other => panic!("no fault {other}"),
        }
    }
    crate::run(args);
}

/// Wait until the recorder this process is answers. Its port.
fn answered() -> u16 {
    let args = std::env::var("TRP_TEST_ARGV").unwrap();
    let port: u16 = args.lines().skip_while(|a| *a != "--port").nth(1).unwrap().parse().unwrap();
    while super::answering(([127, 0, 0, 1], port).into()).is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    port
}

/// The socket this process listens on `port` with, or (none) the files it has open, stay open in what it starts from now on.
/// (Nothing else: some of what macOS opens for a program may not be left open, and ends it.)
fn keep_open(port: Option<u16>) {
    for fd in 3..256 {
        // SAFETY: asks of a descriptor what it is, and clears a flag of it.
        unsafe {
            let (mut s, mut at): (libc::stat, libc::sockaddr_in) = (std::mem::zeroed(), std::mem::zeroed());
            let mut len = size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let keep = match port {
                Some(port) => libc::getsockname(fd, (&raw mut at).cast(), &mut len) == 0 && at.sin_port == port.to_be(),
                None => libc::fstat(fd, &mut s) == 0 && s.st_mode & libc::S_IFMT == libc::S_IFREG,
            };
            if keep {
                libc::fcntl(fd, libc::F_SETFD, 0);
            }
        }
    }
}

/// The store in `data` at a newer version's format, with something of its own in it.
fn newer_store(data: &Path) {
    let c = rusqlite::Connection::open(data.join("trunk-pro.sqlite")).unwrap();
    c.execute_batch(&format!("pragma journal_mode = wal; begin; create table later (x); delete from meta; pragma user_version = {}; commit", SCHEMA_VERSION + 1)).unwrap();
}

/// How a repository's latest release is asked for, whichever it is.
const LATEST: &str = "/releases/latest";

/// GitHub, as far as an update asks it: the latest release and its files.
struct Releases {
    at: String,
    /// They're a Mac's ([`mac`]).
    mac: bool,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl Releases {
    fn new(mac: bool) -> Releases {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let files: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
        let served = files.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let served = served.clone();
                std::thread::spawn(move || answer(s, &served));
            }
        });
        Releases { at, mac, files }
    }

    /// The latest release is `version`, its one file `data`, whose checksum is said to be `sum`.
    fn latest(&self, version: &str, data: Vec<u8>, sum: &str) {
        let name = if self.mac { format!("trunk-pro-{version}-macos.dmg") } else { asset(version) };
        let file = |n: &str| json!({ "name": n, "browser_download_url": format!("{}/{version}/{n}", self.at) });
        let release = json!({ "tag_name": format!("v{version}"), "html_url": format!("{}/{version}", self.at), "assets": [file(&name), file("SHA256SUMS")] });
        *self.files.lock().unwrap() = BTreeMap::from([
            (LATEST.to_string(), release.to_string().into_bytes()),
            (format!("/{version}/SHA256SUMS"), format!("{sum}  {name}\n").into_bytes()),
            (format!("/{version}/{name}"), data),
        ]);
    }
}

fn answer(mut s: TcpStream, files: &Mutex<BTreeMap<String, Vec<u8>>>) {
    let mut head = Vec::new();
    let mut b = [0; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(n @ 1..) => head.extend_from_slice(&b[..n]),
            _ => return,
        }
    }
    let path = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap_or_default().to_string();
    let path = if path.ends_with(LATEST) { LATEST.to_string() } else { path };
    let (status, body) = files.lock().unwrap().get(&path).map_or(("404 Not Found", Vec::new()), |f| ("200 OK", f.clone()));
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = s.write_all(&body);
}

/// A port nothing listens on, for one test's recorders: below those the system gives out by itself, so nothing is given it
/// while a recorder is between two of its versions. (Asked by connecting, not by listening on it: on a Mac a program that
/// another test starts at that moment would be left with the port.)
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    /// The first of the hundred that are this program's for as long as it runs, by its lock on a file: the tests may run
    /// more than once at a time (of two worktrees, say).
    static OURS: OnceLock<(u16, std::fs::File)> = OnceLock::new();
    let (first, _) = OURS.get_or_init(|| {
        let of = |n: u16| {
            let f = std::fs::File::create(std::env::temp_dir().join(format!("trunk-pro-test-ports-{n}"))).ok()?;
            f.try_lock().ok().map(|()| (20_000 + n * 100, f))
        };
        // (From one that goes by its number, so that one after another don't all use the first.)
        (0..100).map(|n| (n + std::process::id() as u16 % 100) % 100).find_map(of).expect("a hundred ports no other tests use")
    });
    loop {
        let port = first + NEXT.fetch_add(1, Ordering::SeqCst) % 100;
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

/// A recorder installed for one test, its config and data, and the releases it updates from.
struct Bench {
    dir: TestDir,
    port: u16,
    releases: Releases,
    /// How it's restarted (`stand_in.rs`): `inPlace`, or in a process of its own ([`super::Restart::HandOver`]), `handOver`,
    /// `handOverAndStay` (the one that hands over stays as long as the other runs: [`super::Platform::stays`]) or `apart`.
    restart: &'static str,
    /// How long a new version has to be well, seconds: short where a test waits for that to be over.
    wait: u32,
}

/// What a release is made with.
#[derive(Clone, Copy, Default)]
struct Made<'a> {
    /// What goes wrong with it once it runs ([`as_trunk_pro`]).
    fault: &'a str,
    /// Lines of the script run before anything else.
    first: &'a str,
    /// What it answers at its trial (empty: what a recorder does).
    trial: &'a str,
}

impl Bench {
    /// 1.0.0, installed and set up to record. Nothing runs yet.
    fn new(name: &str) -> Bench {
        Bench::with(name, false)
    }

    /// The same, as what's updated is: a program by itself, or a Mac's app ([`mac`]).
    fn with(name: &str, mac: bool) -> Bench {
        let b = Bench { dir: TestDir::new(&format!("update-e2e-{name}")), port: free_port(), releases: Releases::new(mac), restart: "inPlace", wait: 180 };
        std::fs::create_dir_all(b.dir.join("install")).unwrap();
        std::fs::create_dir_all(b.data()).unwrap();
        // (20 minutes of nothing, played as a radio would give it: no room on the disk.)
        std::fs::File::create(b.data().join("air.cu8")).unwrap().set_len(20 * 60 * 2 * 240_000).unwrap();
        std::fs::write(b.data().join("keys.json"), r#"{ "keys": [{ "algId": "0xAA", "keyId": 1, "key": "1234567890" }] }"#).unwrap();
        b.configure(json!({}));
        b.install(&b.script("1.0.0", Made { first: r#"for a; do case "$a" in *config.json) d=$(dirname "$a"); if [ -f "$d/keys.json.gone" ]; then mv "$d/keys.json.gone" "$d/keys.json"; fi;; esac; done"#, ..Default::default() }));
        b
    }

    /// The config, with `more` in it.
    fn configure(&self, more: Value) {
        let mut cfg = json!({
            "sources": [{ "type": "file", "path": self.data().join("air.cu8"), "realtime": true, "centerHz": 155_000_000, "rateHz": 240_000 }],
            "conventional": [{ "shortName": "conv", "keys": "keys.json", "channels": [{ "freqHz": 155_050_000, "mode": "p25", "name": "Fire" }] }],
            "recording": { "captureDir": self.data().join("calls") },
            "server": { "advertise": false },
            "monitor": { "checkUpdates": false }
        });
        for (k, v) in more.as_object().unwrap() {
            cfg[k] = v.clone();
        }
        std::fs::write(self.config(), cfg.to_string()).unwrap();
    }

    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn config(&self) -> PathBuf {
        self.data().join("config.json")
    }

    fn program(&self) -> PathBuf {
        self.dir.join("install").join(if self.releases.mac { "Trunk Recorder Pro.app/Contents/MacOS/trunk-pro" } else { "trunk-pro" })
    }

    /// A program that is `version`, made as `m` says.
    fn script(&self, version: &str, m: Made) -> String {
        let trial = if m.trial.is_empty() { String::new() } else { format!("if [ \"$1 $2\" = \"update trial\" ]; then {}; exit; fi\n", m.trial) };
        format!(
            "#!/bin/sh\n{}\n{trial}export TRP_TEST_PROGRAM=\"$0\" TRP_TEST_VERSION={version} TRP_TEST_FAULT='{}'\nTRP_TEST_ARGV=$(printf '%s\\n' \"$@\")\nexport TRP_TEST_ARGV\nexec '{}' --exact update::e2e::as_trunk_pro --ignored --nocapture\n",
            m.first,
            m.fault,
            std::env::current_exe().unwrap().display()
        )
    }

    fn install(&self, script: &str) {
        #[cfg(target_os = "macos")]
        if self.releases.mac {
            return super::macos::tests::app(self.program().ancestors().nth(3).unwrap(), "1.0.0", script);
        }
        // (By a program of its own: were it open here to be written, whatever another test starts at that moment would have it
        // open too, and Linux doesn't run a file that is.)
        let made = self.dir.join("script");
        std::fs::write(&made, script).unwrap();
        assert!(Command::new("cp").arg(&made).arg(self.program()).status().unwrap().success());
        std::fs::set_permissions(self.program(), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Release `version`, made as `m` says. Its script.
    fn release(&self, version: &str, m: Made) -> String {
        let script = self.script(version, m);
        #[cfg(target_os = "macos")]
        if self.releases.mac {
            mac::release(self, version, &script, |_| {});
            return script;
        }
        let data = tar_gz(&[(&format!("trunk-pro-{version}/trunk-pro"), script.as_bytes()), (&format!("trunk-pro-{version}/README.md"), b"hi")], None);
        let sum = sha256_hex(&data);
        self.releases.latest(version, data, &sum);
        script
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.program());
        c.args(args).env("TRP_TEST_FROM", "someone/trunk-pro").env("TRP_TEST_GITHUB", &self.releases.at).env("TRP_TEST_STARTS", self.dir.join("starts")).stdin(Stdio::null());
        c.env("TRP_TEST_RESTART", self.restart).env("TRP_TEST_WAIT", self.wait.to_string());
        if self.releases.mac {
            c.env("TRP_TEST_PLATFORM", "mac");
        }
        c
    }

    /// The recorder's arguments, and `more`.
    fn recorder(&self, more: &[&str]) -> Command {
        let (config, port) = (self.config().display().to_string(), self.port.to_string());
        let mut c = self.command(&["--config", &config, "--port", &port, "--no-open"]);
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("log")).unwrap();
        c.args(more).stdout(log.try_clone().unwrap()).stderr(log);
        c
    }

    /// Started, and answering.
    fn start(&self, more: &[&str]) -> Running {
        self.start_as("1.0.0", more)
    }

    fn start_as(&self, version: &str, more: &[&str]) -> Running {
        let r = Running { child: Some(self.recorder(more).spawn().unwrap()), over: Arc::default() };
        self.answers(version);
        r
    }

    /// Started again each time it ends otherwise than well, as a service is.
    fn served(&self, more: &[&str]) -> Running {
        let over: Arc<AtomicBool> = Arc::default();
        let (mut c, done) = (self.recorder(more), over.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if c.spawn().unwrap().wait().unwrap().success() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        self.answers("1.0.0");
        Running { child: None, over }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }

    /// Wait for `what`; the log, if it doesn't come.
    #[track_caller]
    fn until<T>(&self, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let t = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(t.elapsed() < LONG, "not in {} s: {what}\nstarts:\n{}\nlog:\n{}", LONG.as_secs(), self.starts().iter().map(|(v, p)| format!("{v} {p}")).collect::<Vec<_>>().join("\n"), self.log());
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[track_caller]
    fn answers(&self, version: &str) {
        self.until(&format!("{version} answers"), || (super::answering(([127, 0, 0, 1], self.port).into()).as_deref() == Some(version)).then_some(()));
    }

    /// Each start of the recorder so far: its version and its process.
    fn starts(&self) -> Vec<(String, u32)> {
        let text = std::fs::read_to_string(self.dir.join("starts")).unwrap_or_default();
        text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(v, p)| Some((v.to_string(), p.parse().ok()?))).collect()
    }

    fn versions(&self) -> Vec<String> {
        self.starts().into_iter().map(|(v, _)| v).collect()
    }

    /// Connected to `version`, greeted. (Not the one that's on its way out.)
    #[track_caller]
    fn greeted(&self, version: &str) -> (Page, Vec<Value>) {
        self.until(&format!("{version} greets"), || Page::open(self.port).filter(|(_, m)| m.last().unwrap()["version"] == version))
    }

    /// Wait until the update is over and nothing of it is left: no note, no copy, no folder beside the install.
    #[track_caller]
    fn cleared(&self) {
        self.until("nothing of the update is left", || (self.left().is_empty() && !self.data().join("update.json").exists()).then_some(()));
    }

    /// What there is beside the program, and of copies beside the store.
    fn left(&self) -> Vec<String> {
        let names = |d: PathBuf| std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names(self.dir.join("install")).into_iter().filter(|n| n != "trunk-pro" && n != "Trunk Recorder Pro.app").chain(names(self.data()).into_iter().filter(|n| n.contains(".before-"))).collect()
    }

    fn installed(&self) -> String {
        std::fs::read_to_string(self.program()).unwrap()
    }

    /// The old version is back, in every way: it answers, it's what's installed, it records again without having been told to
    /// start, it says what happened, and nothing of the update is left.
    #[track_caller]
    fn is_back(&self, was: &str, why: &str) {
        self.answers("1.0.0");
        let (_, m) = self.greeted("1.0.0");
        assert!(m.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("calls")), "with its store: {}", self.log());
        let failed = m.iter().find(|m| m["type"] == "update").unwrap_or_else(|| panic!("it doesn't say what happened\n{}", self.log()));
        assert_eq!((&failed["stage"], &failed["version"]), (&json!("failed"), &json!("2.0.0")), "{failed}");
        let said = failed["message"].as_str().unwrap();
        assert!(said.starts_with("Trunk Recorder Pro 2.0.0 didn't work here, so 1.0.0 is back: ") && said.contains(why), "{said}");
        self.records("1.0.0");
        assert_eq!(self.installed(), was);
        self.cleared();
    }

    #[track_caller]
    fn records(&self, version: &str) {
        self.until(&format!("{version} records"), || Page::open(self.port).filter(|(_, m)| m.last().unwrap()["version"] == version && phase(m) == "running").map(|_| ()));
    }
}

/// How the recording is, by a greeting.
fn phase(greeting: &[Value]) -> &str {
    greeting.iter().rfind(|m| m["type"] == "state").unwrap()["phase"].as_str().unwrap()
}

/// The recorder's process, while it's the test's child.
struct Running {
    child: Option<Child>,
    over: Arc<AtomicBool>,
}

impl Running {
    fn id(&self) -> u32 {
        self.child.as_ref().unwrap().id()
    }

    fn signal(&self, s: i32) {
        // SAFETY: the test's own child, not waited for yet.
        unsafe { libc::kill(self.id() as i32, s) };
    }

    #[track_caller]
    fn ends(&mut self) -> bool {
        let (c, t) = (self.child.as_mut().unwrap(), Instant::now());
        loop {
            if let Some(s) = c.try_wait().unwrap() {
                return s.success();
            }
            assert!(t.elapsed() < LONG, "it didn't end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Bench {
    /// Whatever recorder the test's own started since, ended: by its id, if it's still one of them.
    fn drop(&mut self) {
        for _ in 0..2 {
            for (_, pid) in self.starts() {
                let is = Command::new("ps").args(["-o", "command=", "-p", &pid.to_string()]).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("update::e2e::as_trunk_pro"));
                if is {
                    // SAFETY: a process this test started.
                    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

/// A browser's connection to the recorder.
struct Page {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// The code it was closed with, once it was (0: none).
    closed: Option<u16>,
}

impl Page {
    /// Connected and greeted, or not.
    fn open(port: u16) -> Option<(Page, Vec<Value>)> {
        let (ws, _) = tungstenite::connect(format!("ws://127.0.0.1:{port}/api/ws")).ok()?;
        if let MaybeTlsStream::Plain(s) = ws.get_ref() {
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        }
        let mut p = Page { ws, closed: None };
        let mut greeting = Vec::new();
        loop {
            greeting.push(p.next()?);
            if greeting.last().unwrap()["type"] == "hello" {
                return Some((p, greeting));
            }
        }
    }

    fn next(&mut self) -> Option<Value> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(t)) => return serde_json::from_str(t.as_str()).ok(),
                Ok(Message::Close(f)) => {
                    self.closed = Some(f.map_or(0, |f| f.code.into()));
                    return None;
                }
                Ok(_) => {}
                Err(_) => {
                    self.closed.get_or_insert(0);
                    return None;
                }
            }
        }
    }

    fn send(&mut self, m: Value) {
        self.ws.send(Message::text(m.to_string())).unwrap();
    }

    /// The next message that is a `kind`.
    #[track_caller]
    fn wait(&mut self, kind: &str) -> Value {
        let t = Instant::now();
        loop {
            assert!(t.elapsed() < LONG, "no {kind} in {} s", LONG.as_secs());
            let m = self.next().unwrap_or_else(|| panic!("closed ({:?}) before a {kind}", self.closed));
            if m["type"] == kind {
                return m;
            }
        }
    }

    /// Start, and recording.
    #[track_caller]
    fn record(&mut self) {
        self.send(json!({ "type": "start" }));
        while self.wait("state")["phase"] != "running" {}
    }

    /// Quit. (Read to its end: closed with something unread, the connection can go without the recorder having heard it.)
    fn quit(mut self) {
        self.send(json!({ "type": "quit" }));
        while self.next().is_some() {}
    }

    /// Ask for the update: each `update` message till it's failed, waits, or closes the connection.
    fn update(&mut self) -> Vec<Value> {
        self.send(json!({ "type": "installUpdate" }));
        let mut said = Vec::new();
        while let Some(m) = self.next() {
            if m["type"] == "error" {
                return vec![m];
            }
            if m["type"] == "update" {
                said.push(m);
                if ["failed", "ready"].contains(&stage(said.last().unwrap())) {
                    break;
                }
            }
        }
        said
    }
}

fn stage(m: &Value) -> &str {
    m["stage"].as_str().unwrap()
}

fn stages(said: &[Value]) -> Vec<&str> {
    said.iter().map(stage).collect()
}

const ALL: [&str; 7] = ["finding", "downloading", "checking", "trying", "stopping", "installing", "restarting"];

/// Update a recorder that's recording (by hand: neither `--start` nor autoStart) to 2.0.0, made as `m` says: what it said.
#[track_caller]
fn updated(b: &Bench, m: Made) -> Vec<Value> {
    b.release("2.0.0", m);
    let (mut p, hello) = b.greeted("1.0.0");
    assert!(hello.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("update")));
    p.record();
    let said = p.update();
    assert_eq!(p.closed, Some(4005), "{said:?}\n{}", b.log());
    said
}

/// An update as it should go: recording till the new version is ready to take over, its connections told why they close, and
/// the new version recording again in the same process, by itself. What was kept goes once it's well.
#[test]
fn an_update_goes_on_recording() {
    let b = Bench::new("normal");
    let r = b.start(&[]);
    let was = b.greeted("1.0.0").1.last().unwrap()["startedAt"].as_u64().unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    let said = updated(&b, Made::default());
    assert_eq!(stages(&said), ALL);
    assert!(said[1..].iter().all(|m| m["version"] == "2.0.0"), "{said:?}");
    let (_, m) = b.greeted("2.0.0");
    assert!(m.last().unwrap()["startedAt"].as_u64().unwrap() > was, "this version's start, not the process's");
    assert!(!m.iter().any(|m| m["type"] == "update"), "nothing's left to say");
    b.records("2.0.0");
    b.cleared();
    assert_eq!(b.starts(), [("1.0.0".to_string(), r.id()), ("2.0.0".to_string(), r.id())], "the same process");
    assert_eq!(b.installed(), b.script("2.0.0", Made::default()));
    assert!(m.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("calls")), "its store is open");
    // And the next one from there.
    b.release("3.0.0", Made::default());
    let mut p = b.greeted("2.0.0").0;
    assert_eq!(stages(&p.update()), ALL);
    b.records("3.0.0");
    b.cleared();
    assert_eq!(b.starts().last(), Some(&("3.0.0".to_string(), r.id())));
}

/// The same where a program can't take over the process: the new version is started beside the old, which lets go of the
/// port and the store, waits until it's well, and ends.
#[test]
fn an_update_handed_over_goes_on_recording() {
    std::thread::scope(|s| ["handOver", "apart"].map(|restart| s.spawn(move || handed_over(restart))).into_iter().for_each(|t| t.join().unwrap()));
}

fn handed_over(restart: &'static str) {
    let mut b = Bench::new(restart);
    b.restart = restart;
    let mut r = b.start(&[]);
    assert_eq!(stages(&updated(&b, Made::default())), ALL);
    let (_, m) = b.greeted("2.0.0");
    assert!(m.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("calls")), "the old one let go of the store: {}", b.log());
    b.records("2.0.0");
    assert!(r.ends(), "the old one ends well");
    b.cleared();
    let starts = b.starts();
    assert!(starts.len() == 2 && starts[0].1 != starts[1].1, "{starts:?}");
    // (What it's started with next time doesn't name whom it replaced.)
    b.release("3.0.0", Made::default());
    let mut p = b.greeted("2.0.0").0;
    assert_eq!(stages(&p.update()), ALL);
    b.records("3.0.0");
    b.cleared();
}

/// Where something may be waiting for the process that hands over, it stays for as long as the one that took its place runs, and
/// ends as that does: after an update, after another, and after one that came to nothing.
#[test]
fn a_process_that_may_be_waited_for_stays() {
    let mut b = Bench::new("stays");
    b.restart = "handOverAndStay";
    let mut r = b.start(&[]);
    updated(&b, Made::default());
    b.records("2.0.0");
    b.cleared();
    b.release("3.0.0", Made { fault: "exit", ..Default::default() });
    let mut p = b.greeted("2.0.0").0;
    p.update();
    b.until("2.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "3.0.0", "2.0.0"]).then_some(()));
    b.records("2.0.0");
    b.cleared();
    assert!(r.child.as_mut().unwrap().try_wait().unwrap().is_none());
    b.greeted("2.0.0").0.quit();
    assert!(r.ends());
    let mut r = b.start_as("2.0.0", &[]);
    b.release("3.0.0", Made::default());
    b.greeted("2.0.0").0.update();
    b.answers("3.0.0");
    b.cleared();
    // SAFETY: a process this test started.
    unsafe { libc::kill(b.starts().last().unwrap().1 as i32, libc::SIGKILL) };
    assert!(!r.ends(), "it says that the other didn't end well");
}

/// Installed while no recorder ran, and started on a platform that watches from beside it: one that dies as nothing in it can
/// catch is gone back on all the same.
#[test]
fn a_first_start_is_watched_from_beside_it() {
    let mut b = Bench::new("watched");
    b.restart = "handOverAndStay";
    let was = b.installed();
    let (config, port) = (b.config().display().to_string(), b.port.to_string());
    // (The one that watches is a start of 2.0.0 too.)
    for (fault, versions) in [("killed", &["2.0.0", "2.0.0", "1.0.0"][..]), ("", &["2.0.0", "2.0.0", "1.0.0", "2.0.0", "2.0.0"])] {
        b.release("2.0.0", Made { fault, ..Default::default() });
        let out = b.command(&["update", "--config", &config, "--port", &port]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let mut r = Running { child: Some(b.recorder(&[]).spawn().unwrap()), over: Arc::default() };
        b.until("the version that's to run does", || (b.versions() == versions).then_some(()));
        b.answers(versions.last().unwrap());
        b.cleared();
        assert_eq!(b.installed() == was, fault == "killed");
        assert!(r.child.as_mut().unwrap().try_wait().unwrap().is_none(), "whoever started it still waits for it");
        b.greeted(versions.last().unwrap()).0.quit();
        assert!(r.ends());
    }
}

/// What wasn't recording doesn't start with the update, whatever it's started with; and a second one asked for meanwhile is refused.
#[test]
fn a_recorder_that_was_stopped_stays_stopped() {
    let b = Bench::new("stopped");
    let _r = b.start(&["--start"]);
    b.records("1.0.0");
    // (Its trial takes a while, to ask in.)
    b.release("2.0.0", Made { first: r#"if [ "$2" = trial ]; then sleep 1; fi"#, ..Default::default() });
    let mut p = b.greeted("1.0.0").0;
    p.send(json!({ "type": "stop" }));
    while p.wait("state")["phase"] != "idle" {}
    let mut q = b.greeted("1.0.0").0;
    p.send(json!({ "type": "installUpdate" }));
    while stage(&p.wait("update")) != "trying" {}
    assert!(q.update()[0]["message"].as_str().unwrap().contains("being installed already"));
    // (One that connects meanwhile hears where it is.)
    assert_eq!(b.greeted("1.0.0").1.iter().find(|m| m["type"] == "update").map(stage), Some("trying"));
    let (_, m) = b.greeted("2.0.0");
    assert_eq!(phase(&m), "idle");
    b.cleared();
    assert_eq!(phase(&b.greeted("2.0.0").1), "idle");
}

/// Whatever goes wrong before the new version is put in place leaves everything as it was: the program, the data, and the
/// recording, which goes on. And it says why.
#[test]
fn a_failure_before_the_swap_changes_nothing() {
    let b = Bench::new("before");
    let r = b.start(&[]);
    let mut p = b.greeted("1.0.0").0;
    p.record();
    let (was, answer) = (b.installed(), |version: &str, more: &str| format!(r#"echo '{{"version":"{version}","schema":{{"version":{SCHEMA_VERSION}}}{more}}}'"#));
    let mut fails = |why: &str, stages_were: &[&str]| {
        let said = p.update();
        assert_eq!(stages(&said), stages_were, "{why}: {said:?}");
        let message = said.last().unwrap()["message"].as_str().unwrap();
        assert!(message.contains(why), "{message}");
        assert_eq!(b.installed(), was, "{why}");
        assert!(b.left().is_empty() && !b.data().join("update.json").exists(), "{why}: {:?} is left", b.left());
        assert_eq!(phase(&b.greeted("1.0.0").1), "running", "{why}");
    };
    const TO_TRIAL: [&str; 5] = ["finding", "downloading", "checking", "trying", "failed"];
    fails("has no published release", &["finding", "failed"]);
    b.release("1.0.0", Made::default());
    fails("nothing newer to install", &["finding", "failed"]);
    b.release("0.9.9", Made::default());
    fails("nothing newer to install", &["finding", "failed"]);
    b.release("nightly", Made::default());
    fails("nothing newer to install", &["finding", "failed"]);
    // What comes isn't what the release says it is.
    let data = tar_gz(&[("trunk-pro", b.script("2.0.0", Made::default()).as_bytes())], None);
    b.releases.latest("2.0.0", data.clone(), &sha256_hex(b"another"));
    fails("doesn't match the release's SHA256SUMS", &["finding", "downloading", "failed"]);
    b.releases.latest("2.0.0", data, "");
    fails("isn't in its SHA256SUMS", &["finding", "downloading", "failed"]);
    // It's what the release says, and not a recorder for this computer.
    let odd = |entries: &[(&str, &[u8])], link: Option<&str>| {
        let data = tar_gz(entries, link);
        let sum = sha256_hex(&data);
        b.releases.latest("2.0.0", data, &sum);
    };
    odd(&[("trunk-pro-2.0.0/README.md", b"hi"), ("trunk-pro-2.0.0/other", b"hi")], None);
    fails("has no trunk-pro in it", &["finding", "downloading", "checking", "failed"]);
    odd(&[("../../trunk-pro", b"hi")], None);
    fails("unsafe path", &["finding", "downloading", "checking", "failed"]);
    odd(&[("pager/README.md", b"hi")], Some("/bin/sh"));
    fails("isn't allowed", &["finding", "downloading", "checking", "failed"]);
    odd(&[("trunk-pro-2.0.0/trunk-pro", b"\x7fELF not really"), ("trunk-pro-2.0.0/README.md", b"hi")], None);
    fails("2.0.0", &TO_TRIAL);
    // It is one, and its trial says it wouldn't do.
    for (trial, why) in [
        ("echo 'no such library' >&2; exit 1".to_string(), "no such library"),
        (answer("1.9.9", ""), "says it's 1.9.9"),
        (answer("2.0.0", r#","config":"it reads no such config""#), "wouldn't start with this config: it reads no such config"),
        (answer("2.0.0", r#","start":"it has no such radio""#), "wouldn't record with this config: it has no such radio"),
        (r#"echo '{"version":"2.0.0","schema":{"version":1}}'"#.to_string(), "doesn't read this version's call store"),
    ] {
        b.release("2.0.0", Made { trial: &trial, ..Default::default() });
        fails(why, &TO_TRIAL);
    }
    assert_eq!(b.starts(), [("1.0.0".to_string(), r.id())]);
}

/// What the platform refuses, or fails to put in place, is as it was: recording again where that had stopped for it.
#[test]
fn a_platform_that_fails_changes_nothing() {
    for (fails, why, last) in [("check", "fails to check", "checking"), ("replace", "couldn't be put in place", "installing")] {
        let b = Bench::new(fails);
        let mut c = b.recorder(&[]);
        let _r = Running { child: Some(c.env("TRP_TEST_PLATFORM", fails).spawn().unwrap()), over: Arc::default() };
        b.answers("1.0.0");
        let (was, mut p) = (b.installed(), b.greeted("1.0.0").0);
        p.record();
        b.release("2.0.0", Made::default());
        let said = p.update();
        let s = stages(&said);
        assert_eq!(s[s.len() - 2..], [last, "failed"], "{said:?}");
        assert!(said.last().unwrap()["message"].as_str().unwrap().contains(why), "{said:?}");
        b.records("1.0.0");
        assert_eq!(b.installed(), was);
        b.cleared();
        // (And Start works again: what the update held is let go of.)
        p.send(json!({ "type": "stop" }));
        while p.wait("state")["phase"] != "idle" {}
        p.record();
    }
}

/// A new version that ends as it starts, by a fatal error, a crash or an abort, isn't left dead with nothing to start it
/// again: the old one is back in the same process, recording.
#[test]
fn a_new_version_that_dies_is_gone_back_on() {
    std::thread::scope(|s| {
        for (fault, why) in [("fatal", "made to fail"), ("holds its port", "made to fail"), ("holds its store", "made to fail"), ("crash", "it stopped before it was ready"), ("abort", "it stopped before it was ready")] {
            s.spawn(move || {
                let b = Bench::new(&format!("dies-{}", fault.replace(' ', "-")));
                let (r, was) = (b.start(&[]), b.installed());
                updated(&b, Made { fault, ..Default::default() });
                b.until("2.0.0 ran", || b.versions().contains(&"2.0.0".into()).then_some(()));
                b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "1.0.0"]).then_some(()));
                b.is_back(&was, why);
                assert!(b.starts().iter().all(|(_, pid)| *pid == r.id()), "one process throughout: {:?}", b.starts());
            });
        }
    });
}

/// One that ends without a word is started again by what looks after it (systemd, say): that's its second start, so it goes back.
#[test]
fn a_new_version_started_a_second_time_goes_back() {
    let b = Bench::new("exits");
    let (_r, was) = (b.served(&[]), b.installed());
    updated(&b, Made { fault: "exit", ..Default::default() });
    b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "2.0.0", "1.0.0"]).then_some(()));
    b.is_back(&was, "it stopped before it was ready");
}

/// One that runs and never does what it's there for (its web server never answers, or it can't record) goes back too.
#[test]
fn a_new_version_that_is_never_well_goes_back() {
    std::thread::scope(|s| {
        for (fault, why) in [("deaf", "it hasn't got as far as its web server"), ("keys", "it didn't record: ")] {
            s.spawn(move || {
                let mut b = Bench::new(&format!("never-{fault}"));
                b.wait = 3;
                let (_r, was) = (b.start(&[]), b.installed());
                updated(&b, Made { fault, ..Default::default() });
                b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "1.0.0"]).then_some(()));
                b.is_back(&was, why);
            });
        }
    });
}

/// Handed over, the old version is still there: it sees the new one die or say it isn't well, and puts itself back.
#[test]
fn a_new_version_that_fails_beside_the_old_goes_back() {
    std::thread::scope(|s| {
        for (restart, fault, why) in [
            ("handOver", "fatal", "made to fail"),
            ("handOver", "killed", "it stopped before it was ready (signal: 9"),
            ("handOver", "exit", "it stopped before it was ready (exit status: 9)"),
            ("handOver", "deaf", "it hasn't got as far"),
            ("handOver", "store", "made to fail"),
            ("apart", "fatal", "made to fail"),
            ("apart", "killed", "it stopped before it was ready (its process is gone)"),
            ("apart", "frozen", "it wasn't ready in 3 s"),
        ] {
            s.spawn(move || {
                let mut b = Bench::new(&format!("{restart}-{fault}"));
                b.restart = restart;
                b.wait = if ["deaf", "frozen"].contains(&fault) { 3 } else { 180 };
                let (_r, was) = (b.start(&[]), b.installed());
                let trial = if fault == "store" { trial_of_a_newer_store("") } else { String::new() };
                updated(&b, Made { fault, trial: &trial, ..Default::default() });
                b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "1.0.0"]).then_some(()));
                b.is_back(&was, why);
            });
        }
    });
}

/// What a version answers at its trial that brings this one's store up to a newer format.
fn trial_of_a_newer_store(more: &str) -> String {
    format!(r#"echo '{{"version":"2.0.0","schema":{{"version":{},"upgrades":[{SCHEMA_VERSION}]}}{more}}}'"#, SCHEMA_VERSION + 1)
}

/// A new version that changes the call store's format has a copy made first. If it then fails, the store is as it was: what
/// was in it is there, and the old version uses it. If it's well, the copy goes.
#[test]
fn the_call_store_goes_back_with_the_old_version() {
    let trial = trial_of_a_newer_store("");
    for (fault, name) in [("store", "store-back"), ("store, and well", "store-on")] {
        let b = Bench::new(name);
        let _r = b.start(&[]);
        let was = b.installed();
        let mut p = b.greeted("1.0.0").0;
        p.send(json!({ "type": "setUnitName", "system": "conv", "unit": 7, "name": "Engine 7" }));
        p.wait("unitNameEdited");
        let said = updated(&b, Made { fault, trial: &trial, ..Default::default() });
        assert_eq!(stages(&said), ["finding", "downloading", "checking", "trying", "stopping", "copying", "installing", "restarting"]);
        let store = b.data().join("trunk-pro.sqlite");
        if fault == "store" {
            b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "1.0.0"]).then_some(()));
            b.is_back(&was, "made to fail");
            assert_eq!(sqlite::version_at(&store), Some(SCHEMA_VERSION));
            let m = b.greeted("1.0.0").1;
            assert!(m.iter().any(|m| m["type"] == "unitNames" && m.to_string().contains("Engine 7")), "what was in it is there");
        } else {
            b.greeted("2.0.0");
            b.cleared();
            assert_eq!(sqlite::version_at(&store), Some(SCHEMA_VERSION + 1), "the new version's, left alone");
        }
    }
}

/// What a version answers at its trial that would start the store afresh, and that a plugin doesn't work with.
fn findings() -> String {
    format!(r#"echo '{{"version":"2.0.0","schema":{{"version":{}}},"misfits":[{{"kind":"plugin","id":"pager","name":"Pager","why":"Needs an update from its author"}}]}}'"#, SCHEMA_VERSION + 1)
}

/// What's to be known first is said once the trial has found it, and it waits for a yes. Recording goes on meanwhile, and a
/// recorder that's quit then leaves nothing behind.
#[test]
fn what_is_to_be_known_first_waits_for_a_yes() {
    let trial = findings();
    let b = Bench::new("findings");
    let mut r = b.start(&[]);
    b.release("2.0.0", Made { trial: &trial, ..Default::default() });
    let mut p = b.greeted("1.0.0").0;
    p.record();
    let said = p.update();
    let ready = said.last().unwrap();
    assert_eq!((stage(ready), ready["findings"].as_array().map(Vec::len)), ("ready", Some(2)), "{ready}");
    assert!(ready["findings"][0].as_str().unwrap().contains("starts the call store afresh") && ready["findings"][1].as_str().unwrap().starts_with("The plugin Pager won't work with it."), "{ready}");
    let (_, m) = b.greeted("1.0.0");
    assert_eq!((phase(&m), m.iter().find(|m| m["type"] == "update")), ("running", Some(ready)));
    assert_eq!(b.left().len(), 1, "it's ready");
    // Quit instead: nothing is left, and nothing was changed.
    p.send(json!({ "type": "quit" }));
    assert!(r.ends());
    assert!(b.left().is_empty() && b.installed() == b.script("1.0.0", Made { first: b.installed().lines().nth(1).unwrap(), ..Default::default() }), "{:?}", b.left());
    // Asked again, and again: it goes on.
    let _r = b.start(&["--start"]);
    b.records("1.0.0");
    let mut p = b.greeted("1.0.0").0;
    assert_eq!(p.update().last().map(stage), Some("ready"));
    assert_eq!(stages(&p.update()), ["stopping", "copying", "installing", "restarting"]);
    assert_eq!(p.closed, Some(4005));
    b.records("2.0.0");
    b.cleared();
}

/// A new version that's quit, or stopped as a service is, before it's known to be well has done nothing wrong: its next start
/// is a first one again.
#[test]
fn a_new_version_stopped_early_is_tried_again() {
    let b = Bench::new("early");
    let mut r = b.start(&[]);
    updated(&b, Made::default());
    b.until("2.0.0 is on trial", || Note::read(&b.data().join("update.json")).filter(|n| n.starts == 1));
    b.answers("2.0.0");
    r.signal(libc::SIGTERM);
    assert!(r.ends());
    let Some(n) = Note::read(&b.data().join("update.json")) else {
        // (So slow a computer that it was well already.)
        return b.cleared();
    };
    assert_eq!((n.starts, n.failed), (0, None));
    let _r = Running { child: Some(b.recorder(&[]).spawn().unwrap()), over: Arc::default() };
    b.records("2.0.0");
    b.cleared();
    assert_eq!(b.versions(), ["1.0.0", "2.0.0", "2.0.0"]);
}

/// The recorder opened again while the new version is on trial (its page or its icon was gone, for a moment): that isn't the new
/// version's second start. It waits, finds the recorder running, and ends.
#[test]
fn a_recorder_opened_again_meanwhile_leaves_the_update_alone() {
    std::thread::scope(|s| {
        for restart in ["inPlace", "handOver", "apart"] {
            s.spawn(move || {
                let mut b = Bench::new(&format!("again-{restart}"));
                b.restart = restart;
                let _r = b.start(&[]);
                updated(&b, Made { fault: "late", ..Default::default() });
                b.until("2.0.0 is on trial", || Note::read(&b.data().join("update.json")).filter(|n| n.starts == 1));
                let mut again = Running { child: Some(b.recorder(&[]).spawn().unwrap()), over: Arc::default() };
                assert!(again.ends(), "{}", b.log());
                assert!(b.log().contains("is already running"), "{}", b.log());
                b.records("2.0.0");
                b.cleared();
                assert_eq!(b.versions(), ["1.0.0", "2.0.0", "2.0.0"]);
            });
        }
    });
}

/// An update cut short before anything was replaced (the power went): the next start clears up, and records as before it.
#[test]
fn an_update_cut_short_is_cleared_up() {
    let b = Bench::new("cut");
    let folder = b.dir.canonicalize().unwrap().join("install/.trunk-pro-update-1-1");
    std::fs::create_dir_all(folder.join("new")).unwrap();
    let (store, copy) = (b.data().join("trunk-pro.sqlite"), b.data().join("trunk-pro.sqlite.before-2.0.0"));
    std::fs::write(&copy, "part of on").unwrap();
    let note = Note {
        from: "1.0.0".into(),
        to: "2.0.0".into(),
        program: b.program().canonicalize().unwrap(),
        old: folder.join("old"),
        folder,
        store: Some(super::note::StoreCopy { store, copy }),
        recording: Some(true),
        ..Default::default()
    };
    note.write(&b.data().join("update.json")).unwrap();
    let _r = b.start(&[]);
    b.records("1.0.0");
    assert!(!b.greeted("1.0.0").1.iter().any(|m| m["type"] == "update"), "nothing failed");
    b.cleared();
    // One about another copy of the recorder isn't this one's to see to.
    drop(_r);
    let note = Note { program: "/elsewhere/trunk-pro".into(), store: None, ..note };
    note.write(&b.data().join("update.json")).unwrap();
    let _r = Running { child: Some(b.recorder(&[]).spawn().unwrap()), over: Arc::default() };
    b.answers("1.0.0");
    assert_eq!((phase(&b.greeted("1.0.0").1), Note::read(&b.data().join("update.json"))), ("idle", Some(note)));
}

/// A copy that isn't a release's is offered nothing and installs nothing, and says why; the newer version is still told of.
#[test]
fn a_copy_that_is_not_a_release_installs_nothing() {
    let b = Bench::new("unofficial");
    b.configure(json!({ "monitor": { "checkUpdates": true } }));
    let _r = Running { child: Some(b.recorder(&[]).env("TRP_TEST_FROM", "").spawn().unwrap()), over: Arc::default() };
    b.answers("1.0.0");
    let (mut p, m) = b.greeted("1.0.0");
    assert!(!m.last().unwrap()["capabilities"].as_array().unwrap().contains(&json!("update")));
    let said = p.update();
    assert!(said.len() == 1 && said[0]["type"] == "error" && said[0]["message"].as_str().unwrap().contains("isn't from a release"), "{said:?}");
    assert!(b.left().is_empty());
}

/// How this copy gets the newer version is in the host's figures, as a page with control access has them.
#[test]
fn the_newer_version_says_how_it_is_installed() {
    let b = Bench::new("offered");
    b.release("2.0.0", Made::default());
    b.configure(json!({ "monitor": { "checkUpdates": true } }));
    let _r = b.start(&[]);
    let mut p = b.greeted("1.0.0").0;
    let update = b.until("the newer version is told of", || Some(p.wait("host")["platform"]["update"].clone()).filter(Value::is_object));
    assert_eq!((&update["version"], &update["install"]), (&json!("2.0.0"), &json!({ "kind": "here" })));
    // Its folder isn't the recorder's to write: it says so, and there's nothing to press.
    let install = b.dir.join("install");
    std::fs::set_permissions(&install, std::fs::Permissions::from_mode(0o555)).unwrap();
    let out = b.command(&["update", "--config", &b.config().display().to_string()]).output().unwrap();
    std::fs::set_permissions(&install, std::fs::Permissions::from_mode(0o755)).unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    // (Root may write anywhere: some CI is.)
    if unsafe { libc::geteuid() } != 0 {
        assert!(!out.status.success() && err.contains("can't write to"), "{err}");
    }
}

/// A recorder that can update itself, to look at while working on its page: no build can yet. It says where it is, with 2.0.0
/// to go to; quitting it there ends this. `TRP_LOOK_AT`: how that goes (nothing: well; `findings`, `store` or another fault of
/// [`as_trunk_pro`]) or why it can't (`folder`, `unofficial`). `TRP_LOOK_PORT`: 8080 for `npm run dev`.
#[test]
#[ignore]
fn to_look_at() {
    let what = std::env::var("TRP_LOOK_AT").unwrap_or_default();
    let mut b = Bench::new("look");
    b.port = std::env::var("TRP_LOOK_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(b.port);
    b.wait = 20;
    b.configure(json!({ "monitor": { "checkUpdates": true } }));
    let trial = match what.as_str() {
        "findings" => findings(),
        "store" | "store, and well" => trial_of_a_newer_store(""),
        _ => String::new(),
    };
    let fault = if ["findings", "folder", "unofficial"].contains(&what.as_str()) { "" } else { &what };
    b.release("2.0.0", Made { fault, trial: &trial, first: r#"if [ "$2" = trial ]; then sleep 3; fi"# });
    let write = |mode| std::fs::set_permissions(b.dir.join("install"), std::fs::Permissions::from_mode(mode)).unwrap();
    write(if what == "folder" { 0o555 } else { 0o755 });
    let mut c = b.recorder(&["--start"]);
    if what == "unofficial" {
        c.env("TRP_TEST_FROM", "");
    }
    let _r = Running { child: Some(c.spawn().unwrap()), over: Arc::default() };
    b.answers("1.0.0");
    println!("http://localhost:{} (quit it there to end this)", b.port);
    // (Between two versions nothing answers for a while, for as long as one that's never well is waited for.)
    let mut seen = Instant::now();
    while seen.elapsed() < Duration::from_secs(40) {
        if super::answering(([127, 0, 0, 1], b.port).into()).is_some() {
            seen = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    write(0o755);
}

/// `trunk-pro update` has the new version answer before it's known to work: it says that it runs only once it's well, so one that
/// goes back is said to have.
#[test]
fn the_command_line_waits_until_it_s_well() {
    let b = Bench::new("cli-waits");
    let _r = Running { child: Some(b.recorder(&["--start"]).env("TRP_TEST_SETTLED", "60000").spawn().unwrap()), over: Arc::default() };
    b.records("1.0.0");
    b.release("2.0.0", Made { fault: "fatal later", ..Default::default() });
    let o = b.command(&["update", "--config", &b.config().display().to_string(), "--port", &b.port.to_string()]).output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(!o.status.success() && out.contains("2.0.0 has started") && !out.contains("is running 2.0.0"), "{out}{err}{}", b.log());
    assert!(err.contains("didn't work here, so 1.0.0 is back: made to fail"), "{err}");
    b.records("1.0.0");
}

/// `trunk-pro update` with a recorder running on the config: it does it, and the command says how it went. With none: the
/// program is replaced, and its next start is the new version's first.
#[test]
fn the_command_line_updates() {
    let b = Bench::new("cli");
    let (config, port) = (b.config().display().to_string(), b.port.to_string());
    let run = |args: &[&str]| {
        let o = b.command(args).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    b.release("2.0.0", Made::default());
    let (ok, out, err) = run(&["update", "--check"]);
    assert!(ok && out.contains("This is 1.0.0.") && out.contains("The latest release is 2.0.0") && out.contains("installs a newer one"), "{out}{err}");
    // Running: a version that fails is said to have.
    let mut r = b.start(&["--start"]);
    b.records("1.0.0");
    b.release("2.0.0", Made { fault: "fatal", ..Default::default() });
    let update = ["update", "--config", &config, "--port", &port];
    let (ok, out, err) = run(&update);
    assert!(!ok && out.contains("restarting") | out.contains("starting again on 2.0.0") && err.contains("didn't work here, so 1.0.0 is back: made to fail"), "{out}{err}{}", b.log());
    b.records("1.0.0");
    // And one that's well.
    b.release("2.0.0", Made::default());
    let (ok, out, err) = run(&update);
    assert!(ok && out.contains("The recorder is running 2.0.0."), "{out}{err}");
    b.records("2.0.0");
    b.cleared();
    b.greeted("2.0.0").0.quit();
    assert!(r.ends());
    // Not running: something to know first isn't gone over without a yes.
    let trial = trial_of_a_newer_store(r#","misfits":[{"kind":"interface","id":"wall","name":"Wall","why":"Needs an update"}]"#).replace("2.0.0", "3.0.0");
    let v3 = b.release("3.0.0", Made { trial: &trial, ..Default::default() });
    let (ok, out, err) = run(&update);
    assert!(!ok && out.contains("The interface Wall won't work with it.") && err.contains("--yes"), "{out}{err}");
    assert!(b.left().is_empty() && b.installed() != v3);
    let (ok, out, err) = run(&["update", "--yes", "--config", &config, "--port", &port]);
    assert!(ok && out.contains("3.0.0 is installed. Start the recorder"), "{out}{err}");
    assert!(b.installed() == v3 && b.left().len() == 2, "the old program and the store's copy are kept: {:?}", b.left());
    let (ok, _, err) = run(&["update", "--config", &config, "--port", &port]);
    assert!(!ok && err.contains("hasn't been started yet") | err.contains("nothing newer"), "{err}");
    // (Not known to have been recording, so it does as it's told.)
    let _r = Running { child: Some(b.recorder(&[]).spawn().unwrap()), over: Arc::default() };
    assert_eq!(phase(&b.greeted("3.0.0").1), "idle");
    b.cleared();
}

/// The same on a Mac's app, with all that's the Mac's own (`macos.rs`): the release's disk image, the app's signature (the
/// tests' are signed by nobody), and the whole app replaced. Restarted in place, as where launchd runs it: opening an app puts
/// it on the screen, so that isn't tested here.
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::update::macos::tests::{app, image};

    /// Release `version`, an app whose program is `script`, changed by `then` once it's signed.
    pub fn release(b: &Bench, version: &str, script: &str, then: impl Fn(&Path)) {
        let of = b.dir.join(format!("release-{version}-{}", trunk_app::files::unique()));
        app(&of.join("Trunk Recorder Pro.app"), version, script);
        then(&of.join("Trunk Recorder Pro.app"));
        let data = image(&of);
        let sum = sha256_hex(&data);
        b.releases.latest(version, data, &sum);
    }

    fn version(b: &Bench) -> bool {
        std::fs::read_to_string(b.program().ancestors().nth(2).unwrap().join("Info.plist")).unwrap().contains("<string>2.0.0</string>")
    }

    #[test]
    fn an_app_s_update_goes_on_recording() {
        let b = Bench::with("mac", true);
        let r = b.start(&[]);
        assert_eq!(stages(&updated(&b, Made::default())), ALL);
        b.records("2.0.0");
        b.cleared();
        assert!(version(&b) && b.installed() == b.script("2.0.0", Made::default()));
        // And the next one from there.
        b.release("3.0.0", Made::default());
        let mut p = b.greeted("2.0.0").0;
        assert_eq!(stages(&p.update()), ALL);
        b.records("3.0.0");
        b.cleared();
        assert!(b.starts().iter().all(|(_, pid)| *pid == r.id()), "one process throughout: {:?}", b.starts());
    }

    /// However the new app fails (it says so, it crashes, it's never well, it ends and is started again), the old one is back whole.
    #[test]
    fn an_app_that_fails_is_gone_back_on() {
        std::thread::scope(|s| {
            for (fault, why) in [("fatal", "made to fail"), ("crash", "it stopped before it was ready"), ("deaf", "it hasn't got as far as its web server"), ("exit", "it stopped before it was ready")] {
                s.spawn(move || {
                    let mut b = Bench::with(&format!("mac-{fault}"), true);
                    b.wait = if fault == "deaf" { 3 } else { 180 };
                    let (_r, was) = (if fault == "exit" { b.served(&[]) } else { b.start(&[]) }, b.installed());
                    updated(&b, Made { fault, ..Default::default() });
                    b.until("1.0.0 is back", || (b.versions().len() > 2 && b.versions().last().unwrap() == "1.0.0").then_some(()));
                    b.is_back(&was, why);
                    assert!(!version(&b));
                });
            }
        });
    }

    /// A release that isn't an app as its makers signed it changes nothing, and nothing of it runs.
    #[test]
    fn an_app_that_is_not_right_changes_nothing() {
        let b = Bench::with("mac-before", true);
        let _r = b.start(&[]);
        b.greeted("1.0.0").0.record();
        let ran = b.dir.join("ran");
        let script = format!("#!/bin/sh\ntouch '{}'\n", ran.display());
        let fails = |why: &str| {
            // (A connection of its own: one that nobody reads while an image is made, which can take minutes, is closed.)
            let said = b.greeted("1.0.0").0.update();
            assert_eq!(stages(&said), ["finding", "downloading", "checking", "failed"], "{said:?}");
            let message = said.last().unwrap()["message"].as_str().unwrap();
            assert!(message.contains(why), "{message}");
            assert!(b.left().is_empty() && !b.data().join("update.json").exists() && !version(&b) && !ran.exists(), "{why}: {:?}", b.left());
            assert_eq!(phase(&b.greeted("1.0.0").1), "running", "{why}");
        };
        release(&b, "2.0.0", &script, |app| std::fs::write(app.join("Contents/Resources/README.md"), "ho").unwrap());
        fails("isn't as its makers signed it");
        release(&b, "2.0.0", &script, |app| std::fs::remove_dir_all(app.join("Contents/_CodeSignature")).unwrap());
        fails("isn't as its makers signed it");
        release(&b, "2.0.0", &script, |at| app(at, "1.9.9", &script));
        fails("The release is 2.0.0, but the app in it says it's 1.9.9");
        b.releases.latest("2.0.0", b"not an image".to_vec(), &sha256_hex(b"not an image"));
        fails("disk image can't be opened");
    }
}

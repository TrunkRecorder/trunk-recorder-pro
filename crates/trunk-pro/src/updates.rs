//! A newer release of the app: looked for on GitHub once a day (`monitor.checkUpdates`), and what the page and the
//! icon say of it. The recorder downloads and installs nothing.
//!
//! On a Mac and Windows another program can have the download ready, the updater
//! (<https://github.com/jlutz33/trunk-pro-updater>), which runs beside the recorder. The two share a folder, `updates`
//! in the app's config folder ([`crate::config::config_dir`], whichever config this recorder has: there's one updater
//! for the user). The updater makes it; without it nothing is written or read. In it:
//!
//! - `recorder.json`, the recorder's: `{ running, newer, told }`. The updater gets `newer` (null: none). `told`: the
//!   version whose download was last announced on this computer, so that it is once.
//! - `updater.json`, the updater's: `{ version, file }` once that's downloaded, checked and in the folder; `problem`:
//!   why the newest isn't.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use trunk_app::backoff::{Backoff, Every};
use trunk_app::files;

use crate::store::Latest;

/// Where the app's releases are, and how often it asks for the latest: sooner when it got no answer (offline as it
/// started, rate-limited).
const APP_REPO: &str = "TrunkRecorder/trunk-recorder-pro";
const ASKS: Every = Every::new(Duration::from_secs(24 * 3600), Backoff::fixed(Duration::from_secs(3600)));
const RUNNING: &str = env!("CARGO_PKG_VERSION");

/// The newer release, and the updater's folder.
pub struct Updates {
    look: Arc<Mutex<Look>>,
    /// None: no updater for this system.
    folder: Option<PathBuf>,
    /// What's downloaded of it, as last seen.
    ready: Mutex<Option<Download>>,
    /// The newer version the updater was last told of.
    told: Mutex<Option<Option<String>>>,
}

/// A newer release's file, on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub version: String,
    pub path: PathBuf,
}

// (What only the icons use is for the systems that have them.)
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
impl Updates {
    pub fn new() -> Updates {
        Updates::with(cfg!(any(target_os = "macos", windows)).then(|| crate::config::config_dir().join("updates")))
    }

    /// With the folder there, or none.
    pub fn with(folder: Option<PathBuf>) -> Updates {
        Updates { look: Arc::default(), folder, ready: Mutex::default(), told: Mutex::default() }
    }

    /// At every tick of the monitor: ask GitHub when it's time to, and see what the updater has. `on`: `monitor.checkUpdates`.
    /// Returns `platform.update`: null when nothing newer is known.
    pub fn tick(&self, on: bool) -> Value {
        if !on {
            // Turned off: nothing claimed, and asked at once when it's turned on again.
            *self.look.lock().unwrap() = Look::default();
        } else if self.look.lock().unwrap().due(Instant::now()) {
            let look = self.look.clone();
            let _ = std::thread::Builder::new().name("update-check".into()).spawn(move || {
                let latest = crate::store::latest_release(APP_REPO);
                look.lock().unwrap().answered(latest, RUNNING, Instant::now());
            });
        }
        let newer = self.look.lock().unwrap().newer.clone();
        self.shown(newer)
    }

    /// `newer` as the page has it, with what the updater has of it; the updater told of it.
    fn shown(&self, newer: Option<Newer>) -> Value {
        self.tell(newer.as_ref().map(|n| n.version.clone()));
        let Some(newer) = newer else {
            *self.ready.lock().unwrap() = None;
            return Value::Null;
        };
        let (download, problem) = self.updater(&newer.version);
        let mut v = json!({ "version": newer.version, "url": newer.page });
        if let Some((name, url)) = newer.file {
            v["file"] = json!({ "name": name, "url": url });
        }
        if let Some(d) = &download {
            v["downloaded"] = json!(d.path);
        } else if let Some(why) = problem {
            v["notDownloaded"] = json!(why);
        }
        *self.ready.lock().unwrap() = download;
        v
    }

    /// The updater's folder, once it has made it.
    fn shared(&self) -> Option<&Path> {
        self.folder.as_deref().filter(|f| f.is_dir())
    }

    /// What the updater has of `version`, or why it has nothing.
    fn updater(&self, version: &str) -> (Option<Download>, Option<String>) {
        let Some(folder) = self.shared() else { return Default::default() };
        let v = read(&folder.join("updater.json"));
        // (A name, of a file in the folder: nothing else is pointed at.)
        let file = v["file"].as_str().filter(|f| v["version"] == version && Path::new(f).file_name().is_some_and(|n| n == *f));
        let path = file.map(|f| folder.join(f)).filter(|p| p.is_file());
        (path.map(|path| Download { version: version.into(), path }), v["problem"].as_str().map(String::from))
    }

    /// Tell the updater which version is newer, when that's news. (Only then: of two recorders here, of two versions,
    /// each would else keep putting its own word in place of the other's.)
    fn tell(&self, newer: Option<String>) {
        let Some(file) = self.shared().map(|f| f.join("recorder.json")) else { return };
        let mut told = self.told.lock().unwrap();
        if told.as_ref() != Some(&newer) || !file.exists() {
            write(&file, &json!({ "running": RUNNING, "newer": newer, "told": read(&file)["told"] }));
            *told = Some(newer);
        }
    }

    /// What's downloaded of the newer release.
    pub fn download(&self) -> Option<Download> {
        self.ready.lock().unwrap().clone()
    }

    /// The download to announce on this computer: once for each version, whichever recorder here does.
    pub fn to_announce(&self) -> Option<Download> {
        let d = self.download()?;
        (read(&self.shared()?.join("recorder.json"))["told"] != d.version.as_str()).then_some(d)
    }

    /// Version `version`'s was announced, or can't be: it isn't tried again.
    pub fn announced(&self, version: &str) {
        let Some(file) = self.shared().map(|f| f.join("recorder.json")) else { return };
        let mut v = read(&file);
        if v.is_object() {
            v["told"] = json!(version);
            write(&file, &v);
        }
    }
}

fn write(file: &Path, v: &Value) {
    if let Err(e) = files::write_atomic(file, v.to_string()) {
        log::warn!("The updater can't be told of a newer release: {e}");
    }
}

/// The JSON in `file`; null when it isn't there, or isn't any.
fn read(file: &Path) -> Value {
    std::fs::read(file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

/// A release newer than the one running: its page, and this computer's file of it (its name and address).
#[derive(Clone, Debug, PartialEq)]
struct Newer {
    version: String,
    page: String,
    file: Option<(String, String)>,
}

impl Newer {
    /// `latest`, only when it's newer than `running` (so the dashboard needs no "up to date" of its own).
    fn of(latest: Latest, running: &str) -> Option<Newer> {
        let version = latest.tag.trim_start_matches('v').to_string();
        let file = package(&version).and_then(|name| latest.files.get_key_value(&name)).map(|(name, url)| (name.clone(), url.clone()));
        crate::store::newer(&latest.tag, running).then_some(Newer { version, page: latest.page, file })
    }
}

/// This computer's file in release `version`, as packaging/package.sh names it. None: there's none for it.
fn package(version: &str) -> Option<String> {
    let of = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => "macos.dmg",
        // (Windows on ARM runs this one.)
        ("windows", _) => "windows-x86_64.zip",
        ("linux", "x86_64") => "linux-x86_64.tar.gz",
        ("linux", "aarch64") => "linux-aarch64.tar.gz",
        _ => return None,
    };
    Some(format!("trunk-pro-{version}-{of}"))
}

/// The look for a newer release: when to ask next (none: now), and what was found.
struct Look {
    asks: Every,
    next: Option<Instant>,
    newer: Option<Newer>,
}

impl Default for Look {
    fn default() -> Look {
        Look { asks: ASKS, next: None, newer: None }
    }
}

impl Look {
    /// Whether to ask at `now`: if so, taken as not answered until it is ([`Look::answered`]).
    fn due(&mut self, now: Instant) -> bool {
        let due = self.next.is_none_or(|t| now >= t);
        if due {
            self.next = Some(now + self.asks.asked(false));
        }
        due
    }

    /// GitHub's answer at `now`, for the version `running`. No answer: what was known stays, and it's
    /// asked again when `due` said.
    fn answered(&mut self, latest: Result<Latest, String>, running: &str, now: Instant) {
        if let Ok(latest) = latest {
            (self.next, self.newer) = (Some(now + self.asks.asked(true)), Newer::of(latest, running));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TestDir;

    /// A release `tag`, with every computer's file.
    fn release(tag: &str) -> Latest {
        let page = format!("https://github.com/{APP_REPO}/releases/tag/{tag}");
        let names = ["macos.dmg", "windows-x86_64.zip", "linux-x86_64.tar.gz", "linux-aarch64.tar.gz"].map(|of| format!("trunk-pro-{}-{of}", tag.trim_start_matches('v')));
        Latest { tag: tag.into(), page, files: names.into_iter().map(|n| (n.clone(), format!("https://github.com/{APP_REPO}/releases/download/{tag}/{n}"))).collect() }
    }

    #[test]
    fn a_newer_release_is_shown_and_no_other() {
        let n = Newer::of(release("v0.4.0"), "0.3.8").unwrap();
        assert_eq!((n.version.as_str(), n.page), ("0.4.0", format!("https://github.com/{APP_REPO}/releases/tag/v0.4.0")));
        if let Some(name) = package("0.4.0") {
            assert_eq!(n.file, Some((name.clone(), format!("https://github.com/{APP_REPO}/releases/download/v0.4.0/{name}"))), "this computer's");
        }
        assert_eq!(Newer::of(Latest { files: Default::default(), ..release("v0.4.0") }, "0.3.8").unwrap().file, None, "a release without it");
        assert_eq!(Newer::of(release("v0.3.8"), "0.3.8"), None, "the one running");
        assert_eq!(Newer::of(release("v0.3.7"), "0.3.8"), None, "older");
        assert!(Newer::of(release("v0.4.0"), "0.4.0-rc1").is_some(), "a release after its prerelease");
        assert_eq!(Newer::of(release("nightly"), "0.3.8"), None, "not a version");
    }

    /// Asked at once, then a day after an answer; an hour after none, what was known staying.
    #[test]
    fn a_look_that_gets_no_answer_is_made_again_within_the_hour() {
        let (mut u, t) = (Look::default(), Instant::now());
        let (hour, day) = (Duration::from_secs(3600), Duration::from_secs(24 * 3600));
        let none = || Err("offline".to_string());
        assert!(u.due(t) && !u.due(t), "at the start, once");
        u.answered(none(), "0.3.8", t);
        assert!(!u.due(t + hour / 2) && u.due(t + hour));
        let t = t + hour;
        u.answered(Ok(release("v0.4.0")), "0.3.8", t);
        assert!(!u.due(t + hour) && u.due(t + day));
        u.answered(none(), "0.3.8", t + day);
        assert_eq!(u.newer.as_ref().map(|n| n.version.as_str()), Some("0.4.0"), "still known");
    }

    /// The updater is told of a newer release, and what it has of that is shown; announced once.
    #[test]
    fn the_updaters_download_is_shown_and_announced_once() {
        let dir = TestDir::new("updates");
        let folder = dir.join("updates");
        let u = Updates::with(Some(folder.clone()));
        let newer = |v: &str| Newer::of(release(&format!("v{v}")), "0.3.8");
        let has = |v: Value| std::fs::write(folder.join("updater.json"), v.to_string()).unwrap();
        let told = || read(&folder.join("recorder.json"));
        // No updater: nothing is made for it.
        assert_eq!(u.shown(newer("0.4.0"))["version"], "0.4.0");
        assert!(!folder.exists() && u.to_announce().is_none());
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(u.shown(None), Value::Null);
        assert_eq!(told(), json!({ "running": RUNNING, "newer": null, "told": null }));
        let v = u.shown(newer("0.4.0"));
        assert_eq!((&told()["newer"], v.get("downloaded"), v.get("notDownloaded")), (&json!("0.4.0"), None, None));
        has(json!({ "updater": "1", "problem": "No answer." }));
        assert_eq!(u.shown(newer("0.4.0"))["notDownloaded"], "No answer.");
        // It says it has it, and so it has.
        has(json!({ "version": "0.4.0", "file": "trunk-pro.dmg" }));
        assert_eq!(u.shown(newer("0.4.0")).get("downloaded"), None, "not there");
        std::fs::write(folder.join("trunk-pro.dmg"), "x").unwrap();
        assert_eq!(u.shown(newer("0.4.0"))["downloaded"], json!(folder.join("trunk-pro.dmg")));
        assert_eq!(u.to_announce(), Some(Download { version: "0.4.0".into(), path: folder.join("trunk-pro.dmg") }));
        u.announced("0.4.0");
        u.shown(newer("0.4.0"));
        assert_eq!((u.to_announce(), &told()["newer"]), (None, &json!("0.4.0")));
        assert_eq!(Updates::with(Some(folder.clone())).shown(newer("0.4.0"))["downloaded"], json!(folder.join("trunk-pro.dmg")), "after a restart");
        assert_eq!(told()["told"], "0.4.0", "still");
        // A newer one yet: the one that's there isn't it.
        assert_eq!(u.shown(newer("0.4.1")).get("downloaded"), None);
        assert_eq!((&told()["newer"], u.to_announce()), (&json!("0.4.1"), None));
        // Nothing outside the folder is pointed at.
        std::fs::write(dir.join("x"), "x").unwrap();
        for file in ["../x", "/etc/hosts", "..", ""] {
            has(json!({ "version": "0.4.1", "file": file }));
            assert_eq!(u.shown(newer("0.4.1")).get("downloaded"), None, "{file}");
        }
    }

    /// Two recorders of two versions, one updater: neither keeps taking back what the other said.
    #[test]
    fn of_two_recorders_each_tells_the_updater_once() {
        let dir = TestDir::new("updates-two");
        let (a, b) = (Updates::with(Some(dir.to_path_buf())), Updates::with(Some(dir.to_path_buf())));
        let newer = || read(&dir.join("recorder.json"))["newer"].clone();
        b.shown(None);
        a.shown(Newer::of(release("v0.4.0"), "0.3.8"));
        b.shown(None);
        assert_eq!(newer(), "0.4.0");
    }

    /// Asks the real GitHub API (needs the network): `cargo test -p trunk-pro -- --ignored live`.
    #[test]
    #[ignore]
    fn live_latest_release() {
        let get = || crate::store::latest_release(APP_REPO).unwrap();
        let (tag, n) = (get().tag, Newer::of(get(), "0.0.1").unwrap());
        println!("latest: {n:?}");
        assert!(n.page.starts_with("https://github.com/") && (package("1").is_none() || n.file.is_some()));
        assert!(Newer::of(get(), tag.trim_start_matches('v')).is_none(), "already on it: nothing newer");
    }
}

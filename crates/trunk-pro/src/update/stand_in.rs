//! For the tests, in `given.rs`'s place (so none of it is in a build): what a program made for a test says it is, from the
//! environment its script sets (`e2e.rs`), and a platform to update on, which is any Unix with nothing of its own to check.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(unix)]
use super::by_root::Running;
use super::install::Cannot;
use super::{Install, Platform, Restart};

/// (Short, where a test waits it out.)
pub fn wait() -> Duration {
    Duration::from_secs(set("TRP_TEST_WAIT").and_then(|s| s.parse().ok()).unwrap_or(180))
}

pub const LONGER: Duration = Duration::from_secs(5);

pub fn settled() -> Duration {
    Duration::from_millis(set("TRP_TEST_SETTLED").and_then(|s| s.parse().ok()).unwrap_or(700))
}

fn set(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn version() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| set("TRP_TEST_VERSION").unwrap_or_else(|| env!("CARGO_PKG_VERSION").into()))
}

pub fn from() -> Option<&'static str> {
    static V: OnceLock<Option<String>> = OnceLock::new();
    V.get_or_init(|| set("TRP_TEST_FROM")).as_deref()
}

pub fn github() -> &'static str {
    static V: OnceLock<String> = OnceLock::new();
    V.get_or_init(|| set("TRP_TEST_GITHUB").unwrap_or_else(|| "https://api.github.com".into()))
}

/// (Whatever the tests themselves run in.)
pub fn container() -> Option<&'static str> {
    None
}

pub fn program() -> std::io::Result<PathBuf> {
    set("TRP_TEST_PROGRAM").map(PathBuf::from).map_or_else(std::env::current_exe, Ok)
}

pub fn platform() -> &'static dyn Platform {
    &StandIn
}

/// This system's own platform on Linux, and everything as [`Platform`] has it elsewhere (`TRP_TEST_PLATFORM=linux`: Linux's
/// there too, as far as it goes), but for the release's file. `TRP_TEST_RESTART=handOver`: restarted in a process of its own, a
/// child of the one before; `handOverAndStay`: and watched and waited for from that ([`Platform::watches`],
/// [`Platform::stays`]); `apart`: in one that's nobody's child (as macOS opens an app). `TRP_TEST_PLATFORM`: what goes wrong
/// with it (`check`, `replace`).
struct StandIn;

impl StandIn {
    fn goes_wrong(what: &str) -> Result<(), String> {
        if set("TRP_TEST_PLATFORM").as_deref() == Some(what) { Err(format!("the test's platform fails to {what}")) } else { Ok(()) }
    }

    fn is(&self) -> &'static dyn Platform {
        #[cfg(unix)]
        if cfg!(target_os = "linux") || set("TRP_TEST_PLATFORM").as_deref() == Some("linux") {
            return &super::linux::Linux;
        }
        &AsItIs
    }
}

impl Platform for StandIn {
    fn cannot(&self, program: &Path) -> Option<Cannot> {
        self.is().cannot(program)
    }

    fn by_hand(&self, install: &Install) -> Option<String> {
        self.is().by_hand(install)
    }

    fn asset(&self, version: &str) -> String {
        asset(version)
    }

    fn loses(&self, install: &Install) -> Option<String> {
        self.is().loses(install)
    }

    fn check(&self, new: &Path, version: &str, install: &Install) -> Result<(), String> {
        StandIn::goes_wrong("check")?;
        self.is().check(new, version, install)
    }

    fn replace(&self, install: &Install, new: &Path, old: &Path) -> Result<(), String> {
        StandIn::goes_wrong("replace")?;
        self.is().replace(install, new, old)
    }

    fn put_back(&self, install: &Install, old: &Path) -> Result<(), String> {
        self.is().put_back(install, old)
    }

    #[cfg(unix)]
    fn put_back_crashed(&self, install: &Install, old: &Path) -> Option<Box<dyn Fn() + Send + Sync>> {
        self.is().put_back_crashed(install, old)
    }

    fn settled(&self) -> Result<(), String> {
        self.is().settled()
    }

    fn stopped(&self) {
        self.is().stopped()
    }

    fn restart(&self) -> Restart {
        match set("TRP_TEST_RESTART").as_deref() {
            Some("handOver" | "handOverAndStay" | "apart") => Restart::HandOver,
            _ => Restart::InPlace,
        }
    }

    fn stays(&self) -> bool {
        set("TRP_TEST_RESTART").as_deref() == Some("handOverAndStay")
    }

    fn watches(&self) -> bool {
        self.stays()
    }

    fn launch(&self, install: &Install, args: &[String]) -> Result<Option<Child>, String> {
        if set("TRP_TEST_RESTART").as_deref() != Some("apart") {
            return AsItIs.launch(install, args);
        }
        // (The shell ends at once, and what it started is nobody's child.)
        let s = Command::new("/bin/sh").args(["-c", "\"$@\" &", "sh"]).arg(&install.program).args(args).status().map_err(|e| e.to_string())?;
        if s.success() { Ok(None) } else { Err(s.to_string()) }
    }
}

/// [`Platform`]'s own of everything.
struct AsItIs;

impl Platform for AsItIs {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        None
    }
    fn asset(&self, version: &str) -> String {
        asset(version)
    }
    fn restart(&self) -> Restart {
        Restart::InPlace
    }
}

/// Whether the command is run as root's (`TRP_TEST_ROOT`): by whoever runs the tests.
#[cfg(unix)]
pub fn root() -> bool {
    set("TRP_TEST_ROOT").is_some()
}

/// (Who runs the tests is root to them.)
#[cfg(unix)]
pub fn is_root(uid: u32) -> bool {
    // SAFETY: asks for a number of this process.
    uid == unsafe { libc::geteuid() }
}

#[cfg(unix)]
pub fn door() -> PathBuf {
    set("TRP_TEST_DOOR").unwrap_or_default().into()
}

/// The recorders a test started, those that still run ([`super::e2e`]'s `starts`); its programs are scripts, so the system names
/// another. `TRP_TEST_OLD`: one that doesn't listen for a call.
#[cfg(unix)]
pub fn running(_program: &Path) -> Vec<Running> {
    let starts = std::fs::read_to_string(set("TRP_TEST_STARTS").unwrap()).unwrap_or_default();
    let pids: std::collections::BTreeSet<u32> = starts.lines().filter_map(|l| l.split_once(' ')?.1.parse().ok()).collect();
    let uid = unsafe { libc::geteuid() };
    pids.into_iter().filter(|p| crate::platform::process_runs(*p)).map(|pid| Running { pid, uid, knows: set("TRP_TEST_OLD") != Some(pid.to_string()) }).collect()
}

/// The release's file for the platform made for the tests.
pub fn asset(version: &str) -> String {
    format!("trunk-pro-{version}-stand-in.tar.gz")
}

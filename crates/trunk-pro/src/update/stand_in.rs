//! For the tests, in `given.rs`'s place (so none of it is in a build): what a program made for a test says it is, from the
//! environment its script sets (`e2e.rs`), and a platform to update on, which is any Unix with nothing of its own to check. (On
//! Windows, that's Windows itself: there's no other way to do it there, and nothing in it but what a test can have.)

#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(not(windows))]
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(not(windows))]
use super::install::Cannot;
use super::Platform;
#[cfg(not(windows))]
use super::Restart;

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
    #[cfg(windows)]
    return &super::windows::Windows;
    #[cfg(not(windows))]
    &StandIn
}

/// Everything as [`Platform`] has it. `TRP_TEST_RESTART=handOver`: restarted in a process of its own, a child of the one
/// before; `handOverAndStay`: and watched and waited for from that ([`Platform::watches`], [`Platform::stays`]); `apart`: in one
/// that's nobody's child (as macOS opens an app). `TRP_TEST_PLATFORM`: what goes wrong with it (`check`, `replace`).
#[cfg(not(windows))]
struct StandIn;

#[cfg(not(windows))]
impl StandIn {
    fn goes_wrong(what: &str) -> Result<(), String> {
        if set("TRP_TEST_PLATFORM").as_deref() == Some(what) { Err(format!("the test's platform fails to {what}")) } else { Ok(()) }
    }
}

#[cfg(not(windows))]
impl Platform for StandIn {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        None
    }

    fn asset(&self, version: &str) -> String {
        asset(version)
    }

    fn check(&self, _new: &Path, _version: &str, _install: &super::Install) -> Result<(), String> {
        StandIn::goes_wrong("check")
    }

    fn replace(&self, install: &super::Install, new: &Path, old: &Path) -> Result<(), String> {
        StandIn::goes_wrong("replace")?;
        AsItIs.replace(install, new, old)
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

    fn launch(&self, install: &super::Install, args: &[String]) -> Result<Option<Child>, String> {
        if set("TRP_TEST_RESTART").as_deref() != Some("apart") {
            return AsItIs.launch(install, args);
        }
        // (The shell ends at once, and what it started is nobody's child.)
        let s = Command::new("/bin/sh").args(["-c", "\"$@\" &", "sh"]).arg(&install.program).args(args).status().map_err(|e| e.to_string())?;
        if s.success() { Ok(None) } else { Err(s.to_string()) }
    }
}

/// [`Platform`]'s own of everything.
#[cfg(not(windows))]
struct AsItIs;

#[cfg(not(windows))]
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

/// The release's file for the platform made for the tests.
#[cfg(not(windows))]
pub fn asset(version: &str) -> String {
    format!("trunk-pro-{version}-stand-in.tar.gz")
}

#[cfg(windows)]
pub fn asset(version: &str) -> String {
    platform().asset(version)
}

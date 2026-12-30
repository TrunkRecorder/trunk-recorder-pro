//! What a build goes by when it updates itself: its version, where its releases are, which platform it's on and how long
//! a new version has. The tests have `stand_in.rs` in this file's place, which takes the same from the environment: what a
//! test can turn isn't in a release at all.

use std::path::PathBuf;
use std::time::Duration;

use super::Platform;

/// How long a new version has to be well: its web server answering and, if it was recording, recording. (A radio can take
/// a while to open.) Longer when the call store changes ([`super::ready::Ready::wait_s`]).
pub fn wait() -> Duration {
    Duration::from_secs(180)
}

/// How much longer than that the version it replaces, still there ([`super::restart::hand_over`]), waits for it: it gives up
/// by itself first, and says why.
pub const LONGER: Duration = Duration::from_secs(60);

/// How long it must stay well before the version it replaced goes.
pub fn settled() -> Duration {
    Duration::from_secs(10)
}

/// This program's version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The GitHub repository (`owner/repo`) whose release workflow made this build: what it updates from. None: it was built
/// some other way (from source, a development build, a container's), and isn't replaced.
pub fn from() -> Option<&'static str> {
    option_env!("TRP_UPDATES_FROM").filter(|r| !r.is_empty())
}

/// GitHub's API.
pub fn github() -> &'static str {
    "https://api.github.com"
}

/// What kind of container it runs in, if any.
pub fn container() -> Option<&'static str> {
    crate::platform::container()
}

/// This program's file, as the system says.
pub fn program() -> std::io::Result<PathBuf> {
    std::env::current_exe()
}

/// Whether this is run as root (`sudo trunk-pro update`).
#[cfg(target_os = "linux")]
pub fn root() -> bool {
    // SAFETY: asks for a number of this process.
    is_root(unsafe { libc::geteuid() })
}

/// Whether user `uid` is root.
#[cfg(target_os = "linux")]
pub fn is_root(uid: u32) -> bool {
    uid == 0
}

/// Where recorders come to root's command ([`super::by_root`]): in a folder that's root's alone, emptied as the computer starts.
#[cfg(target_os = "linux")]
pub fn door() -> PathBuf {
    "/run/trunk-pro-update.sock".into()
}

/// The recorders running from `program`.
#[cfg(target_os = "linux")]
pub fn running(program: &std::path::Path) -> Vec<super::by_root::Running> {
    super::by_root::running(program)
}

pub fn platform() -> &'static dyn Platform {
    #[cfg(target_os = "linux")]
    return &super::linux::Linux;
    #[cfg(target_os = "macos")]
    return &super::macos::MacOs;
    #[cfg(windows)]
    return &super::windows::Windows;
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    return &super::platform::Elsewhere;
}

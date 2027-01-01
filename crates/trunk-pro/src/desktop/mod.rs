//! The recorder's place on the screen, besides its pages: on a Mac the app's icon in the menu bar, in the
//! Dock, both or neither (`server.macIcon`); on Windows an icon by the clock (`--tray`, as
//! `trunk-pro-launcher.exe` starts it, with no console window). Each has the same menu: how the recording
//! is, Open, Start / Stop, Quit. A newer release that the updater downloaded ([`crate::updates`]) is announced
//! from there, as the system's notification, and is a line of the menu.
//!
//! Everything of it is in this folder; the rest of the recorder calls [`in_app`], [`tray`], [`run`],
//! [`show`] and [`alert`], which do nothing where there's no such thing.
//!
//! - `status.rs`: what an icon and its menu say, from the recorder's state, and what the menu does
//!   ([`status::Recorder`]). No windows, so tested as it is.
//! - `macos.rs`, `macos_icon.rs`, `macos_notify.rs`: AppKit's side. It must have the main thread, so [`run`] gives it that and
//!   the server a thread of its own. Quitting (the menu, the Dock, logging out) waits for the server to
//!   finish, which saves the calls in progress; App Nap is held off while it runs.
//! - `windows.rs`: Windows' side, on a thread of its own. Its hidden window is there without `--tray` too:
//!   it's how Windows says somebody is signing out.

use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_icon;
#[cfg(target_os = "macos")]
mod macos_notify;
#[cfg(any(target_os = "macos", windows, test))]
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
mod status;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::{run, show};
#[cfg(windows)]
pub use windows::{alert, run};

/// What the recorder is called, in a menu.
#[cfg(any(target_os = "macos", windows, test))]
const NAME: &str = "Trunk Recorder Pro";

/// Info.plist's `CFBundleIdentifier`.
#[cfg(target_os = "macos")]
const BUNDLE_ID: &str = "org.trunkrecorder.pro";

/// Opened as the Mac app (Finder, the Dock, Login Items, `open`), so there's a screen to be on. The same
/// binary run from a terminal, ssh or launchd isn't, even the one inside the app: macOS names the app
/// it opened in the environment.
#[cfg(target_os = "macos")]
pub fn in_app() -> bool {
    std::env::var("__CFBundleIdentifier").is_ok_and(|id| id == BUNDLE_ID)
}

#[cfg(not(target_os = "macos"))]
pub fn in_app() -> bool {
    false
}

static TRAY: AtomicBool = AtomicBool::new(false);

/// Asked for an icon by the clock (`--tray`): Windows'.
pub fn ask_tray() {
    TRAY.store(cfg!(windows), Ordering::Relaxed);
}

/// With an icon by the clock, so nobody sees a console.
pub fn tray() -> bool {
    TRAY.load(Ordering::Relaxed)
}

/// Run `serve` to its end: beside the icon, where there is one.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn run(_ctx: &std::sync::Arc<crate::runtime::Ctx>, _url: String, serve: impl FnOnce() + Send + 'static) {
    serve();
}

/// Show the Mac app's icon where the config now says.
#[cfg(not(target_os = "macos"))]
pub fn show(_at: trunk_app::config::MacIcon) {}

/// Show the file at `path` in its folder: in the Finder, or Windows' Explorer.
#[cfg(any(target_os = "macos", windows, test))]
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn reveal(path: &std::path::Path) {
    let mut c = std::process::Command::new(if cfg!(windows) { "explorer" } else { "open" });
    // (Explorer reads its command line in a way of its own: quotes around the path alone.)
    #[cfg(windows)]
    std::os::windows::process::CommandExt::raw_arg(&mut c, format!("/select,\"{}\"", path.display()));
    #[cfg(not(windows))]
    c.arg("-R").arg(path);
    if let Err(e) = c.spawn() {
        log::warn!("{} can't be shown: {e}", path.display());
    }
}

/// Say `text` in a window of its own, and wait until it's read.
#[cfg(not(windows))]
pub fn alert(_text: &str) {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// [`super::in_app`] goes by the id the package gives the app.
    #[test]
    fn the_bundle_id_is_the_packages() {
        let plist = include_str!("../../../../packaging/macos/Info.plist");
        assert!(plist.contains(&format!("<key>CFBundleIdentifier</key><string>{}</string>", super::BUNDLE_ID)));
    }
}

//! The Mac app's place on the screen: an icon in the menu bar, in the Dock, both or neither
//! (`server.macIcon`), and its menu (how the recording is, Open, Start / Stop, Quit).
//!
//! Everything of it is in this folder; the rest of the recorder has three calls into it, which do
//! nothing off a Mac or for the command-line program: [`in_app`], [`run`] and [`show`].
//!
//! - `app.rs`: AppKit's side. It must have the main thread, so [`run`] gives it that and the server a
//!   thread of its own. Quitting (the menu, the Dock, logging out) waits for the server to finish, which
//!   saves the calls in progress; App Nap is held off while it runs.
//! - `icon.rs`: the menu bar's picture.
//! - `status.rs`: what the icon and menu say, from the recorder's state. No AppKit, so tested as it is.

#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod icon;
#[cfg(target_os = "macos")]
mod status;

#[cfg(target_os = "macos")]
pub use app::{run, show};

/// Info.plist's `CFBundleIdentifier`.
#[cfg(target_os = "macos")]
const BUNDLE_ID: &str = "org.trunkrecorder.pro";

/// Opened as the app (Finder, the Dock, Login Items, `open`), so there's a screen to be on. The same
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

/// Run `serve` to its end: beside the icon, in the app.
#[cfg(not(target_os = "macos"))]
pub fn run(_ctx: &std::sync::Arc<crate::runtime::Ctx>, _url: String, serve: impl FnOnce() + Send + 'static) {
    serve();
}

/// Show the icon where the config now says.
#[cfg(not(target_os = "macos"))]
pub fn show(_at: trunk_app::config::MacIcon) {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// [`super::in_app`] goes by the id the package gives the app.
    #[test]
    fn the_bundle_id_is_the_packages() {
        let plist = include_str!("../../../../packaging/macos/Info.plist");
        assert!(plist.contains(&format!("<key>CFBundleIdentifier</key><string>{}</string>", super::BUNDLE_ID)));
    }
}

//! `trunk-pro-launcher.exe`, what people double-click on Windows: it starts the `trunk-pro.exe` beside it
//! with an icon by the clock (`--tray`) and its console hidden, and ends. Its own arguments are passed on.
//!
//! A program of its own because Windows decides by the program, before it runs, whether it gets a console
//! window: `trunk-pro.exe` has one, so that it can be run from a command prompt or a script, its log there.
//! The console is hidden, not absent: what the recorder starts (ffmpeg, plugins) shares it, where each
//! would otherwise open a window.
//!
//! While the recorder updates itself, there's a moment with no `trunk-pro.exe`: the one before is kept by
//! another name already, the new one doesn't have its own yet. If the power goes right then, it's here that
//! the one before gets its name back ([`put_back`]).

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::Path;

/// What an update calls its folder beside the programs, and something of its own after it
/// (trunk-pro's `update::ready::FOLDER`); in it, `old` has what was installed.
#[cfg_attr(not(windows), allow(dead_code))]
const UPDATE: &str = ".trunk-pro-update-";

/// `recorder` isn't there: back at its place, if an update that was cut short has it (the latest does, if there are several).
#[cfg_attr(not(windows), allow(dead_code))]
fn put_back(recorder: &Path) {
    let (Some(folder), Some(name)) = (recorder.parent(), recorder.file_name()) else { return };
    let kept = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let kept = kept.filter(|e| e.file_name().to_string_lossy().starts_with(UPDATE)).map(|e| e.path().join("old").join(name)).filter(|p| p.is_file());
    if let Some(last) = kept.max_by_key(|p| p.parent().and_then(|old| old.metadata().ok()?.modified().ok())) {
        // (It not working is said by the recorder not starting.)
        let _ = std::fs::rename(last, recorder);
    }
}

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    /// `CREATE_NO_WINDOW`.
    const HIDDEN_CONSOLE: u32 = 0x0800_0000;
    let started = std::env::current_exe().and_then(|me| {
        let recorder = me.with_file_name("trunk-pro.exe");
        if !recorder.exists() {
            put_back(&recorder);
        }
        std::process::Command::new(&recorder)
            .args(["serve", "--tray"])
            .args(std::env::args_os().skip(1))
            .creation_flags(HIDDEN_CONSOLE)
            .spawn()
            .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", recorder.display())))
    });
    if let Err(e) = started {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let text = wide(&format!("Trunk Recorder Pro couldn't start. Keep trunk-pro-launcher.exe and trunk-pro.exe in the same folder.\n\n{e}"));
        // SAFETY: both strings are 0-ended and outlive the call.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), wide("Trunk Recorder Pro").as_ptr(), MB_OK | MB_ICONERROR) };
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("trunk-pro-launcher is for Windows: run trunk-pro.");
    std::process::exit(2);
}

/// (Windows opens no folder as a file, to set its time.)
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The recorder is found again where the last update left it; with none, there's nothing to do.
    #[test]
    fn a_recorder_an_update_left_aside_is_back() {
        let dir = std::env::temp_dir().join(format!("trunk-pro-launcher-{}", std::process::id()));
        let recorder = dir.join("trunk-pro.exe");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("old")).unwrap();
        std::fs::write(dir.join("old/trunk-pro.exe"), "somebody's").unwrap();
        put_back(&recorder);
        assert!(!recorder.exists());
        for (n, days) in [("1-1", 2), ("2-1", 0), ("3-1", 5)] {
            let old = dir.join(format!("{UPDATE}{n}/old"));
            std::fs::create_dir_all(&old).unwrap();
            std::fs::write(old.join("trunk-pro.exe"), n).unwrap();
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86400);
            std::fs::File::open(&old).unwrap().set_modified(then).unwrap();
        }
        put_back(&recorder);
        assert_eq!(std::fs::read_to_string(&recorder).unwrap(), "2-1");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

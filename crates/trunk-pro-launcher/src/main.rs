//! `trunk-pro-launcher.exe`, what people double-click on Windows: it starts the `trunk-pro.exe` beside it
//! with an icon by the clock (`--tray`) and its console hidden, and ends. Its own arguments are passed on.
//!
//! A program of its own because Windows decides by the program, before it runs, whether it gets a console
//! window: `trunk-pro.exe` has one, so that it can be run from a command prompt or a script, its log there.
//! The console is hidden, not absent: what the recorder starts (ffmpeg, plugins) shares it, where each
//! would otherwise open a window.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    /// `CREATE_NO_WINDOW`.
    const HIDDEN_CONSOLE: u32 = 0x0800_0000;
    let started = std::env::current_exe().and_then(|me| {
        let recorder = me.with_file_name("trunk-pro.exe");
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

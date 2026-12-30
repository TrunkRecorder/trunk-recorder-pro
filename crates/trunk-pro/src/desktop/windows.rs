//! Windows' side: a hidden window on a thread of its own, and with `--tray` an icon by the clock with it.
//!
//! The window is there either way. Windows asks a program's windows, not its console, before somebody is
//! signed out or the computer shuts down, once the program has loaded user32.dll (ours always has, through
//! shell32.dll): without one, calls in progress would be lost then.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::status::{Does, Line, Mark, Now, Recorder};
use super::NAME;
use crate::runtime::Ctx;

/// The window's class, and its title with an icon and without: how one recorder finds the others.
const CLASS: &str = "TrunkRecorderPro";
const WITH_ICON: &str = "Trunk Recorder Pro (tray)";
/// The icon, of the window's; what Windows sends about it.
const ICON: u32 = 1;
const ON_ICON: u32 = WM_APP + 1;
/// The window is to go, and its icon ([`over`]).
const OVER: u32 = WM_APP + 2;
/// `NIN_KEYSELECT`: Enter or Space on it.
const KEY_SELECT: u32 = NIN_SELECT | 1;
/// The icon follows the recorder this often, ms.
const EVERY_MS: u32 = 1000;
/// Signing out waits this long at most for the calls in progress to be saved (Windows gives about 5 s, longer if the user lets it).
const SAVING: Duration = Duration::from_secs(20);

/// The window, while it's there.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The server's end, waited for.
type Ended = Arc<(Mutex<bool>, Condvar)>;

struct Tray {
    window: HWND,
    recorder: Recorder,
    ended: Ended,
    /// With an icon (`--tray`); it's there; and what it shows.
    wanted: bool,
    there: Cell<bool>,
    shown: RefCell<Option<(Mark, String)>>,
    /// What Windows sends when the taskbar starts again (Explorer's crash): the icon went with it.
    taskbar_started: u32,
    /// Quit's question is up.
    asking: Cell<bool>,
    /// The dashboard was last opened: a double click opens it once.
    opened: Cell<Option<Instant>>,
}

thread_local! {
    static TRAY: OnceCell<Tray> = const { OnceCell::new() };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// `s` in a fixed field, cut to it, with its closing 0.
fn wide_into(field: &mut [u16], s: &str) {
    let most = field.len() - 1;
    let mut at = 0;
    for c in s.chars() {
        let mut two = [0; 2];
        let units = c.encode_utf16(&mut two);
        if at + units.len() > most {
            break;
        }
        field[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    field[at] = 0;
}

/// Run `serve` to its end, here; the window beside it.
pub fn run(ctx: &Arc<Ctx>, url: String, serve: impl FnOnce() + Send + 'static) {
    let ended = Ended::default();
    let (recorder, theirs) = (Recorder::new(ctx, url), ended.clone());
    let (tell, window) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new().name("window".into()).spawn(move || window_thread(recorder, theirs, tell));
    if let Err(e) = thread {
        log::warn!("No icon by the clock: starting its thread: {e}");
    }
    let window: Option<usize> = window.recv().ok();
    WINDOW.store(window.unwrap_or(0), Ordering::Relaxed);
    serve();
    *ended.0.lock().unwrap() = true;
    ended.1.notify_all();
    if let Some(window) = window {
        // (Else it stays, dead, until the mouse passes over it.)
        let data = icon_data(window as HWND);
        // SAFETY: `data` is whole; any thread may take an icon away.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
    }
}

/// The recorder has ended, and its process has more to do, or waits: its icon and its window go now. (Another recorder is about
/// to have its own; and Windows waits for the answer of every window there is before somebody is signed out.)
pub fn over() {
    let window = WINDOW.swap(0, Ordering::Relaxed);
    if window != 0 {
        // SAFETY: a message of our own to our window; its thread has a moment to take it.
        unsafe { SendMessageTimeoutW(window as HWND, OVER, 0, 0, SMTO_ABORTIFHUNG, 5000, null_mut()) };
    }
}

/// Say `text` in a window of its own, and wait until it's read.
pub fn alert(text: &str) {
    message(null_mut(), text, MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
}

fn message(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let (text, title) = (wide(text), wide(NAME));
    // SAFETY: both are 0-ended and outlive the call.
    unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), style) }
}

/// The window and its messages, until the process ends. `tell`: the window's handle, once there.
fn window_thread(recorder: Recorder, ended: Ended, tell: std::sync::mpsc::Sender<usize>) {
    let wanted = super::tray();
    let (class, title) = (wide(CLASS), wide(if wanted { WITH_ICON } else { NAME }));
    // SAFETY: the strings are 0-ended and outlive the calls; the class's procedure is ours; the window is
    // this thread's, whose messages are taken below.
    unsafe {
        // (Sharp at any scale, not stretched.)
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module, lpszClassName: class.as_ptr(), ..std::mem::zeroed() });
        // (A top-level window never shown: a message-only one isn't told of signing out.)
        let window = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), module, null());
        if window.is_null() {
            log::warn!("No icon by the clock, and signing out may lose calls in progress: {}", std::io::Error::last_os_error());
            return;
        }
        let taskbar_started = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        TRAY.with(|t| drop(t.set(Tray { window, recorder, ended, wanted, there: Cell::default(), shown: RefCell::default(), taskbar_started, asking: Cell::default(), opened: Cell::default() })));
        if wanted {
            with(Tray::refresh);
            SetTimer(window, 1, EVERY_MS, None);
        }
        let _ = tell.send(window as usize);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn with<R>(f: impl FnOnce(&Tray) -> R) -> Option<R> {
    TRAY.with(|t| t.get().map(f))
}

/// The window's messages.
///
/// SAFETY: Windows calls it, on the window's thread.
unsafe extern "system" fn on_message(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            with(Tray::refresh);
            0
        }
        // (Version 4's: what happened is in the low half of `l`, where in `w`.)
        ON_ICON => {
            let at = |v: usize| (v & 0xffff) as u16 as i16 as i32;
            match l as u32 & 0xffff {
                NIN_SELECT | KEY_SELECT => drop(with(Tray::open)),
                WM_CONTEXTMENU => drop(with(|t| t.menu(POINT { x: at(w), y: at(w >> 16) }))),
                _ => {}
            }
            0
        }
        WM_QUERYENDSESSION => 1,
        // Signing out, or shutting down: the process ends once this returns.
        WM_ENDSESSION => {
            if w != 0 {
                with(Tray::finish);
            }
            0
        }
        OVER => {
            // SAFETY: the window is this thread's; its icon by its name.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                DestroyWindow(window);
                PostQuitMessage(0);
            }
            0
        }
        // (Not the user's doing, there being nothing to close: `taskkill`, a setup program.)
        WM_CLOSE => {
            with(|t| t.recorder.quit());
            0
        }
        _ => {
            if with(|t| t.wanted && msg == t.taskbar_started) == Some(true) {
                with(|t| {
                    t.there.set(false);
                    t.refresh();
                });
            }
            // SAFETY: the message as it came.
            unsafe { DefWindowProcW(window, msg, w, l) }
        }
    }
}

/// The icon by its name (the window and [`ICON`]), nothing said of it.
fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: plain data, for which 0 is "not given".
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: ICON, ..unsafe { std::mem::zeroed() } }
}

/// Its picture: build.rs's resources (packaging/icons/tray.py makes them).
fn picture(mark: Mark) -> HICON {
    let id = match mark {
        Mark::Recording => 2,
        Mark::Idle => 3,
        Mark::Trouble => 4,
    };
    // SAFETY: a resource by its number; shared, so Windows' to free. One missing (built elsewhere than on
    // Windows) is Windows' own picture of a program.
    unsafe {
        let (wide, tall) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let icon = LoadImageW(GetModuleHandleW(null()), id as *const c_void as PCWSTR, IMAGE_ICON, wide, tall, LR_SHARED);
        if icon.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { icon }
    }
}

/// Another recorder here has an icon too.
fn others() -> bool {
    let (class, title) = (wide(CLASS), wide(WITH_ICON));
    let next = |after: HWND| {
        // SAFETY: the strings are 0-ended and outlive the call.
        unsafe { FindWindowExW(null_mut(), after, class.as_ptr(), title.as_ptr()) }
    };
    let first = next(null_mut());
    !first.is_null() && !next(first).is_null()
}

impl Tray {
    fn now(&self) -> Now {
        self.recorder.now(others())
    }

    /// The icon, as the recorder is now.
    fn refresh(&self) {
        if *self.ended.0.lock().unwrap() {
            return;
        }
        let now = self.now();
        let shows = Some((now.mark(), now.tooltip()));
        if self.there.get() && *self.shown.borrow() == shows {
            return;
        }
        let mut data = icon_data(self.window);
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = ON_ICON;
        data.hIcon = picture(now.mark());
        wide_into(&mut data.szTip, &now.tooltip());
        // SAFETY: `data` is whole. (Not there yet, as when signing in, the taskbar still starting: tried again.)
        let done = unsafe {
            if self.there.get() {
                Shell_NotifyIconW(NIM_MODIFY, &data)
            } else {
                let added = Shell_NotifyIconW(NIM_ADD, &data);
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                if added != 0 {
                    Shell_NotifyIconW(NIM_SETVERSION, &data);
                }
                added
            }
        };
        self.there.set(done != 0);
        self.shown.replace(shows);
    }

    fn open(&self) {
        // SAFETY: asks for a setting.
        let twice = Duration::from_millis(unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() }.into());
        if self.opened.replace(Some(Instant::now())).is_none_or(|t| t.elapsed() > twice) {
            self.recorder.open();
        }
    }

    /// The menu, at `at`, and what's chosen in it.
    fn menu(&self, at: POINT) {
        let lines = self.now().menu(true);
        // SAFETY: the menu is made, shown and freed here; its texts are 0-ended and copied by Windows.
        let chosen = unsafe {
            let menu = CreatePopupMenu();
            for (i, line) in lines.iter().enumerate() {
                let (how, text) = match line {
                    Line::Gap => (MF_SEPARATOR, ""),
                    Line::Says(t) => (MF_STRING | MF_GRAYED, t.as_str()),
                    Line::Does(t, _) => (MF_STRING, t.as_str()),
                };
                // (A single & would underline the letter after it.)
                AppendMenuW(menu, how, i + 1, wide(&text.replace('&', "&&")).as_ptr());
            }
            // (In front, or the menu stays when somebody clicks elsewhere; and a message after, or it closes at once the next time.)
            SetForegroundWindow(self.window);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, self.window, null());
            PostMessageW(self.window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            chosen
        };
        let Some(Line::Does(_, does)) = (chosen as usize).checked_sub(1).and_then(|i| lines.get(i)) else { return };
        match does {
            Does::Open => self.recorder.open(),
            Does::Start => self.recorder.start(),
            Does::Stop => self.recorder.stop(),
            Does::Quit => self.quit(),
        }
    }

    fn quit(&self) {
        if self.asking.replace(true) {
            return;
        }
        let yes = self.now().before_quitting().is_none_or(|(question, rest)| message(self.window, &format!("{question}\n\n{rest}"), MB_OKCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND) == IDOK);
        self.asking.set(false);
        if yes {
            self.recorder.quit();
        }
    }

    /// The server ended, and waited for.
    fn finish(&self) {
        log::info!("Signing out or shutting down");
        self.recorder.quit();
        let ended = self.ended.0.lock().unwrap();
        drop(self.ended.1.wait_timeout_while(ended, SAVING, |ended| !*ended));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_tooltip_is_cut_whole() {
        let mut field = [7u16; 4];
        wide_into(&mut field, "ab📻");
        assert_eq!(field[..3], [97, 98, 0], "half a character isn't left");
        wide_into(&mut field, "abcdef");
        assert_eq!(field, [97, 98, 99, 0]);
    }
}

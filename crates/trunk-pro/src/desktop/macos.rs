//! AppKit's side: the application, its icons and menus.

use std::cell::{Cell, OnceCell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use block2::Block;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationTerminateReply, NSMenu, NSMenuDelegate, NSMenuItem, NSRunningApplication, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSActivityOptions, NSObject, NSObjectProtocol, NSProcessInfo, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use trunk_app::config::MacIcon;

use super::macos_icon as icon;
use super::macos_notify as notify;
use super::status::{Does, Line, Mark, Now, Recorder};
use super::NAME;
use crate::runtime::Ctx;

/// The icon follows the recorder this often, s.
const EVERY_S: f64 = 1.0;
/// A click on the app's notification comes this close to macOS opening the app again for it.
const CLICK: Duration = Duration::from_millis(250);

/// The application is running (else there's no main thread to ask, [`show`]).
static RUNNING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The application's delegate, on the main thread.
    static APP: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

/// Run `serve` to its end. In the app ([`super::in_app`]) it has a thread of its own and this one, which
/// must be the main thread, is AppKit's: it doesn't return (AppKit ends the process). Else it's run here.
pub fn run(ctx: &Arc<Ctx>, url: String, serve: impl FnOnce() + Send + 'static) {
    let Some(mtm) = MainThreadMarker::new().filter(|_| super::in_app()) else { return serve() };
    let app = NSApplication::sharedApplication(mtm);
    let delegate = Delegate::new(mtm, Ivars { recorder: Recorder::new(ctx, url), item: RefCell::default(), shown: RefCell::default(), leaving: Cell::default(), done: Cell::default(), clicked: Cell::default() });
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.setMainMenu(Some(&delegate.main_menu()));
    // (Read first: placing it reads the config too, for the name.)
    let at = ctx.config.lock().unwrap().server.mac_icon;
    delegate.place(at);
    // SAFETY: the delegate has `tick:`, and lives as long as the process.
    let timer = unsafe { NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(EVERY_S, &delegate, sel!(tick:), None, true) };
    timer.setTolerance(EVERY_S / 2.0);
    // SAFETY: AppKit's own mode, a constant.
    unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    notify::told_to(&delegate);
    APP.with(|a| drop(a.set(delegate)));
    // No App Nap: with no window it would be slowed, and samples lost. (The Mac may still sleep when idle, as before.)
    let _awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &NSString::from_str("Recording radio calls"));
    RUNNING.store(true, Ordering::Release);
    let server = std::thread::Builder::new().name("server".into()).spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(serve)).is_err() {
            // (As when it panics on the main thread; the hook said why.)
            std::process::exit(101);
        }
        on_main(Delegate::server_done);
    });
    if let Err(e) = server {
        crate::fatal(&format!("starting the server's thread: {e}"));
    }
    app.run();
}

/// Show the icon where the config now says (from any thread).
pub fn show(at: MacIcon) {
    if RUNNING.load(Ordering::Acquire) {
        on_main(move |d| d.place(at));
    }
}

fn on_main(f: impl FnOnce(&Delegate) + Send + 'static) {
    DispatchQueue::main().exec_async(move || APP.with(|a| a.get().map(|d| f(d)).unwrap_or_default()));
}

/// Another recorder is open as the app here (`open -n`, with a config of its own). By its program too: what
/// the app starts (osascript's alerts) goes by the app's id.
fn others() -> bool {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(super::BUNDLE_ID))
        .iter()
        .filter(|a| a.executableURL().and_then(|u| u.lastPathComponent()).is_some_and(|n| n.to_string() == "trunk-pro"))
        .count()
        > 1
}

struct Ivars {
    recorder: Recorder,
    /// The menu bar's, while it's shown there, and the picture it has (the mark, and the label under it).
    item: RefCell<Option<Retained<NSStatusItem>>>,
    shown: RefCell<Option<(Mark, Option<String>)>>,
    /// AppKit was told to wait for the server's end.
    leaving: Cell<bool>,
    done: Cell<bool>,
    /// The notification was last clicked.
    clicked: Cell<Option<Instant>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Delegate doesn't implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        /// Opened again (Finder, a click in the Dock): macOS asks the running one. It does for a click on the
        /// notification too, which shows a file instead: whichever comes first, that's known a moment later.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &NSApplication, _windows: bool) -> bool {
            std::thread::spawn(|| {
                std::thread::sleep(CLICK);
                on_main(|d| {
                    if d.ivars().clicked.get().is_none_or(|t| t.elapsed() > 2 * CLICK) {
                        d.ivars().recorder.open();
                    }
                });
            });
            false
        }

        /// Quit, from anywhere (our menu, the Dock's, logging out): once the server is through.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            if self.ivars().done.get() {
                return NSApplicationTerminateReply::TerminateNow;
            }
            self.ivars().leaving.set(true);
            self.ivars().recorder.quit();
            NSApplicationTerminateReply::TerminateLater
        }

        #[unsafe(method_id(applicationDockMenu:))]
        fn dock_menu(&self, _app: &NSApplication) -> Option<Retained<NSMenu>> {
            let menu = self.menu();
            // (The Dock adds its own Quit.)
            self.fill(&menu, false);
            Some(menu)
        }
    }

    unsafe impl NSMenuDelegate for Delegate {
        /// The menu bar's, about to open.
        #[unsafe(method(menuNeedsUpdate:))]
        fn opening(&self, menu: &NSMenu) {
            menu.removeAllItems();
            self.fill(menu, true);
        }
    }

    impl Delegate {
        #[unsafe(method(openDashboard:))]
        fn open_dashboard(&self, _from: Option<&AnyObject>) {
            self.ivars().recorder.open();
        }

        #[unsafe(method(startRecording:))]
        fn start_recording(&self, _from: Option<&AnyObject>) {
            self.ivars().recorder.start();
        }

        #[unsafe(method(stopRecording:))]
        fn stop_recording(&self, _from: Option<&AnyObject>) {
            self.ivars().recorder.stop();
        }

        #[unsafe(method(showDownload:))]
        fn show_download(&self, _from: Option<&AnyObject>) {
            self.ivars().recorder.show_download();
        }

        #[unsafe(method(quitApp:))]
        fn quit_app(&self, _from: Option<&AnyObject>) {
            if self.now().before_quitting().is_none_or(|(question, rest)| self.confirm(question, &rest)) {
                NSApplication::sharedApplication(self.mtm()).terminate(None);
            }
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _timer: &NSTimer) {
            self.refresh();
            if let Some((title, text, version)) = self.ivars().recorder.to_announce() {
                self.ivars().recorder.announced(&version);
                notify::show(title, text);
            }
        }

        // The notification's (UNUserNotificationCenterDelegate), which may come on any thread: clicked, and about to be shown.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _center: &AnyObject, _response: &AnyObject, done: &Block<dyn Fn()>) {
            on_main(|d| {
                d.ivars().clicked.set(Some(Instant::now()));
                d.ivars().recorder.show_download();
            });
            done.call(());
        }

        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn presented(&self, _center: &AnyObject, _notification: &AnyObject, how: &Block<dyn Fn(usize)>) {
            how.call((notify::SHOWN,));
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    fn now(&self) -> Now {
        self.ivars().recorder.now(others())
    }

    fn place(&self, at: MacIcon) {
        let policy = if at.in_dock() { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
        NSApplication::sharedApplication(self.mtm()).setActivationPolicy(policy);
        let mut item = self.ivars().item.borrow_mut();
        let bar = NSStatusBar::systemStatusBar();
        if at.in_menu_bar() && item.is_none() {
            let new = bar.statusItemWithLength(NSVariableStatusItemLength);
            let menu = self.menu();
            menu.setDelegate(Some(ProtocolObject::from_ref(self)));
            new.setMenu(Some(&menu));
            *item = Some(new);
            self.ivars().shown.replace(None);
        } else if let Some(old) = item.take_if(|_| !at.in_menu_bar()) {
            bar.removeStatusItem(&old);
        }
        drop(item);
        self.refresh();
    }

    /// The menu bar's icon, as the recorder is now.
    fn refresh(&self) {
        let item = self.ivars().item.borrow();
        let Some(button) = item.as_ref().and_then(|i| i.button(self.mtm())) else { return };
        let now = self.now();
        let mark = now.mark();
        let label = now.label();
        let shows = Some((mark, label.clone()));
        if self.ivars().shown.replace(shows.clone()) != shows {
            button.setImage(Some(&icon::mark(mark == Mark::Trouble, label)));
            button.setAppearsDisabled(mark == Mark::Idle);
        }
        button.setToolTip(Some(&NSString::from_str(&now.tooltip())));
    }

    fn menu(&self) -> Retained<NSMenu> {
        let menu = NSMenu::new(self.mtm());
        menu.setAutoenablesItems(false);
        menu
    }

    /// A line of a menu: `does` when clicked, or only said.
    fn add(&self, menu: &NSMenu, title: &str, does: Option<Sel>, key: &str) {
        // SAFETY: the selectors are this class's, each taking the sender.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(self.mtm()), &NSString::from_str(title), does, &NSString::from_str(key)) };
        // SAFETY: the target is the delegate, which lives as long as the process.
        unsafe { item.setTarget(Some(self)) };
        item.setEnabled(does.is_some());
        menu.addItem(&item);
    }

    fn fill(&self, menu: &NSMenu, quit: bool) {
        for line in self.now().menu(quit) {
            match line {
                Line::Gap => menu.addItem(&NSMenuItem::separatorItem(self.mtm())),
                Line::Says(t) => self.add(menu, &t, None, ""),
                Line::Does(t, Does::Open) => self.add(menu, &t, Some(sel!(openDashboard:)), ""),
                Line::Does(t, Does::Start) => self.add(menu, &t, Some(sel!(startRecording:)), ""),
                Line::Does(t, Does::Stop) => self.add(menu, &t, Some(sel!(stopRecording:)), ""),
                Line::Does(t, Does::ShowDownload) => self.add(menu, &t, Some(sel!(showDownload:)), ""),
                Line::Does(t, Does::Quit) => self.add(menu, &t, Some(sel!(quitApp:)), "q"),
            }
        }
    }

    /// The menu bar's left while the app is in front (from the Dock): its name's menu.
    fn main_menu(&self) -> Retained<NSMenu> {
        let (bar, menu) = (self.menu(), self.menu());
        self.add(&menu, &format!("Open {NAME}"), Some(sel!(openDashboard:)), "o");
        menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
        self.add(&menu, &format!("Quit {NAME}"), Some(sel!(quitApp:)), "q");
        let name = NSMenuItem::new(self.mtm());
        name.setSubmenu(Some(&menu));
        bar.addItem(&name);
        bar
    }

    /// Ask `question` before quitting.
    fn confirm(&self, question: &str, rest: &str) -> bool {
        #[allow(deprecated)] // (activate() is macOS 14's.)
        NSApplication::sharedApplication(self.mtm()).activateIgnoringOtherApps(true);
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(question));
        alert.setInformativeText(&NSString::from_str(rest));
        alert.addButtonWithTitle(&NSString::from_str("Quit"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        alert.runModal() == NSAlertFirstButtonReturn
    }

    /// The server has ended, by whichever way: so does the application.
    fn server_done(&self) {
        self.ivars().done.set(true);
        let app = NSApplication::sharedApplication(self.mtm());
        if self.ivars().leaving.get() {
            app.replyToApplicationShouldTerminate(true);
        } else {
            app.terminate(None);
        }
    }
}

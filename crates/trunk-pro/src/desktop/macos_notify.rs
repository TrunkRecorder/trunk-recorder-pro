//! macOS's notifications (the UserNotifications framework), of which the app has one: a newer release's download.

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSError, NSObject, NSString};

#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

/// `UNAuthorizationOptionAlert`.
const ALERT: usize = 1 << 2;
/// `UNNotificationPresentationOptionList` and `Banner`: shown with the app in front too.
pub const SHOWN: usize = 1 << 3 | 1 << 4;

/// The app's. (Only in the app: macOS ends a program that asks for it without one.)
fn center() -> Retained<NSObject> {
    // SAFETY: a class of the framework linked above, and its method of no arguments.
    unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
}

/// What's clicked goes to `delegate`, which has to live as long as the process
/// (`userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:`).
pub fn told_to(delegate: &NSObject) {
    // SAFETY: the property takes any object, and asks it what it answers to.
    unsafe { msg_send![&center(), setDelegate: delegate] }
}

/// Show `title` and `text`. The first time, macOS asks the user whether the app may; not being allowed is their answer.
pub fn show(title: String, text: &'static str) {
    let allowed = RcBlock::new(move |yes: Bool, why: *mut NSError| {
        // SAFETY: an error, or null, that lives as long as the call.
        match unsafe { why.as_ref() } {
            _ if yes.as_bool() => add(&title, text),
            Some(e) => log::warn!("{title}. macOS didn't show that: {}", e.localizedDescription()),
            None => log::info!("{title}. The app's notifications are off in macOS"),
        }
    });
    // SAFETY: the options, and a block of the arguments the method says, which it copies.
    unsafe { msg_send![&center(), requestAuthorizationWithOptions: ALERT, completionHandler: &*allowed] }
}

/// (From any thread, as all of the framework.)
fn add(title: &str, text: &str) {
    // SAFETY: the framework's classes, made and filled as it says; nothing is kept here.
    unsafe {
        let content: Retained<NSObject> = msg_send![class!(UNMutableNotificationContent), new];
        let _: () = msg_send![&content, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&content, setBody: &*NSString::from_str(text)];
        // (By one name: another recorder's here, or an older one still shown, is replaced. No trigger: now.)
        let now: Option<&AnyObject> = None;
        let request: Retained<NSObject> = msg_send![class!(UNNotificationRequest), requestWithIdentifier: &*NSString::from_str("update"), content: &*content, trigger: now];
        let done: Option<&Block<dyn Fn(*mut NSError)>> = None;
        let _: () = msg_send![&center(), addNotificationRequest: &*request, withCompletionHandler: done];
    }
}

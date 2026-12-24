// SPDX-License-Identifier: Apache-2.0
//! Small things of macOS that Slint has not: the icon in the Dock, a second start and the files
//! that the Finder gives us.

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationWillFinishLaunchingNotification,
};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter};

/// "Reduce motion" in the settings of the system.
pub fn reduce_motion() -> bool {
    // SAFETY: a plain question to an object that is always there; both exist since 10.12.
    unsafe {
        let workspace: Retained<NSObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        msg_send![&workspace, accessibilityDisplayShouldReduceMotion]
    }
}

/// The window is closed to the tray: the app leaves both the Dock and Cmd+Tab.
pub fn set_dock_icon(visible: bool) {
    let Some(main) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main).setActivationPolicy(if visible {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    });
}

pub fn activate() {
    let Some(main) = MainThreadMarker::new() else { return };
    #[allow(deprecated)] // A replacement exists only since macOS 14, and we run on 11.
    NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
}

/// What the system asks of a program that runs or is only starting.
#[derive(Clone, Copy)]
pub struct Requests {
    /// Started once more from the Finder or the Dock. There is no second process then.
    pub reopen: fn(),
    /// Files from "Open With" or dropped on the icon in the Dock.
    pub open: fn(Vec<PathBuf>),
    /// Cmd+Q, "Quit" in the menu bar.
    pub quit: fn(),
}

thread_local! {
    static HANDLER: RefCell<Option<Retained<Handler>>> = const { RefCell::new(None) };
    /// Files that came before the program was ready for them.
    static EARLY: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(Some(Vec::new())) };
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and there is no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Requests]
    struct Handler;

    impl Handler {
        #[unsafe(method(starting:))]
        fn starting(&self, _: &NSNotification) {
            self.listen();
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _: Option<&NSObject>) {
            (self.ivars().quit)();
        }

        #[unsafe(method(reopen:reply:))]
        fn reopen(&self, _: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            (self.ivars().reopen)();
        }

        #[unsafe(method(open:reply:))]
        fn open(&self, event: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            let files = files_of(event);
            let ready = EARLY.with_borrow_mut(|early| match early {
                Some(early) => {
                    early.extend_from_slice(&files);
                    false
                }
                None => true,
            });
            if ready && !files.is_empty() {
                (self.ivars().open)(files);
            }
        }
    }
);

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

impl Handler {
    fn listen(&self) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        for (event, method) in [(b"rapp", sel!(reopen:reply:)), (b"odoc", sel!(open:reply:))] {
            // SAFETY: both methods have the signature of a handler, and `HANDLER` keeps the
            // object until the end of the process.
            unsafe {
                let () = msg_send![
                    &manager,
                    setEventHandler: self,
                    andSelector: method,
                    forEventClass: code(b"aevt"),
                    andEventID: code(event),
                ];
            }
        }
    }
}

fn files_of(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    // SAFETY: `keyDirectObject` is four bytes, the result may be nil.
    let list: Option<Retained<NSAppleEventDescriptor>> =
        unsafe { msg_send![event, paramDescriptorForKeyword: code(b"----")] };
    list.map(|list| files_in(&list)).unwrap_or_default()
}

fn files_in(list: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    // One file comes without a list, and the first in a list has the number 1.
    let path = |item: &NSAppleEventDescriptor| Some(PathBuf::from(item.fileURLValue()?.path()?.to_string()));
    match list.numberOfItems() {
        0 => path(list).into_iter().collect(),
        count => (1..=count).filter_map(|at| path(&*list.descriptorAtIndex(at)?)).collect(),
    }
}

/// To be called before the event loop starts. The file hitpad was started with comes before the
/// first turn of the loop, and AppKit takes these events for itself just before that, so the
/// handlers are set in between.
pub fn listen(requests: Requests) {
    let Some(main) = MainThreadMarker::new() else { return };
    let this = Handler::alloc(main).set_ivars(requests);
    // SAFETY: the plain `init` of NSObject.
    let this: Retained<Handler> = unsafe { msg_send![super(this), init] };
    // SAFETY: the method takes a notification, and `HANDLER` keeps the object alive.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &this,
            sel!(starting:),
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
        );
    }
    HANDLER.with(|h| *h.borrow_mut() = Some(this));
}

/// The item "Quit" of winit ends the process on the spot. After this it does what "Quit" in our own
/// menus does. The end of the session and the menu in the Dock go another way and stay as they are.
/// The menu bar is there once the loop runs.
pub fn take_over_quit() {
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    let none: Option<&NSObject> = None;
    HANDLER.with_borrow(|handler| {
        let Some(handler) = handler else { return };
        // SAFETY: plain questions to the menus of AppKit, whose methods and types these are; an
        // index comes from the menu it is used on. `HANDLER` keeps the target alive.
        unsafe {
            let bar: Option<Retained<NSObject>> = msg_send![&app, mainMenu];
            let Some(bar) = bar else { return };
            let count: isize = msg_send![&bar, numberOfItems];
            for at in 0..count {
                let item: Retained<NSObject> = msg_send![&bar, itemAtIndex: at];
                let menu: Option<Retained<NSObject>> = msg_send![&item, submenu];
                let Some(menu) = menu else { continue };
                let at: isize = msg_send![&menu, indexOfItemWithTarget: none, andAction: sel!(terminate:)];
                if at >= 0 {
                    let item: Retained<NSObject> = msg_send![&menu, itemAtIndex: at];
                    let () = msg_send![&item, setTarget: &**handler];
                    let () = msg_send![&item, setAction: sel!(quit:)];
                }
            }
        }
    });
}

/// The files hitpad was started with. Those that come later go to `Requests::open`.
pub fn early_files() -> Vec<PathBuf> {
    EARLY.with_borrow_mut(Option::take).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use objc2_foundation::{NSString, NSURL};

    use super::*;

    #[test]
    fn files_come_alone_and_in_a_list() {
        let file = |path: &str| {
            NSAppleEventDescriptor::descriptorWithFileURL(&NSURL::fileURLWithPath(&NSString::from_str(path)))
        };
        assert_eq!(files_in(&file("/tmp/a b/гудок.mp3")), [PathBuf::from("/tmp/a b/гудок.mp3")]);
        let list = NSAppleEventDescriptor::listDescriptor();
        list.insertDescriptor_atIndex(&file("/tmp/1.wav"), 1);
        list.insertDescriptor_atIndex(&file("/tmp/2.wav"), 2);
        assert_eq!(files_in(&list), [PathBuf::from("/tmp/1.wav"), PathBuf::from("/tmp/2.wav")]);
    }
}

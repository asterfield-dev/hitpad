//! Мелочи macOS, которых нет в Slint: значок в Dock и повторный запуск.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

/// Окно закрыто в трей: приложение исчезает и из Dock, и из Cmd+Tab.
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
    #[allow(deprecated)] // Замена есть только с macOS 14, а мы работаем с 11.
    NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
}

thread_local! {
    static HANDLER: RefCell<Option<Retained<Reopen>>> = const { RefCell::new(None) };
}

struct Ivars {
    action: fn(),
}

define_class!(
    // SAFETY: у NSObject нет требований к наследникам, Drop не реализован.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Reopen;

    impl Reopen {
        #[unsafe(method(reopen:reply:))]
        fn reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            (objc2::DefinedClass::ivars(self).action)();
        }
    }
);

/// Запуск из Finder или Dock, когда kvak уже работает в трее. Второго процесса
/// система не создаёт, а присылает событие «открыть заново».
pub fn on_reopen(action: fn()) {
    let Some(main) = MainThreadMarker::new() else { return };
    let this = Reopen::alloc(main).set_ivars(Ivars { action });
    // SAFETY: обычный init у NSObject.
    let this: Retained<Reopen> = unsafe { msg_send![super(this), init] };
    let code = |s: &[u8; 4]| u32::from_be_bytes(*s);
    // SAFETY: у метода ровно такая сигнатура, а объект живёт до конца процесса.
    unsafe {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let () = msg_send![
            &manager,
            setEventHandler: &*this,
            andSelector: sel!(reopen:reply:),
            forEventClass: code(b"aevt"),
            andEventID: code(b"rapp"),
        ];
    }
    HANDLER.with(|h| *h.borrow_mut() = Some(this));
}

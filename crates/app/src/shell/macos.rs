// SPDX-License-Identifier: Apache-2.0
//! macOS: the lights in our row, the panel above full screen windows, the icon.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSColor, NSEventMask, NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSScreen,
    NSStatusBarButton, NSStatusWindowLevel, NSTitlebarSeparatorStyle, NSToolbar, NSView, NSWindow,
    NSWindowButton, NSWindowCollectionBehavior, NSWindowDidExitFullScreenNotification, NSWindowTabbingMode,
    NSWindowToolbarStyle, NSWindowWillEnterFullScreenNotification, NSWindowWillExitFullScreenNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSRect, NSUserDefaults, ns_string};
use slint::Timer;
use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::{Window, WindowAttributes};

use super::{Rect, Spot};

pub fn attributes(attrs: WindowAttributes, mini: bool) -> WindowAttributes {
    if mini {
        return attrs;
    }
    attrs.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
}

pub fn dress_main(window: &Window) {
    let Some((main, view, window)) = native(window) else { return };
    pass_clicks(view);
    window.setTabbingMode(NSWindowTabbingMode::Disallowed);
    window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    if window.toolbar().is_none() {
        // An empty toolbar raises the header to 52 px, and the system itself keeps the lights
        // in the middle, on resize too.
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(main), ns_string!("hitpad"));
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        window.setToolbar(Some(&toolbar));
    }
    watch_full_screen(main);
}

pub fn dress_mini(window: &Window) {
    let Some((_, view, window)) = native(window) else { return };
    act_as_panel(&window);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    // Our frame is opaque all over (see vendor/softbuffer/HITPAD.md), the layer cuts the corners.
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(super::MINI_CORNER.into());
        layer.setMasksToBounds(true);
    }
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(true);
    window.invalidateShadow();
}

pub fn pointer(window: &Window) -> Option<(f32, f32)> {
    let (_, view, window) = native(window)?;
    let at = window.mouseLocationOutsideOfEventStream();
    // In a window of macOS the zero is at the bottom.
    Some((at.x as f32, (view.frame().size.height - at.y) as f32))
}

/// `Window::focus_window` would make the whole program active: a full screen game minimizes
/// because of that, and the main window pops up together with the panel.
pub fn focus_mini(window: &Window) {
    if let Some((_, _, window)) = native(window) {
        window.makeKeyAndOrderFront(None);
    }
}

/// We have no frame, but the system draws dimmed lights for its own theme, and on a light
/// header under a dark system they cannot be seen. The theme of the window stays as it is:
/// winit learns of a change of the system theme by it.
pub fn tint(window: &Window, dark: bool, _rgb: [u8; 3]) {
    let Some((_, _, window)) = native(window) else { return };
    // SAFETY: these are constant strings of AppKit.
    let name = unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
    // SAFETY: the button lives as long as the window does, and its parent with it.
    let bar = window.standardWindowButton(NSWindowButton::CloseButton).and_then(|b| unsafe { b.superview() });
    if let Some(bar) = bar {
        bar.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }
}

pub fn lead(window: &Window) -> f32 {
    if FULL.get() {
        return 0.0;
    }
    let Some((_, _, window)) = native(window) else { return 0.0 };
    // The last Resized on leaving full screen comes while the toolbar and the lights are not
    // in place yet. The previous answer does then.
    if window.toolbar().is_some_and(|toolbar| toolbar.isVisible()) {
        let edge = |button| {
            let button = window.standardWindowButton(button)?;
            Some(button.convertRect_toView(button.bounds(), None))
        };
        if let (Some(close), Some(zoom)) =
            (edge(NSWindowButton::CloseButton), edge(NSWindowButton::ZoomButton))
        {
            // As much to the right of the lights as to the left.
            LEAD.set((zoom.origin.x + zoom.size.width + close.origin.x) as f32);
        }
    }
    LEAD.get()
}

pub fn title_double_click(window: &Window) {
    let Some((_, _, window)) = native(window) else { return };
    let action = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleActionOnDoubleClick"));
    match action.map(|action| action.to_string()).as_deref() {
        Some("None") => {}
        Some("Minimize") => window.performMiniaturize(None),
        // "Fill" of macOS 15 has no public call, and the difference is only in the margins.
        _ => window.performZoom(None),
    }
}

pub fn tray_icon(_show: impl Fn(slint::Image) + 'static) {}

/// Slint creates the icon later than `Tray::show`, so we wait for it to appear.
pub fn dress_tray() {
    fn attempt(left: u32) {
        let button = MainThreadMarker::new().and_then(tray_button);
        if let Some(button) = button {
            button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        } else if left > 0 {
            Timer::single_shot(Duration::from_millis(100), move || attempt(left - 1));
        }
    }
    attempt(50);
}

pub fn has_tray() -> bool {
    true
}

pub fn tray_clicked() -> Option<Spot> {
    let main = MainThreadMarker::new()?;
    // Each screen has its own copy of the icon: the clicked one is the one whose window is in the event.
    let event = NSApplication::sharedApplication(main).currentEvent();
    let clicked = event.and_then(|event| event.window(main)).filter(|w| w.level() == NSStatusWindowLevel);
    spot(main, clicked)
}

pub fn tray_clicked_right() -> bool {
    let Some(main) = MainThreadMarker::new() else { return false };
    let event = NSApplication::sharedApplication(main).currentEvent();
    event.is_some_and(|event| {
        event.r#type() == NSEventType::RightMouseUp
            || event.modifierFlags().contains(NSEventModifierFlags::Control)
    })
}

pub fn tray_corner() -> Option<Spot> {
    spot(MainThreadMarker::new()?, None)
}

fn spot(main: MainThreadMarker, icon: Option<Retained<NSWindow>>) -> Option<Spot> {
    // Cocoa counts from the bottom of the main screen, winit from the top.
    let height = NSScreen::screens(main).firstObject()?.frame().size.height;
    let rect = |r: NSRect| Rect {
        x: r.origin.x,
        y: height - r.origin.y - r.size.height,
        w: r.size.width,
        h: r.size.height,
    };
    // Until the system has found a place for the icon, or hides it, its window lies off screen.
    let seen = icon.or_else(|| tray_button(main)?.window()).and_then(|window| {
        let (icon, screen) = (rect(window.frame()), window.screen()?);
        super::overlap(icon, rect(screen.frame())).map(|_| (icon, screen))
    });
    if let Some((icon, screen)) = seen {
        return Some(Spot { icon, area: rect(screen.visibleFrame()), scale: Some(1.0) });
    }
    let area = rect(NSScreen::mainScreen(main)?.visibleFrame());
    let icon = Rect { x: area.x + area.w, y: area.y, w: 0.0, h: 0.0 };
    Some(Spot { icon, area, scale: Some(1.0) })
}

/// The button of the icon that Slint created: Slint does not give it out.
fn tray_button(main: MainThreadMarker) -> Option<Retained<NSStatusBarButton>> {
    fn find(view: &NSView) -> Option<Retained<NSStatusBarButton>> {
        view.subviews().iter().find_map(|view| match view.downcast::<NSStatusBarButton>() {
            Ok(button) => Some(button),
            Err(view) => find(&view),
        })
    }
    let windows = NSApplication::sharedApplication(main).windows();
    windows.iter().filter(|w| w.level() == NSStatusWindowLevel).find_map(|w| find(&*w.contentView()?))
}

fn native(window: &Window) -> Option<(MainThreadMarker, &NSView, Retained<NSWindow>)> {
    let main = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else { return None };
    // SAFETY: winit gives the NSView of its live window, and the reference lives no longer than it.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    Some((main, view, view.window()?))
}

/// Above a full screen window of another program, a program with an icon in the Dock can show
/// only a non-activating panel, and only such a panel takes the keyboard without making the
/// program active. winit creates a plain NSWindow, and changing its class to NSPanel breaks KVO,
/// so the program crashes when it closes the window. So we answer "yes" to the question AppKit
/// asks the window itself. The method is private: without it the panel is seen only on its own desktops.
fn act_as_panel(window: &NSWindow) {
    extern "C-unwind" fn is_panel(window: &NSWindow, _: Sel) -> Bool {
        // All winit windows have one class, and only the panel lives above the others.
        Bool::new(window.level() == NSFloatingWindowLevel)
    }
    // SAFETY: the receiver of a window method is always NSWindow, the signature is `- (BOOL)method`.
    unsafe {
        let imp = std::mem::transmute::<extern "C-unwind" fn(&NSWindow, Sel) -> Bool, Imp>(is_panel);
        answer(window, sel!(_isNonactivatingPanel), imp);
    }
}

/// Without this AppKit takes the top 66 px of the window for a header, takes the presses and
/// drags the window by them: the search field and the buttons in our row would not work.
/// `movable = false` turns that off too, but also macOS tiling and the move off a disconnected screen.
fn pass_clicks(view: &NSView) {
    extern "C-unwind" fn no(_: &NSView, _: Sel) -> Bool {
        Bool::NO
    }
    // SAFETY: the receiver of a view method is always NSView, the signature is `- (BOOL)method`.
    unsafe {
        let imp = std::mem::transmute::<extern "C-unwind" fn(&NSView, Sel) -> Bool, Imp>(no);
        answer(view, sel!(mouseDownCanMoveWindow), imp);
    }
}

/// Adds a `- (BOOL)method` method to the class of the object. Changes nothing if it is there already.
///
/// # Safety
/// `imp` takes an object of this class and a selector, and returns `Bool`.
unsafe fn answer(object: &AnyObject, method: Sel, imp: Imp) {
    // BOOL: signed char on Intel, a real bool on ARM.
    let types = if cfg!(target_arch = "x86_64") { c"c@:" } else { c"B@:" };
    // SAFETY: classes live until the process ends, the caller answers for the signature.
    unsafe { class_addMethod(std::ptr::from_ref(object.class()).cast_mut(), method, imp, types.as_ptr()) };
}

thread_local! {
    /// The main window is in full screen or on its way there.
    static FULL: Cell<bool> = const { Cell::new(false) };
    static LEAD: Cell<f32> = const { Cell::new(0.0) };
}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, Drop is not implemented.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct FullScreen;

    impl FullScreen {
        #[unsafe(method(enter:))]
        fn enter(&self, note: &NSNotification) {
            FULL.set(true);
            show_toolbar(note, false);
        }

        #[unsafe(method(exit:))]
        fn exit(&self, note: &NSNotification) {
            FULL.set(false);
            show_toolbar(note, true);
        }
    }
);

/// In full screen the empty toolbar would cover our top row with its bar.
fn show_toolbar(note: &NSNotification, visible: bool) {
    let window = note.object().and_then(|object| object.downcast::<NSWindow>().ok());
    if let Some(toolbar) = window.and_then(|window| window.toolbar()) {
        toolbar.setVisible(visible);
    }
}

/// winit holds the window delegate, so we watch by notifications: once for all windows.
fn watch_full_screen(main: MainThreadMarker) {
    thread_local! {
        static WATCHER: RefCell<Option<Retained<FullScreen>>> = const { RefCell::new(None) };
    }
    WATCHER.with_borrow_mut(|slot| {
        if slot.is_some() {
            return;
        }
        let this = FullScreen::alloc(main).set_ivars(());
        // SAFETY: the usual init of NSObject.
        let this: Retained<FullScreen> = unsafe { msg_send![super(this), init] };
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: the methods have the signature of a notification handler, window notifications
        // come on the main thread, and the observer lives until the process ends.
        unsafe {
            for (selector, name) in [
                (sel!(enter:), NSWindowWillEnterFullScreenNotification),
                (sel!(exit:), NSWindowWillExitFullScreenNotification),
                (sel!(exit:), NSWindowDidExitFullScreenNotification),
            ] {
                center.addObserver_selector_name_object(&this, selector, Some(name), None);
            }
        }
        *slot = Some(this);
    });
}

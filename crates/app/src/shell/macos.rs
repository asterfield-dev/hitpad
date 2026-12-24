//! macOS: светофор в нашей строке, панель поверх полноэкранных окон, значок.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSColor, NSEventMask, NSFloatingWindowLevel, NSScreen, NSStatusBarButton, NSStatusWindowLevel,
    NSTitlebarSeparatorStyle, NSToolbar, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior,
    NSWindowDidExitFullScreenNotification, NSWindowTabbingMode, NSWindowToolbarStyle,
    NSWindowWillEnterFullScreenNotification, NSWindowWillExitFullScreenNotification,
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
        // Пустой тулбар поднимает шапку до 52 px, и система сама держит светофор
        // по середине, в том числе при изменении размера.
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(main), ns_string!("kvak"));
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
    // Кадр у нас непрозрачный целиком (см. vendor/softbuffer/KVAK.md), углы срезает слой.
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

/// `Window::focus_window` сделал бы активной всю программу: игра на весь экран от
/// этого сворачивается, а вместе с панелью выскакивает главное окно.
pub fn focus_mini(window: &Window) {
    if let Some((_, _, window)) = native(window) {
        window.makeKeyAndOrderFront(None);
    }
}

/// Рамки у нас нет, но погасший светофор система рисует под свою тему, и на светлой
/// шапке при тёмной системе его не видно. Тему окна не трогаем: по ней winit узнаёт
/// о смене темы системы.
pub fn tint(window: &Window, dark: bool, _rgb: [u8; 3]) {
    let Some((_, _, window)) = native(window) else { return };
    // SAFETY: это постоянные строки AppKit.
    let name = unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
    // SAFETY: кнопка жива, пока живо окно, и её родитель вместе с ней.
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
    // Последний Resized при выходе из полного экрана приходит, пока тулбара и светофора
    // ещё нет на месте. Тогда годится прежний ответ.
    if window.toolbar().is_some_and(|toolbar| toolbar.isVisible()) {
        let edge = |button| {
            let button = window.standardWindowButton(button)?;
            Some(button.convertRect_toView(button.bounds(), None))
        };
        if let (Some(close), Some(zoom)) =
            (edge(NSWindowButton::CloseButton), edge(NSWindowButton::ZoomButton))
        {
            // Справа от светофора столько же, сколько слева.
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
        // Для «Заполнить» из macOS 15 открытого вызова нет, а разница только в полях.
        _ => window.performZoom(None),
    }
}

pub fn tray_icon(_show: impl Fn(slint::Image) + 'static) {}

/// Slint создаёт значок не в `Tray::show`, а позже, поэтому ждём его появления.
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
    // На каждом экране своя копия значка: щёлкнули по той, чьё окно в событии.
    let event = NSApplication::sharedApplication(main).currentEvent();
    let clicked = event.and_then(|event| event.window(main)).filter(|w| w.level() == NSStatusWindowLevel);
    spot(main, clicked)
}

pub fn tray_corner() -> Option<Spot> {
    spot(MainThreadMarker::new()?, None)
}

fn spot(main: MainThreadMarker, icon: Option<Retained<NSWindow>>) -> Option<Spot> {
    // Cocoa считает снизу от главного экрана, winit сверху.
    let height = NSScreen::screens(main).firstObject()?.frame().size.height;
    let rect = |r: NSRect| Rect {
        x: r.origin.x,
        y: height - r.origin.y - r.size.height,
        w: r.size.width,
        h: r.size.height,
    };
    // Пока система не нашла значку место или прячет его, окно значка лежит за экраном.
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

/// Кнопка значка, который создал Slint: наружу он её не отдаёт.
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
    // SAFETY: winit отдаёт NSView своего живого окна, а ссылка живёт не дольше него.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    Some((main, view, view.window()?))
}

/// Поверх чужого полноэкранного окна программа со значком в Dock может показать только
/// неактивирующую панель, и только та берёт клавиатуру, не делая программу активной.
/// winit создаёт обычное NSWindow, а смена его класса на NSPanel ломает KVO, и программа
/// падает, закрывая окно. Поэтому отвечаем «да» на вопрос, который AppKit задаёт самому
/// окну. Метод закрытый: если его не станет, панель будет видна только на своих столах.
fn act_as_panel(window: &NSWindow) {
    extern "C-unwind" fn is_panel(window: &NSWindow, _: Sel) -> Bool {
        // Класс у всех окон winit один, а поверх остальных живёт только панель.
        Bool::new(window.level() == NSFloatingWindowLevel)
    }
    // SAFETY: получатель у метода окна всегда NSWindow, сигнатура `- (BOOL)метод`.
    unsafe {
        let imp = std::mem::transmute::<extern "C-unwind" fn(&NSWindow, Sel) -> Bool, Imp>(is_panel);
        answer(window, sel!(_isNonactivatingPanel), imp);
    }
}

/// Без этого AppKit считает верхние 66 px окна шапкой, забирает нажатия себе и таскает
/// за них окно: поле поиска и кнопки в нашей строке не работали бы. `movable = false`
/// отключает то же самое, но заодно и плитки macOS, и переезд с отключённого экрана.
fn pass_clicks(view: &NSView) {
    extern "C-unwind" fn no(_: &NSView, _: Sel) -> Bool {
        Bool::NO
    }
    // SAFETY: получатель у метода вида всегда NSView, сигнатура `- (BOOL)метод`.
    unsafe {
        let imp = std::mem::transmute::<extern "C-unwind" fn(&NSView, Sel) -> Bool, Imp>(no);
        answer(view, sel!(mouseDownCanMoveWindow), imp);
    }
}

/// Добавляет классу объекта метод `- (BOOL)метод`. Если он там уже есть, ничего не меняет.
///
/// # Safety
/// `imp` принимает объект этого класса и селектор, а возвращает `Bool`.
unsafe fn answer(object: &AnyObject, method: Sel, imp: Imp) {
    // BOOL: на Intel это signed char, на ARM настоящий bool.
    let types = if cfg!(target_arch = "x86_64") { c"c@:" } else { c"B@:" };
    // SAFETY: классы живут до конца процесса, за сигнатуру отвечает вызывающий.
    unsafe { class_addMethod(std::ptr::from_ref(object.class()).cast_mut(), method, imp, types.as_ptr()) };
}

thread_local! {
    /// Главное окно в полном экране или на пути туда.
    static FULL: Cell<bool> = const { Cell::new(false) };
    static LEAD: Cell<f32> = const { Cell::new(0.0) };
}

define_class!(
    // SAFETY: у NSObject нет требований к наследникам, Drop не реализован.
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

/// В полном экране пустой тулбар закрыл бы нашу верхнюю строку своей полосой.
fn show_toolbar(note: &NSNotification, visible: bool) {
    let window = note.object().and_then(|object| object.downcast::<NSWindow>().ok());
    if let Some(toolbar) = window.and_then(|window| window.toolbar()) {
        toolbar.setVisible(visible);
    }
}

/// Делегат окна занят winit, поэтому следим через уведомления: один раз на все окна.
fn watch_full_screen(main: MainThreadMarker) {
    thread_local! {
        static WATCHER: RefCell<Option<Retained<FullScreen>>> = const { RefCell::new(None) };
    }
    WATCHER.with_borrow_mut(|slot| {
        if slot.is_some() {
            return;
        }
        let this = FullScreen::alloc(main).set_ivars(());
        // SAFETY: обычный init у NSObject.
        let this: Retained<FullScreen> = unsafe { msg_send![super(this), init] };
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: у методов сигнатура обработчика уведомлений, сами уведомления окна
        // приходят в главном потоке, а наблюдатель живёт до конца процесса.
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

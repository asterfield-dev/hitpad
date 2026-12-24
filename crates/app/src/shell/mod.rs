//! Окна и системы: то, что на каждой ОС делается по-своему и чего нет в Slint.
//! Остальному приложению видно только объявленное здесь.
//!
//! Порядок для любого окна: [`attributes`] в крючке winit, потом [`dress_main`]
//! или [`dress_mini`], когда окно winit создано. Лучше до `show()`: тогда человек
//! не увидит, как светофор прыгает на место. На Wayland окна до показа нет.

use std::cell::Cell;

use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::window::{Window, WindowAttributes};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(all(unix, not(target_os = "macos")), path = "linux.rs")]
mod os;
#[cfg(any(windows, test))]
mod tray;

/// Просвет между панелью и значком или краем экрана, логические px.
const GAP: f64 = 8.0;

/// Скругление мини-панели, логические px: им же рисовать её рамку, а фон лить до
/// самых углов. Срезает углы система. Там, где она этого не умеет (Windows 10, X11),
/// или режет по-своему (Windows 11), панель рисуется прямоугольной.
pub const MINI_CORNER: f32 = if cfg!(target_os = "macos") { 12.0 } else { 0.0 };

thread_local! {
    static MINI: Cell<bool> = const { Cell::new(false) };
}

/// Создаёт мини-панель: `shell::mini(ui::MiniWindow::new)`. Заголовок окна в крючок
/// winit ещё не попадает, поэтому [`attributes`] узнаёт панель по этой обёртке.
pub fn mini<T>(create: impl FnOnce() -> T) -> T {
    MINI.set(true);
    let made = create();
    MINI.set(false);
    made
}

/// Для `BackendSelector::with_winit_window_attributes_hook`.
pub fn attributes(attrs: WindowAttributes) -> WindowAttributes {
    os::attributes(attrs, MINI.get())
}

/// Главное окно: светофор, шапка, полный экран. Повторный вызов безвреден.
pub fn dress_main(window: &Window) {
    os::dress_main(window);
}

/// Мини-панель: поверх чужих окон, на текущем рабочем столе, без кнопки на панели
/// задач. Повторный вызов безвреден.
pub fn dress_mini(window: &Window) {
    os::dress_mini(window);
}

/// Фокус на мини-панель вместо `Window::focus_window`: на macOS без активации всей программы.
pub fn focus_mini(window: &Window) {
    os::focus_mini(window);
}

/// Whether a window has to be shown before it can be dressed: on Wayland the system makes
/// it only then.
pub fn shows_first() -> bool {
    cfg!(all(unix, not(target_os = "macos"))) && wayland()
}

/// The same choice as in winit.
fn wayland() -> bool {
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Рамка главного окна в цвет фона `rgb`. Звать после `dress_main` и при смене темы.
pub fn tint(window: &Window, dark: bool, rgb: [u8; 3]) {
    os::tint(window, dark, rgb);
}

/// Отступ слева в верхней строке, где стоит светофор, логические px. Меняется при
/// входе в полный экран и выходе из него: перечитывать на `WindowEvent::Resized`.
pub fn lead(window: &Window) -> f32 {
    os::lead(window)
}

/// Двойной щелчок по пустому месту шапки.
pub fn title_double_click(window: &Window) {
    os::title_double_click(window);
}

/// Отдаёт `show` значок трея под размер и цвет панели задач: сразу и после каждой их смены.
/// Звать до `Tray::show`. Нужно только на Windows, на остальных системах `show` не зовут:
/// там хватает картинки из tray.slint.
pub fn tray_icon(show: impl Fn(slint::Image) + 'static) {
    os::tray_icon(show);
}

/// Учит значок в трее правой кнопке. Звать после `Tray::show`.
pub fn dress_tray() {
    os::dress_tray();
}

/// Есть ли кому показать значок. Панель с треем может запуститься позже нас,
/// поэтому спрашивать, когда ответ нужен, а не один раз при старте.
pub fn has_tray() -> bool {
    os::has_tray()
}

/// Where the pointer is in the window, logical px. winit is silent about it while files are
/// dragged over the window. `None` where the system does not tell (Wayland).
pub fn pointer(window: &slint::Window) -> Option<(f32, f32)> {
    window.with_winit_window(os::pointer).flatten()
}

/// Место, у которого открывают мини-панель.
#[derive(Clone, Debug)]
pub struct Anchor(Option<Spot>);

/// Координаты системные: на macOS логические, на остальных физические px,
/// начало в левом верхнем углу главного экрана.
#[derive(Clone, Debug)]
struct Spot {
    icon: Rect,
    /// Экран без панелей системы.
    area: Rect,
    /// Сколько системных px в логическом на этом экране. `None`: столько же,
    /// сколько у окна (X11 держит один масштаб на все экраны).
    scale: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Где щёлкнули по значку. Звать первым делом из `Tray.clicked`.
pub fn tray_clicked() -> Anchor {
    Anchor(os::tray_clicked())
}

/// То же, когда панель открывают не щелчком, а клавишей, командой или кнопкой.
pub fn tray_corner() -> Anchor {
    Anchor(os::tray_corner())
}

/// Куда поставить панель нынешнего размера: готово для `window.set_outer_position`.
/// `None`: система сама решает, где стоять окнам (Wayland).
pub fn place(anchor: &Anchor, window: &Window) -> Option<PhysicalPosition<i32>> {
    let spot = anchor.0.as_ref()?;
    // Панель ещё стоит на своём экране, а у экрана значка масштаб бывает другой.
    let own = window.scale_factor();
    let scale = spot.scale.unwrap_or(own);
    let size = window.outer_size().to_logical::<f64>(own);
    let (x, y) = beside(spot.icon, spot.area, (size.width * scale, size.height * scale), GAP * scale);
    // На macOS winit переведёт px обратно в логические по масштабу самого окна.
    let back = if cfg!(target_os = "macos") { own } else { 1.0 };
    Some(PhysicalPosition::new((x * back).round() as i32, (y * back).round() as i32))
}

/// Под значком или над ним, смотря с какого края экрана он стоит, и не дальше границ.
fn beside(icon: Rect, area: Rect, (w, h): (f64, f64), gap: f64) -> (f64, f64) {
    // Не clamp: панель бывает больше экрана, и тогда важнее её левый верхний угол.
    let keep = |at: f64, from: f64, room: f64, size: f64| at.min(from + room - size - gap).max(from + gap);
    let x = icon.x + (icon.w - w) / 2.0;
    let y =
        if icon.y + icon.h / 2.0 < area.y + area.h / 2.0 { icon.y + icon.h + gap } else { icon.y - h - gap };
    (keep(x, area.x, area.w, w), keep(y, area.y, area.h, h))
}

/// Общая часть двух прямоугольников.
#[cfg(not(windows))]
fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (w, h) = ((a.x + a.w).min(b.x + b.w) - x, (a.y + a.h).min(b.y + b.h) - y);
    (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: (f64, f64) = (320.0, 460.0);

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn hangs_under_menu_bar_icon() {
        let area = rect(0.0, 33.0, 1728.0, 1000.0);
        assert_eq!(beside(rect(1200.0, 0.0, 30.0, 33.0), area, PANEL, 8.0), (1055.0, 41.0));
        // Значок у самого края: панель не вылезает за экран.
        assert_eq!(beside(rect(1700.0, 0.0, 28.0, 33.0), area, PANEL, 8.0), (1400.0, 41.0));
    }

    #[test]
    fn stands_on_taskbar() {
        // Второй экран слева от главного: координаты отрицательные.
        let area = rect(-1920.0, 0.0, 1920.0, 1032.0);
        assert_eq!(beside(rect(-100.0, 1032.0, 0.0, 0.0), area, PANEL, 8.0), (-328.0, 564.0));
    }

    #[test]
    #[cfg(not(windows))]
    fn icon_off_screen_does_not_count() {
        let screen = rect(0.0, 0.0, 1728.0, 1117.0);
        assert_eq!(overlap(rect(0.0, 1117.0, 34.0, 33.0), screen), None);
        assert_eq!(overlap(rect(1700.0, 0.0, 34.0, 33.0), screen), Some(rect(1700.0, 0.0, 28.0, 33.0)));
    }

    #[test]
    fn huge_panel_keeps_its_header() {
        let area = rect(0.0, 0.0, 300.0, 400.0);
        assert_eq!(beside(rect(290.0, 400.0, 0.0, 0.0), area, PANEL, 8.0), (8.0, 8.0));
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Windows and systems: what every OS does in its own way and Slint does not have.
//! The rest of the app sees only what is declared here.
//!
//! The order for any window: [`attributes`] in the winit hook, then [`dress_main`]
//! or [`dress_mini`] once the winit window exists. Better before `show()`: then the person
//! does not see the lights jump into place. On Wayland there is no window before it is shown.

use std::cell::Cell;

use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::window::{Window, WindowAttributes};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(all(unix, not(target_os = "macos")), path = "linux.rs")]
mod os;
#[cfg(any(windows, test))]
mod tray;

/// The gap between the panel and the icon or the edge of the screen, logical px.
const GAP: f64 = 8.0;

/// The corner radius of the mini panel, logical px: pour the
/// background to the very corners. The system cuts the corners. Where it cannot (Windows 10,
/// X11), or cuts in its own way (Windows 11), the panel is drawn square.
pub const MINI_CORNER: f32 = if cfg!(target_os = "macos") { 12.0 } else { 0.0 };

/// Whether the panel needs a line round it. On macOS and Windows its shadow parts it from what is
/// under it, and with a line of ours there would be two. On Linux nobody promises a shadow.
pub const MINI_EDGE: bool = cfg!(all(unix, not(target_os = "macos")));

thread_local! {
    static MINI: Cell<bool> = const { Cell::new(false) };
}

/// Creates the mini panel: `shell::mini(ui::MiniWindow::new)`. The title of the window does not
/// reach the winit hook yet, so [`attributes`] knows the panel by this wrapper.
pub fn mini<T>(create: impl FnOnce() -> T) -> T {
    MINI.set(true);
    let made = create();
    MINI.set(false);
    made
}

/// Makes the backend, before the first window.
pub fn select_backend() -> Result<(), slint::PlatformError> {
    // Slint gives a context menu to the system, and there it is grey and square on Windows and has
    // nothing in common with our window. With this it draws ui/style/menu.slint. The menu bar of
    // macOS stays with the system.
    // SAFETY: called on the main thread before hitpad starts any other one.
    unsafe { std::env::set_var("SLINT_NO_MUDA", "1") };
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(attributes)
        .select()
}

/// Of every window that winit makes.
pub fn attributes(attrs: WindowAttributes) -> WindowAttributes {
    os::attributes(attrs, MINI.get())
}

/// The main window: the lights, the header, full screen. A second call does no harm.
pub fn dress_main(window: &Window) {
    os::dress_main(window);
}

/// The mini panel: above the windows of others, on the current desktop, with no button on the
/// taskbar. A second call does no harm.
pub fn dress_mini(window: &Window) {
    os::dress_mini(window);
}

/// Focus to the mini panel in place of `Window::focus_window`: on macOS it does not activate the program.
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

/// The frame of the main window in the background colour `rgb`. Call after `dress_main` and on a new theme.
pub fn tint(window: &Window, dark: bool, rgb: [u8; 3]) {
    os::tint(window, dark, rgb);
}

/// The left indent of the top row, where the lights are, logical px. It changes on entering
/// and leaving full screen: read it again on `WindowEvent::Resized`.
pub fn lead(window: &Window) -> f32 {
    os::lead(window)
}

/// A double click on an empty spot of the header.
pub fn title_double_click(window: &Window) {
    os::title_double_click(window);
}

/// Gives `show` the icon in the tray for the size and colour of the taskbar: at once and after each
/// change of them. Needed only on Windows, other systems do not call `show`: the picture from
/// tray.slint is enough there.
pub fn tray_icon(show: impl Fn(slint::Image) + 'static) {
    os::tray_icon(show);
}

/// Teaches the icon in the tray the right button: it comes as `Tray.clicked` too. Call after
/// `Tray::show`.
pub fn dress_tray() {
    os::dress_tray();
}

/// Is there anybody to show the icon. A panel with a tray may start later than we do,
/// so ask when the answer is needed, not once at start.
pub fn has_tray() -> bool {
    os::has_tray()
}

/// Where the pointer is in the window, logical px. winit is silent about it while files are
/// dragged over the window. `None` where the system does not tell (Wayland).
pub fn pointer(window: &slint::Window) -> Option<(f32, f32)> {
    window.with_winit_window(os::pointer).flatten()
}

/// The place where the mini panel is opened.
#[derive(Clone, Debug)]
pub struct Anchor(Option<Spot>);

/// System coordinates: logical on macOS, physical px on the others,
/// the origin in the top left corner of the main screen.
#[derive(Clone, Debug)]
struct Spot {
    icon: Rect,
    /// The screen without the panels of the system.
    area: Rect,
    /// How many system px are in a logical one on this screen. `None`: as many
    /// as for the window (X11 keeps one scale for all screens).
    scale: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Where the icon was clicked. Call first thing in `Tray.clicked`.
pub fn tray_clicked() -> Anchor {
    Anchor(os::tray_clicked())
}

/// Whether that click was with the right button. Call there too.
pub fn tray_clicked_right() -> bool {
    os::tray_clicked_right()
}

/// The same when the panel is opened not by a click but by a key, a command or a button.
pub fn tray_corner() -> Anchor {
    Anchor(os::tray_corner())
}

/// Where to put the panel of its present size: ready for `window.set_outer_position`.
/// `None`: the system decides where windows stand (Wayland).
pub fn place(anchor: &Anchor, window: &Window) -> Option<PhysicalPosition<i32>> {
    let spot = anchor.0.as_ref()?;
    // The panel is still on its own screen, and the screen of the icon may have another scale.
    let own = window.scale_factor();
    let scale = spot.scale.unwrap_or(own);
    let size = window.outer_size().to_logical::<f64>(own);
    let (x, y) = beside(spot.icon, spot.area, (size.width * scale, size.height * scale), GAP * scale);
    // On macOS winit turns px back into logical ones by the scale of the window itself.
    let back = if cfg!(target_os = "macos") { own } else { 1.0 };
    Some(PhysicalPosition::new((x * back).round() as i32, (y * back).round() as i32))
}

/// Whether a window of this size can be seen and dragged at `at`: its top is on some screen.
pub fn on_screen(at: PhysicalPosition<i32>, window: &Window) -> bool {
    let width = window.outer_size().width;
    let mut screens = window.available_monitors().map(|m| (m.position(), m.size())).peekable();
    // Nobody tells about the screens: leave it where it was.
    screens.peek().is_none() || screens.any(|(from, size)| reachable(at, width, from, size))
}

fn reachable(
    at: PhysicalPosition<i32>,
    width: u32,
    from: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
) -> bool {
    /// So much of the panel is enough to take it with the pointer.
    const GRIP: i32 = 48;
    let (right, bottom) = (from.x + size.width as i32, from.y + size.height as i32);
    at.x + width as i32 >= from.x + GRIP && at.x <= right - GRIP && at.y >= from.y && at.y <= bottom - GRIP
}

/// Under the icon or above it, by the edge of the screen it is on, and not past the borders.
fn beside(icon: Rect, area: Rect, (w, h): (f64, f64), gap: f64) -> (f64, f64) {
    // Not clamp: the panel can be bigger than the screen, and then its top left corner matters more.
    let keep = |at: f64, from: f64, room: f64, size: f64| at.min(from + room - size - gap).max(from + gap);
    let x = icon.x + (icon.w - w) / 2.0;
    let y =
        if icon.y + icon.h / 2.0 < area.y + area.h / 2.0 { icon.y + icon.h + gap } else { icon.y - h - gap };
    (keep(x, area.x, area.w, w), keep(y, area.y, area.h, h))
}

/// The common part of two rectangles.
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
        // The icon is at the very edge: the panel does not stick out of the screen.
        assert_eq!(beside(rect(1700.0, 0.0, 28.0, 33.0), area, PANEL, 8.0), (1400.0, 41.0));
    }

    #[test]
    fn stands_on_taskbar() {
        // The second screen is left of the main one: the coordinates are negative.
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
    fn a_screen_that_is_gone() {
        let seen = |x, y| {
            let (from, size) = (PhysicalPosition::new(0, 0), PhysicalSize::new(1920, 1080));
            reachable(PhysicalPosition::new(x, y), 320, from, size)
        };
        assert!(seen(100, 100) && seen(-200, 0) && seen(1800, 900), "a part is enough");
        assert!(!seen(2500, 100) && !seen(-300, 100), "it stood on another screen");
        assert!(!seen(100, -30) && !seen(100, 1060), "the header cannot be reached");
    }

    #[test]
    fn huge_panel_keeps_its_header() {
        let area = rect(0.0, 0.0, 300.0, 400.0);
        assert_eq!(beside(rect(290.0, 400.0, 0.0, 0.0), area, PANEL, 8.0), (8.0, 8.0));
    }
}

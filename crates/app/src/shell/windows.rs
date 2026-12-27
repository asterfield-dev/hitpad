// SPDX-License-Identifier: Apache-2.0
//! Windows: the frame in the background colour, the panel by the taskbar.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::platform::windows::{
    Color, CornerPreference, IconExtWindows, WindowAttributesExtWindows, WindowExtWindows,
};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::{Icon, Window, WindowAttributes};
use slint::{Image, Timer, TimerMode};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetCursorPos, GetWindowThreadProcessId, SM_CXSMICON, WM_APP, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETTINGCHANGE,
};
use windows::core::{BOOL, w};

use super::{Rect, Spot, tray};

pub fn attributes(attrs: WindowAttributes, mini: bool) -> WindowAttributes {
    // Icon 1 of the program itself. Without it the title bar and the taskbar show a blank one.
    let icon = Icon::from_resource(1, None).ok();
    let attrs = attrs.with_window_icon(icon.clone()).with_taskbar_icon(icon);
    if !mini {
        return attrs;
    }
    // Windows 11 rounds by itself, together with the shadow. On Windows 10 the corners are square.
    // Its thin frame would stand round the panel like a line of ours: `None` leaves only the shadow.
    attrs.with_skip_taskbar(true).with_corner_preference(CornerPreference::Round).with_border_color(None)
}

/// Windows puts each new window a step lower than the last one, and on a small screen the bottom
/// bar ends up behind the taskbar. So a window that is about to appear goes into the middle.
pub fn dress_main(window: &Window) {
    if window.is_visible() != Some(false) {
        return;
    }
    let Ok(at) = window.outer_position() else { return };
    let Some((_, area, _)) = monitor(POINT { x: at.x, y: at.y }) else { return };
    let (outer, inner) = (window.outer_size(), window.inner_size());
    let (width, height) = (outer.width.min(area.w as u32), outer.height.min(area.h as u32));
    if (width, height) != (outer.width, outer.height) {
        let frame = (outer.width - inner.width, outer.height - inner.height);
        let _ = window.request_inner_size(PhysicalSize::new(
            width.saturating_sub(frame.0),
            height.saturating_sub(frame.1),
        ));
    }
    let middle = |from: f64, room: f64, size: u32| (from + (room - f64::from(size)) / 2.0) as i32;
    window.set_outer_position(PhysicalPosition::new(
        middle(area.x, area.w, width),
        middle(area.y, area.h, height),
    ));
}

pub fn dress_mini(window: &Window) {
    window.set_skip_taskbar(true);
}

pub fn focus_mini(window: &Window) {
    window.focus_window();
}

/// The header colour exists only in Windows 11; Windows 10 keeps the dark or the light one.
pub fn tint(window: &Window, dark: bool, [r, g, b]: [u8; 3]) {
    window.set_title_background_color(Some(Color::from_rgb(r, g, b)));
    let text = if dark { Color::from_rgb(255, 255, 255) } else { Color::from_rgb(0, 0, 0) };
    window.set_title_text_color(text);
    // The buttons of the header. `Window::set_theme` does the same, but after it winit stops
    // reporting changes of the system theme.
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw()) else {
        return;
    };
    let dark = BOOL::from(dark);
    // SAFETY: the window is alive while there is a reference to it; the size of the value is passed right.
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(handle.hwnd.get() as *mut _),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        )
    };
}

pub fn lead(_window: &Window) -> f32 {
    0.0
}

pub fn title_double_click(_window: &Window) {}

thread_local! {
    /// Draws the icon anew if the taskbar has become another one.
    static LOOK: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    /// The click that is being handled now is of the right button.
    static RIGHT: Cell<bool> = const { Cell::new(false) };
}

pub fn tray_icon(show: impl Fn(Image) + 'static) {
    let mut shown = None;
    let mut look = move || {
        let now = (tray_size(), light_taskbar());
        if shown.replace(now) != Some(now) {
            let (size, light) = now;
            show(Image::from_rgba8(tray::draw(size, if light { [0; 3] } else { [255; 3] })));
        }
    };
    look();
    LOOK.set(Some(Box::new(look)));
}

/// The icons stand on the taskbar of the main screen, and their size follows its scale.
fn tray_size() -> u32 {
    let scale = monitor(POINT::default()).map_or(1.0, |(_, _, scale)| scale);
    // SAFETY: the function only returns a number.
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, (scale * 96.0).round() as u32) };
    u32::try_from(size).ok().filter(|&size| size > 0).unwrap_or(16)
}

/// The theme of the taskbar is set apart from the theme of programs: `Palette` in Slint knows only
/// the latter. Before Windows 10 1903 there is no such value, and the taskbar there is always dark.
fn light_taskbar() -> bool {
    let mut light = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: we ask only for a DWORD, and `light` has room for exactly that.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && light != 0
}

/// The icon has a hidden window of Slint. It answers the right button only with a menu of the
/// system, and does not tell that the theme or the scale of the taskbar has changed, so its
/// messages go through [`tray_message`] first.
pub fn dress_tray() {
    fn attempt(left: u32) {
        if let Some(window) = tray_window() {
            // SAFETY: the window belongs to this thread, and the procedure lives as long as the program.
            let _ = unsafe { SetWindowSubclass(window, Some(tray_message), 1, 0) };
        } else if left > 0 {
            // Slint makes the window later than `Tray::show`.
            Timer::single_shot(Duration::from_millis(100), move || attempt(left - 1));
        }
    }
    attempt(50);
}

/// Another program on Slint has a window of the same class.
fn tray_window() -> Option<HWND> {
    let mut last = None;
    loop {
        // SAFETY: both functions only read; the handle is from the previous step.
        let (window, thread) = unsafe {
            let window = FindWindowExW(None, last, w!("SlintSystemTrayWindow"), None).ok()?;
            (window, GetWindowThreadProcessId(window, None))
        };
        // SAFETY: the function only returns a number.
        if thread == unsafe { GetCurrentThreadId() } {
            return Some(window);
        }
        last = Some(window);
    }
}

unsafe extern "system" fn tray_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    /// What the icon of Slint sends: its number is in `wparam`, the event of the mouse in the low
    /// word of `lparam`.
    const ICON: u32 = WM_APP + 1;
    thread_local! {
        static SOON: Timer = Timer::default();
    }
    match message {
        ICON if lparam.0 as u32 & 0xFFFF == WM_RBUTTONUP => {
            RIGHT.set(true);
            // SAFETY: the same message with another button, for the procedure it was sent to.
            let answer = unsafe { DefSubclassProc(window, message, wparam, LPARAM(WM_LBUTTONUP as isize)) };
            RIGHT.set(false);
            return answer;
        }
        // They come in a crowd, and the registry may be written after the first of them.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => SOON.with(|timer| {
            timer.start(TimerMode::SingleShot, Duration::from_millis(500), || {
                LOOK.with_borrow_mut(|look| look.as_mut().map(|look| look()));
            });
        }),
        _ => {}
    }
    // SAFETY: the message goes on as it came.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

pub fn has_tray() -> bool {
    true
}

pub fn pointer(window: &Window) -> Option<(f32, f32)> {
    let mut at = POINT::default();
    // SAFETY: the function only writes to the point it was given.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    let zero = window.inner_position().ok()?;
    let scale = window.scale_factor() as f32;
    Some(((at.x - zero.x) as f32 / scale, (at.y - zero.y) as f32 / scale))
}

pub fn tray_clicked() -> Option<Spot> {
    let mut at = POINT::default();
    // SAFETY: the function only writes into the point it is given.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    let (_, area, scale) = monitor(at)?;
    // The icon can also be in the "hidden icons" flyout, so the height of the click is not used:
    // the panel always stands right at the edge of the work area.
    let below = f64::from(at.y) > area.y + area.h / 2.0;
    let icon = Rect { x: at.x.into(), y: if below { area.y + area.h } else { area.y }, w: 0.0, h: 0.0 };
    Some(Spot { icon, area, scale: Some(scale) })
}

pub fn tray_clicked_right() -> bool {
    RIGHT.get()
}

pub fn tray_corner() -> Option<Spot> {
    // The origin is always on the main screen, the clock and the icons are there too.
    let (screen, area, scale) = monitor(POINT::default())?;
    let icon = Rect {
        x: if area.x > screen.x { area.x } else { area.x + area.w },
        y: if area.y > screen.y { area.y } else { area.y + area.h },
        w: 0.0,
        h: 0.0,
    };
    Some(Spot { icon, area, scale: Some(scale) })
}

/// The whole screen, the same without the taskbar, the scale.
fn monitor(at: POINT) -> Option<(Rect, Rect, f64)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: cbSize holds the real size of the struct, the other pointers are to our own variables.
    unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same).ok()?;
    }
    let rect = |r: RECT| Rect {
        x: r.left.into(),
        y: r.top.into(),
        w: (r.right - r.left).into(),
        h: (r.bottom - r.top).into(),
    };
    Some((rect(info.rcMonitor), rect(info.rcWork), f64::from(dpi) / 96.0))
}

//! Windows: рамка в цвет фона, панель у панели задач.

use std::time::Duration;

use slint::winit_030::winit::platform::windows::{
    Color, CornerPreference, IconExtWindows, WindowAttributesExtWindows, WindowExtWindows,
};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::{Icon, Window, WindowAttributes};
use slint::{Image, Timer, TimerMode};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SM_CXSMICON};
use windows::core::{BOOL, w};

use super::{Rect, Spot, tray};

pub fn attributes(attrs: WindowAttributes, mini: bool) -> WindowAttributes {
    // Icon 1 of the program itself. Without it the title bar and the taskbar show a blank one.
    let icon = Icon::from_resource(1, None).ok();
    let attrs = attrs.with_window_icon(icon.clone()).with_taskbar_icon(icon);
    if !mini {
        return attrs;
    }
    // Скругляет Windows 11 сама, вместе с тенью. На десятке углы прямые.
    attrs.with_skip_taskbar(true).with_corner_preference(CornerPreference::Round)
}

pub fn dress_main(_window: &Window) {}

pub fn dress_mini(window: &Window) {
    window.set_skip_taskbar(true);
}

pub fn focus_mini(window: &Window) {
    window.focus_window();
}

/// Цвет шапки есть только в Windows 11; на десятке остаётся тёмная или светлая.
pub fn tint(window: &Window, dark: bool, [r, g, b]: [u8; 3]) {
    window.set_title_background_color(Some(Color::from_rgb(r, g, b)));
    let text = if dark { Color::from_rgb(255, 255, 255) } else { Color::from_rgb(0, 0, 0) };
    window.set_title_text_color(text);
    // Кнопки шапки. `Window::set_theme` делает то же, но после него winit перестаёт
    // сообщать о смене темы системы.
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw()) else {
        return;
    };
    let dark = BOOL::from(dark);
    // SAFETY: окно живо, пока есть ссылка на него; размер значения передан верно.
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

pub fn tray_icon(show: impl Fn(Image) + 'static) {
    thread_local! {
        static WATCH: Timer = Timer::default();
    }
    let mut shown = None;
    let mut look = move || {
        let now = (tray_size(), light_taskbar());
        if shown.replace(now) != Some(now) {
            let (size, light) = now;
            show(Image::from_rgba8(tray::draw(size, if light { [0; 3] } else { [255; 3] })));
        }
    };
    look();
    // О смене масштаба и темы Windows рассказывает только окнам, а у программы в трее своего
    // окна нет: сообщения окна значка Slint оставляет себе.
    WATCH.with(|timer| timer.start(TimerMode::Repeated, Duration::from_secs(5), look));
}

/// Значки стоят на панели задач главного экрана, и размер у них по его масштабу.
fn tray_size() -> u32 {
    let scale = monitor(POINT::default()).map_or(1.0, |(_, _, scale)| scale);
    // SAFETY: функция только возвращает число.
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, (scale * 96.0).round() as u32) };
    u32::try_from(size).ok().filter(|&size| size > 0).unwrap_or(16)
}

/// Тема панели задач настраивается отдельно от темы программ: `Palette` в Slint знает только
/// вторую. До Windows 10 1903 записи нет, и панель там всегда тёмная.
fn light_taskbar() -> bool {
    let mut light = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: просим только DWORD, и места в `light` ровно на него.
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

pub fn dress_tray() {}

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
    // SAFETY: функция только пишет в переданную точку.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    let (_, area, scale) = monitor(at)?;
    // Значок бывает и в окошке «скрытые значки», поэтому высоту щелчка не берём:
    // панель всегда стоит вплотную к краю рабочей области.
    let below = f64::from(at.y) > area.y + area.h / 2.0;
    let icon = Rect { x: at.x.into(), y: if below { area.y + area.h } else { area.y }, w: 0.0, h: 0.0 };
    Some(Spot { icon, area, scale: Some(scale) })
}

pub fn tray_corner() -> Option<Spot> {
    // Начало координат всегда на главном экране, часы и значки там же.
    let (screen, area, scale) = monitor(POINT::default())?;
    let icon = Rect {
        x: if area.x > screen.x { area.x } else { area.x + area.w },
        y: if area.y > screen.y { area.y } else { area.y + area.h },
        w: 0.0,
        h: 0.0,
    };
    Some(Spot { icon, area, scale: Some(scale) })
}

/// Экран целиком, он же без панели задач, масштаб.
fn monitor(at: POINT) -> Option<(Rect, Rect, f64)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: в cbSize настоящий размер структуры, остальные указатели на свои переменные.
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

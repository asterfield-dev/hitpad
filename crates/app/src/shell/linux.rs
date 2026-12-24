// SPDX-License-Identifier: Apache-2.0
//! Linux: the frame is the system's, on X11 we place the panel, on Wayland the compositor does.

use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::platform::x11::{WindowAttributesExtX11, WindowType};
use slint::winit_030::winit::window::{Window, WindowAttributes};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use super::{Rect, Spot, overlap};

pub fn attributes(attrs: WindowAttributes, mini: bool) -> WindowAttributes {
    if !mini {
        return attrs;
    }
    // Such windows are not shown on the taskbar. The type is read when the window appears,
    // changing it later is too late. Wayland has nothing like it.
    //
    // The position itself does not matter, but having one marks it as chosen by us. Without
    // the mark a window manager puts the panel where it likes, whatever we asked before.
    attrs.with_x11_window_type(vec![WindowType::Utility]).with_position(PhysicalPosition::new(0, 0))
}

pub fn dress_main(_window: &Window) {}

pub fn dress_mini(_window: &Window) {}

pub fn focus_mini(window: &Window) {
    window.focus_window();
}

pub fn tint(_window: &Window, _dark: bool, _rgb: [u8; 3]) {}

pub fn lead(_window: &Window) -> f32 {
    0.0
}

pub fn title_double_click(_window: &Window) {}

pub fn tray_icon(_show: impl Fn(slint::Image) + 'static) {}

pub fn dress_tray() {}

pub fn has_tray() -> bool {
    let ask = || {
        let bus = zbus::blocking::Connection::session()?;
        let name = zbus::names::BusName::try_from("org.kde.StatusNotifierWatcher")?;
        zbus::Result::Ok(zbus::blocking::fdo::DBusProxy::new(&bus)?.name_has_owner(name)?)
    };
    ask().unwrap_or(false)
}

pub fn pointer(window: &Window) -> Option<(f32, f32)> {
    thread_local! {
        // Asked thirty times a second, so the connection stays.
        static X11: Option<(RustConnection, u32)> = (!super::wayland())
            .then(|| x11rb::connect(None).ok())
            .flatten()
            .and_then(|(x11, number)| {
                let root = x11.setup().roots.get(number)?.root;
                Some((x11, root))
            });
    }
    let at = X11.with(|x11| {
        let (x11, root) = x11.as_ref()?;
        x11.query_pointer(*root).ok()?.reply().ok()
    })?;
    let zero = window.inner_position().ok()?;
    let scale = window.scale_factor() as f32;
    Some(((i32::from(at.root_x) - zero.x) as f32 / scale, (i32::from(at.root_y) - zero.y) as f32 / scale))
}

/// Slint does not give out the coordinates from the StatusNotifierItem signal, and the pointer is
/// still over the icon.
pub fn tray_clicked() -> Option<Spot> {
    let desktop = Desktop::ask()?;
    let (x, y) = desktop.pointer;
    Some(Spot { icon: Rect { x, y, w: 0.0, h: 0.0 }, area: desktop.area, scale: None })
}

/// The right button opens the menu of the desktop and does not come to us.
pub fn tray_clicked_right() -> bool {
    false
}

/// The right corner by the panel that took the room: at the top, as in GNOME, or at the bottom.
pub fn tray_corner() -> Option<Spot> {
    let Desktop { screen, area, .. } = Desktop::ask()?;
    let y = if area.y > screen.y { area.y } else { area.y + area.h };
    Some(Spot { icon: Rect { x: area.x + area.w, y, w: 0.0, h: 0.0 }, area, scale: None })
}

/// The X11 screen the pointer is over now.
struct Desktop {
    pointer: (f64, f64),
    screen: Rect,
    /// Without the panels.
    area: Rect,
}

impl Desktop {
    fn ask() -> Option<Self> {
        // Under Wayland we do not go to X11: that would start Xwayland.
        if super::wayland() {
            return None;
        }
        let (x11, number) = x11rb::connect(None).ok()?;
        let root = x11.setup().roots.get(number)?;
        let whole = Rect { x: 0.0, y: 0.0, w: root.width_in_pixels.into(), h: root.height_in_pixels.into() };
        let at = x11.query_pointer(root.root).ok()?.reply().ok()?;
        let pointer = (f64::from(at.root_x), f64::from(at.root_y));
        let screen = monitors(&x11, root.root)
            .unwrap_or_default()
            .into_iter()
            .find(|m| (m.x..m.x + m.w).contains(&pointer.0) && (m.y..m.y + m.h).contains(&pointer.1))
            .unwrap_or(whole);
        // In X11 there is one work area for all screens at once.
        let area = work_area(&x11, root.root).and_then(|work| overlap(work, screen)).unwrap_or(screen);
        Some(Self { pointer, screen, area })
    }
}

fn monitors(x11: &RustConnection, root: u32) -> Option<Vec<Rect>> {
    let reply = x11.randr_get_monitors(root, true).ok()?.reply().ok()?;
    let rect = |m: &x11rb::protocol::randr::MonitorInfo| Rect {
        x: m.x.into(),
        y: m.y.into(),
        w: m.width.into(),
        h: m.height.into(),
    };
    Some(reply.monitors.iter().map(rect).collect())
}

fn work_area(x11: &RustConnection, root: u32) -> Option<Rect> {
    let read = |name: &str, length: u32| -> Option<Vec<u32>> {
        let atom = x11.intern_atom(true, name.as_bytes()).ok()?.reply().ok()?.atom;
        let reply = x11.get_property(false, root, atom, AtomEnum::CARDINAL, 0, length).ok()?.reply().ok()?;
        Some(reply.value32()?.collect())
    };
    let desktop =
        read("_NET_CURRENT_DESKTOP", 1).and_then(|list| list.first().copied()).unwrap_or(0) as usize;
    let areas = read("_NET_WORKAREA", 4 * 64)?;
    let (list, _) = areas.as_chunks::<4>();
    let [x, y, w, h] = *list.get(desktop).or(list.first())?;
    Some(Rect { x: x.into(), y: y.into(), w: w.into(), h: h.into() })
}

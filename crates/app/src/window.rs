// SPDX-License-Identifier: Apache-2.0
//! The window: creation, closing to the tray, events of the system.

use std::path::PathBuf;
use std::time::Duration;
use std::{env, io};

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, Timer};

use crate::app::App;
use crate::rings::Rings;
use crate::{shell, ui, with};

/// Calls `then` when the window of winit exists. Slint makes it neither in `new()` nor in
/// `show()` but on the next turn of the loop, and until then there is nothing to dress or to
/// move. Where the system can, the window is shown only by `then`, already in its place.
pub fn once_ready<T: ComponentHandle + 'static>(ui: &T, then: fn(&mut App)) {
    if shell::shows_first() {
        let _ = ui.show();
    }
    let ui = ui.clone_strong();
    let task = async move {
        if let Err(e) = ui.window().winit_window().await {
            eprintln!("hitpad: no window from the system: {e}");
        }
        drop(ui);
        with(then);
    };
    if let Err(e) = slint::spawn_local(task) {
        eprintln!("hitpad: cannot show a window: {e}");
    }
}

impl App {
    /// Shows the window; if it was closed to the tray, creates it anew.
    pub fn show_window(&mut self) {
        self.dock(true);
        if self.ui.is_none()
            && let Err(e) = self.open_window()
        {
            eprintln!("hitpad: cannot open the window: {e}");
            return;
        }
        let Some(ui) = &self.ui else { return };
        ui.window().set_minimized(false);
        once_ready(ui, Self::present_window);
        self.live.visible = true;
        // Whatever opened the window, the first time it begins with the setup.
        if !self.lib.settings.setup_done && !ui.global::<ui::Setup>().get_open() {
            self.open_setup();
        }
        self.tell_theme_mistake();
        self.tell_updated();
        self.wake_live();
    }

    fn present_window(&mut self) {
        let Some(ui) = &self.ui else { return };
        ui.window().with_winit_window(shell::dress_main);
        self.show_chrome();
        let _ = ui.show();
        ui.window().with_winit_window(|w| w.focus_window());
        #[cfg(target_os = "macos")]
        crate::mac::activate();
    }

    /// Makes the window and fills it, but does not show it.
    pub fn open_window(&mut self) -> Result<(), slint::PlatformError> {
        let window = ui::AppWindow::new()?;
        self.apply_language();
        if let Some([width, height]) = self.lib.settings.window {
            window.window().set_size(LogicalSize::new(width as f32, height as f32));
        }
        self.bind_pads(&window);
        self.bind_editor(&window);
        self.bind_prefs(&window);
        self.bind_banner(&window);
        self.bind_toasts(&window);
        self.bind_keys(&window);
        self.bind_setup(&window);
        self.bind_update(&window.global::<ui::Update>());
        bind_chrome(&window);
        crate::rings::bind(&window);
        window.window().on_close_requested(|| {
            // The window cannot be destroyed from inside its own event.
            Timer::single_shot(Duration::ZERO, || with(|a| a.close_window()));
            CloseRequestResponse::KeepWindowShown
        });
        window.window().on_winit_window_event(|_, event| {
            if handle(event) { EventResult::PreventDefault } else { EventResult::Propagate }
        });
        self.ui = Some(window);
        self.show_prefs();
        self.show_groups();
        self.refresh_pads();
        self.show_update();
        self.show_driver();
        self.show_editor();
        Ok(())
    }

    /// The top of the window: room for the lights (full screen hides them) and the colour of the frame.
    pub fn show_chrome(&self) {
        let Some(ui) = &self.ui else { return };
        let theme = ui.global::<ui::Theme>();
        let field = theme.get_field();
        let lead = ui.window().with_winit_window(|w| {
            shell::tint(w, theme.get_dark(), [field.red(), field.green(), field.blue()]);
            shell::lead(w)
        });
        ui.global::<ui::Chrome>().set_lead(lead.unwrap_or(0.0));
    }

    fn close_window(&mut self) {
        if !self.lib.settings.close_to_tray {
            return self.leave();
        }
        // Nowhere to hide: there is no icon to bring the window back. Asked now and not at the
        // start, a panel with a tray may come up later than hitpad.
        if !shell::has_tray() {
            if let Some(ui) = &self.ui {
                ui.window().set_minimized(true);
            }
            return;
        }
        self.remember_window();
        self.release_keys();
        self.end_capture();
        self.leave_prefs();
        self.toasts.clear();
        // Files not yet added wait: open the window, and the sheet is there.
        if let Some(ui) = self.ui.take() {
            let _ = ui.hide();
        }
        self.rest();
        self.dock(false);
    }

    pub fn remember_window(&mut self) {
        let Some(ui) = &self.ui else { return };
        let size = ui.window().size().to_logical(ui.window().scale_factor());
        let size = Some([size.width.round() as u32, size.height.round() as u32]);
        if self.lib.settings.window != size && size != Some([0, 0]) {
            self.lib.settings.window = size;
            self.save_settings();
        }
    }

    fn focus_changed(&mut self, focused: bool) {
        self.live.focused = focused;
        if focused {
            self.recheck_driver();
        } else {
            // We will not see keys released in the window of another program.
            self.modifiers_changed(Default::default());
            self.unpick();
            self.release_keys();
            self.end_capture();
        }
        self.wake_live();
    }

    fn occluded(&mut self, hidden: bool) {
        self.live.visible = !hidden;
        if hidden { self.rest() } else { self.wake_live() }
    }

    fn files_over(&mut self, over: bool) {
        // Every file of a pack comes with an event of its own.
        if over == self.rings.is_some() {
            return;
        }
        self.rings = if over { Some(Rings::start()) } else { None };
        self.draw_rings();
        if let Some(ui) = &self.ui {
            ui.global::<ui::Pads>().set_files_over(over);
        }
        if !over {
            // The last frame stays under the overlay while it leaves, then the memory goes back.
            Timer::single_shot(Duration::from_millis(400), || with(|a| a.forget_rings()));
        }
    }
}

fn bind_chrome(window: &ui::AppWindow) {
    let chrome = window.global::<ui::Chrome>();
    let weak = window.as_weak();
    chrome.on_drag(move || {
        if let Some(w) = weak.upgrade() {
            w.window().with_winit_window(|w| w.drag_window());
        }
    });
    let weak = window.as_weak();
    chrome.on_double_clicked(move || {
        if let Some(w) = weak.upgrade() {
            w.window().with_winit_window(shell::title_double_click);
        }
    });
}

/// Returns true if Slint must not see this event.
fn handle(event: &WindowEvent) -> bool {
    match event {
        WindowEvent::HoveredFile(_) => with(|a| a.files_over(true)),
        WindowEvent::HoveredFileCancelled => with(|a| a.files_over(false)),
        WindowEvent::DroppedFile(path) => dropped(path.clone()),
        WindowEvent::Focused(focused) => {
            let focused = *focused;
            with(move |a| a.focus_changed(focused));
        }
        WindowEvent::Occluded(hidden) => {
            let hidden = *hidden;
            with(move |a| a.occluded(hidden));
        }
        WindowEvent::Resized(_) => with(|a| a.show_chrome()),
        // The colours change a little later, when the interface learns of the new theme.
        WindowEvent::ThemeChanged(_) => {
            Timer::single_shot(Duration::from_millis(50), || with(|a| a.show_chrome()));
        }
        WindowEvent::ModifiersChanged(mods) => {
            let mods = mods.state();
            with(move |a| a.modifiers_changed(mods));
        }
        WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
            let mut taken = false;
            crate::with_now(|a| {
                a.shift_event(event, !is_synthetic);
                taken = a.key_event(event);
            });
            return taken;
        }
        WindowEvent::MouseInput { button, state, .. } => {
            let mut taken = false;
            crate::with_now(|a| taken = a.mouse_event(*button, *state));
            return taken;
        }
        _ => {}
    }
    false
}

/// Files come one by one. We gather a batch so that the queue knows its length at once.
fn dropped(path: PathBuf) {
    thread_local! {
        static BATCH: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let first = BATCH.with_borrow_mut(|batch| {
        batch.push(path);
        batch.len() == 1
    });
    if first {
        Timer::single_shot(Duration::from_millis(30), || {
            let files = BATCH.with_borrow_mut(std::mem::take);
            with(move |a| {
                a.files_over(false);
                a.import(files);
            });
        });
    }
}

/// Licenses of the code of others: next to the program, in .app inside Resources.
pub fn licenses() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    let dir = exe.parent().unwrap_or(&exe);
    [dir.join("../Resources/LICENSES.txt"), dir.join("LICENSES.txt"), PathBuf::from("dist/LICENSES.txt")]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LICENSES.txt"))
}

//! Окно: создание, закрытие в трей, события системы.

use std::path::PathBuf;
use std::time::Duration;
use std::{env, io};

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, Timer};

use crate::app::App;
use crate::dots::Rings;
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
            eprintln!("kvak: no window from the system: {e}");
        }
        drop(ui);
        with(then);
    };
    if let Err(e) = slint::spawn_local(task) {
        eprintln!("kvak: cannot show a window: {e}");
    }
}

impl App {
    /// Показывает окно; если оно было закрыто в трей, создаёт заново.
    pub fn show_window(&mut self) {
        self.dock(true);
        if self.ui.is_none()
            && let Err(e) = self.open_window()
        {
            eprintln!("kvak: cannot open the window: {e}");
            return;
        }
        let Some(ui) = &self.ui else { return };
        ui.window().set_minimized(false);
        once_ready(ui, Self::present_window);
        self.live.visible = true;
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
        bind_chrome(&window);
        crate::dots::bind(&window);
        window.window().on_close_requested(|| {
            // Уничтожать окно изнутри его же события нельзя.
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
        self.show_driver();
        self.show_editor();
        Ok(())
    }

    /// Верх окна: место под светофор (в полном экране его прячет система) и цвет рамки.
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
            return self.quit();
        }
        // Прятать окно некуда: значка, чтобы вернуть его, на экране нет.
        if !self.has_tray {
            if let Some(ui) = &self.ui {
                ui.window().set_minimized(true);
            }
            return;
        }
        self.remember_window();
        self.sleep_live();
        self.end_capture();
        self.engine.probe(false);
        self.toasts.clear();
        // Недобавленные файлы ждут: окно откроют, и лист будет на месте.
        if let Some(ui) = self.ui.take() {
            let _ = ui.hide();
        }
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
            // Отпускание клавиш в чужом окне мы не увидим.
            self.modifiers_changed(Default::default());
            self.end_capture();
        }
        self.wake_live();
    }

    fn occluded(&mut self, hidden: bool) {
        self.live.visible = !hidden;
        if hidden { self.sleep_live() } else { self.wake_live() }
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

/// Возвращает true, если Slint этого события видеть не должен.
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
        // Цвета сменятся чуть позже, когда о новой теме узнает интерфейс.
        WindowEvent::ThemeChanged(_) => {
            Timer::single_shot(Duration::from_millis(50), || with(|a| a.show_chrome()));
        }
        WindowEvent::ModifiersChanged(mods) => {
            let mods = mods.state();
            with(move |a| a.modifiers_changed(mods));
        }
        WindowEvent::KeyboardInput { event, .. } => {
            let mut taken = false;
            crate::with_now(|a| taken = a.key_event(event));
            return taken;
        }
        _ => {}
    }
    false
}

/// Файлы приходят по одному. Собираем пачку, чтобы очередь сразу знала длину.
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

/// Лицензии чужого кода: рядом с программой, в .app внутри Resources.
pub fn licenses() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    let dir = exe.parent().unwrap_or(&exe);
    [dir.join("../Resources/LICENSES.txt"), dir.join("LICENSES.txt"), PathBuf::from("dist/LICENSES.txt")]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LICENSES.txt"))
}

//! Окно: создание, закрытие в трей, события системы.

use std::path::PathBuf;
use std::time::Duration;
use std::{env, io};

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, Timer};

use crate::app::App;
use crate::{ui, with};

impl App {
    /// Показывает окно; если оно было закрыто в трей, создаёт заново.
    pub fn show_window(&mut self) {
        self.dock(true);
        if self.ui.is_none()
            && let Err(e) = self.open_window()
        {
            eprintln!("kvak: окно не открылось: {e}");
            return;
        }
        let Some(ui) = &self.ui else { return };
        ui.window().set_minimized(false);
        let _ = ui.show();
        ui.window().with_winit_window(|w| w.focus_window());
        #[cfg(target_os = "macos")]
        crate::mac::activate();
        self.live.visible = true;
        self.wake_live();
    }

    fn open_window(&mut self) -> Result<(), slint::PlatformError> {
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

    fn close_window(&mut self) {
        if !self.lib.settings.close_to_tray {
            return self.quit();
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

    fn files_over(&self, over: bool) {
        if let Some(ui) = &self.ui {
            ui.global::<ui::Pads>().set_files_over(over);
        }
    }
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

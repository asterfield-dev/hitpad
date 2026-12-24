//! Окно без окна: программный рендер в память, время и ввод под управлением сцены.
#![allow(dead_code)] // модуль общий для shots и checks, каждому нужна своя часть

use crate::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, PhysicalSize, PlatformError, Rgb8Pixel, SharedString};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

const SCALE: f32 = 2.0;

thread_local! {
    static NOW: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct Headless;

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        WINDOW.set(Some(window.clone()));
        Ok(window)
    }
    fn duration_since_start(&self) -> Duration {
        NOW.get()
    }
}

pub struct Stage {
    pub ui: AppWindow,
    pub data: common::Data,
    window: Rc<MinimalSoftwareWindow>,
    size: (u32, u32),
    pixels: RefCell<Vec<Rgb8Pixel>>,
}

impl Stage {
    pub fn new(size: (u32, u32), pads: Vec<Pad>) -> Self {
        let ui = AppWindow::new().unwrap();
        let window = WINDOW.take().unwrap();
        ui.global::<Theme>().set_mode(ThemeMode::Dark);
        let data = common::fill(&ui, pads);
        ui.show().unwrap();
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE });
        let physical = ((size.0 as f32 * SCALE) as u32, (size.1 as f32 * SCALE) as u32);
        window.set_size(PhysicalSize::new(physical.0, physical.1));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let pixels = RefCell::new(vec![Rgb8Pixel::default(); (physical.0 * physical.1) as usize]);
        let stage = Self { ui, data, window, size: physical, pixels };
        stage.wait(400);
        stage
    }

    /// Прокручивает время кадрами по 16 мс и рисует каждый.
    pub fn wait(&self, ms: u64) {
        for _ in 0..ms.div_ceil(16) {
            NOW.set(NOW.get() + Duration::from_millis(16));
            slint::platform::update_timers_and_animations();
            self.draw();
        }
    }

    /// Рисует, если есть что; возвращает, сколько пикселей перерисовано.
    pub fn draw(&self) -> u32 {
        let mut painted = 0;
        self.window.draw_if_needed(|renderer| {
            let region = renderer.render(&mut self.pixels.borrow_mut(), self.size.0 as usize);
            painted = region.iter().map(|(_, size)| size.width * size.height).sum();
        });
        painted
    }

    pub fn send(&self, event: WindowEvent) {
        self.window.dispatch_event(event);
    }
    pub fn hover(&self, x: f32, y: f32) {
        self.send(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
        self.wait(200);
    }
    pub fn press(&self, x: f32, y: f32, button: PointerEventButton) {
        self.send(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
        self.send(WindowEvent::PointerPressed { position: LogicalPosition::new(x, y), button });
        self.wait(200);
    }
    pub fn release(&self, x: f32, y: f32, button: PointerEventButton) {
        self.send(WindowEvent::PointerReleased { position: LogicalPosition::new(x, y), button });
        self.wait(200);
    }
    pub fn click(&self, x: f32, y: f32) {
        self.press(x, y, PointerEventButton::Left);
        self.release(x, y, PointerEventButton::Left);
    }
    pub fn key(&self, text: impl Into<SharedString>) {
        let text = text.into();
        self.send(WindowEvent::KeyPressed { text: text.clone() });
        self.send(WindowEvent::KeyReleased { text });
        self.wait(200);
    }

    pub fn save(&self, path: &Path) {
        self.draw();
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut encoder = png::Encoder::new(file, self.size.0, self.size.1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let bytes: Vec<u8> = self.pixels.borrow().iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        encoder.write_header().unwrap().write_image_data(&bytes).unwrap();
    }

    pub fn play(&self, index: usize, progress: f32, change: impl FnOnce(&mut Pad)) {
        let mut pad = self.data.pads.row_data(index).unwrap();
        pad.playing = true;
        change(&mut pad);
        self.data.pads.set_row_data(index, pad);
        self.data.progress.set_row_data(index, progress);
        self.ui.global::<Mixer>().set_playing(true);
    }
    pub fn settings(&self, page: SettingsPage) {
        let prefs = self.ui.global::<Prefs>();
        prefs.set_page(page);
        prefs.set_open(true);
        self.wait(300);
    }
    pub fn editor(&self) -> Editor<'_> {
        let editor = self.ui.global::<Editor>();
        editor.set_open(true);
        self.wait(300);
        editor
    }
}

/// Ставит платформу и создаёт первое окно: переводы подключаются вместе с ним.
pub fn start() -> AppWindow {
    slint::platform::set_platform(Box::new(Headless)).unwrap();
    AppWindow::new().unwrap()
}

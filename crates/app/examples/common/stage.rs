// SPDX-License-Identifier: Apache-2.0
//! A window with no window: a software render into memory, time and input driven by the stage.
#![allow(dead_code)] // a module shared by shots and checks, each needs its own part

use crate::*;
use common::points::Hit;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, LogicalPosition, Model, ModelRc, PhysicalSize, PlatformError, Rgb8Pixel, SharedString,
    VecModel,
};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    /// What a scene is shown in; shots sets it from its arguments.
    pub static VIEW: Cell<View> = const { Cell::new(View { scale: 2.0, theme: ThemeMode::Dark, language: "ru", shape: None, hide: "" }) };
    static NOW: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
pub struct View {
    pub scale: f32,
    pub theme: ThemeMode,
    pub language: &'static str,
    /// Gap, group, radius, size of letters, width and height of a tile: a theme of the person.
    pub shape: Option<[f32; 6]>,
    /// Parts of the window that a theme leaves out, with commas between.
    pub hide: &'static str,
}

impl View {
    fn apply<'a, T: ComponentHandle + 'static>(&self, ui: &'a T)
    where
        Theme<'a>: slint::Global<'a, T>,
        Parts<'a>: slint::Global<'a, T>,
    {
        let theme = ui.global::<Theme>();
        theme.set_mode(self.theme);
        theme.set_language(self.language.into());
        if let Some([gap, group, radius, letters, tile_width, tile_height]) = self.shape {
            let colors = match self.theme {
                ThemeMode::Light => theme.get_light_colors(),
                ThemeMode::Color => theme.get_mark_colors(),
                _ => theme.get_dark_colors(),
            };
            theme.set_custom_colors(colors);
            theme.set_custom_shape(Shape {
                gap,
                group,
                edge: group,
                radius,
                text_scale: letters,
                display_scale: letters,
                tile_width,
                tile_height,
                ..theme.get_own_shape()
            });
            theme.set_custom(true);
        }
        let parts = ui.global::<Parts>();
        for part in self.hide.split(',').filter(|part| !part.is_empty()) {
            match part {
                "groups" => parts.set_groups(false),
                "search" => parts.set_search(false),
                "list-switch" => parts.set_list_switch(false),
                "mini-button" => parts.set_mini_button(false),
                "settings-button" => parts.set_settings_button(false),
                "add-button" => parts.set_add_button(false),
                "microphone" => parts.set_microphone(false),
                "meter" => parts.set_meter(false),
                "ducking" => parts.set_ducking(false),
                "my-volume" => parts.set_my_volume(false),
                "others-volume" => parts.set_others_volume(false),
                "stop" => parts.set_stop(false),
                "durations" => parts.set_durations(false),
                "keys" => parts.set_keys(false),
                "notice" => parts.set_notice(false),
                _ => panic!("no part {part}"),
            }
        }
    }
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

pub struct Stage<T: ComponentHandle + 'static = AppWindow> {
    pub ui: T,
    pub data: common::Data,
    window: Rc<MinimalSoftwareWindow>,
    size: (u32, u32),
    scale: f32,
    pixels: RefCell<Vec<Rgb8Pixel>>,
}

impl Stage {
    pub fn new(size: (u32, u32), pads: Vec<Pad>) -> Self {
        let ui = AppWindow::new().unwrap();
        VIEW.get().apply(&ui);
        let data = common::fill(&ui, pads);
        Self::open(ui, data, size)
    }

    pub fn play(&self, index: usize, progress: f32, change: impl FnOnce(&mut Pad)) {
        self.data.play(index, progress, change);
        self.ui.global::<Mixer>().set_playing(true);
    }
    pub fn settings(&self, page: SettingsPage) {
        let prefs = self.ui.global::<Prefs>();
        prefs.set_page(page);
        prefs.set_open(true);
        self.wait(300);
    }
    /// Speaks for `ms` and lets the ducking answer, so that its graph has something to show. Gives
    /// back what every tick of the engine painted, in pixels.
    #[allow(dead_code, reason = "not every example speaks")]
    pub fn speak(&self, ms: u64) -> Vec<u32> {
        let (live, prefs) = (self.ui.global::<Live>(), self.ui.global::<Prefs>());
        let mut duck = 0.0;
        (0..ms)
            .step_by(32)
            .map(|at| {
                let level = common::voice(at as f32 / 1000.0);
                let speaking = level > live.get_threshold();
                let goal = if speaking { -prefs.get_duck_depth_db() } else { 0.0 };
                let time = if goal < duck { prefs.get_duck_attack_ms() } else { prefs.get_duck_release_ms() };
                duck += (goal - duck) * (64.0 / time).min(1.0);
                live.set_mic(level);
                live.set_speaking(speaking);
                live.set_duck_db(duck);
                self.step(16) + self.step(16)
            })
            .collect()
    }
    pub fn editor(&self) -> Editor<'_> {
        let editor = self.ui.global::<Editor>();
        editor.set_open(true);
        self.wait(300);
        editor
    }
}

impl Stage<InstallWindow> {
    /// The window that installs, `age` seconds after a hit on the tile with this number.
    pub fn install(hit: Option<(i32, f32)>, change: impl FnOnce(&Install)) -> Self {
        let ui = InstallWindow::new().unwrap();
        let theme = ui.global::<Theme>();
        theme.set_mode(ThemeMode::Color);
        theme.set_language(VIEW.get().language.into());
        let _ = slint::select_bundled_translation(if VIEW.get().language == "en" {
            ""
        } else {
            VIEW.get().language
        });
        let install = ui.global::<Install>();
        let name = |key: &str| ui.global::<Tr>().invoke_starter_name(key.into());
        let pad = |key| InstallPad { name: name(key), ..Default::default() };
        install
            .set_pads(ModelRc::new(VecModel::from_iter(["croak", "airhorn", "drums", "trombone"].map(pad))));
        install.set_version(env!("CARGO_PKG_VERSION").into());
        let at = |row| ui.invoke_middle(row);
        let hits = Vec::from_iter(hit.map(|(row, age)| Hit { at: (at(row).x, at(row).y), age, force: 1.0 }));
        for (row, mut pad) in install.get_pads().iter().enumerate() {
            pad.rise =
                9.0 * hits.iter().map(|hit| hit.crest(at(row as i32).x, at(row as i32).y)).sum::<f32>();
            install.get_pads().set_row_data(row, pad);
        }
        let scale = VIEW.get().scale;
        let side = (560.0 * scale) as u32;
        install.set_dots(common::points::Dots::new(scale).struck(side, side, &hits));
        change(&install);
        Self::open(ui, common::Data::default(), (560, 560))
    }
}

impl Stage<MiniWindow> {
    pub fn mini(pads: Vec<Pad>) -> Self {
        let ui = MiniWindow::new().unwrap();
        VIEW.get().apply(&ui);
        let data = common::fill_mini(&ui, pads);
        let size = (320, ui.get_tall() as u32);
        let mut stage = Self::open(ui, data, size);
        // The height depends on the scale too, and the window knows it only now.
        let high = (stage.ui.get_tall() * stage.scale).round() as u32;
        if high == stage.size.1 {
            return stage;
        }
        stage.size.1 = high;
        stage.pixels = RefCell::new(vec![Rgb8Pixel::default(); (stage.size.0 * high) as usize]);
        stage.window.set_size(PhysicalSize::new(stage.size.0, high));
        stage.wait(50);
        stage
    }

    pub fn play(&self, index: usize, progress: f32, change: impl FnOnce(&mut Pad)) {
        self.data.play(index, progress, change);
        self.ui.global::<Mixer>().set_playing(true);
    }
}

impl<T: ComponentHandle + 'static> Stage<T> {
    /// `ui` has only just been created: its window is the last one created.
    fn open(ui: T, data: common::Data, size: (u32, u32)) -> Self {
        let window = WINDOW.take().unwrap();
        let scale = VIEW.get().scale;
        ui.show().unwrap();
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        let physical = ((size.0 as f32 * scale) as u32, (size.1 as f32 * scale) as u32);
        window.set_size(PhysicalSize::new(physical.0, physical.1));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let pixels = RefCell::new(vec![Rgb8Pixel::default(); (physical.0 * physical.1) as usize]);
        let stage = Self { ui, data, window, size: physical, scale, pixels };
        stage.wait(400);
        stage
    }

    /// Runs time forward in frames of 16 ms and draws each one.
    pub fn wait(&self, ms: u64) {
        for _ in 0..ms.div_ceil(16) {
            NOW.set(NOW.get() + Duration::from_millis(16));
            slint::platform::update_timers_and_animations();
            self.draw();
        }
    }

    /// One frame, this much later: to look at a motion piece by piece.
    pub fn step(&self, ms: u64) -> u32 {
        NOW.set(NOW.get() + Duration::from_millis(ms));
        slint::platform::update_timers_and_animations();
        self.draw()
    }

    /// The colour on the screen here, in logical px.
    #[allow(dead_code)]
    pub fn pixel(&self, x: f32, y: f32) -> Rgb8Pixel {
        let at = |v: f32| (v * self.scale) as usize;
        self.pixels.borrow()[at(y) * self.size.0 as usize + at(x)]
    }

    /// Draws if there is something to draw; returns how many pixels were redrawn.
    pub fn draw(&self) -> u32 {
        let mut painted = 0;
        self.window.draw_if_needed(|renderer| {
            let region = renderer.render(&mut self.pixels.borrow_mut(), self.size.0 as usize);
            if std::env::var_os("REGIONS").is_some() {
                for (at, size) in region.iter() {
                    println!("      {},{} {}x{}", at.x, at.y, size.width, size.height);
                }
            }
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

    /// The same with circles where the lights are: the system draws them, and without them a picture
    /// does not show a tight fit.
    pub fn save_with_lights(&self, path: &Path) {
        self.draw();
        let (radius, width) = (7.0 * self.scale, self.size.0 as usize);
        for (index, color) in [(0, (255, 95, 87)), (1, (254, 188, 46)), (2, (40, 200, 64))] {
            let center = ((27.0 + 23.0 * index as f32) * self.scale, 26.0 * self.scale);
            for (at, pixel) in self.pixels.borrow_mut().iter_mut().enumerate() {
                let (x, y) = ((at % width) as f32, (at / width) as f32);
                if (x - center.0).hypot(y - center.1) < radius {
                    *pixel = Rgb8Pixel::new(color.0, color.1, color.2);
                }
            }
        }
        self.save(path);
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
}

/// Sets the platform and creates the first window: the translations are connected with it.
pub fn start() -> AppWindow {
    slint::platform::set_platform(Box::new(Headless)).unwrap();
    AppWindow::new().unwrap()
}

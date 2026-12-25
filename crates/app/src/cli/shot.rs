// SPDX-License-Identifier: Apache-2.0
//! `hitpad shot`: a picture of the window without the window.
//!
//! A window is made, filled the way the real one is, drawn into memory and thrown away, all in
//! one turn of the event loop. Slint asks the system for a window only on the next turn, so
//! nothing appears on the screen, and no permission to record it is needed.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read};
use std::path::Path;

use hitpad_library::model::Theme;
use hitpad_platform::instance::{Answer, Failure, Shot, closest};
use hitpad_platform::{autostart, system};
use serde_json::json;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalSize, Rgba8Pixel, SharedPixelBuffer, Window};

use super::client::not_saved;
use super::{serve, themes};
use crate::app::App;
use crate::editor::Editing;
use crate::look::Look;
use crate::mini::Mini;
use crate::pads::PadList;
use crate::ui::SettingsPage;
use crate::{ui, with_now};

const USUAL: (u32, u32) = (900, 600);
const LEAST: u32 = 200;
const MOST: u32 = 4000;
/// Four bytes each, for a moment.
const MOST_PIXELS: f32 = 24e6;
const PNG: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Main,
    Editor,
    Setup,
    Mini,
    Settings(SettingsPage),
}

const PAGES: [(&str, Page); 12] = [
    ("main", Page::Main),
    ("editor", Page::Editor),
    ("mini", Page::Mini),
    ("setup", Page::Setup),
    ("devices", Page::Settings(SettingsPage::Devices)),
    ("loudness", Page::Settings(SettingsPage::Loudness)),
    ("ducking", Page::Settings(SettingsPage::Ducking)),
    ("playback", Page::Settings(SettingsPage::Playback)),
    ("hotkeys", Page::Settings(SettingsPage::Hotkeys)),
    ("look", Page::Settings(SettingsPage::Look)),
    ("app", Page::Settings(SettingsPage::App)),
    ("news", Page::Settings(SettingsPage::News)),
];

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Pixels as they go to another thread.
struct Picture {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

pub fn serve(shot: Shot) -> Answer {
    let page = page(shot.page.as_deref())?;
    may_write(&shot.file)?;
    if let Some((width, height)) = shot.size {
        let fits = |side: u32| (LEAST..=MOST).contains(&side);
        if !fits(width) || !fits(height) {
            let why = format!("a size is from {LEAST}x{LEAST} to {MOST}x{MOST}, not {width}x{height}");
            return Err(Failure::new("bad_value", why).with("field", "size"));
        }
    }
    let Shot { file, size, theme, scale, .. } = shot;
    let picture = serve::in_main_thread(move || {
        let pixels = draw(page, size, theme.as_deref(), scale)?;
        Ok(Picture { width: pixels.width(), height: pixels.height(), bytes: pixels.as_bytes().to_vec() })
    })
    .flatten()?;
    save(&file, &picture).map_err(|e| not_saved(&file, &e))?;
    let name = PAGES.iter().find(|(_, known)| *known == page).map(|(name, _)| *name);
    Ok(json!({
        "file": file.display().to_string(), "page": name,
        "width": picture.width, "height": picture.height, "scale": super::fields::number(scale.into()),
    }))
}

fn page(name: Option<&str>) -> Result<Page, Failure> {
    let name = name.unwrap_or("main").to_lowercase();
    if let Some((_, page)) = PAGES.iter().find(|(known, _)| *known == name) {
        return Ok(*page);
    }
    let known = PAGES.map(|(name, _)| name);
    let near = closest(&name, known).map(|near| format!(", did you mean \"{near}\"?")).unwrap_or_default();
    let why = format!("there is no page \"{name}\"{near}");
    Err(Failure::new("bad_value", why).with("field", "page").with("allowed", known.to_vec()))
}

/// Only pictures are written, and only over pictures.
fn may_write(file: &Path) -> Result<(), Failure> {
    if file.extension().is_none_or(|ext| !ext.eq_ignore_ascii_case("png")) {
        return Err(
            Failure::usage("the picture is a PNG, name the file like window.png").hint("hitpad help shot")
        );
    }
    let mut head = [0; PNG.len()];
    match File::open(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(not_saved(file, &error)),
        Ok(mut old) => match old.read_exact(&mut head) {
            Ok(()) if head == PNG => Ok(()),
            _ => {
                let why = format!("{} is there and is not a picture, it stays as it is", file.display());
                Err(Failure::new("bad_value", why).with("field", "file"))
            }
        },
    }
}

fn save(file: &Path, picture: &Picture) -> io::Result<()> {
    let mut fresh = file.as_os_str().to_owned();
    fresh.push(format!(".{}.tmp", std::process::id()));
    let fresh = Path::new(&fresh);
    let write = || -> io::Result<()> {
        let mut encoder =
            png::Encoder::new(BufWriter::new(File::create(fresh)?), picture.width, picture.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&picture.bytes)?;
        fs::rename(fresh, file)
    };
    write().inspect_err(|_| _ = fs::remove_file(fresh))
}

/// What the real windows show, put aside while a picture is made.
struct Aside {
    ui: Option<ui::AppWindow>,
    mini: Option<Mini>,
    pads: PadList,
    look: Look,
    editing: Editing,
    /// The open sheet is in the picture and has to come back from there.
    lent: bool,
    bars: usize,
    theme: Theme,
    custom_theme: String,
    reduce_motion: bool,
}

impl App {
    fn put_aside(&mut self) -> Aside {
        let bars = self.editing.bars;
        let settings = &mut self.lib.settings;
        Aside {
            ui: self.ui.take(),
            mini: self.mini.take(),
            pads: std::mem::take(&mut self.pads),
            look: std::mem::take(&mut self.look),
            editing: std::mem::take(&mut self.editing),
            lent: false,
            bars,
            theme: settings.theme,
            custom_theme: settings.custom_theme.clone(),
            // Nothing moves in a picture, so what is drawn first is already the end.
            reduce_motion: std::mem::replace(&mut settings.reduce_motion, true),
        }
    }

    fn put_back(&mut self, aside: Aside) {
        self.ui = aside.ui;
        self.mini = aside.mini;
        self.pads = aside.pads;
        self.look = aside.look;
        let shown = std::mem::replace(&mut self.editing, aside.editing);
        if aside.lent {
            self.editing = shown;
        }
        self.editing.bars = aside.bars;
        let settings = &mut self.lib.settings;
        settings.theme = aside.theme;
        settings.custom_theme = aside.custom_theme;
        settings.reduce_motion = aside.reduce_motion;
    }

    /// Runs `f` with a window: the open one, or one that is made for it and never seen. For
    /// what lives only in the files of the interface: our colours, icons and sizes.
    pub fn with_a_window<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> Result<T, Failure> {
        if self.ui.is_some() {
            return Ok(f(self));
        }
        let aside = self.put_aside();
        let opened = self.open_window();
        let result = opened.map(|()| f(self));
        self.put_back(aside);
        result.map_err(no_window)
    }
}

fn no_window(error: slint::PlatformError) -> Failure {
    Failure::new("failed", format!("cannot draw the window: {error}"))
}

/// Without the state of the program in our hands: the window calls us back while it is drawn,
/// and asks for the state itself.
fn draw(page: Page, size: Option<(u32, u32)>, theme: Option<&str>, scale: f32) -> Result<Pixels, Failure> {
    let (mut aside, mut result) = (None, Err(Failure::new("busy", "hitpad is busy, try again")));
    with_now(|a| {
        let theme = theme.map(|name| a.find_theme(name));
        let real = a.ui.as_ref().map(|ui| {
            let size = ui.window().size().to_logical(ui.window().scale_factor());
            (size.width, size.height, ui.global::<ui::Theme>().get_system_dark())
        });
        let put = a.put_aside();
        // The sheet that is open now, or that of the first sound.
        let editing = |a: &mut App, aside: &mut Aside| {
            if aside.editing.is_open() {
                aside.lent = true;
                return Some(std::mem::take(&mut aside.editing));
            }
            a.lib.sounds().iter().find_map(|sound| a.sheet_of(sound))
        };
        let put = aside.insert(put);
        result = (|| {
            match theme.transpose()? {
                Some(themes::Known::Ours(theme)) => {
                    (a.lib.settings.theme, a.lib.settings.custom_theme) = (theme, String::new());
                }
                Some(themes::Known::File(name)) => a.lib.settings.custom_theme = name,
                None => {}
            }
            if page == Page::Editor {
                let why = || Failure::new("not_found", "there is no sound to show in the editor");
                a.editing = editing(a, put).ok_or_else(why)?;
            }
            a.open(page)?;
            // Only the drawing stands still, the switch on the page tells the truth.
            if let Some(ui) = &a.ui {
                ui.global::<ui::Prefs>().set_reduce_motion(put.reduce_motion);
            }
            if let Some(mistake) = &a.look.mistake {
                return Err(themes::broken(&a.lib.settings.custom_theme, mistake));
            }
            let usual = a.lib.settings.window.map_or(USUAL, |[width, height]| (width, height));
            let usual =
                real.map_or(usual, |(width, height, _)| (width.round() as u32, height.round() as u32));
            let mut size = size.unwrap_or(usual);
            if let Some(mini) = &a.mini {
                size = (size.0.min(320), mini.window.get_tall() as u32);
            }
            if size.0 as f32 * size.1 as f32 * scale * scale > MOST_PIXELS {
                let why = "the picture would be too large, take a smaller --size or --scale";
                return Err(Failure::new("bad_value", why).with("field", "size"));
            }
            if let (Some(ui), Some((.., dark))) = (&a.ui, real) {
                ui.global::<ui::Theme>().set_system_dark(dark);
            }
            a.on_stage(|window| {
                window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
                window.set_size(LogicalSize::new(size.0 as f32, size.1 as f32));
            });
            Ok(())
        })();
    });
    let Some(aside) = aside else { return Err(Failure::new("busy", "hitpad is busy, try again")) };
    let mut picture = Err(slint::PlatformError::NoPlatform);
    if result.is_ok() {
        // The first drawing finds the sizes. What asked for its size (the wave, the dots) gets
        // it with the timers, and the next one shows it.
        for _ in 0..3 {
            slint::platform::update_timers_and_animations();
            let mut stage = None;
            with_now(|a| stage = a.stage());
            picture = match stage {
                Some(Stage::Main(window)) => window.window().take_snapshot(),
                Some(Stage::Mini(window)) => window.window().take_snapshot(),
                None => break,
            };
        }
    }
    with_now(|a| a.put_back(aside));
    result.and_then(|()| picture.map_err(no_window))
}

enum Stage {
    Main(ui::AppWindow),
    Mini(ui::MiniWindow),
}

impl App {
    fn stage(&self) -> Option<Stage> {
        let mini = self.mini.as_ref().map(|mini| Stage::Mini(mini.window.clone_strong()));
        mini.or_else(|| self.ui.as_ref().map(|ui| Stage::Main(ui.clone_strong())))
    }

    fn on_stage(&self, f: impl FnOnce(&Window)) {
        match self.stage() {
            Some(Stage::Main(window)) => f(window.window()),
            Some(Stage::Mini(window)) => f(window.window()),
            None => {}
        }
    }

    /// Fills the page as the window does, but opens no microphone for its meters.
    fn open(&mut self, page: Page) -> Result<(), Failure> {
        if page == Page::Mini {
            return self.make_mini(None).map_err(no_window);
        }
        self.open_window().map_err(no_window)?;
        let Some(ui) = &self.ui else { return Ok(()) };
        let prefs = ui.global::<ui::Prefs>();
        match page {
            Page::Main | Page::Editor | Page::Mini => {}
            Page::Setup => self.show_setup(),
            Page::Settings(page) => {
                prefs.set_page(page);
                prefs.set_open(true);
                match page {
                    SettingsPage::Devices => self.show_devices(),
                    SettingsPage::Look => self.show_theme_choice(),
                    SettingsPage::Hotkeys | SettingsPage::Playback => self.show_hotkeys(),
                    SettingsPage::App => {
                        prefs.set_data_mb(self.lib.disk_usage() as f32 / 1e6);
                        prefs.set_memory_mb(system::memory_bytes().unwrap_or(0) as f32 / 1e6);
                        prefs.set_autostart(autostart::is_enabled());
                        prefs.set_agents(super::skill::is_installed());
                    }
                    SettingsPage::News => prefs.set_news(crate::news::model()),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_only_over_pictures() {
        let dir = std::env::temp_dir().join(format!("hitpad-shot-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        assert!(may_write(&file).is_ok());
        let picture = Picture { width: 2, height: 1, bytes: vec![255, 0, 0, 255, 0, 0, 255, 255] };
        save(&file, &picture).unwrap();
        assert!(may_write(&file).is_ok(), "our own picture again");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "nothing is left behind");
        fs::write(&file, "my notes").unwrap();
        assert_eq!(may_write(&file).unwrap_err().code, "bad_value");
        assert_eq!(may_write(&dir.join("a.txt")).unwrap_err().code, "usage");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pages() {
        assert!(page(None).is_ok_and(|page| page == Page::Main));
        assert!(page(Some("Look")).is_ok_and(|page| page == Page::Settings(SettingsPage::Look)));
        assert!(page(Some("lok")).err().unwrap().message.contains("did you mean \"look\"?"));
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The window that installs, shown when hitpad is started from the disk image or by its installer on
//! Windows. The program itself does not run yet: no library, no tray, only the four tiles and the bubble.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use hitpad_engine::{DeviceChoice, Engine, EngineConfig, MixParams, PlayMode, Press, VirtualOut};
use hitpad_library::Prepared;
use hitpad_platform::install::{Error, Source};
use hitpad_platform::system;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::dots::{Dots, Hit};
#[cfg(target_os = "macos")]
use crate::mac::reduce_motion;
use crate::setup::{STARTER, starter_voice, unpack};
use crate::{lang, shell, ui};

/// Sounds of the four tiles, then what is heard when it is done and when it failed.
const SOUNDS: [&str; 6] = ["croak", "airhorn", "drums", "trombone", "right", "wrong"];
const TILES: usize = 4;
const DONE: usize = 4;
const FAILED: usize = 5;
/// The copy itself takes a moment that nobody would see.
const COPYING: Duration = Duration::from_millis(900);
/// How long "Done" stays before hitpad takes over.
const FAREWELL: Duration = Duration::from_millis(1400);
/// How high a ring throws a tile, logical px.
const THROW: f32 = 9.0;

thread_local!(static SCENE: RefCell<Option<Scene>> = const { RefCell::new(None) });

struct Scene {
    ui: ui::InstallWindow,
    pads: ModelRc<ui::InstallPad>,
    engine: Engine,
    sounds: Vec<Option<Prepared>>,
    source: Arc<Source>,
    /// Hits and when each begins: the last ones wait for their turn.
    hits: Vec<(Instant, Hit)>,
    dots: Option<Dots>,
    still: bool,
    copy: Option<Copy>,
    done: Option<(Instant, PathBuf)>,
    timer: Timer,
}

struct Copy {
    since: Instant,
    /// How much is done, bits of an `f32`.
    part: Arc<AtomicU32>,
    result: Option<Result<PathBuf, Error>>,
}

fn with(f: impl FnOnce(&mut Scene)) {
    SCENE.with_borrow_mut(|scene| scene.as_mut().map(f));
}

fn post(f: impl FnOnce(&mut Scene) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

pub fn run(source: Source) -> Result<(), Box<dyn std::error::Error>> {
    shell::select_backend()?;
    let ui = ui::InstallWindow::new()?;
    let language = lang::choose("", &system::languages());
    let _ = slint::select_bundled_translation(if language == "en" { "" } else { language });
    let theme = ui.global::<ui::Theme>();
    theme.set_mode(ui::ThemeMode::Color);
    theme.set_language(language.into());
    let install = ui.global::<ui::Install>();
    install.set_version(env!("CARGO_PKG_VERSION").into());
    install.set_update(source.is_update());
    let name = |key: &&str| ui.global::<ui::Tr>().invoke_starter_name(SharedString::from(*key));
    let pad = |key| ui::InstallPad { name: name(key), ..Default::default() };
    let pads = ModelRc::new(VecModel::from_iter(SOUNDS[..TILES].iter().map(pad)));
    install.set_pads(pads.clone());

    install.on_hit(|index, x, y| with(|s| s.hit(index as usize, (x, y))));
    install.on_install(|x, y| with(|s| s.install((x, y))));
    install.on_close(leave);
    let weak = ui.as_weak();
    install.on_drag(move || {
        if let Some(ui) = weak.upgrade() {
            ui.window().with_winit_window(|w| w.drag_window());
        }
    });

    let engine = Engine::start(EngineConfig {
        mic: DeviceChoice::Off,
        monitor: DeviceChoice::Default,
        virtual_out: VirtualOut::None,
        mix: MixParams::default(),
    });
    let tmp = std::env::temp_dir().join(format!("hitpad-install-{}", std::process::id()));
    unpack_all(tmp.clone());
    let shown = ui.clone_strong();
    SCENE.set(Some(Scene {
        ui,
        pads,
        engine,
        sounds: SOUNDS.iter().map(|_| None).collect(),
        source: Arc::new(source),
        hits: Vec::new(),
        dots: None,
        still: reduce_motion(),
        copy: None,
        done: None,
        timer: Timer::default(),
    }));
    let failure = Rc::new(Cell::new(None));
    let told = failure.clone();
    slint::spawn_local(async move {
        // Dressed first and shown after that: nobody sees the frame change or the window jump.
        let ready = shown.window().winit_window().await.map(drop);
        let field = shown.global::<ui::Theme>().get_field();
        shown.window().with_winit_window(|window| {
            shell::dress_main(window);
            shell::tint(window, true, [field.red(), field.green(), field.blue()]);
        });
        if let Err(error) = ready.and_then(|()| shown.show()) {
            told.set(Some(error));
            return leave();
        }
        #[cfg(target_os = "macos")]
        crate::mac::activate();
        with(Scene::draw_dots);
    })?;
    let result = slint::run_event_loop();
    SCENE.take();
    let _ = std::fs::remove_dir_all(&tmp);
    result?;
    failure.take().map_or(Ok(()), |error| Err(error.into()))
}

/// "Animation effects" in the settings of the system.
#[cfg(windows)]
fn reduce_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };

    let mut animations = windows::core::BOOL::from(true);
    let into = Some((&raw mut animations).cast());
    // SAFETY: the question is about a BOOL, and that is what the address points to.
    let known = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, into, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
    };
    known.is_ok() && !animations.as_bool()
}

fn leave() {
    let _ = slint::quit_event_loop();
}

fn unpack_all(tmp: PathBuf) {
    std::thread::spawn(move || {
        for (place, key) in SOUNDS.iter().enumerate() {
            let Some(&sound) = STARTER.iter().find(|(name, _)| name == key) else { continue };
            // A window without sounds still installs.
            if let Ok(prepared) = unpack(sound, &tmp) {
                post(move |s| s.sounds[place] = Some(prepared));
            }
        }
    });
}

impl Scene {
    fn hit(&mut self, index: usize, at: (f32, f32)) {
        self.play(index);
        self.ring(Duration::ZERO, at, 0.8);
        self.wake();
    }

    fn play(&self, index: usize) {
        if let Some(Some(sound)) = self.sounds.get(index) {
            let voice = starter_voice(index as u32, sound);
            self.engine.trigger(hitpad_engine::Voice { mode: PlayMode::Restart, ..voice }, Press::Down);
        }
    }

    fn ring(&mut self, later: Duration, at: (f32, f32), force: f32) {
        if !self.still {
            self.hits.push((Instant::now() + later, Hit { at, age: 0.0, force }));
        }
    }

    fn install(&mut self, at: (f32, f32)) {
        self.ring(Duration::ZERO, at, 1.0);
        let install = self.ui.global::<ui::Install>();
        install.set_part(0.0);
        install.set_stage(ui::InstallStage::Copying);
        let (source, part) = (self.source.clone(), Arc::new(AtomicU32::new(0)));
        self.copy = Some(Copy { since: Instant::now(), part: part.clone(), result: None });
        std::thread::spawn(move || {
            let result = source.install(&mut |done| part.store(done.to_bits(), Relaxed));
            post(move |s| {
                if let Some(copy) = &mut s.copy {
                    copy.result = Some(result);
                }
            });
        });
        self.wake();
    }

    fn wake(&mut self) {
        if !self.timer.running() {
            self.timer.start(TimerMode::Repeated, Duration::from_millis(16), || with(Scene::frame));
        }
    }

    fn frame(&mut self) {
        let playing = self.show_sounds();
        self.show_copy();
        self.show_hits();
        let waits = self.copy.is_some() || self.done.is_some();
        if !playing && !waits && self.hits.is_empty() {
            self.timer.stop();
        }
    }

    fn show_sounds(&mut self) -> bool {
        let voices = self.engine.snapshot().voices;
        for row in 0..TILES {
            let Some(mut pad) = self.pads.row_data(row) else { continue };
            let voice = voices.iter().find(|voice| voice.id == row as u32);
            let frames = self.sounds[row].as_ref().map_or(1, |sound| sound.frames.max(1));
            pad.playing = voice.is_some();
            pad.part = voice.map_or(0.0, |voice| voice.frame as f32 / frames as f32);
            if self.pads.row_data(row).as_ref() != Some(&pad) {
                self.pads.set_row_data(row, pad);
            }
        }
        // A press comes to the engine a moment later.
        !voices.is_empty() || self.hits.iter().any(|(since, _)| since.elapsed() < Duration::from_millis(300))
    }

    fn show_copy(&mut self) {
        if let Some((since, installed)) = &self.done {
            if since.elapsed() > FAREWELL {
                if let Err(error) = self.source.hand_over(installed) {
                    eprintln!("hitpad: cannot start the installed program: {error}");
                }
                self.timer.stop();
                leave();
            }
            return;
        }
        let Some(copy) = &self.copy else { return };
        let shown = copy.since.elapsed().as_secs_f32() / COPYING.as_secs_f32();
        let install = self.ui.global::<ui::Install>();
        install.set_part(f32::from_bits(copy.part.load(Relaxed)).min(shown));
        if shown < 1.0 || copy.result.is_none() {
            return;
        }
        match self.copy.take().and_then(|copy| copy.result) {
            Some(Ok(installed)) => {
                install.set_stage(ui::InstallStage::Done);
                self.play(DONE);
                let middle = self.ui.get_bubble();
                for turn in 0..3 {
                    self.ring(Duration::from_millis(150 * turn), (middle.x, middle.y), 1.0);
                }
                self.done = Some((Instant::now(), installed));
            }
            Some(Err(error)) => {
                eprintln!("hitpad: {error}");
                install.set_fault(match &error {
                    Error::Taken(_) => ui::InstallFault::Taken,
                    Error::Running => ui::InstallFault::Running,
                    Error::Io(_) => ui::InstallFault::Other,
                });
                install.set_fault_detail(error.to_string().into());
                install.set_stage(ui::InstallStage::Failed);
                self.play(FAILED);
            }
            None => {}
        }
    }

    fn show_hits(&mut self) {
        if self.hits.is_empty() {
            return;
        }
        let now = Instant::now();
        for (since, hit) in &mut self.hits {
            hit.age = now.saturating_duration_since(*since).as_secs_f32();
        }
        self.hits.retain(|(_, hit)| hit.age < Hit::LIFE);
        self.draw_dots();
        let crest = |x, y| {
            let begun = self.hits.iter().filter(|(since, _)| *since <= now);
            // What was hit is held down by the finger, the ring moves only the others.
            begun.filter(|(_, hit)| hit.at != (x, y)).map(|(_, hit)| hit.crest(x, y)).sum::<f32>().min(1.0)
        };
        for row in 0..TILES {
            let middle = self.ui.invoke_middle(row as i32);
            if let Some(pad) = self.pads.row_data(row) {
                self.pads
                    .set_row_data(row, ui::InstallPad { rise: THROW * crest(middle.x, middle.y), ..pad });
            }
        }
        let middle = self.ui.get_bubble();
        self.ui.global::<ui::Install>().set_rise(THROW * crest(middle.x, middle.y));
    }

    fn draw_dots(&mut self) {
        let (size, scale) = (self.ui.window().size(), self.ui.window().scale_factor());
        let dots = match self.dots.take() {
            Some(dots) if dots.scale == scale => self.dots.insert(dots),
            _ => self.dots.insert(Dots::new(scale)),
        };
        let now = Instant::now();
        let hits: Vec<_> =
            self.hits.iter().filter(|(since, _)| *since <= now).map(|(_, hit)| hit.clone()).collect();
        self.ui.global::<ui::Install>().set_dots(dots.struck(size.width, size.height, &hits));
    }
}

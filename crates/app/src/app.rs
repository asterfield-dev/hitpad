//! Состояние приложения и действия, которые не зависят от того, откуда их
//! вызвали: из окна, клавишей, из трея или из консоли.

use std::io;

use kvak_dsp::RATE;
use kvak_engine as engine;
use kvak_engine::{DeviceChoice, DuckParams, Engine, EngineConfig, MixParams, Press, Route, Voice};
use kvak_library::Library;
use kvak_library::model::{Device, PlayMode, Sound, SoundId};
use kvak_platform::hotkeys::Action;
use kvak_platform::{paths, system};
use slint::{ComponentHandle, PlatformError};

use crate::editor::Editing;
use crate::keys::Keys;
use crate::live::Live;
use crate::mic::VirtualMic;
use crate::pads::PadList;
use crate::prefs::Calibration;
use crate::toasts::ToastList;
use crate::ui;

pub struct App {
    pub lib: Library,
    pub engine: Engine,
    /// Окна нет, пока приложение в трее: так память занимает только движок.
    pub ui: Option<ui::AppWindow>,
    pub tray: ui::Tray,
    pub keys: Keys,
    pub pads: PadList,
    pub toasts: ToastList,
    pub editing: Editing,
    pub mic: VirtualMic,
    pub live: Live,
    pub calibration: Option<Calibration>,
    pub hear_mix: bool,
}

impl App {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let lib = Library::open(paths::data_dir())?;
        let mic = VirtualMic::new();
        let engine = Engine::start(engine_config(&lib, &mic, false));
        let tray = ui::Tray::new()?;
        let app = Self {
            lib,
            engine,
            ui: None,
            tray,
            keys: Keys::default(),
            pads: PadList::default(),
            toasts: ToastList::default(),
            editing: Editing::default(),
            mic,
            live: Live::default(),
            calibration: None,
            hear_mix: false,
        };
        app.apply_language();
        Ok(app)
    }

    /// Цикл событий пошёл.
    pub fn launched(&mut self, hidden: bool) {
        #[cfg(target_os = "macos")]
        crate::mac::on_reopen(|| crate::with(|a| a.show_window()));
        if let Err(e) = self.start_tray() {
            eprintln!("kvak: значок в трее не появился: {e}");
        }
        self.keys.start();
        self.apply_hotkeys(false);
        self.prepare_virtual_mic();
        if hidden {
            self.dock(false);
        } else {
            self.show_window();
        }
    }

    fn start_tray(&self) -> Result<(), PlatformError> {
        self.tray.on_open(|| crate::with(|a| a.show_window()));
        self.tray.on_mic_toggled(|| crate::with(|a| a.set_mic(!a.lib.settings.mic_on)));
        self.tray.on_stop_all(|| crate::with(|a| a.engine.stop_all()));
        self.tray.on_quit(|| crate::with(|a| a.quit()));
        self.tray.set_mic_on(self.lib.settings.mic_on);
        self.tray.show()
    }

    pub fn quit(&mut self) {
        self.remember_window();
        self.engine.stop_all();
        let _ = slint::quit_event_loop();
    }

    // ---- Звуки ----

    /// Нажали или отпустили звук: плиткой, клавишей или командой.
    pub fn press(&mut self, id: SoundId, press: Press) {
        let Some(sound) = self.lib.get(id) else { return };
        let voice = self.voice(sound, Route::Everyone);
        if press == Press::Down && !voice.path.is_file() {
            let name = sound.name.clone();
            self.toast_error(|tr| tr.invoke_file_missing(name.into()));
            return;
        }
        self.engine.trigger(voice, press);
        self.wake_live();
    }

    /// «Послушать самому»: собеседники не слышат, повторное нажатие останавливает.
    pub fn listen(&mut self, id: SoundId) {
        let Some(sound) = self.lib.get(id) else { return };
        let mut voice = self.voice(sound, Route::OnlyMe);
        voice.mode = engine::PlayMode::Toggle;
        voice.solo = false;
        self.engine.trigger(voice, Press::Down);
        self.wake_live();
    }

    pub fn voice(&self, sound: &Sound, route: Route) -> Voice {
        let frames = |ms: u32| (ms as u64 * RATE as u64 / 1000) as u32;
        Voice {
            id: sound.id,
            path: self.lib.wav_path(sound.id),
            start: sound.start,
            end: sound.end,
            fade_in: frames(sound.fade_in_ms),
            fade_out: frames(sound.fade_out_ms),
            gain_db: sound.playback_gain_db(self.target_lufs()),
            mode: play_mode(sound.mode),
            looped: sound.looped,
            solo: sound.solo,
            route,
        }
    }

    /// `None`: выравнивание выключено целиком.
    pub fn target_lufs(&self) -> Option<f32> {
        self.lib.settings.normalize.then_some(self.lib.settings.target_lufs)
    }

    /// Громкость звуков зависит от настроек: обновляет те, что уже играют.
    pub fn retune_playing(&self) {
        for playing in self.engine.snapshot().voices {
            if let Some(sound) = self.lib.get(playing.id) {
                let route = if playing.only_me { Route::OnlyMe } else { Route::Everyone };
                self.engine.update(self.voice(sound, route));
            }
        }
    }

    // ---- Действия ----

    pub fn act(&mut self, action: Action, down: bool) {
        match action {
            Action::PlaySound(id) => self.press(id, if down { Press::Down } else { Press::Up }),
            _ if !down => {}
            Action::StopAll => self.engine.stop_all(),
            Action::ToggleMic => self.set_mic(!self.lib.settings.mic_on),
            Action::ShowWindow => self.show_window(),
            Action::ToggleDuck => self.set_duck(!self.lib.settings.duck),
        }
    }

    pub fn set_mic(&mut self, on: bool) {
        self.lib.settings.mic_on = on;
        self.tray.set_mic_on(on);
        if let Some(ui) = &self.ui {
            ui.global::<ui::Mixer>().set_mic_on(on);
        }
        self.apply_mix();
        self.save_settings();
    }

    pub fn set_duck(&mut self, on: bool) {
        self.lib.settings.duck = on;
        if let Some(ui) = &self.ui {
            ui.global::<ui::Prefs>().set_duck(on);
        }
        self.apply_mix();
        self.save_settings();
    }

    /// Ползунки и переключатели: дёшево, без пересборки устройств.
    pub fn apply_mix(&self) {
        self.engine.set_mix(mix(&self.lib, self.hear_mix));
    }

    /// Сменились устройства.
    pub fn apply_devices(&self) {
        self.engine.configure(engine_config(&self.lib, &self.mic, self.hear_mix));
    }

    pub fn apply_language(&self) {
        let chosen = self.lib.settings.language.as_str();
        let language = if chosen.is_empty() { system::language().code() } else { chosen };
        // Английский вшит как исходный: для него перевод снимается.
        let _ = slint::select_bundled_translation(if language == "en" { "" } else { language });
    }

    pub fn save(&mut self) {
        let result = self.lib.save();
        self.report(result);
    }

    pub fn save_settings(&mut self) {
        let result = self.lib.save_settings();
        self.report(result);
    }

    pub fn report(&mut self, result: io::Result<()>) {
        if let Err(e) = result {
            self.toast_error(|tr| tr.invoke_save_failed(e.to_string().into()));
        }
    }

    /// Значок в Dock есть, только пока есть окно.
    pub fn dock(&self, visible: bool) {
        #[cfg(target_os = "macos")]
        crate::mac::set_dock_icon(visible);
        #[cfg(not(target_os = "macos"))]
        let _ = visible;
    }
}

fn mix(lib: &Library, hear_mix: bool) -> MixParams {
    let s = &lib.settings;
    MixParams {
        mic_on: s.mic_on,
        mic_gain_db: s.mic_gain_db,
        monitor_volume: s.monitor_volume,
        out_volume: s.out_volume,
        duck: DuckParams {
            enabled: s.duck,
            depth_db: s.duck_depth_db,
            sensitivity: s.duck_sensitivity,
            attack_ms: s.duck_attack_ms,
            hold_ms: s.duck_hold_ms,
            release_ms: s.duck_release_ms,
        },
        duck_monitor: s.duck_monitor,
        hear_mix,
        stop_fade_ms: s.stop_fade_ms,
    }
}

fn engine_config(lib: &Library, mic: &VirtualMic, hear_mix: bool) -> EngineConfig {
    let choice = |d: &Device| match d {
        Device::Default => DeviceChoice::Default,
        Device::Id { id, .. } => DeviceChoice::Id(id.clone()),
        Device::Off => DeviceChoice::Off,
    };
    EngineConfig {
        mic: choice(&lib.settings.mic),
        monitor: choice(&lib.settings.monitor),
        virtual_out: mic.output(),
        mix: mix(lib, hear_mix),
    }
}

fn play_mode(mode: PlayMode) -> engine::PlayMode {
    match mode {
        PlayMode::Restart => engine::PlayMode::Restart,
        PlayMode::Overlap => engine::PlayMode::Overlap,
        PlayMode::Toggle => engine::PlayMode::Toggle,
        PlayMode::Pause => engine::PlayMode::Pause,
        PlayMode::Hold => engine::PlayMode::Hold,
    }
}

/// Порядок вариантов в ui::PlayMode тот же.
pub fn mode_to_ui(mode: PlayMode) -> ui::PlayMode {
    match mode {
        PlayMode::Restart => ui::PlayMode::Restart,
        PlayMode::Overlap => ui::PlayMode::Overlap,
        PlayMode::Toggle => ui::PlayMode::Toggle,
        PlayMode::Pause => ui::PlayMode::Pause,
        PlayMode::Hold => ui::PlayMode::Hold,
    }
}

pub fn mode_from_ui(mode: ui::PlayMode) -> PlayMode {
    match mode {
        ui::PlayMode::Restart => PlayMode::Restart,
        ui::PlayMode::Overlap => PlayMode::Overlap,
        ui::PlayMode::Toggle => PlayMode::Toggle,
        ui::PlayMode::Pause => PlayMode::Pause,
        ui::PlayMode::Hold => PlayMode::Hold,
    }
}

pub fn link_to_ui(link: &engine::Link) -> ui::LinkState {
    match link {
        engine::Link::Off => ui::LinkState::Off,
        engine::Link::Starting => ui::LinkState::Starting,
        engine::Link::Ok => ui::LinkState::Ok,
        engine::Link::Lost(_) => ui::LinkState::Lost,
        engine::Link::Denied => ui::LinkState::Denied,
    }
}

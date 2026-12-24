//! Состояние приложения и действия, которые не зависят от того, откуда их
//! вызвали: из окна, клавишей, из трея или из консоли.

use std::io;
use std::time::Instant;

use kvak_dsp::RATE;
use kvak_engine as engine;
use kvak_engine::{DeviceChoice, DuckParams, Engine, EngineConfig, MixParams, Press, Route, Voice};
use kvak_library::model::{Device, PlayMode, Sound, SoundId};
use kvak_library::{Library, Trash};
use kvak_platform::hotkeys::Action;
use kvak_platform::{paths, system};
use slint::{ComponentHandle, PlatformError};

use crate::cli::watch::Hub;
use crate::dots::Rings;
use crate::editor::Editing;
use crate::keys::Keys;
use crate::live::Live;
use crate::look::Look;
use crate::mic::VirtualMic;
use crate::mini::Mini;
use crate::pads::PadList;
use crate::prefs::Calibration;
use crate::setup::Setup;
use crate::toasts::ToastList;
use crate::{shell, ui, with};

pub struct App {
    pub lib: Library,
    pub engine: Engine,
    /// Окна нет, пока приложение в трее: так память занимает только движок.
    pub ui: Option<ui::AppWindow>,
    pub mini: Option<Mini>,
    pub mini_closed: Option<Instant>,
    pub tray: ui::Tray,
    pub keys: Keys,
    pub pads: PadList,
    pub toasts: ToastList,
    pub editing: Editing,
    pub mic: VirtualMic,
    pub live: Live,
    /// Значок в трее есть куда поставить.
    pub has_tray: bool,
    pub calibration: Option<Calibration>,
    pub setup: Setup,
    pub hear_mix: bool,
    /// Files are held over the window.
    pub rings: Option<Rings>,
    /// Removed with a command. `kvak restore` brings them back until kvak closes.
    pub removed: Vec<Trash>,
    /// Who listens to `kvak watch`.
    pub watch: Hub,
    pub look: Look,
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
            mini: None,
            mini_closed: None,
            setup: Setup::default(),
            tray,
            keys: Keys::default(),
            pads: PadList::default(),
            toasts: ToastList::default(),
            editing: Editing::default(),
            mic,
            live: Live::default(),
            has_tray: shell::has_tray(),
            calibration: None,
            hear_mix: false,
            rings: None,
            removed: Vec::new(),
            watch: Hub::default(),
            look: Look::default(),
        };
        app.apply_language();
        Ok(app)
    }

    /// Цикл событий пошёл.
    /// `adding`: запустили, чтобы добавить файлы, первая настройка подождёт.
    pub fn launched(&mut self, hidden: bool, adding: bool) {
        if let Err(e) = self.start_tray() {
            eprintln!("kvak: no tray icon: {e}");
        }
        self.keys.start();
        self.apply_hotkeys(false);
        self.prepare_virtual_mic();
        if hidden {
            self.dock(false);
        } else {
            self.show_window();
            if !self.lib.settings.setup_done && !adding {
                self.open_setup();
            }
        }
        if self.lib.settings.mini_pinned {
            self.toggle_mini(None);
        }
    }

    fn start_tray(&self) -> Result<(), PlatformError> {
        let tray = &self.tray;
        // На macOS меню нет: оба щелчка открывают панель, а всё остальное есть в ней.
        tray.set_has_menu(!cfg!(target_os = "macos"));
        tray.on_icon_clicked(|| {
            // Где щёлкнули, известно только сейчас, внутри события.
            let anchor = shell::tray_clicked();
            with(move |a| a.toggle_mini(Some(anchor)));
        });
        tray.on_mini(|| with(|a| a.toggle_mini(None)));
        tray.on_open(|| with(|a| a.show_window()));
        tray.on_settings(|| with(|a| a.open_settings()));
        tray.on_play(|id| {
            with(move |a| {
                a.press(id as SoundId, Press::Down);
                a.press(id as SoundId, Press::Up);
            });
        });
        tray.on_mic_toggled(|| with(|a| a.set_mic(!a.lib.settings.mic_on)));
        tray.on_duck_toggled(|| with(|a| a.set_duck(!a.lib.settings.duck)));
        tray.on_stop_all(|| with(|a| a.engine.stop_all()));
        tray.on_quit(|| with(|a| a.quit()));
        tray.set_mic_on(self.lib.settings.mic_on);
        self.show_duck();
        self.show_tray_sounds();
        let weak = tray.as_weak();
        shell::tray_icon(move |icon| {
            if let Some(tray) = weak.upgrade() {
                tray.set_drawn(icon);
            }
        });
        tray.show()?;
        shell::dress_tray();
        Ok(())
    }

    pub fn open_settings(&mut self) {
        self.show_window();
        self.open_prefs(ui::SettingsPage::Devices);
    }

    pub fn quit(&mut self) {
        self.remember_window();
        self.remember_mini();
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
            Action::ToggleMini => self.toggle_mini(None),
        }
    }

    pub fn set_mic(&mut self, on: bool) {
        self.lib.settings.mic_on = on;
        self.tray.set_mic_on(on);
        for mixer in self.mixers() {
            mixer.set_mic_on(on);
        }
        self.apply_mix();
        self.save_settings();
    }

    pub fn set_duck(&mut self, on: bool) {
        self.lib.settings.duck = on;
        self.show_duck();
        self.apply_mix();
        self.save_settings();
    }

    /// Даккинг переключается из четырёх мест, показываем везде одинаково.
    pub fn show_duck(&self) {
        let on = self.lib.settings.duck;
        for mixer in self.mixers() {
            mixer.set_duck_on(on);
        }
        if let Some(ui) = &self.ui {
            ui.global::<ui::Prefs>().set_duck(on);
        }
        self.tray.set_duck_on(on);
    }

    /// Микшер есть в обоих окнах, и у каждого окна свой экземпляр глобала.
    pub fn mixers(&self) -> impl Iterator<Item = ui::Mixer<'_>> {
        let main = self.ui.iter().map(|w| w.global::<ui::Mixer>());
        main.chain(self.mini.iter().map(|m| m.window.global::<ui::Mixer>()))
    }

    /// Ползунки и переключатели: дёшево, без пересборки устройств.
    pub fn apply_mix(&self) {
        self.engine.set_mix(mix(&self.lib, self.hear_mix));
    }

    /// Сменились устройства.
    pub fn apply_devices(&self) {
        self.engine.configure(engine_config(&self.lib, &self.mic, self.hear_mix));
    }

    /// The language on the screen, as the folder in lang.
    pub fn language(&self) -> &'static str {
        crate::lang::choose(&self.lib.settings.language, &system::languages())
    }

    pub fn apply_language(&self) {
        let language = self.language();
        // Английский вшит как исходный: для него перевод снимается.
        let _ = slint::select_bundled_translation(if language == "en" { "" } else { language });
    }

    pub fn save(&mut self) {
        let result = self.lib.save();
        self.report(result);
        self.tell_saved();
    }

    pub fn save_settings(&mut self) {
        let result = self.lib.save_settings();
        self.report(result);
        self.tell_saved();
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

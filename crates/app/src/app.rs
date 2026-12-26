// SPDX-License-Identifier: Apache-2.0
//! The state of the program and the actions that do not depend on where they were called
//! from: the window, a key, the tray or the console.

use std::io;
use std::time::Instant;

use hitpad_dsp::RATE;
use hitpad_engine as engine;
use hitpad_engine::{
    DeviceChoice, DuckParams, Engine, EngineConfig, MixParams, Press, Route, VirtualOut, Voice,
};
use hitpad_library::model::{Device, PlayMode, Sound, SoundId};
use hitpad_library::{Library, Trash};
use hitpad_platform::hotkeys::Action;
use hitpad_platform::{paths, system, virtual_mic};
use slint::{ComponentHandle, PlatformError};

use crate::cli::watch::Hub;
use crate::editor::Editing;
use crate::keys::Keys;
use crate::live::Live;
use crate::look::Look;
use crate::mic::{self, VirtualMic};
use crate::mini::Mini;
use crate::pads::PadList;
use crate::prefs::{Calibration, DeviceWatch};
use crate::rings::Rings;
use crate::setup::Setup;
use crate::toasts::ToastList;
use crate::update::Updates;
use crate::{shell, ui, with};

pub struct App {
    pub lib: Library,
    pub engine: Engine,
    /// There is no window while the program is in the tray: then only the engine takes memory.
    pub ui: Option<ui::AppWindow>,
    pub mini: Option<Mini>,
    pub mini_closed: Option<Instant>,
    pub tray: ui::Tray,
    pub keys: Keys,
    pub pads: PadList,
    /// Pressed with Shift, in that order: they play together when it is let go.
    pub picked: Vec<SoundId>,
    pub toasts: ToastList,
    pub editing: Editing,
    pub mic: VirtualMic,
    pub live: Live,
    pub calibration: Option<Calibration>,
    pub device_watch: DeviceWatch,
    pub setup: Setup,
    pub hear_mix: bool,
    /// Files are held over the window.
    pub rings: Option<Rings>,
    /// Removed with a command. `hitpad restore` brings them back until hitpad closes.
    pub removed: Vec<Trash>,
    /// Who listens to `hitpad watch`.
    pub watch: Hub,
    pub look: Look,
    pub update: Updates,
}

impl App {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let lib = Library::open(paths::data_dir())?;
        let mic = VirtualMic::new(mic::chosen(&lib.settings));
        // First who listens, then the virtual microphone. The other way round every start would
        // open the real one for a moment, and a Bluetooth headset would go into its call mode.
        let config = engine_config(&lib, &mic, false);
        let engine = Engine::start(EngineConfig { virtual_out: VirtualOut::None, ..config.clone() });
        virtual_mic::watch(engine.listened());
        engine.configure(config);
        Self::with(lib, mic, engine)
    }

    /// Apart for the tests: they must not touch the devices of the person.
    pub fn with(lib: Library, mic: VirtualMic, engine: Engine) -> Result<Self, Box<dyn std::error::Error>> {
        let tray = ui::Tray::new()?;
        let app = Self {
            update: Updates::new(lib.dir().join("update")),
            lib,
            engine,
            ui: None,
            mini: None,
            mini_closed: None,
            setup: Setup::default(),
            tray,
            keys: Keys::default(),
            pads: PadList::default(),
            picked: Vec::new(),
            toasts: ToastList::default(),
            editing: Editing::default(),
            mic,
            live: Live::default(),
            calibration: None,
            device_watch: DeviceWatch::default(),
            hear_mix: false,
            rings: None,
            removed: Vec::new(),
            watch: Hub::default(),
            look: Look::default(),
        };
        app.apply_language();
        Ok(app)
    }

    /// The loop of events runs.
    pub fn launched(&mut self, hidden: bool) {
        if let Err(e) = self.start_tray() {
            eprintln!("hitpad: no tray icon: {e}");
        }
        self.keys.start();
        self.apply_hotkeys(false);
        self.prepare_virtual_mic();
        if hidden {
            self.dock(false);
        } else {
            self.show_window();
        }
        if self.lib.settings.mini_pinned {
            self.toggle_mini(None);
        }
        self.start_updates();
    }

    fn start_tray(&self) -> Result<(), PlatformError> {
        let tray = &self.tray;
        // On macOS and Windows both clicks open the panel, and it has all the rest. A panel of Linux
        // may not tell about a click at all, there the menu of the desktop stays.
        tray.set_has_menu(cfg!(all(unix, not(target_os = "macos"))));
        tray.on_icon_clicked(|| {
            // Where the click was is known only now, inside the event.
            let anchor = shell::tray_clicked();
            if shell::tray_clicked_right() {
                with(move |a| a.show_mini_menu(anchor));
            } else {
                with(move |a| a.toggle_mini(Some(anchor)));
            }
        });
        tray.on_mini(|| with(|a| a.toggle_mini(None)));
        tray.on_open(|| with(|a| a.show_window()));
        tray.on_settings(|| with(|a| a.open_settings()));
        tray.on_play(|id| with(move |a| a.tap(id as SoundId)));
        tray.on_mic_toggled(|| with(|a| a.set_mic(!a.lib.settings.mic_on)));
        tray.on_duck_toggled(|| with(|a| a.set_duck(!a.lib.settings.duck)));
        tray.on_stop_all(|| with(|a| a.engine.stop_all()));
        tray.on_update_now(|| with(|a| a.update_now()));
        tray.on_quit(|| with(|a| a.leave()));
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
        // The first setup comes before the settings and has the same devices.
        if self.lib.settings.setup_done {
            self.open_prefs(ui::SettingsPage::Devices);
        }
    }

    pub fn quit(&mut self) {
        self.remember_window();
        self.remember_mini();
        self.engine.stop_all();
        let _ = slint::quit_event_loop();
    }

    // ---- Sounds ----

    /// A sound was pressed or released: by a tile, a key or a command.
    pub fn press(&mut self, id: SoundId, press: Press) {
        self.trigger(id, press, |mode| mode);
    }

    /// Played from where nothing can be held down: a menu, Enter in the search, a screen reader.
    /// A sound that plays while it is held begins with one tap and ends with the next.
    pub fn tap(&mut self, id: SoundId) {
        self.trigger(id, Press::Down, |mode| match mode {
            engine::PlayMode::Hold => engine::PlayMode::Toggle,
            mode => mode,
        });
    }

    fn trigger(&mut self, id: SoundId, press: Press, mode: fn(engine::PlayMode) -> engine::PlayMode) {
        let Some(sound) = self.lib.get(id) else { return };
        let mut voice = self.voice(sound, Route::Everyone);
        voice.mode = mode(voice.mode);
        if press == Press::Down && !voice.path.is_file() {
            let name = sound.name.clone();
            self.toast_error(|tr| tr.invoke_file_missing(name.into()));
            return;
        }
        self.engine.trigger(voice, press);
        self.wake_live();
    }

    /// A tile was pressed with Shift.
    pub fn pick(&mut self, id: SoundId) {
        // The window may have missed that Shift went up, and nobody would ever play the chosen one.
        if !self.keys.mods.shift_key() {
            return self.tap(id);
        }
        match self.picked.iter().position(|&other| other == id) {
            Some(at) => _ = self.picked.remove(at),
            None => self.picked.push(id),
        }
        self.show_picked();
    }

    /// Shift was let go: all that was chosen starts in the same moment.
    pub fn play_picked(&mut self) {
        let mut voices = Vec::new();
        for id in self.unpick() {
            let Some(sound) = self.lib.get(id) else { continue };
            let mut voice = self.voice(sound, Route::Everyone);
            // Nothing is held down any more: the next press ends it, as after a tap.
            if voice.mode == engine::PlayMode::Hold {
                voice.mode = engine::PlayMode::Toggle;
            }
            if voice.path.is_file() {
                voices.push(voice);
            } else {
                let name = sound.name.clone();
                self.toast_error(|tr| tr.invoke_file_missing(name.into()));
            }
        }
        if !voices.is_empty() {
            self.engine.together(voices);
            self.wake_live();
        }
    }

    /// Forgets the choice and gives it back.
    pub fn unpick(&mut self) -> Vec<SoundId> {
        let picked = std::mem::take(&mut self.picked);
        if !picked.is_empty() {
            self.show_picked();
        }
        picked
    }

    /// "Play for yourself": the others do not hear it, a second press stops it.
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

    /// `None`: even volume is off altogether.
    pub fn target_lufs(&self) -> Option<f32> {
        self.lib.settings.normalize.then_some(self.lib.settings.target_lufs)
    }

    /// The volume of sounds depends on the settings: updates those that are playing already.
    pub fn retune_playing(&self) {
        for playing in self.engine.snapshot().voices {
            if let Some(sound) = self.lib.get(playing.id) {
                let route = if playing.only_me { Route::OnlyMe } else { Route::Everyone };
                self.engine.update(self.voice(sound, route));
            }
        }
    }

    // ---- Actions ----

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
        self.turn_mic(on);
        self.save_settings();
    }

    pub fn set_duck(&mut self, on: bool) {
        self.turn_duck(on);
        self.save_settings();
    }

    /// Without writing it down: a command wants to know itself whether that went well.
    pub fn turn_mic(&mut self, on: bool) {
        self.lib.settings.mic_on = on;
        self.show_mixer();
        self.apply_mix();
    }

    pub fn turn_duck(&mut self, on: bool) {
        self.lib.settings.duck = on;
        self.show_duck();
        self.apply_mix();
    }

    /// The ducking is switched in four places, show it the same in all of them.
    pub fn show_duck(&self) {
        let on = self.lib.settings.duck;
        for mixer in self.mixers() {
            mixer.set_duck_on(on);
            mixer.set_duck_depth_db(self.lib.settings.duck_depth_db);
        }
        if let Some(ui) = &self.ui {
            ui.global::<ui::Prefs>().set_duck(on);
        }
        self.tray.set_duck_on(on);
    }

    /// Both windows have the mixer, and each has its own copy of the global.
    pub fn mixers(&self) -> impl Iterator<Item = ui::Mixer<'_>> {
        let main = self.ui.iter().map(|w| w.global::<ui::Mixer>());
        main.chain(self.mini.iter().map(|m| m.window.global::<ui::Mixer>()))
    }

    /// Sliders and switches: cheap, the devices are not opened anew.
    pub fn apply_mix(&self) {
        self.engine.set_mix(mix(&self.lib, self.hear_mix));
    }

    /// The devices have changed.
    pub fn apply_devices(&self) {
        self.engine.configure(engine_config(&self.lib, &self.mic, self.hear_mix));
    }

    /// The language on the screen, as the folder in lang.
    pub fn language(&self) -> &'static str {
        crate::lang::choose(&self.lib.settings.language, &system::languages())
    }

    pub fn apply_language(&self) {
        let language = self.language();
        // English is built in as the source: for it the translation is taken off.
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

    /// The icon is in the Dock only while there is a window.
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

/// The order of the options in ui::PlayMode is the same.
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

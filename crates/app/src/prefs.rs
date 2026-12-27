// SPDX-License-Identifier: Apache-2.0
//! The settings. One rule: a field changes, `edited` applies it, `committed` writes it to the
//! disk.

use std::any::Any;
use std::thread;
use std::time::{Duration, Instant};

use hitpad_engine::{DeviceInfo, Devices, Engine, Snapshot};
use hitpad_library::model::{Device, Settings, Theme, Updates};
use hitpad_platform::{autostart, system};
use slint::{ComponentHandle, Model, ModelRc, ModelTracker, SharedString, VecModel};

use crate::app::{App, mode_from_ui, mode_to_ui};
use crate::cli::skill;
use crate::lang::LANGUAGES;
use crate::update::wants_betas;
use crate::{post, ui, with};

const LEVELS: [f32; 3] = [-23.0, -18.0, -14.0];
/// Depth, attack, hold, release.
const DUCKS: [[f32; 4]; 3] =
    [[6.0, 150.0, 500.0, 800.0], [12.0, 80.0, 350.0, 500.0], [24.0, 40.0, 300.0, 350.0]];
/// In the order of the options in the window.
const UPDATES: [Updates; 3] = [Updates::Auto, Updates::Tell, Updates::Off];
const CALIBRATION: Duration = Duration::from_secs(5);
/// How often the system is asked for its devices while a list of them is on the screen.
const DEVICES_EVERY: Duration = Duration::from_secs(2);

pub struct Calibration {
    since: Instant,
    /// The microphone is off already, we wait for the number from the engine.
    finishing: bool,
}

/// Looks for new devices while a list of them is on the screen.
#[derive(Default)]
pub struct DeviceWatch {
    asking: bool,
    asked: Option<Instant>,
}

/// The rows of a list of devices together with the devices. By the time somebody picks a row the
/// system may have others, and the same number would mean another one.
#[derive(PartialEq)]
struct DeviceRows {
    names: Vec<SharedString>,
    devices: Vec<Device>,
}

impl DeviceRows {
    /// The same list set once more would be painted once more.
    fn differ(&self, shown: &ModelRc<SharedString>) -> bool {
        shown.as_any().downcast_ref::<Self>() != Some(self)
    }
}

impl Model for DeviceRows {
    type Data = SharedString;

    fn row_count(&self) -> usize {
        self.names.len()
    }

    fn row_data(&self, row: usize) -> Option<SharedString> {
        self.names.get(row).cloned()
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl App {
    pub fn bind_prefs(&self, window: &ui::AppWindow) {
        let p = window.global::<ui::Prefs>();
        p.on_edited(|| with(|a| a.prefs_edited()));
        p.on_committed(|| with(|a| a.save_settings()));
        p.on_page_shown(|| with(|a| a.prefs_page_shown()));
        p.on_driver_install(|| with(|a| a.install_driver()));
        p.on_driver_remove(|| with(|a| a.remove_driver()));
        p.on_inline_install(|| with(|a| a.install_inline()));
        p.on_level_preset_picked(|| with(|a| a.level_picked()));
        p.on_duck_preset_picked(|| with(|a| a.duck_picked()));
        p.on_calibrate(|on| with(move |a| if on { a.start_calibration() } else { a.stop_calibration() }));
        p.on_open_data_dir(|| {
            with(|a| {
                let result = system::reveal(a.lib.dir());
                a.report(result);
            });
        });
        p.on_connect_agents(|| {
            with(|a| {
                if let Err(why) = skill::install_for_all() {
                    a.toast_error(|tr| tr.invoke_save_failed(why.into()));
                }
                if let Some(ui) = &a.ui {
                    ui.global::<ui::Prefs>().set_agents(skill::is_installed());
                }
            });
        });
        // The cards show the same numbers that a press on them sets.
        p.set_level_presets(ModelRc::new(VecModel::from(LEVELS.to_vec())));
        let shape = |[depth_db, attack_ms, hold_ms, release_ms]: [f32; 4]| ui::DuckShape {
            depth_db,
            attack_ms,
            hold_ms,
            release_ms,
        };
        p.set_duck_presets(ModelRc::new(VecModel::from(DUCKS.map(shape).to_vec())));
        p.on_open_themes_dir(|| with(|a| a.open_themes_dir()));
        p.on_open_licenses(|| {
            with(|a| {
                let result = crate::window::licenses().and_then(|path| system::reveal(&path));
                a.report(result);
            });
        });

        self.bind_mixer(&window.global::<ui::Mixer>(), |a| Some(a.ui.as_ref()?.global()));
    }

    /// The mixer is the same in the main window and in the mini panel; `of` tells whose
    /// sliders are being moved now.
    pub fn bind_mixer(&self, m: &ui::Mixer, of: fn(&App) -> Option<ui::Mixer<'_>>) {
        m.on_mic_toggled(|| with(|a| a.set_mic(!a.lib.settings.mic_on)));
        m.on_duck_toggled(|| with(|a| a.set_duck(!a.lib.settings.duck)));
        m.on_monitor_changed(move || with(move |a| a.volumes_changed(of)));
        m.on_out_changed(move || with(move |a| a.volumes_changed(of)));
        m.on_monitor_released(|| with(|a| a.save_settings()));
        m.on_out_released(|| with(|a| a.save_settings()));
        m.on_stop_all(|| with(|a| a.engine.stop_all()));
    }

    fn volumes_changed(&mut self, of: fn(&App) -> Option<ui::Mixer<'_>>) {
        let Some((monitor, out)) = of(self).map(|m| (m.get_monitor_volume(), m.get_out_volume())) else {
            return;
        };
        self.lib.settings.monitor_volume = monitor;
        self.lib.settings.out_volume = out;
        self.show_volumes();
        self.apply_mix();
    }

    fn show_volumes(&self) {
        let s = &self.lib.settings;
        for m in self.mixers() {
            m.set_monitor_volume(s.monitor_volume);
            m.set_out_volume(s.out_volume);
        }
    }

    pub fn show_mixer(&self) {
        for m in self.mixers() {
            m.set_mic_on(self.lib.settings.mic_on);
        }
        self.tray.set_mic_on(self.lib.settings.mic_on);
        self.show_voice();
        self.show_volumes();
        self.show_duck();
    }

    /// There is a switch for the microphone only where the voice goes through hitpad.
    pub fn show_voice(&self) {
        let has_voice = self.mic.has_voice();
        for m in self.mixers() {
            m.set_has_voice(has_voice);
        }
        self.tray.set_has_voice(has_voice);
    }

    pub fn open_prefs(&mut self, page: ui::SettingsPage) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        p.set_page(page);
        p.set_open(true);
        self.prefs_page_shown();
    }

    /// The window goes away with the settings in it: nobody looks at the meters any more, and
    /// nobody would remember that they hear themselves.
    pub fn leave_prefs(&mut self) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        if p.get_open() {
            p.set_open(false);
            self.prefs_page_shown();
        } else {
            // The first setup listens too. A mix that a command has turned on stays.
            self.engine.probe(false);
        }
    }

    /// A section was opened, changed or closed.
    fn prefs_page_shown(&mut self) {
        let page = ui_page(&self.ui);
        // The microphone is kept open only while somebody looks at it.
        self.engine.probe(matches!(page, Some(ui::SettingsPage::Devices | ui::SettingsPage::Ducking)));
        if page != Some(ui::SettingsPage::Loudness) {
            self.stop_calibration();
        }
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        match page {
            Some(ui::SettingsPage::Devices) => self.show_devices(),
            Some(ui::SettingsPage::Hotkeys | ui::SettingsPage::Playback) => self.show_hotkeys(),
            Some(ui::SettingsPage::Look) => {
                self.show_theme_choice();
                return;
            }
            Some(ui::SettingsPage::App) => {
                p.set_data_mb(self.lib.disk_usage() as f32 / 1e6);
                p.set_memory_mb(system::memory_bytes().unwrap_or(0) as f32 / 1e6);
                p.set_autostart(autostart::is_enabled());
                p.set_agents(skill::is_installed());
            }
            Some(ui::SettingsPage::News) => p.set_news(crate::news::model()),
            None if self.hear_mix => {
                // People forget to turn off hearing the mix, and then they hear themselves.
                self.hear_mix = false;
                p.set_hear_mix(false);
                self.apply_mix();
            }
            _ => {}
        }
        self.wake_live();
    }

    pub fn show_prefs(&mut self) {
        // These are also in the mini panel and in the menu of the tray.
        self.show_mixer();
        self.show_look();
        let Some(ui) = &self.ui else { return };
        let s = &self.lib.settings;
        let p = ui.global::<ui::Prefs>();
        p.set_mic_gain_db(s.mic_gain_db);
        p.set_hear_mix(self.hear_mix);
        p.set_normalize(s.normalize);
        p.set_target_lufs(s.target_lufs);
        p.set_level_preset(level_preset(s.target_lufs));
        p.set_duck_preset(duck_preset(s));
        p.set_duck_depth_db(s.duck_depth_db);
        p.set_duck_sensitivity(s.duck_sensitivity);
        p.set_duck_attack_ms(s.duck_attack_ms);
        p.set_duck_hold_ms(s.duck_hold_ms);
        p.set_duck_release_ms(s.duck_release_ms);
        p.set_duck_monitor(s.duck_monitor);
        p.set_stop_fade_ms(s.stop_fade_ms);
        p.set_new_mode(mode_to_ui(s.new_mode));
        p.set_new_trim_silence(s.new_trim_silence);
        p.set_new_fade_in_ms(s.new_fade_in_ms as i32);
        p.set_new_fade_out_ms(s.new_fade_out_ms as i32);
        p.set_hotkeys_on(s.hotkeys_on);
        p.set_theme(theme_to_ui(s.theme));
        p.set_compact(s.compact);
        p.set_reduce_motion(s.reduce_motion);
        p.set_close_to_tray(s.close_to_tray);
        p.set_updates(UPDATES.iter().position(|wish| *wish == s.updates).unwrap_or(0) as i32);
        p.set_betas(wants_betas(s));
        p.set_data_dir(self.lib.dir().display().to_string().into());
        p.set_version(env!("CARGO_PKG_VERSION").into());
        self.show_languages();
        self.show_hotkeys();
    }

    fn show_languages(&self) {
        let Some(ui) = &self.ui else { return };
        let mut names = vec![ui.global::<ui::Tr>().invoke_system_language()];
        names.extend(LANGUAGES.iter().map(|(_, name)| SharedString::from(*name)));
        let p = ui.global::<ui::Prefs>();
        p.set_languages(ModelRc::new(VecModel::from(names)));
        let chosen = LANGUAGES.iter().position(|(code, _)| *code == self.lib.settings.language);
        p.set_language(chosen.map_or(0, |i| i as i32 + 1));
        let spoken = self.language();
        let name = LANGUAGES.iter().find(|(code, _)| *code == spoken).map_or(spoken, |(_, name)| name);
        p.set_language_name(name.into());
    }

    /// Theme, density, motion: what is seen at once.
    pub fn show_look(&mut self) {
        let s = &self.lib.settings;
        let language = self.language();
        let main = self.ui.iter().map(|w| w.global::<ui::Theme>());
        for theme in main.chain(self.mini.iter().map(|m| m.window.global::<ui::Theme>())) {
            theme.set_mode(theme_to_ui(s.theme));
            theme.set_reduce_motion(s.reduce_motion);
            // Some languages are not in our fonts.
            theme.set_language(language.into());
        }
        if let Some(ui) = &self.ui {
            ui.global::<ui::Pads>().set_compact(s.compact);
        }
        self.show_theme();
    }

    pub fn show_devices(&self) {
        self.fill_devices(&Engine::devices());
    }

    fn fill_devices(&self, found: &Devices) {
        let Some(ui) = &self.ui else { return };
        let (p, tr) = (ui.global::<ui::Prefs>(), ui.global::<ui::Tr>());
        let rows = |list: &[DeviceInfo], chosen: &Device| {
            let devices = devices_to_show(list, chosen);
            let name = |device: &Device| match device {
                Device::Default => {
                    let default = list.iter().find(|d| d.is_default).map_or("–", |d| d.name.as_str());
                    tr.invoke_system_device(default.into())
                }
                Device::Off => tr.invoke_device_off(),
                Device::Id { id, name } if list.iter().any(|d| d.id == *id) => name.as_str().into(),
                Device::Id { name, .. } => tr.invoke_device_missing(name.as_str().into()),
            };
            DeviceRows { names: devices.iter().map(name).collect(), devices }
        };
        let s = &self.lib.settings;
        let (mics, outputs) = (rows(&found.inputs, &s.mic), rows(&found.outputs, &s.monitor));
        let (mic, output) = (row_of(&mics.devices, &s.mic), row_of(&outputs.devices, &s.monitor));
        if mics.differ(&p.get_mics()) {
            p.set_mics(ModelRc::new(mics));
        }
        p.set_mic(mic.map_or(0, |row| row as i32));
        if outputs.differ(&p.get_outputs()) {
            p.set_outputs(ModelRc::new(outputs));
        }
        p.set_output(output.map_or(0, |row| row as i32));
    }

    /// Called with every frame of the meters. What is plugged in while the list is on the screen
    /// appears in it. The system is asked aside, its answer can take a while.
    pub fn watch_devices(&mut self) {
        let Some(ui) = &self.ui else { return };
        let listed =
            ui.global::<ui::Setup>().get_open() || ui_page(&self.ui) == Some(ui::SettingsPage::Devices);
        let watch = &mut self.device_watch;
        let rested = watch.asked.is_none_or(|at| at.elapsed() > DEVICES_EVERY);
        if !listed || !self.live.visible || watch.asking || !rested {
            return;
        }
        watch.asking = true;
        thread::spawn(|| {
            let found = Engine::devices();
            post(move |a| {
                a.device_watch = DeviceWatch { asking: false, asked: Some(Instant::now()) };
                a.fill_devices(&found);
            });
        });
    }

    // ---- Changes ----

    fn prefs_edited(&mut self) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        let old = self.lib.settings.clone();
        let s = &mut self.lib.settings;
        s.mic_gain_db = p.get_mic_gain_db();
        s.normalize = p.get_normalize();
        s.target_lufs = p.get_target_lufs();
        s.duck = p.get_duck();
        s.duck_depth_db = p.get_duck_depth_db();
        s.duck_sensitivity = p.get_duck_sensitivity();
        s.duck_attack_ms = p.get_duck_attack_ms();
        s.duck_hold_ms = p.get_duck_hold_ms();
        s.duck_release_ms = p.get_duck_release_ms();
        s.duck_monitor = p.get_duck_monitor();
        s.stop_fade_ms = p.get_stop_fade_ms();
        s.new_mode = mode_from_ui(p.get_new_mode());
        s.new_trim_silence = p.get_new_trim_silence();
        s.new_fade_in_ms = p.get_new_fade_in_ms().max(0) as u32;
        s.new_fade_out_ms = p.get_new_fade_out_ms().max(0) as u32;
        s.hotkeys_on = p.get_hotkeys_on();
        s.theme = theme_from_ui(p.get_theme());
        s.compact = p.get_compact();
        s.reduce_motion = p.get_reduce_motion();
        s.close_to_tray = p.get_close_to_tray();
        s.updates = UPDATES.get(p.get_updates() as usize).copied().unwrap_or_default();
        // Written down only once the person has chosen, so that until then it follows the version.
        if p.get_betas() != wants_betas(s) {
            s.betas = Some(p.get_betas());
        }
        s.language = match p.get_language() {
            0 => String::new(),
            i => LANGUAGES.get(i as usize - 1).map_or(String::new(), |(code, _)| (*code).into()),
        };
        self.hear_mix = p.get_hear_mix();
        p.set_duck_preset(duck_preset(s));

        // The list of themes is read only on its own page.
        if p.get_page() == ui::SettingsPage::Look {
            s.custom_theme = self.look.chosen(p.get_custom_theme());
        }

        let autostart = p.get_autostart();
        // Off this page the lists may be of another day, see `show_all_settings`.
        if p.get_page() == ui::SettingsPage::Devices {
            pick_device(&p.get_mics(), p.get_mic(), &mut s.mic);
            pick_device(&p.get_outputs(), p.get_output(), &mut s.monitor);
        }
        // Start at login is read from the disk only in its own section: in the others the value of
        // the switch is not the real one yet.
        if ui_page(&self.ui) == Some(ui::SettingsPage::App)
            && autostart != autostart::is_enabled()
            && let Err(e) = autostart::set(autostart)
        {
            self.toast_error(|tr| match &e {
                autostart::Error::Translocated => tr.invoke_autostart_translocated(),
                autostart::Error::Io(e) => tr.invoke_save_failed(e.to_string().into()),
            });
            // Else the switch would lie, and the attempt would be repeated with every change.
            if let Some(ui) = &self.ui {
                ui.global::<ui::Prefs>().set_autostart(!autostart);
            }
        }
        self.apply_changes(&old);
    }

    pub fn apply_changes(&mut self, old: &Settings) {
        let s = self.lib.settings.clone();
        if (&s.mic, &s.monitor) != (&old.mic, &old.monitor) {
            self.forget_hidden_banner();
            self.apply_devices();
            // There the sounds go into the very microphone that is chosen.
            if cfg!(windows) && s.mic != old.mic {
                self.recheck_driver();
            }
        } else {
            self.apply_mix();
        }
        if (s.normalize, s.target_lufs) != (old.normalize, old.target_lufs) {
            self.retune_playing();
        }
        if s.hotkeys_on != old.hotkeys_on {
            self.apply_hotkeys(true);
        }
        if s.updates != old.updates {
            self.follow_updates();
        }
        if wants_betas(&s) != wants_betas(old) {
            self.follow_betas();
        }
        if s.language != old.language {
            self.apply_language();
            // The lists are made of translated text, so they have to be made again.
            self.show_languages();
            self.show_devices();
            self.show_groups();
            self.show_hotkeys();
        }
        self.show_duck();
        self.show_look();
    }

    fn level_picked(&mut self) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        // The fourth option is "own": the number stays as it was, and a slider appears.
        if let Some(level) = LEVELS.get(p.get_level_preset().max(0) as usize) {
            p.set_target_lufs(*level);
        }
        self.prefs_edited();
        self.save_settings();
    }

    fn duck_picked(&mut self) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        if let Some([depth, attack, hold, release]) = DUCKS.get(p.get_duck_preset().max(0) as usize) {
            p.set_duck_depth_db(*depth);
            p.set_duck_attack_ms(*attack);
            p.set_duck_hold_ms(*hold);
            p.set_duck_release_ms(*release);
        }
        self.prefs_edited();
        self.save_settings();
    }

    // ---- "Match my voice" ----

    fn start_calibration(&mut self) {
        self.calibration = Some(Calibration { since: Instant::now(), finishing: false });
        self.engine.calibrate(true);
        if let Some(ui) = &self.ui {
            let p = ui.global::<ui::Prefs>();
            p.set_calibrating(true);
            p.set_calibrated(false);
            p.set_calibrated_part(0.0);
        }
        self.wake_live();
    }

    fn stop_calibration(&mut self) {
        if self.calibration.take().is_some() {
            self.engine.calibrate(false);
            if let Some(ui) = &self.ui {
                ui.global::<ui::Prefs>().set_calibrating(false);
            }
        }
    }

    pub fn calibrate_tick(&mut self, s: &Snapshot) {
        let (Some(c), Some(ui)) = (&mut self.calibration, &self.ui) else { return };
        let p = ui.global::<ui::Prefs>();
        let elapsed = c.since.elapsed();
        if !c.finishing {
            p.set_calibrated_part((elapsed.as_secs_f32() / CALIBRATION.as_secs_f32()).min(1.0));
            if elapsed >= CALIBRATION {
                c.finishing = true;
                self.engine.calibrate(false);
            }
            return;
        }
        // The number comes after one or two callbacks; a second is more than enough.
        let Some(voice) = s.voice_lufs else {
            if elapsed > CALIBRATION + Duration::from_secs(1) {
                self.calibration = None;
                p.set_calibrating(false);
                self.toast_error(|tr| tr.invoke_voice_not_heard());
            }
            return;
        };
        self.calibration = None;
        p.set_calibrating(false);
        if voice < -50.0 {
            self.toast_error(|tr| tr.invoke_voice_not_heard());
            return;
        }
        p.set_voice_lufs(voice);
        p.set_calibrated(true);
        p.set_target_lufs(voice.clamp(-30.0, -10.0).round());
        p.set_level_preset(level_preset(p.get_target_lufs()));
        self.prefs_edited();
        self.save_settings();
    }
}

fn devices_to_show(found: &[DeviceInfo], chosen: &Device) -> Vec<Device> {
    let mut rows = vec![Device::Default];
    rows.extend(found.iter().map(|d| Device::Id { id: d.id.clone(), name: d.name.clone() }));
    // The one chosen is unplugged: it stays in the list, and so stays chosen.
    if row_of(&rows, chosen).is_none() && *chosen != Device::Off {
        rows.push(chosen.clone());
    }
    rows.push(Device::Off);
    rows
}

/// The name of a device may have changed since it was chosen, its id is the same.
fn row_of(rows: &[Device], device: &Device) -> Option<usize> {
    rows.iter().position(|row| match (row, device) {
        (Device::Id { id, .. }, Device::Id { id: other, .. }) => id == other,
        _ => row == device,
    })
}

/// Whatever was edited, all is read again. The device changes only when somebody has picked
/// another row, and then to the one that stood there.
fn pick_device(shown: &ModelRc<SharedString>, row: i32, device: &mut Device) {
    let Some(rows) = shown.as_any().downcast_ref::<DeviceRows>() else { return };
    let picked = usize::try_from(row).ok().and_then(|row| rows.devices.get(row));
    if let Some(picked) = picked
        && row_of(&rows.devices, device) != Some(row as usize)
    {
        *device = picked.clone();
    }
}

fn ui_page(ui: &Option<ui::AppWindow>) -> Option<ui::SettingsPage> {
    ui.as_ref().map(|ui| ui.global::<ui::Prefs>()).filter(|p| p.get_open()).map(|p| p.get_page())
}

fn level_preset(target: f32) -> i32 {
    LEVELS.iter().position(|l| (l - target).abs() < 0.05).unwrap_or(LEVELS.len()) as i32
}

fn duck_preset(s: &Settings) -> i32 {
    let own = [s.duck_depth_db, s.duck_attack_ms, s.duck_hold_ms, s.duck_release_ms];
    let same = |preset: &[f32; 4]| preset.iter().zip(own).all(|(a, b)| (a - b).abs() < 0.5);
    DUCKS.iter().position(same).map_or(-1, |i| i as i32)
}

fn theme_to_ui(theme: Theme) -> ui::ThemeMode {
    match theme {
        Theme::System => ui::ThemeMode::System,
        Theme::Dark => ui::ThemeMode::Dark,
        Theme::Light => ui::ThemeMode::Light,
        Theme::Color => ui::ThemeMode::Color,
    }
}

fn theme_from_ui(theme: ui::ThemeMode) -> Theme {
    match theme {
        ui::ThemeMode::System => Theme::System,
        ui::ThemeMode::Dark => Theme::Dark,
        ui::ThemeMode::Light => Theme::Light,
        ui::ThemeMode::Color => Theme::Color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_middle_presets() {
        let mut s = Settings::default();
        assert_eq!((level_preset(s.target_lufs), duck_preset(&s)), (1, 1));
        s.duck_depth_db = 13.0;
        assert_eq!((level_preset(-17.0), duck_preset(&s)), (3, -1));
    }

    fn device(id: &str) -> Device {
        Device::Id { id: id.into(), name: id.to_uppercase() }
    }

    fn found(ids: &[&str]) -> Vec<DeviceInfo> {
        let info = |id: &&str| DeviceInfo { id: id.to_string(), name: id.to_uppercase(), is_default: false };
        ids.iter().map(info).collect()
    }

    #[test]
    fn the_chosen_device_is_always_in_the_list() {
        let rows = |ids: &[&str], chosen: &Device| devices_to_show(&found(ids), chosen);
        assert_eq!(rows(&[], &Device::Default), [Device::Default, Device::Off]);
        assert_eq!(rows(&["a"], &Device::Off), [Device::Default, device("a"), Device::Off]);
        let gone = rows(&["a"], &device("b"));
        assert_eq!(gone, [Device::Default, device("a"), device("b"), Device::Off]);
        assert_eq!(row_of(&gone, &device("b")), Some(2));
        let renamed = Device::Id { id: "a".into(), name: "before".into() };
        assert_eq!(row_of(&rows(&["a"], &renamed), &renamed), Some(1));
    }

    #[test]
    fn a_device_changes_only_with_its_row() {
        let shown = |ids: &[&str], chosen: &Device| {
            let devices = devices_to_show(&found(ids), chosen);
            ModelRc::new(DeviceRows { names: vec![SharedString::default(); devices.len()], devices })
        };
        let mut mic = device("b");
        let list = shown(&["a", "b", "c"], &mic);
        // A slider was moved: the row is the one of the device, whatever the system has by now.
        pick_device(&list, 2, &mut mic);
        assert_eq!(mic, device("b"));
        pick_device(&list, 3, &mut mic);
        assert_eq!(mic, device("c"));
        pick_device(&list, 4, &mut mic);
        assert_eq!(mic, Device::Off);
        pick_device(&list, 0, &mut mic);
        assert_eq!(mic, Device::Default);
        // The one chosen is unplugged and the page is open: it stays.
        let mut mic = device("b");
        let list = shown(&["a"], &mic);
        pick_device(&list, 2, &mut mic);
        assert_eq!(mic, device("b"));
        // The page was never opened, and its rows are not ours.
        pick_device(&ModelRc::default(), 0, &mut mic);
        assert_eq!(mic, device("b"));
    }

    #[test]
    fn betas_are_written_down_only_when_chosen() {
        let home = crate::editor::tests::Home::new();
        let mut a = crate::editor::tests::app(&home);
        let window = a.ui.as_ref().unwrap().clone_strong();
        let prefs = window.global::<ui::Prefs>();
        a.show_prefs();
        let by_version = prefs.get_betas();
        prefs.set_close_to_tray(false);
        a.prefs_edited();
        assert_eq!(a.lib.settings.betas, None, "another setting leaves it to the version");
        prefs.set_betas(!by_version);
        a.prefs_edited();
        assert_eq!(a.lib.settings.betas, Some(!by_version));
        assert_eq!(a.update.newer(), None);
    }

    #[test]
    fn the_list_follows_the_system_and_the_choice_stays() {
        let home = crate::editor::tests::Home::new();
        let mut a = crate::editor::tests::app(&home);
        a.lib.settings.mic = device("b");
        a.lib.settings.monitor = Device::Off;
        let system = |inputs: &[&str]| Devices { inputs: found(inputs), outputs: Vec::new() };
        let window = a.ui.as_ref().unwrap().clone_strong();
        let prefs = window.global::<ui::Prefs>();
        prefs.set_page(ui::SettingsPage::Devices);
        a.fill_devices(&system(&["b"]));
        assert_eq!((prefs.get_mic(), prefs.get_mics().row_count()), (1, 3));
        // The same again is not painted again.
        let shown = prefs.get_mics();
        a.fill_devices(&system(&["b"]));
        assert_eq!(prefs.get_mics(), shown);

        a.fill_devices(&system(&["a", "b"]));
        assert_eq!((prefs.get_mic(), prefs.get_mics().row_count()), (2, 4));
        prefs.set_mic_gain_db(3.0);
        a.prefs_edited();
        let s = &a.lib.settings;
        assert_eq!((&s.mic, &s.monitor, s.mic_gain_db), (&device("b"), &Device::Off, 3.0));
    }
}

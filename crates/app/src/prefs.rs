//! Экран настроек. Правило одно: поле меняется, `edited` применяет, `committed`
//! пишет на диск.

use std::time::{Duration, Instant};

use kvak_engine::{DeviceInfo, Engine, Snapshot};
use kvak_library::model::{Device, Settings, Theme};
use kvak_platform::{autostart, system};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::{App, mode_from_ui, mode_to_ui};
use crate::lang::LANGUAGES;
use crate::{ui, with};

const LEVELS: [f32; 3] = [-23.0, -18.0, -14.0];
/// Глубина, спад, удержание, возврат.
const DUCKS: [[f32; 4]; 3] =
    [[6.0, 150.0, 500.0, 800.0], [12.0, 80.0, 350.0, 500.0], [24.0, 40.0, 300.0, 350.0]];
const CALIBRATION: Duration = Duration::from_secs(5);

pub struct Calibration {
    since: Instant,
    /// Микрофон уже выключили, ждём число от движка.
    finishing: bool,
}

impl App {
    pub fn bind_prefs(&self, window: &ui::AppWindow) {
        let p = window.global::<ui::Prefs>();
        p.on_edited(|| with(|a| a.prefs_edited()));
        p.on_committed(|| with(|a| a.save_settings()));
        p.on_page_shown(|| with(|a| a.prefs_page_shown()));
        p.on_driver_install(|| with(|a| a.install_driver()));
        p.on_driver_remove(|| with(|a| a.remove_driver()));
        p.on_level_preset_picked(|| with(|a| a.level_picked()));
        p.on_duck_preset_picked(|| with(|a| a.duck_picked()));
        p.on_calibrate(|on| with(move |a| if on { a.start_calibration() } else { a.stop_calibration() }));
        p.on_open_data_dir(|| {
            with(|a| {
                let result = system::reveal(a.lib.dir());
                a.report(result);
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

    /// Микшер одинаков в главном окне и в мини-панели; `of` говорит, чьи
    /// ползунки сейчас двигают.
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
        self.show_volumes();
        self.show_duck();
    }

    pub fn open_prefs(&mut self, page: ui::SettingsPage) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        p.set_page(page);
        p.set_open(true);
        self.prefs_page_shown();
    }

    /// Раздел открыт, сменён или закрыт.
    fn prefs_page_shown(&mut self) {
        let page = ui_page(&self.ui);
        // Микрофон держим открытым, только пока на него смотрят.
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
            }
            None if self.hear_mix => {
                // Прослушивание микса забывают выключить, а потом слышат себя.
                self.hear_mix = false;
                p.set_hear_mix(false);
                self.apply_mix();
            }
            _ => {}
        }
        self.wake_live();
    }

    pub fn show_prefs(&mut self) {
        let Some(ui) = &self.ui else { return };
        let s = &self.lib.settings;
        self.show_mixer();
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
        p.set_data_dir(self.lib.dir().display().to_string().into());
        p.set_version(env!("CARGO_PKG_VERSION").into());
        self.show_languages();
        self.show_look();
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

    /// Тема, плотность, движение: то, что видно сразу.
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
        let Some(ui) = &self.ui else { return };
        let (p, tr) = (ui.global::<ui::Prefs>(), ui.global::<ui::Tr>());
        let devices = Engine::devices();
        let fill = |list: &[DeviceInfo], chosen: &Device| {
            let default = list.iter().find(|d| d.is_default).map(|d| d.name.as_str()).unwrap_or("–");
            let mut names = vec![tr.invoke_system_device(default.into())];
            names.extend(list.iter().map(|d| SharedString::from(d.name.as_str())));
            let index = match chosen {
                Device::Default => 0,
                Device::Off => names.len(),
                Device::Id { id, name } => match list.iter().position(|d| d.id == *id) {
                    Some(i) => i + 1,
                    None => {
                        names.push(tr.invoke_device_missing(name.as_str().into()));
                        names.len() - 1
                    }
                },
            };
            names.push(tr.invoke_device_off());
            (ModelRc::new(VecModel::from(names)), index as i32)
        };
        let (mics, mic) = fill(&devices.inputs, &self.lib.settings.mic);
        let (outputs, output) = fill(&devices.outputs, &self.lib.settings.monitor);
        p.set_mics(mics);
        p.set_mic(mic);
        p.set_outputs(outputs);
        p.set_output(output);
    }

    // ---- Изменения ----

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
        let (mic, output) = (p.get_mic(), p.get_output());
        if p.get_page() == ui::SettingsPage::Devices {
            self.pick_devices(mic, output);
        }
        // Автозапуск читается с диска только в своём разделе: в остальных значение
        // переключателя ещё не настоящее.
        if ui_page(&self.ui) == Some(ui::SettingsPage::App)
            && autostart != autostart::is_enabled()
            && let Err(e) = autostart::set(autostart)
        {
            self.toast_error(|tr| match &e {
                autostart::Error::Translocated => tr.invoke_autostart_translocated(),
                autostart::Error::Io(e) => tr.invoke_save_failed(e.to_string().into()),
            });
            // Иначе переключатель врал бы, а попытка повторялась с каждой правкой.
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
        } else {
            self.apply_mix();
        }
        if (s.normalize, s.target_lufs) != (old.normalize, old.target_lufs) {
            self.retune_playing();
        }
        if s.hotkeys_on != old.hotkeys_on {
            self.apply_hotkeys(true);
        }
        if s.language != old.language {
            self.apply_language();
            // Списки собраны из переведённых строк, их надо собрать заново.
            self.show_languages();
            self.show_devices();
            self.show_groups();
            self.show_hotkeys();
        }
        self.show_duck();
        self.show_look();
    }

    fn pick_devices(&mut self, mic: i32, output: i32) {
        let devices = Engine::devices();
        let pick = |list: &[DeviceInfo], index: i32, old: &Device| {
            let index = index.max(0) as usize;
            // Между последним устройством и «Выключено» может стоять отключённое.
            let missing = matches!(old, Device::Id { id, .. } if !list.iter().any(|d| d.id == *id)) as usize;
            match index {
                0 => Device::Default,
                i if i <= list.len() => {
                    Device::Id { id: list[i - 1].id.clone(), name: list[i - 1].name.clone() }
                }
                i if i < list.len() + 1 + missing => old.clone(),
                _ => Device::Off,
            }
        };
        self.lib.settings.mic = pick(&devices.inputs, mic, &self.lib.settings.mic);
        self.lib.settings.monitor = pick(&devices.outputs, output, &self.lib.settings.monitor);
    }

    fn level_picked(&mut self) {
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        // Четвёртый вариант «свой»: число остаётся прежним, появляется ползунок.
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

    // ---- «Подстроить под мой голос» ----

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
        // Число появляется через один-два колбэка; секунды хватит с запасом.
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
}

//! Первая настройка: одна страница, где строки сами получают отметки.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kvak_dsp::RATE;
use kvak_engine::{PlayMode, Press, Route, Snapshot, Voice};
use kvak_library::Prepared;
use kvak_library::model::Sound;
use kvak_platform::virtual_mic::{self, Listeners};
use slint::ComponentHandle;

use crate::app::App;
use crate::{post, ui, with};

/// Проверка наушников играет под своим номером: в библиотеке такого не бывает.
const TEST: u32 = u32::MAX - 1;
/// Громче этого в комнате говорит уже человек, а не вентилятор.
const VOICE_DB: f32 = -42.0;
const EVERY: Duration = Duration::from_secs(1);

/// Звуки для начала. Свои: их считает scripts/sounds.py.
const STARTER: [(&str, &[u8]); 6] = [
    ("kvak", include_bytes!("../../../assets/starter/kvak.opus")),
    ("airhorn", include_bytes!("../../../assets/starter/airhorn.opus")),
    ("drums", include_bytes!("../../../assets/starter/drums.opus")),
    ("wrong", include_bytes!("../../../assets/starter/wrong.opus")),
    ("right", include_bytes!("../../../assets/starter/right.opus")),
    ("trombone", include_bytes!("../../../assets/starter/trombone.opus")),
];

#[derive(Default)]
pub struct Setup {
    /// Сколько кадров подряд слышен голос: один щелчок мыши отметки не стоит.
    loud: u32,
    checked: Option<Instant>,
    checking: bool,
    test: Option<Prepared>,
}

impl App {
    pub fn bind_setup(&self, window: &ui::AppWindow) {
        let setup = window.global::<ui::Setup>();
        setup.on_test_output(|| with(|a| a.test_output()));
        setup.on_opened(|| with(|a| a.open_setup()));
        setup.on_finish(|| with(|a| a.finish_setup()));
    }

    pub fn open_setup(&mut self) {
        if self.ui.is_none() {
            return;
        }
        self.show_setup();
        self.setup = Setup::default();
        self.engine.probe(true);
        self.wake_live();
    }

    /// The page as it begins. The microphone for it is opened by `open_setup`.
    pub fn show_setup(&self) {
        let Some(ui) = &self.ui else { return };
        let setup = ui.global::<ui::Setup>();
        setup.set_kind(if cfg!(target_os = "macos") {
            ui::MicSetup::Driver
        } else if cfg!(windows) {
            ui::MicSetup::Download
        } else {
            ui::MicSetup::Builtin
        });
        setup.set_voice_heard(false);
        setup.set_output_tested(false);
        setup.set_heard(false);
        setup.set_starter_available(self.lib.sounds().is_empty());
        // Выбор устройств здесь тот же, что в настройках, и читается так же.
        ui.global::<ui::Prefs>().set_page(ui::SettingsPage::Devices);
        setup.set_open(true);
        self.show_devices();
    }

    fn finish_setup(&mut self) {
        let Some(ui) = &self.ui else { return };
        let setup = ui.global::<ui::Setup>();
        let starter = setup.get_starter_available() && setup.get_starter_sounds();
        let heard = setup.get_heard();
        setup.set_open(false);
        if heard {
            // Выбрать микрофон в Discord уже получилось, напоминать не о чем.
            self.lib.settings.seen_discord_hint = true;
            self.discord_explained();
        }
        self.engine.probe(false);
        self.engine.stop(TEST);
        if let Some(test) = self.setup.test.take() {
            test.discard();
        }
        self.lib.settings.setup_done = true;
        self.save_settings();
        if starter {
            self.add_starter_sounds();
        }
    }

    /// Вызывается с каждым кадром индикаторов.
    pub fn setup_tick(&mut self, s: &Snapshot) {
        let Some(ui) = &self.ui else { return };
        let setup = ui.global::<ui::Setup>();
        if !setup.get_open() {
            return;
        }
        self.setup.loud = if s.mic_db > VOICE_DB { self.setup.loud + 1 } else { 0 };
        if self.setup.loud >= 6 {
            setup.set_voice_heard(true);
        }
        let testing = s.voices.iter().any(|v| v.id == TEST);
        if setup.get_testing() && !testing {
            setup.set_output_tested(true);
        }
        setup.set_testing(testing);
        if !self.setup.checking && self.setup.checked.is_none_or(|at| at.elapsed() > EVERY) {
            self.setup.checking = true;
            std::thread::spawn(|| {
                let found = virtual_mic::listeners();
                post(move |a| a.listeners_found(&found));
            });
            // VB-CABLE ставят в другом окне: замечаем его, не дожидаясь фокуса.
            self.recheck_driver();
        }
    }

    fn listeners_found(&mut self, found: &Listeners) {
        self.setup.checking = false;
        self.setup.checked = Some(Instant::now());
        let Some(ui) = &self.ui else { return };
        let setup = ui.global::<ui::Setup>();
        setup.set_heard(found.count > 0);
        setup.set_listener(found.names.join(", ").into());
    }

    // ---- Проверка наушников ----

    fn test_output(&mut self) {
        if let Some(test) = &self.setup.test {
            let voice = test_voice(test);
            self.engine.trigger(voice, Press::Down);
            self.wake_live();
            return;
        }
        let tmp = self.lib.tmp_dir();
        std::thread::spawn(move || {
            let result = unpack(STARTER[0], &tmp);
            post(move |a| match result {
                Ok(prepared) => {
                    a.setup.test = Some(prepared);
                    a.test_output();
                }
                Err(e) => a.report(Err(e)),
            });
        });
    }

    // ---- Звуки для начала ----

    fn add_starter_sounds(&mut self) {
        let tmp = self.lib.tmp_dir();
        std::thread::spawn(move || {
            let list: Vec<_> = STARTER.iter().map(|&s| (s.0, unpack(s, &tmp))).collect();
            post(move |a| {
                for (key, result) in list {
                    let added = result.and_then(|prepared| {
                        let sound = a.starter_sound(key, &prepared);
                        a.lib.add(prepared, sound)
                    });
                    if let Err(e) = added {
                        a.report(Err(e));
                        break;
                    }
                }
                a.library_changed();
            });
        });
    }

    fn starter_sound(&self, key: &str, prepared: &Prepared) -> Sound {
        let mut sound = self.new_sound(prepared);
        if let Some(ui) = &self.ui {
            sound.name = ui.global::<ui::Tr>().invoke_starter_name(key.into()).into();
        }
        sound
    }
}

fn unpack((name, bytes): (&str, &[u8]), tmp: &Path) -> io::Result<Prepared> {
    std::fs::create_dir_all(tmp)?;
    let file: PathBuf = tmp.join(format!("{name}.opus"));
    std::fs::write(&file, bytes)?;
    let result = kvak_library::prepare(&file, tmp, &mut |_| true);
    let _ = std::fs::remove_file(&file);
    result.map_err(io::Error::other)
}

fn test_voice(test: &Prepared) -> Voice {
    Voice {
        id: TEST,
        path: test.wav.clone(),
        start: 0,
        end: test.frames,
        fade_in: 0,
        fade_out: RATE / 100,
        gain_db: 0.0,
        mode: PlayMode::Restart,
        looped: false,
        solo: false,
        route: Route::OnlyMe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_sounds_unpack() {
        let tmp = std::env::temp_dir().join(format!("kvak-starter-{}", std::process::id()));
        for sound in STARTER {
            let prepared = unpack(sound, &tmp).unwrap_or_else(|e| panic!("{}: {e}", sound.0));
            assert!(prepared.frames > RATE as u64 / 4, "{}", sound.0);
            prepared.discard();
        }
        assert_eq!(std::fs::read_dir(&tmp).map_or(0, |d| d.count()), 0);
        let _ = std::fs::remove_dir(&tmp);
    }
}

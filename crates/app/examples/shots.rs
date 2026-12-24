//! Снимки всех экранов без окна: `cargo run --example shots -- <папка> [часть имени]`.
//! Время и ввод управляются отсюда, поэтому снимки повторяются точь-в-точь.

mod common;
#[path = "common/stage.rs"]
mod stage;

use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, ModelRc, VecModel};
use stage::Stage;
use std::cell::RefCell;
use std::path::PathBuf;

slint::include_modules!();

thread_local!(static OUT: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) });

fn png(name: &str) -> PathBuf {
    OUT.with(|out| out.borrow().join(format!("{name}.png")))
}

const NORMAL: (u32, u32) = (900, 600);
const SMALL: (u32, u32) = (640, 420);
const LARGE: (u32, u32) = (1400, 900);

fn full(size: (u32, u32)) -> Stage {
    let stage = Stage::new(size, common::pads());
    stage.play(2, 0.62, |_| {});
    stage.play(13, 0.2, |_| {});
    stage
}

fn long_names() -> Vec<Pad> {
    let mut list = common::pads();
    let names = [
        "Очень длинное название звука, которое никак не помещается в две строки плитки",
        "Сверхдлинноесловобезпробеловкотороенепереносится",
        "final_v2_REALLY_final (3) — копия.mp3",
        "Рассказчик: «А в это время на другом конце города…»",
        "Высокопревосходительство",
        "ОЙ",
    ];
    for (pad, name) in list.iter_mut().zip(names) {
        pad.name = name.into();
        pad.hotkey = "Ctrl+Shift+Alt+K".into();
        pad.seconds = 3723.0;
        pad.favorite = true;
        pad.looped = true;
    }
    list
}

type Scene = (&'static str, fn(&str));

const SCENES: &[Scene] = &[
    ("main-empty", |name| Stage::new(NORMAL, vec![]).save(&png(name))),
    ("main-tiles", |name| full(NORMAL).save(&png(name))),
    ("main-tiles-light", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Theme>().set_mode(ThemeMode::Light);
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("main-tiles-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        full(NORMAL).save(&png(name));
    }),
    ("main-small", |name| full(SMALL).save(&png(name))),
    ("main-large", |name| full(LARGE).save(&png(name))),
    ("main-compact", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Pads>().set_compact(true);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("main-long", |name| Stage::new(NORMAL, long_names()).save(&png(name))),
    ("main-long-small", |name| Stage::new(SMALL, long_names()).save(&png(name))),
    ("main-states", |name| {
        let stage = full(NORMAL);
        stage.play(4, 0.4, |pad| pad.paused = true);
        stage.play(5, 0.7, |pad| pad.preview = true);
        stage.press(480.0, 170.0, PointerEventButton::Left);
        stage.save(&png(name));
    }),
    ("main-hover", |name| {
        let stage = full(NORMAL);
        stage.hover(300.0, 240.0);
        stage.save(&png(name));
    }),
    ("main-focus", |name| {
        let stage = full(NORMAL);
        stage.key(Key::DownArrow);
        stage.key(Key::RightArrow);
        stage.key(Key::DownArrow);
        stage.save(&png(name));
    }),
    ("list", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Pads>().set_as_list(true);
        stage.hover(300.0, 240.0);
        stage.save(&png(name));
    }),
    ("list-small", |name| {
        let stage = Stage::new(SMALL, long_names());
        stage.ui.global::<Pads>().set_as_list(true);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("search", |name| {
        let stage = full(NORMAL);
        let all = common::pads();
        let weak = stage.ui.as_weak();
        stage.ui.global::<Pads>().on_search(move || {
            let ui = weak.unwrap();
            let pads = ui.global::<Pads>();
            let query = pads.get_query().to_lowercase();
            let found: Vec<Pad> = all.iter().filter(|p| p.name.to_lowercase().contains(&query)).cloned().collect();
            pads.set_items(ModelRc::new(VecModel::from(found)));
        });
        // Печать в пустом окне должна сама попасть в поиск.
        for letter in ["з", "в", "о"] {
            stage.key(letter);
        }
        stage.save(&png(name));
    }),
    ("search-none", |name| {
        let stage = Stage::new(NORMAL, vec![]);
        stage.ui.global::<Pads>().set_total(24);
        for letter in ["ъ", "ъ"] {
            stage.key(letter);
        }
        stage.save(&png(name));
    }),
    ("banner-install", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Banner>().set_kind(BannerKind::InstallMic);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("banner-discord", |name| {
        let stage = full(SMALL);
        let banner = stage.ui.global::<Banner>();
        banner.set_kind(BannerKind::PickInDiscord);
        banner.set_detail("Kvak Microphone".into());
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("banner-denied", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Banner>().set_kind(BannerKind::MicDenied);
        stage.ui.global::<Mixer>().set_mic_link(LinkState::Denied);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("banner-error", |name| banner_error(name, NORMAL)),
    ("banner-error-small", |name| banner_error(name, SMALL)),
    ("drop", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Pads>().set_files_over(true);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("menu", |name| {
        let stage = full(NORMAL);
        stage.press(300.0, 100.0, PointerEventButton::Right);
        stage.release(300.0, 100.0, PointerEventButton::Right);
        stage.hover(360.0, 200.0);
        stage.wait(800);
        stage.save(&png(name));
    }),
    ("menu-group", |name| {
        let stage = full(NORMAL);
        stage.press(415.0, 27.0, PointerEventButton::Right);
        stage.release(415.0, 27.0, PointerEventButton::Right);
        stage.save(&png(name));
    }),
    ("group-new", |name| {
        let stage = full(NORMAL);
        stage.click(563.0, 27.0);
        stage.key("С");
        stage.save(&png(name));
    }),
    ("tooltip", |name| {
        let stage = full(NORMAL);
        stage.hover(872.0, 26.0);
        stage.wait(900);
        stage.save(&png(name));
    }),
    ("toast", |name| {
        let stage = full(NORMAL);
        let tr = stage.ui.global::<Tr>();
        stage.ui.global::<Toasts>().set_items(ModelRc::new(VecModel::from(vec![Toast {
            id: 1,
            text: tr.invoke_sound_removed("Барабанная дробь".into()),
            action: tr.invoke_undo(),
            error: false,
        }])));
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("toast-error", |name| {
        let stage = full(SMALL);
        let tr = stage.ui.global::<Tr>();
        stage.ui.global::<Toasts>().set_items(ModelRc::new(VecModel::from(vec![
            Toast {
                id: 1,
                text: tr.invoke_sound_removed("Барабанная дробь".into()),
                action: tr.invoke_undo(),
                error: false,
            },
            Toast {
                id: 2,
                text: tr.invoke_not_audio("Отчёт за третий квартал, исправленный и дополненный.xlsx".into()),
                action: "".into(),
                error: true,
            },
        ])));
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("editor-preparing", |name| {
        let stage = full(NORMAL);
        let editor = stage.editor();
        editor.set_stage(EditorStage::Preparing);
        editor.set_prepared(0.42);
        editor.set_measured(false);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-failed", |name| {
        let stage = full(NORMAL);
        let editor = stage.editor();
        editor.set_stage(EditorStage::Failed);
        editor.set_error("В файле нет звука".into());
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-ready", |name| {
        let stage = full(NORMAL);
        stage.editor();
        stage.save(&png(name));
    }),
    ("editor-light", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Theme>().set_mode(ThemeMode::Light);
        let editor = stage.editor();
        editor.set_silence(Silence::Removed);
        editor.set_silence_seconds(1.2);
        editor.set_playing(true);
        editor.set_position(0.37);
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("editor-queue", |name| {
        let stage = full(NORMAL);
        let editor = stage.editor();
        editor.set_queue_index(2);
        editor.set_queue_total(7);
        editor.set_silence(Silence::Removed);
        editor.set_silence_seconds(1.2);
        editor.set_playing(true);
        editor.set_position(0.37);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-queue-small", |name| {
        let stage = full(SMALL);
        let editor = stage.editor();
        editor.set_queue_index(2);
        editor.set_queue_total(7);
        editor.set_silence(Silence::Removed);
        editor.set_silence_seconds(1.2);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-small-scrolled", |name| {
        let stage = full(SMALL);
        stage.editor();
        stage.send(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(320.0, 320.0),
            delta_x: 0.0,
            delta_y: -800.0,
        });
        stage.wait(600);
        stage.save(&png(name));
    }),
    ("editor-mode-overlap", |name| mode(name, PlayMode::Overlap)),
    ("editor-mode-toggle", |name| mode(name, PlayMode::Toggle)),
    ("editor-mode-pause", |name| mode(name, PlayMode::Pause)),
    ("editor-mode-hold", |name| mode(name, PlayMode::Hold)),
    ("editor-dropdown", |name| {
        let stage = full(NORMAL);
        stage.editor();
        stage.click(260.0, 346.0);
        stage.save(&png(name));
    }),
    ("editor-hotkey", |name| {
        let stage = full(NORMAL);
        let weak = stage.ui.as_weak();
        stage.ui.global::<Hotkeys>().on_capture(move |target| {
            weak.unwrap().global::<Hotkeys>().set_capturing(target);
        });
        stage.editor();
        stage.click(260.0, 386.0);
        stage.save(&png(name));
    }),
    ("editor-drag", |name| {
        let stage = full(NORMAL);
        stage.editor();
        stage.press(161.0, 165.0, PointerEventButton::Left);
        stage.hover(240.0, 165.0);
        stage.save(&png(name));
    }),
    ("editor-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        let stage = full(NORMAL);
        stage.editor().set_is_new(false);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("settings-devices", |name| settings(name, SettingsPage::Devices, NORMAL)),
    ("settings-devices-installed", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Prefs>().set_driver(DriverState::Ready);
        stage.settings(SettingsPage::Devices);
        stage.save(&png(name));
    }),
    ("settings-devices-list", |name| {
        let stage = full(NORMAL);
        stage.settings(SettingsPage::Devices);
        stage.click(680.0, 210.0);
        stage.save(&png(name));
    }),
    ("settings-loudness", |name| settings(name, SettingsPage::Loudness, NORMAL)),
    ("settings-loudness-custom", |name| {
        let stage = full(NORMAL);
        let prefs = stage.ui.global::<Prefs>();
        prefs.set_level_preset(3);
        prefs.set_calibrating(true);
        prefs.set_calibrated_part(0.6);
        stage.settings(SettingsPage::Loudness);
        stage.save(&png(name));
    }),
    ("settings-ducking", |name| settings(name, SettingsPage::Ducking, NORMAL)),
    ("settings-ducking-details", |name| {
        let stage = Stage::new(LARGE, common::pads());
        stage.settings(SettingsPage::Ducking);
        stage.click(500.0, 373.0);
        stage.save(&png(name));
    }),
    ("settings-playback", |name| settings(name, SettingsPage::Playback, NORMAL)),
    ("settings-hotkeys", |name| settings(name, SettingsPage::Hotkeys, NORMAL)),
    ("settings-look", |name| settings(name, SettingsPage::Look, NORMAL)),
    ("settings-app", |name| settings(name, SettingsPage::App, NORMAL)),
    ("settings-small", |name| settings(name, SettingsPage::Devices, SMALL)),
    ("settings-small-loudness", |name| settings(name, SettingsPage::Loudness, SMALL)),
    ("settings-small-playback", |name| settings(name, SettingsPage::Playback, SMALL)),
    ("settings-large", |name| settings(name, SettingsPage::Hotkeys, LARGE)),
    ("settings-light", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Theme>().set_mode(ThemeMode::Light);
        stage.settings(SettingsPage::Ducking);
        stage.save(&png(name));
    }),
    ("settings-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        settings(name, SettingsPage::Devices, NORMAL);
    }),
];

/// Самая длинная плашка: список звуков восстановлен, прежний файл отложен.
fn banner_error(name: &str, size: (u32, u32)) {
    let stage = full(size);
    let backup = "/Users/konstantin/Library/Application Support/kvak/library.json.broken-2026-12-24-151302";
    let banner = stage.ui.global::<Banner>();
    banner.set_kind(BannerKind::Error);
    banner.set_detail(stage.ui.global::<Tr>().invoke_library_broken(23, backup.into()));
    stage.wait(100);
    stage.save(&png(name));
}

fn mode(name: &str, mode: PlayMode) {
    let stage = full(NORMAL);
    stage.editor().set_mode(mode);
    stage.wait(300);
    stage.save(&png(name));
}

fn settings(name: &str, page: SettingsPage, size: (u32, u32)) {
    let stage = full(size);
    stage.settings(page);
    stage.save(&png(name));
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("первый аргумент: папка для PNG"));
    let filter = args.next().unwrap_or_default();
    std::fs::create_dir_all(&out).unwrap();
    OUT.set(out);
    let _first = stage::start();
    for (name, scene) in SCENES.iter().filter(|(name, _)| name.contains(&filter)) {
        slint::select_bundled_translation("ru").unwrap();
        scene(name);
    }
}

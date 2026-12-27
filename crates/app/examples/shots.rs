// SPDX-License-Identifier: Apache-2.0
//! Pictures of all screens with no window: `cargo run --example shots -- <folder> [part of a name]`.
//! After them: `--scale=1.25`, `--theme=light`, `--language=de`, `--shape=0,4,24,1.3,96,44`,
//! `--hide=search,meter`. A scene that begins with `film`
//! leaves several pictures of one motion, the number is the milliseconds since it began.
//! Time and input are driven from here, so the pictures repeat exactly.

mod common;
#[path = "common/stage.rs"]
mod stage;

use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, ModelRc, VecModel};
use stage::Stage;
use std::cell::RefCell;
use std::path::PathBuf;

slint::include_modules!();

#[path = "../src/news.rs"]
mod news;
mod ui {
    pub use crate::{NewsItem, NewsPart, NewsRelease};
}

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
    // "Stop" lights up.
    stage.wait(150);
    stage
}

/// Windows with the effect in the microphone of the person.
fn inline(ui: &AppWindow) {
    ui.global::<Setup>().set_kind(MicSetup::Inline);
    ui.global::<Mixer>().set_has_voice(false);
    ui.global::<Prefs>().set_driver(DriverState::Ready);
    ui.global::<Prefs>().set_driver_name("Rode NT-USB Mini".into());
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

/// Forty sounds: its own list is enough for twenty four.
fn many() -> Vec<Pad> {
    let mut list = common::pads();
    let more: Vec<Pad> = list.iter().take(16).cloned().map(|pad| Pad { id: pad.id + 100, ..pad }).collect();
    list.extend(more);
    list
}

/// Room for the lights, as macOS gives it with a 52 px row.
const LEAD: f32 = 92.0;

fn mac(size: (u32, u32)) -> Stage {
    let stage = full(size);
    stage.ui.global::<Chrome>().set_lead(LEAD);
    stage.wait(50);
    stage
}

/// The picture at the top of README.md: `shots -- docs/img readme`.
fn readme(name: &str, theme: ThemeMode) {
    const NAMES: [&str; 24] = [
        "Drum roll",
        "Crickets",
        "Sad trombone",
        "Applause",
        "Honk",
        "Whoosh",
        "Airhorn",
        "Bruh",
        "Modem dialing in",
        "Glass breaking",
        "Doorbell",
        "Hungry cat",
        "Creaky door",
        "Elevator music",
        "Laugh track",
        "Dramatic pause",
        "Record scratch",
        "Recording on",
        "Fanfare",
        "Thunder",
        "Whisper",
        "Cork pop",
        "Typewriter",
        "Final chord",
    ];
    slint::select_bundled_translation("en").unwrap();
    let mut list = common::pads();
    for (pad, name) in list.iter_mut().zip(NAMES) {
        pad.name = name.into();
    }
    let stage = Stage::new(NORMAL, list);
    stage.ui.global::<Theme>().set_mode(theme);
    stage.ui.global::<Chrome>().set_lead(LEAD);
    stage.ui.global::<Pads>().set_groups(ModelRc::new(VecModel::from(vec![
        Group { id: 0, name: "Memes".into(), count: 9 },
        Group { id: 1, name: "Games".into(), count: 5 },
    ])));
    stage.play(2, 0.62, |_| {});
    stage.play(13, 0.2, |_| {});
    stage.wait(300);
    stage.save_with_lights(&png(name));
}

/// There is a newer hitpad.
fn update(ui: &AppWindow, stage: UpdateStage, why: &str) {
    let update = ui.global::<Update>();
    update.set_version("0.2.0".into());
    update.set_stage(stage);
    update.set_by_itself(stage == UpdateStage::Ready);
    update.set_why(why.into());
}

/// The first setup before one press of "Install".
fn setup(stage: &Stage, change: impl FnOnce(&Setup, &Prefs)) {
    let (setup, prefs) = (stage.ui.global::<Setup>(), stage.ui.global::<Prefs>());
    setup.set_kind(MicSetup::Driver);
    change(&setup, &prefs);
    setup.set_open(true);
    stage.wait(300);
}

fn click_now(stage: &Stage, x: f32, y: f32) {
    let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
    stage.send(WindowEvent::PointerMoved { position });
    stage.send(WindowEvent::PointerPressed { position, button });
    stage.send(WindowEvent::PointerReleased { position, button });
}

/// The first setup with names of devices that do not fit into the fields.
fn long_devices() -> Stage {
    let stage = full(NORMAL);
    setup(&stage, |_, prefs| {
        prefs.set_mics(common::strings(&[
            "Как в системе (Микрофон (Conference Room Podcast Microphone))",
            "Микрофон (Conference Room Podcast Microphone)",
            "Выключено",
        ]));
        prefs.set_outputs(common::strings(&[
            "Как в системе (Наушники (Wireless Buds Pro))",
            "Наушники (Wireless Buds Pro)",
            "Динамики (High Definition Audio)",
            "Выключено",
        ]));
    });
    stage
}

type Scene = (&'static str, fn(&str));

const SCENES: &[Scene] = &[
    ("film-group", |name| film(name, &full(NORMAL), |stage| click_now(stage, 260.0, 30.0))),
    ("film-stop", |name| {
        film(name, &full(NORMAL), |stage| {
            let mut pad = stage.data.pads.row_data(2).unwrap();
            pad.playing = false;
            stage.data.pads.set_row_data(2, pad);
            stage.data.progress.set_row_data(2, 0.0);
        });
    }),
    ("film-refused", |name| {
        film(name, &Stage::new(NORMAL, common::pads()), |stage| click_now(stage, 850.0, 564.0));
    }),
    ("film-list", |name| film(name, &full(NORMAL), |stage| stage.ui.global::<Pads>().set_as_list(true))),
    ("film-volume", |name| {
        let stage = full(NORMAL);
        film(name, &stage, |stage| stage.ui.global::<Mixer>().set_monitor_volume(0.38));
    }),
    ("film-drag", |name| {
        let stage = full(NORMAL);
        film(name, &stage, |stage| {
            let position = LogicalPosition::new(440.0, 564.0);
            stage.send(WindowEvent::PointerMoved { position });
            stage.send(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        });
    }),
    ("film-toast", |name| {
        film(name, &full(NORMAL), |stage| {
            let toast =
                Toast {
                    id: 1, text: "Скопировано".into(), action: "".into(), error: false, leaving: false
                };
            stage.ui.global::<Toasts>().set_items(ModelRc::new(VecModel::from(vec![toast])));
        });
    }),
    ("film-toast-leaves", |name| {
        let stage = full(NORMAL);
        let toast =
            Toast {
                id: 1, text: "Скопировано".into(), action: "".into(), error: false, leaving: false
            };
        let items = std::rc::Rc::new(VecModel::from(vec![toast.clone()]));
        stage.ui.global::<Toasts>().set_items(items.clone().into());
        film(name, &stage, |_| items.set_row_data(0, Toast { leaving: true, ..toast }));
    }),
    ("film-drop", |name| film(name, &full(NORMAL), |stage| stage.ui.global::<Pads>().set_files_over(true))),
    ("film-settings", |name| film(name, &full(NORMAL), |stage| stage.ui.global::<Prefs>().set_open(true))),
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
        stage.wait(300);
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
    // Three chosen with Shift, one of them plays from before.
    ("main-picked", |name| {
        let stage = full(NORMAL);
        stage.play(1, 0.4, |_| {});
        for row in [1, 2, 6] {
            let mut pad = stage.data.pads.row_data(row).unwrap();
            pad.picked = true;
            stage.data.pads.set_row_data(row, pad);
        }
        stage.wait(200);
        stage.save(&png(name));
    }),
    ("main-carry", |name| carried(name, false, (500.0, 185.0))),
    ("main-carry-group", |name| carried(name, false, (330.0, 32.0))),
    ("list-carry", |name| carried(name, true, (300.0, 200.0))),
    ("main-key", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Hotkeys>().set_capturing("sound:1".into());
        stage.hover(520.0, 143.0);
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
        stage.wait(300);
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
            let found: Vec<Pad> =
                all.iter().filter(|p| p.name.to_lowercase().contains(&query)).cloned().collect();
            pads.set_items(ModelRc::new(VecModel::from(found)));
        });
        // Typing into an empty window must land in the search by itself.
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
        banner.set_detail("Hitpad Microphone".into());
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
    ("banner-update", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Banner>().set_kind(BannerKind::Update);
        update(&stage.ui, UpdateStage::Ready, "");
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("banner-update-failed", |name| {
        let stage = full(SMALL);
        stage.ui.global::<Banner>().set_kind(BannerKind::Update);
        let why = stage.ui.global::<Tr>().invoke_update_error(0, "".into());
        update(&stage.ui, UpdateStage::Failed, &why);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("drop", |name| {
        let stage = full(NORMAL);
        let (size, scale) = (stage.ui.window().size(), stage.ui.window().scale_factor());
        stage.ui.global::<Dots>().set_rings(common::dots(size.width, size.height, scale, true));
        stage.ui.global::<Pads>().set_files_over(true);
        stage.wait(200);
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
        stage.press(260.0, 30.0, PointerEventButton::Right);
        stage.release(260.0, 30.0, PointerEventButton::Right);
        stage.save(&png(name));
    }),
    ("group-new", |name| {
        let stage = full(NORMAL);
        stage.click(464.0, 30.0);
        stage.key("С");
        stage.save(&png(name));
    }),
    ("tooltip", |name| {
        let stage = full(NORMAL);
        stage.hover(750.0, 30.0);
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
            leaving: false,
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
                leaving: false,
            },
            Toast {
                id: 2,
                text: tr.invoke_not_audio("Отчёт за третий квартал, исправленный и дополненный.xlsx".into()),
                action: "".into(),
                error: true,
                leaving: false,
            },
        ])));
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("editor-ready", |name| {
        let stage = full(NORMAL);
        stage.editor();
        stage.save(&png(name));
    }),
    ("editor-playing", |name| {
        let stage = full(NORMAL);
        play_edited(&stage.editor(), 0.37);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-queue", |name| {
        let stage = full(NORMAL);
        queue(&stage.editor());
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-queue-small", |name| {
        let stage = full(SMALL);
        queue(&stage.editor());
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("editor-small", |name| {
        let stage = full(SMALL);
        play_edited(&stage.editor(), 0.37);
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
    ("editor-large", |name| {
        let stage = full(LARGE);
        play_edited(&stage.editor(), 0.37);
        stage.wait(100);
        stage.save(&png(name));
    }),
    // A click of 0.3 s, nothing cut, the usual fades are long against it.
    ("editor-short", |name| {
        let stage = full(NORMAL);
        let editor = stage.editor();
        common::show_bars(&stage.ui, common::wave::click(BARS));
        editor.set_total_seconds(0.3);
        editor.set_start(0.0);
        editor.set_end(1.0);
        editor.set_fade_in_ms(5);
        editor.set_fade_out_ms(30);
        stage.wait(300);
        stage.save(&png(name));
    }),
    // Ten minutes with loud parts cut.
    ("editor-long", |name| {
        let stage = full(NORMAL);
        let editor = stage.editor();
        common::show_bars(&stage.ui, common::wave::talk(BARS));
        editor.set_total_seconds(600.0);
        editor.set_start(0.22);
        editor.set_end(0.7);
        editor.set_fade_in_ms(20_000);
        editor.set_fade_out_ms(60_000);
        play_edited(&editor, 0.4);
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("editor-preparing", |name| {
        let stage = full(NORMAL);
        preparing(&stage, 0.42);
        stage.save(&png(name));
    }),
    ("editor-failed", |name| failed(name, NORMAL)),
    ("editor-failed-small", |name| failed(name, SMALL)),
    ("editor-mode-pause", |name| mode(name, PlayMode::Pause)),
    ("editor-mode-hold", |name| mode(name, PlayMode::Hold)),
    ("editor-dropdown", |name| {
        let stage = full(NORMAL);
        stage.editor();
        stage.click(260.0, 340.0);
        stage.save(&png(name));
    }),
    ("editor-hotkey", |name| {
        let stage = full(NORMAL);
        let weak = stage.ui.as_weak();
        stage.ui.global::<Hotkeys>().on_capture(move |target| {
            weak.unwrap().global::<Hotkeys>().set_capturing(target);
        });
        stage.editor();
        stage.click(260.0, 390.0);
        stage.save(&png(name));
    }),
    ("editor-conflict", |name| {
        let stage = full(NORMAL);
        let editor = stage.editor();
        editor.set_hotkey(Hotkey { text: "F9".into(), conflict: "Airhorn".into() });
        editor.set_normalize_available(false);
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("editor-drag-start", |name| drag(name, wave_x(0.14) - 8.0, 60.0, 150.0)),
    ("editor-drag-end", |name| drag(name, wave_x(0.86) + 8.0, -120.0, 150.0)),
    ("editor-drag-rise", |name| drag(name, wave_x(0.14) + 6.0, 90.0, 78.0)),
    ("editor-drag-fall", |name| drag(name, wave_x(0.86) - 0.42 / 4.3 * 822.0 - 6.0, -100.0, 78.0)),
    ("editor-focus", |name| {
        let stage = full(NORMAL);
        stage.editor();
        for _ in 0..3 {
            stage.key(Key::Tab);
        }
        stage.save(&png(name));
    }),
    ("editor-hover", |name| {
        let stage = full(NORMAL);
        stage.editor();
        stage.hover(wave_x(0.5), 100.0);
        stage.save(&png(name));
    }),
    ("editor-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        let stage = full(NORMAL);
        stage.editor().set_is_new(false);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("film-editor-open", |name| {
        film(name, &full(NORMAL), |stage| stage.ui.global::<Editor>().set_open(true))
    }),
    ("film-editor-ready", |name| {
        let stage = full(NORMAL);
        preparing(&stage, 1.0);
        film(name, &stage, |stage| {
            let editor = stage.ui.global::<Editor>();
            common::show_bars(&stage.ui, common::wave::sample(BARS));
            editor.set_start(0.14);
            editor.set_end(0.86);
            editor.set_stage(EditorStage::Ready);
        });
    }),
    ("film-editor-silence", |name| {
        let stage = full(NORMAL);
        stage.editor();
        film(name, &stage, |stage| {
            let editor = stage.ui.global::<Editor>();
            editor.set_start(0.0);
            editor.set_end(1.0);
        });
    }),
    ("film-editor-stop", |name| {
        let stage = full(NORMAL);
        play_edited(&stage.editor(), 0.8);
        film(name, &stage, |stage| {
            let editor = stage.ui.global::<Editor>();
            editor.set_playing(false);
            editor.set_position(-1.0);
        });
    }),
    ("film-editor-mode", |name| {
        let stage = full(NORMAL);
        stage.editor();
        film(name, &stage, |stage| click_now(stage, 800.0, 450.0));
    }),
    ("film-editor-preparing", |name| {
        let stage = full(NORMAL);
        preparing(&stage, 0.42);
        film(name, &stage, |stage| stage.ui.global::<Editor>().set_prepared(0.5));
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
        stage.click(700.0, 166.0);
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
    ("settings-ducking", |name| {
        let stage = full(NORMAL);
        stage.settings(SettingsPage::Ducking);
        stage.speak(6200);
        stage.save(&png(name));
    }),
    ("settings-ducking-off", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Prefs>().set_duck(false);
        stage.settings(SettingsPage::Ducking);
        stage.save(&png(name));
    }),
    ("settings-ducking-details", |name| {
        let stage = Stage::new(LARGE, common::pads());
        stage.settings(SettingsPage::Ducking);
        stage.speak(6200);
        stage.click(500.0, 501.0);
        stage.save(&png(name));
    }),
    ("film-details-open", |name| {
        let stage = Stage::new(LARGE, common::pads());
        stage.settings(SettingsPage::Ducking);
        film(name, &stage, |stage| click_now(stage, 500.0, 501.0));
    }),
    ("film-details-close", |name| {
        let stage = Stage::new(LARGE, common::pads());
        stage.settings(SettingsPage::Ducking);
        stage.click(500.0, 501.0);
        film(name, &stage, |stage| click_now(stage, 500.0, 501.0));
    }),
    ("settings-playback", |name| settings(name, SettingsPage::Playback, NORMAL)),
    ("settings-hotkeys", |name| settings(name, SettingsPage::Hotkeys, NORMAL)),
    ("settings-look", |name| settings(name, SettingsPage::Look, NORMAL)),
    ("settings-look-found", |name| {
        let stage = full(NORMAL);
        found_themes(&stage);
        stage.ui.global::<Prefs>().set_theme_error("dusk.json: line 5: solid is a color like #1A2B3C".into());
        stage.settings(SettingsPage::Look);
        stage.save(&png(name));
    }),
    ("film-settings-page", |name| {
        let stage = full(NORMAL);
        stage.settings(SettingsPage::Devices);
        film(name, &stage, |stage| click_now(stage, 100.0, 284.0));
    }),
    ("film-settings-cards", |name| {
        let stage = full(NORMAL);
        found_themes(&stage);
        stage.settings(SettingsPage::Look);
        film(name, &stage, |stage| click_now(stage, 440.0, 212.0));
    }),
    ("settings-app", |name| settings(name, SettingsPage::App, NORMAL)),
    ("settings-news", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Prefs>().set_news(news::model());
        stage.settings(SettingsPage::News);
        stage.save(&png(name));
    }),
    ("settings-app-update", |name| {
        let stage = full(SMALL);
        update(&stage.ui, UpdateStage::Found, "");
        stage.settings(SettingsPage::App);
        stage.save(&png(name));
    }),
    ("settings-small", |name| settings(name, SettingsPage::Devices, SMALL)),
    ("settings-small-ducking", |name| {
        let stage = full(SMALL);
        stage.settings(SettingsPage::Ducking);
        stage.speak(4000);
        stage.save(&png(name));
    }),
    ("settings-small-look", |name| settings(name, SettingsPage::Look, SMALL)),
    ("settings-small-tooltip", |name| {
        let stage = full(SMALL);
        stage.settings(SettingsPage::Devices);
        stage.hover(36.0, 184.0);
        stage.wait(900);
        stage.save(&png(name));
    }),
    ("settings-small-loudness", |name| settings(name, SettingsPage::Loudness, SMALL)),
    ("settings-small-playback", |name| settings(name, SettingsPage::Playback, SMALL)),
    ("settings-large", |name| settings(name, SettingsPage::Hotkeys, LARGE)),
    ("settings-light", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Theme>().set_mode(ThemeMode::Light);
        stage.settings(SettingsPage::Ducking);
        stage.speak(6200);
        stage.save(&png(name));
    }),
    ("settings-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        settings(name, SettingsPage::Devices, NORMAL);
    }),
    ("readme-dark", |name| readme(name, ThemeMode::Dark)),
    ("readme-light", |name| readme(name, ThemeMode::Light)),
    ("chrome-main", |name| {
        let stage = mac(NORMAL);
        stage.save_with_lights(&png(name));
    }),
    ("chrome-main-small", |name| mac(SMALL).save_with_lights(&png(name))),
    ("chrome-settings", |name| {
        let stage = mac(NORMAL);
        stage.settings(SettingsPage::App);
        stage.save_with_lights(&png(name));
    }),
    ("chrome-settings-small", |name| {
        let stage = mac(SMALL);
        stage.settings(SettingsPage::Hotkeys);
        stage.save_with_lights(&png(name));
    }),
    ("chrome-editor", |name| {
        let stage = mac(NORMAL);
        stage.editor();
        stage.save_with_lights(&png(name));
    }),
    ("chrome-editor-small", |name| {
        let stage = mac(SMALL);
        stage.editor();
        stage.save_with_lights(&png(name));
    }),
    ("chrome-setup", |name| {
        let stage = mac(NORMAL);
        setup(&stage, |_, _| {});
        stage.save_with_lights(&png(name));
    }),
    ("chrome-setup-small", |name| {
        let stage = mac(SMALL);
        setup(&stage, |_, _| {});
        stage.save_with_lights(&png(name));
    }),
    ("tooltip-mini", |name| {
        let stage = full(NORMAL);
        stage.hover(736.0, 26.0);
        stage.wait(900);
        stage.save(&png(name));
    }),
    ("setup-start", |name| {
        let stage = mac(NORMAL);
        setup(&stage, |_, _| {});
        stage.save_with_lights(&png(name));
    }),
    ("setup-done", |name| {
        let stage = full(NORMAL);
        setup(&stage, |setup, prefs| {
            prefs.set_driver(DriverState::Ready);
            setup.set_voice_heard(true);
            setup.set_output_tested(true);
            setup.set_heard(true);
            setup.set_listener("Discord".into());
        });
        stage.save(&png(name));
    }),
    ("setup-light", |name| {
        let stage = mac(NORMAL);
        stage.ui.global::<Theme>().set_mode(ThemeMode::Light);
        setup(&stage, |setup, prefs| {
            prefs.set_driver(DriverState::Installing);
            setup.set_voice_heard(true);
            setup.set_testing(true);
            setup.set_output_tested(true);
        });
        stage.save_with_lights(&png(name));
    }),
    ("setup-small", |name| {
        let stage = mac(SMALL);
        setup(&stage, |_, prefs| {
            prefs.set_driver_error("установщик завершился с ошибкой 1, пароль не введён".into());
        });
        stage.save_with_lights(&png(name));
    }),
    ("setup-small-scrolled", |name| {
        let stage = mac(SMALL);
        setup(&stage, |setup, prefs| {
            prefs.set_mic_link(LinkState::Denied);
            setup.set_heard(true);
        });
        stage.send(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(320.0, 320.0),
            delta_x: 0.0,
            delta_y: -800.0,
        });
        stage.wait(600);
        stage.save_with_lights(&png(name));
    }),
    ("setup-windows-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        let stage = full(NORMAL);
        setup(&stage, |setup, prefs| {
            setup.set_kind(MicSetup::Download);
            prefs.set_driver_name("CABLE Output".into());
            setup.set_heard(true);
            setup.set_listener("Discord, OBS".into());
        });
        stage.save(&png(name));
    }),
    // The sounds go into the real microphone of the person, VB-CABLE stays as the spare way.
    ("setup-inline", |name| {
        let stage = full(NORMAL);
        setup(&stage, |setup, prefs| {
            setup.set_kind(MicSetup::Inline);
            setup.set_spare(true);
            setup.set_voice_heard(true);
            prefs.set_driver_name("Rode NT-USB Mini".into());
        });
        stage.save(&png(name));
    }),
    ("inline-main", |name| {
        let stage = full(NORMAL);
        inline(&stage.ui);
        stage.ui.global::<Banner>().set_kind(BannerKind::PickInDiscord);
        stage.ui.global::<Banner>().set_detail("Rode NT-USB Mini".into());
        stage.wait(600);
        stage.save(&png(name));
    }),
    ("inline-mini", |name| {
        let stage = Stage::mini(vec![]);
        stage.ui.global::<Mixer>().set_has_voice(false);
        stage.save(&png(name));
    }),
    ("cable-settings", |name| {
        let stage = full(NORMAL);
        stage.ui.global::<Setup>().set_kind(MicSetup::Download);
        stage.settings(SettingsPage::Devices);
        let prefs = stage.ui.global::<Prefs>();
        prefs.set_driver(DriverState::Ready);
        prefs.set_driver_name("CABLE Output".into());
        prefs.set_inline(DriverState::Missing);
        stage.wait(150);
        stage.save(&png(name));
    }),
    ("inline-settings", |name| {
        let stage = full(NORMAL);
        inline(&stage.ui);
        stage.settings(SettingsPage::Devices);
        stage.save(&png(name));
    }),
    ("inline-settings-off", |name| {
        let stage = full(NORMAL);
        inline(&stage.ui);
        stage.settings(SettingsPage::Devices);
        stage.ui.global::<Prefs>().set_driver(DriverState::Missing);
        stage.wait(150);
        stage.save(&png(name));
    }),
    ("film-setup-check", |name| {
        let stage = full(NORMAL);
        setup(&stage, |_, _| {});
        film(name, &stage, |stage| {
            stage.ui.global::<Setup>().set_voice_heard(true);
            stage.ui.global::<Prefs>().set_driver(DriverState::Ready);
        });
    }),
    ("film-list-opens", |name| film(name, &long_devices(), |stage| click_now(stage, 700.0, 216.0))),
    ("film-list-leaves", |name| {
        let stage = long_devices();
        stage.click(700.0, 216.0);
        film(name, &stage, |stage| click_now(stage, 300.0, 560.0));
    }),
    // The field ends at the edge of the page: the list has only the left to grow to.
    ("setup-list-left", |name| {
        let stage = long_devices();
        stage.click(700.0, 88.0);
        stage.wait(100);
        stage.save(&png(name));
    }),
    ("setup-linux", |name| {
        let stage = full(LARGE);
        setup(&stage, |setup, _| {
            setup.set_kind(MicSetup::Builtin);
            setup.set_starter_available(false);
        });
        stage.save(&png(name));
    }),
    ("setup-focus", |name| {
        let stage = full(NORMAL);
        setup(&stage, |_, _| {});
        stage.key(Key::Tab);
        stage.key(Key::Tab);
        stage.key(Key::Tab);
        stage.save(&png(name));
    }),
    ("install", |name| Stage::install(None, |_| {}).save(&png(name))),
    ("install-plays", |name| {
        let stage = Stage::install(Some((1, 0.28)), |install| {
            let mut pad = install.get_pads().row_data(1).unwrap();
            (pad.playing, pad.part) = (true, 0.4);
            install.get_pads().set_row_data(1, pad);
        });
        stage.save(&png(name));
    }),
    ("install-copies", |name| {
        let stage = Stage::install(None, |install| {
            install.set_stage(InstallStage::Copying);
            install.set_part(0.6);
        });
        stage.save(&png(name));
    }),
    ("install-done", |name| Stage::install(None, |i| i.set_stage(InstallStage::Done)).save(&png(name))),
    ("install-failed", |name| {
        let stage = Stage::install(None, |install| {
            install.set_fault(InstallFault::Taken);
            install.set_stage(InstallStage::Failed);
        });
        stage.save(&png(name));
    }),
    ("mini-empty", |name| Stage::mini(vec![]).save(&png(name))),
    ("mini-three", |name| {
        let list = common::pads().drain(..3).collect();
        Stage::mini(list).save(&png(name));
    }),
    ("mini-many", |name| {
        let stage = Stage::mini(many());
        stage.play(0, 0.62, |_| {});
        stage.play(4, 0.4, |pad| pad.paused = true);
        stage.play(7, 0.7, |pad| pad.preview = true);
        stage.wait(150);
        stage.save(&png(name));
    }),
    ("mini-light", |name| {
        let stage = Stage::mini(many());
        stage.ui.global::<Theme>().set_mode(ThemeMode::Light);
        stage.play(0, 0.62, |_| {});
        stage.ui.global::<Mini>().set_pinned(true);
        stage.wait(300);
        stage.save(&png(name));
    }),
    ("mini-long", |name| Stage::mini(long_names()).save(&png(name))),
    ("mini-en", |name| {
        slint::select_bundled_translation("en").unwrap();
        Stage::mini(vec![]).save(&png(name));
    }),
    ("mini-off", |name| {
        let stage = Stage::mini(many());
        let mixer = stage.ui.global::<Mixer>();
        mixer.set_mic_on(false);
        mixer.set_duck_on(false);
        stage.hover(80.0, 80.0);
        stage.save(&png(name));
    }),
    ("mini-menu", |name| {
        let stage = Stage::mini(vec![]);
        stage.click(300.0, 20.0);
        stage.hover(220.0, 60.0);
        stage.save(&png(name));
    }),
    ("mini-tooltip", |name| {
        let stage = Stage::mini(many());
        stage.hover(240.0, 20.0);
        stage.wait(900);
        stage.save(&png(name));
    }),
    ("mini-focus", |name| {
        let stage = Stage::mini(many());
        for _ in 0..7 {
            stage.key(Key::DownArrow);
        }
        stage.save(&png(name));
    }),
];

/// A sound taken by its handle and not let go.
fn carried(name: &str, list: bool, to: (f32, f32)) {
    let stage = full(NORMAL);
    stage.ui.global::<Pads>().set_as_list(list);
    stage.wait(300);
    let (x, y) = if list { (830.0, 80.0) } else { (172.0, 74.0) };
    stage.press(x, y, PointerEventButton::Left);
    stage.hover(x - 20.0, y + 10.0);
    stage.hover(to.0, to.1);
    stage.wait(100);
    stage.save(&png(name));
}

/// The longest notice: the list of sounds is restored, the previous file is set aside.
fn banner_error(name: &str, size: (u32, u32)) {
    let stage = full(size);
    let backup = "/Users/me/Library/Application Support/hitpad/library.json.broken-2026-12-24-151302";
    let banner = stage.ui.global::<Banner>();
    banner.set_kind(BannerKind::Error);
    banner.set_detail(stage.ui.global::<Tr>().invoke_library_broken(23, backup.into()));
    stage.wait(100);
    stage.save(&png(name));
}

/// Bars of the wave in the window of 900 px.
const BARS: usize = 274;

/// Where a place of the sound stands in the window of 900 px.
fn wave_x(part: f32) -> f32 {
    39.0 + part * BARS as f32 * 3.0
}

fn play_edited(editor: &Editor, position: f32) {
    editor.set_silence(Silence::Removed);
    editor.set_silence_seconds(1.2);
    editor.set_playing(true);
    editor.set_position(position);
}

fn queue(editor: &Editor) {
    editor.set_queue_index(2);
    editor.set_queue_total(7);
    editor.set_silence(Silence::Kept);
}

fn preparing(stage: &Stage, part: f32) {
    let editor = stage.ui.global::<Editor>();
    editor.set_stage(EditorStage::Preparing);
    editor.set_bars(ModelRc::default());
    editor.set_measured(false);
    editor.set_total_seconds(4.3);
    editor.set_open(true);
    editor.set_prepared(part);
    stage.wait(700);
}

fn failed(name: &str, size: (u32, u32)) {
    let stage = full(size);
    let editor = stage.editor();
    editor.set_stage(EditorStage::Failed);
    let file = "Отчёт за третий квартал, исправленный и дополненный после совещания (копия 3).mp4";
    editor.set_error(stage.ui.global::<Tr>().invoke_not_supported(file.into()));
    stage.wait(100);
    stage.save(&png(name));
}

/// A handle of the wave taken and not let go.
fn drag(name: &str, x: f32, by: f32, y: f32) {
    let stage = full(NORMAL);
    stage.editor();
    stage.press(x, y, PointerEventButton::Left);
    stage.hover(x + by, y);
    stage.save(&png(name));
}

fn mode(name: &str, mode: PlayMode) {
    let stage = full(NORMAL);
    stage.editor().set_mode(mode);
    stage.wait(300);
    stage.save(&png(name));
}

/// Two themes as if they were read from files.
fn found_themes(stage: &Stage) {
    let theme = stage.ui.global::<Theme>();
    let color = |hex: u32| slint::Color::from_rgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
    let mut night = theme.get_dark_colors();
    (night.field, night.deep, night.lift) = (color(0x101014), color(0x202028), color(0x30303C));
    (night.ink, night.solid, night.on_solid) = (color(0xE8E8EE), color(0xFFB000), color(0x101014));
    let mut swamp = theme.get_light_colors();
    (swamp.field, swamp.deep, swamp.lift) = (color(0xE9F0E4), color(0xD2DFCA), color(0xBFD0B5));
    (swamp.ink, swamp.solid, swamp.on_solid) = (color(0x173312), color(0x2F7A26), color(0xE9F0E4));
    stage.ui.global::<Prefs>().set_themes(ModelRc::new(VecModel::from(vec![
        FoundTheme { name: "Night".into(), colors: night },
        FoundTheme { name: "Swamp".into(), colors: swamp },
    ])));
}

fn settings(name: &str, page: SettingsPage, size: (u32, u32)) {
    let stage = full(size);
    stage.settings(page);
    stage.save(&png(name));
}

/// Presses with `act` and saves what is on the screen a little later and later.
fn film(name: &str, stage: &Stage, act: impl FnOnce(&Stage)) {
    stage.wait(500);
    act(stage);
    let mut now = 0;
    for at in [0, 50, 100, 150, 220, 320] {
        stage.step(at - now);
        now = at;
        stage.save(&png(&format!("{name}-{at:03}")));
    }
}

fn view(flags: &[String]) -> stage::View {
    let mut view = stage::VIEW.get();
    for flag in flags {
        match flag.split_once('=') {
            Some(("--scale", scale)) => view.scale = scale.parse().expect("a number"),
            Some(("--theme", "light")) => view.theme = ThemeMode::Light,
            Some(("--theme", "color")) => view.theme = ThemeMode::Color,
            Some(("--theme", "dark")) => view.theme = ThemeMode::Dark,
            Some(("--language", code)) => view.language = code.to_owned().leak(),
            // A theme of the person: gap, group, radius, letters, width and height of a tile.
            Some(("--shape", numbers)) => {
                let numbers: Vec<f32> = numbers.split(',').map(|n| n.parse().expect("a number")).collect();
                view.shape = Some(numbers.try_into().expect("six numbers"));
            }
            Some(("--hide", parts)) => view.hide = parts.to_owned().leak(),
            _ => panic!("what is {flag}?"),
        }
    }
    view
}

fn main() {
    let (flags, words): (Vec<_>, Vec<_>) = std::env::args().skip(1).partition(|arg| arg.starts_with("--"));
    stage::VIEW.set(view(&flags));
    let mut args = words.into_iter();
    let out = PathBuf::from(args.next().expect("first argument: a folder for the PNG files"));
    let filter = args.next().unwrap_or_default();
    std::fs::create_dir_all(&out).unwrap();
    OUT.set(out);
    let _first = stage::start();
    for (name, scene) in SCENES.iter().filter(|(name, _)| name.contains(&filter)) {
        slint::select_bundled_translation(stage::VIEW.get().language).unwrap();
        scene(name);
    }
}

//! Проверки поведения без окна: `cargo run -p kvak --example checks [часть имени]`.
//! Каждая проверка жмёт мышь и клавиши так, как это делает человек, и смотрит, что дошло до Rust.

mod common;
#[path = "common/stage.rs"]
mod stage;

use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};
use stage::Stage;
use std::cell::RefCell;
use std::rc::Rc;

slint::include_modules!();

const SIZE: (u32, u32) = (900, 600);

/// Записывает вызовы callback в порядке прихода.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>);

impl Log {
    fn add(&self, line: impl Into<String>) {
        self.0.borrow_mut().push(line.into());
    }
    fn take(&self) -> Vec<String> {
        self.0.take()
    }
}

/// Сцена, где каждый callback пишет в журнал своё имя.
fn stage() -> (Stage, Log) {
    with(common::pads())
}

macro_rules! record {
    ($stage:ident $log:ident $global:ty: $($on:ident $name:literal ($($arg:ident),*);)*) => {
        let global = $stage.ui.global::<$global>();
        $( let l = $log.clone();
           global.$on(move |$($arg),*| l.add([$name.to_string(), $($arg.to_string()),*].join(" "))); )*
    };
}

fn mini(pads: Vec<Pad>) -> (Stage<MiniWindow>, Log) {
    let stage = Stage::mini(pads);
    let log = Log::default();
    record!(stage log Pads:
        on_down "down" (id);
        on_up "up" (id);
        on_edit "edit" (id);
        on_remove "remove" (id);
    );
    record!(stage log Mixer:
        on_mic_toggled "mic" ();
        on_duck_toggled "duck" ();
        on_out_released "out-released" ();
        on_stop_all "stop-all" ();
    );
    record!(stage log Mini:
        on_pin_toggled "pin" ();
        on_open_main "open-main" ();
        on_open_settings "open-settings" ();
        on_quit "quit" ();
        on_close "close" ();
        on_drag "drag" ();
    );
    (stage, log)
}

fn with(pads: Vec<Pad>) -> (Stage, Log) {
    let stage = Stage::new(SIZE, pads);
    let log = Log::default();
    record!(stage log Chrome:
        on_drag "drag" ();
        on_double_clicked "double-clicked" ();
    );
    record!(stage log Setup:
        on_opened "opened" ();
        on_test_output "test-output" ();
        on_finish "finish" ();
    );
    record!(stage log Prefs:
        on_driver_install "install" ();
        on_committed "committed" ();
    );
    record!(stage log Pads:
        on_search "search" ();
        on_group_picked "group-picked" ();
        on_group_created "group-created" (name);
        on_group_renamed "group-renamed" (id, name);
        on_view_changed "view" ();
        on_down "down" (id);
        on_up "up" (id);
        on_edit "edit" (id);
        on_remove "remove" (id);
        on_add "add" ();
        on_mini "mini" ();
    );
    record!(stage log Mixer:
        on_mic_toggled "mic" ();
        on_duck_toggled "duck" ();
        on_monitor_changed "monitor-changed" ();
        on_monitor_released "monitor-released" ();
        on_out_changed "out-changed" ();
        on_out_released "out-released" ();
        on_stop_all "stop-all" ();
    );
    record!(stage log Editor:
        on_trim_changed "trim-changed" ();
        on_trim_released "trim-released" ();
        on_fades_changed "fades-changed" ();
        on_edited "edited" ();
        on_play_toggled "play" ();
        on_seek "seek" (at);
        on_cancel "cancel" ();
        on_accept "accept" ();
        on_skip "skip" ();
        on_accept_all "accept-all" ();
    );
    record!(stage log Hotkeys:
        on_capture "capture" (target);
        on_cancel "capture-cancel" ();
    );
    (stage, log)
}

/// Where a part of the file is on the wave of the editor: 274 bars, one in 3 px.
fn wave_x(part: f32) -> f32 {
    39.0 + part * 822.0
}

fn seeks(calls: &[String]) -> Vec<f32> {
    calls.iter().filter_map(|c| c.strip_prefix("seek ")?.parse().ok()).collect()
}

fn near(value: f32, expected: f32, error: f32) {
    assert!((value - expected).abs() <= error, "{value}, not {expected}");
}

fn point(x: f32, y: f32) -> LogicalPosition {
    LogicalPosition::new(x, y)
}

/// Потянуть и бросить так, как делает система: дальше окно ведёт она, отпускания не будет.
fn pull<T: ComponentHandle + 'static>(stage: &Stage<T>, x: f32, y: f32) {
    stage.press(x, y, PointerEventButton::Left);
    for step in 1..=5 {
        stage.hover(x + step as f32 * 4.0, y);
    }
}

fn double_click<T: ComponentHandle + 'static>(stage: &Stage<T>, x: f32, y: f32) {
    for _ in 0..2 {
        stage.send(WindowEvent::PointerPressed { position: point(x, y), button: PointerEventButton::Left });
        stage.send(WindowEvent::PointerReleased { position: point(x, y), button: PointerEventButton::Left });
    }
    stage.wait(50);
}

fn chord(stage: &Stage, modifier: Key, text: &str) {
    stage.send(WindowEvent::KeyPressed { text: modifier.into() });
    stage.key(text);
    stage.send(WindowEvent::KeyReleased { text: modifier.into() });
    stage.wait(50);
}

type Check = (&'static str, fn());

const CHECKS: &[Check] = &[
    (
        "плитка: нажали и увели указатель, up всё равно пришёл",
        || {
            let (stage, log) = stage();
            stage.press(100.0, 90.0, PointerEventButton::Left);
            assert_eq!(log.take(), ["down 1"]);
            stage.hover(500.0, 560.0);
            assert_eq!(log.take(), [""; 0]);
            stage.release(500.0, 560.0, PointerEventButton::Left);
            assert_eq!(log.take(), ["up 1"]);
        },
    ),
    (
        "плитка с клавиатуры: Enter держит, автоповтор не срабатывает",
        || {
            let (stage, log) = stage();
            stage.key(Key::DownArrow);
            stage.key(Key::RightArrow);
            stage.send(WindowEvent::KeyPressed { text: Key::Return.into() });
            stage.send(WindowEvent::KeyPressRepeated { text: Key::Return.into() });
            stage.wait(50);
            assert_eq!(log.take(), ["down 2"]);
            stage.send(WindowEvent::KeyReleased { text: Key::Return.into() });
            stage.wait(50);
            assert_eq!(log.take(), ["up 2"]);
            stage.key(Key::F2);
            stage.key(Key::Delete);
            assert_eq!(log.take(), ["edit 2", "remove 2"]);
        },
    ),
    (
        "поиск: Ctrl+F на обеих раскладках, Enter играет первый, Esc чистит",
        || {
            for letter in ["f", "а"] {
                let (stage, log) = stage();
                let pads = stage.ui.global::<Pads>();
                chord(&stage, Key::Control, letter);
                assert_eq!(pads.get_query(), "", "сама комбинация в поле не попадает");
                stage.key("ы");
                assert_eq!(pads.get_query(), "ы");
                assert_eq!(log.take(), ["search"]);
                stage.key(Key::Return);
                assert_eq!(log.take(), ["down 1", "up 1"]);
                stage.key(Key::Escape);
                assert_eq!(pads.get_query(), "");
                assert_eq!(log.take(), ["search"]);
                // Пустое поле отпускает клавиатуру к плиткам.
                stage.key(Key::Escape);
                stage.key(Key::Return);
                assert_eq!(log.take(), ["down 1", "up 1"]);
            }
        },
    ),
    ("поиск: печать без фокуса, Esc в плитках чистит запрос", || {
        let (stage, log) = stage();
        let pads = stage.ui.global::<Pads>();
        for text in ["з", "7"] {
            stage.key(text);
        }
        assert_eq!(pads.get_query(), "з7");
        stage.key(Key::DownArrow);
        log.take();
        stage.key(Key::Escape);
        assert_eq!(pads.get_query(), "");
        assert_eq!(log.take(), ["search"]);
    }),
    ("выборка сократилась: Enter не жмёт исчезнувший звук", || {
        let (stage, log) = stage();
        stage.key(Key::DownArrow);
        stage.key(Key::End);
        while stage.data.pads.row_count() > 3 {
            stage.data.pads.remove(3);
        }
        stage.wait(50);
        stage.key(Key::Return);
        assert_eq!(log.take(), ["down 3", "up 3"]);
    }),
    (
        "новая группа: Enter создаёт, клавиатура возвращается окну",
        || {
            let (stage, log) = stage();
            stage.click(464.0, 30.0);
            stage.key("Я");
            stage.key(Key::Return);
            assert_eq!(log.take(), ["group-created Я"]);
            stage.key("ж");
            assert_eq!(stage.ui.global::<Pads>().get_query(), "ж");
            // Esc: ничего не создано, клавиатура снова у окна.
            let (stage, log) = with(common::pads());
            stage.click(464.0, 30.0);
            stage.key("Я");
            stage.key(Key::Escape);
            stage.key("ж");
            assert_eq!(log.take(), ["search"]);
        },
    ),
    (
        "ползунок: changed на движение, released один раз, двойной щелчок возвращает",
        || {
            let (stage, log) = stage();
            let mixer = stage.ui.global::<Mixer>();
            stage.press(480.0, 564.0, PointerEventButton::Left);
            for x in [470.0, 450.0, 430.0] {
                stage.hover(x, 564.0);
            }
            stage.release(430.0, 564.0, PointerEventButton::Left);
            let calls = log.take();
            assert!(calls.iter().filter(|c| *c == "monitor-changed").count() >= 3, "{calls:?}");
            assert_eq!(calls.iter().filter(|c| *c == "monitor-released").count(), 1, "{calls:?}");
            assert_eq!(calls.last().unwrap(), "monitor-released");
            assert!(mixer.get_monitor_volume() < 0.6);
            double_click(&stage, 430.0, 564.0);
            assert_eq!(mixer.get_monitor_volume(), 1.0);
        },
    ),
    (
        "редактор: пробел играет, Enter подтверждает, Esc закрывает",
        || {
            let (stage, log) = stage();
            stage.editor();
            stage.key(" ");
            stage.key(Key::Return);
            stage.key(Key::Escape);
            assert_eq!(log.take(), ["play", "accept", "cancel"]);
            // В поле имени пробел: просто пробел.
            stage.click(260.0, 291.0);
            stage.key(" ");
            assert_eq!(log.take(), ["edited"]);
            assert!(stage.ui.global::<Editor>().get_name().contains(' '));
            stage.key(Key::Return);
            assert_eq!(log.take(), ["accept"]);
        },
    ),
    ("editor: the handles of the trim and of the fades", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        let drag = |from: (f32, f32), by: f32| {
            stage.press(from.0, from.1, PointerEventButton::Left);
            for step in 1..=4 {
                stage.hover(from.0 + by * step as f32 / 4.0, from.1);
            }
            stage.release(from.0 + by, from.1, PointerEventButton::Left);
            log.take()
        };

        // The place under the hand stays under the hand, and the result is heard at once.
        let calls = drag((wave_x(0.14) - 8.0, 150.0), 100.0);
        near(editor.get_start(), 0.14 + 100.0 / 822.0, 0.002);
        assert_eq!(calls.iter().filter(|c| *c == "trim-changed").count(), 4, "{calls:?}");
        assert_eq!(calls.iter().filter(|c| *c == "trim-released").count(), 1, "{calls:?}");
        assert_eq!(seeks(&calls), [editor.get_start()]);
        let calls = drag((wave_x(0.86) + 8.0, 150.0), -60.0);
        near(editor.get_end(), 0.86 - 60.0 / 822.0, 0.002);
        near(seeks(&calls)[0], editor.get_end() - 1.0 / 4.3, 0.002);

        let second = 822.0 / 4.3;
        let calls = drag((wave_x(editor.get_end()) - 0.42 * second - 6.0, 78.0), -50.0);
        near(editor.get_fade_out_ms() as f32, 420.0 + 50.0 / second * 1000.0, 4.0);
        assert!(calls.contains(&"fades-changed".to_string()));
        assert_eq!(seeks(&calls).len(), 1);
        drag((wave_x(editor.get_start()) + 7.0, 78.0), 80.0);
        near(editor.get_fade_in_ms() as f32, 5.0 + 80.0 / second * 1000.0, 4.0);

        // The fades never cross, and never outgrow what is left after the trim.
        drag(
            (wave_x(editor.get_start()) + (editor.get_fade_in_ms() as f32 / 1000.0) * second + 6.0, 78.0),
            600.0,
        );
        let left = || (editor.get_end() - editor.get_start()) * 4300.0;
        near((editor.get_fade_in_ms() + editor.get_fade_out_ms()) as f32, left(), 2.0);
        drag((wave_x(editor.get_start()) - 8.0, 150.0), 300.0);
        near((editor.get_fade_in_ms() + editor.get_fade_out_ms()) as f32, left(), 2.0);

        // A double click takes a handle back.
        let prefs = stage.ui.global::<Prefs>();
        double_click(&stage, wave_x(editor.get_start()) - 8.0, 150.0);
        assert_eq!(editor.get_start(), 0.0);
        assert!(log.take().contains(&"trim-released".to_string()));
        double_click(&stage, wave_x(editor.get_end()) + 8.0, 150.0);
        assert_eq!(editor.get_end(), 1.0);
        // The handles glide to the new place.
        stage.wait(300);
        double_click(&stage, wave_x(editor.get_fade_in_ms() as f32 / 4300.0) + 6.0, 78.0);
        assert_eq!(editor.get_fade_in_ms(), prefs.get_new_fade_in_ms());
    }),
    ("editor: a handle is easy to take, a click on the wave plays from there", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        for (name, middle, y) in [("start", wave_x(0.14) - 8.0, 150.0), ("end", wave_x(0.86) + 8.0, 150.0)] {
            let zone = (-30..30)
                .filter(|dx| {
                    let x = middle + *dx as f32;
                    stage.press(x, y, PointerEventButton::Left);
                    stage.hover(x + 5.0, y);
                    stage.release(x + 5.0, y, PointerEventButton::Left);
                    let taken = log.take().contains(&"trim-changed".to_string());
                    editor.set_start(0.14);
                    editor.set_end(0.86);
                    stage.wait(300);
                    taken
                })
                .count();
            println!("    {name}: {zone} px");
            assert!(zone >= 28, "{name} {zone}");
        }
        stage.click(wave_x(0.5), 150.0);
        near(seeks(&log.take())[0], 0.5, 0.001);
        // Outside the trim too: to hear what is cut.
        stage.click(wave_x(0.05), 150.0);
        near(seeks(&log.take())[0], 0.05, 0.001);
    }),
    ("editor: the handles from the keyboard", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        let press = |key: Key| stage.key(key);
        let shift = |key: Key| chord(&stage, Key::Shift, &slint::SharedString::from(key));
        // The cross, then the handles from left to right.
        press(Key::Tab);
        press(Key::Tab);
        press(Key::RightArrow);
        near(editor.get_start(), 0.14 + 0.01 / 4.3, 0.0001);
        assert_eq!(log.take().last().unwrap(), &format!("seek {}", editor.get_start()));
        shift(Key::LeftArrow);
        near(editor.get_start(), 0.14 - 0.09 / 4.3, 0.0001);
        press(Key::Delete);
        assert_eq!(editor.get_start(), 0.0);
        press(Key::Tab);
        shift(Key::RightArrow);
        assert_eq!(editor.get_fade_in_ms(), 105);
        press(Key::Tab);
        // To the left the fade at the end gets longer: the arrow moves the handle.
        press(Key::LeftArrow);
        assert_eq!(editor.get_fade_out_ms(), 430);
        press(Key::Tab);
        shift(Key::LeftArrow);
        near(editor.get_end(), 0.86 - 0.1 / 4.3, 0.0001);
        log.take();
        // The space key and Enter work on a handle too.
        press(Key::Space);
        press(Key::Return);
        assert_eq!(log.take(), ["play", "accept"]);
    }),
    ("editor: while the file is read, when it is ready and when it is not", || {
        let (stage, log) = stage();
        let editor = stage.ui.global::<Editor>();
        editor.set_stage(EditorStage::Preparing);
        editor.set_total_seconds(0.0);
        editor.set_prepared(0.4);
        stage.editor();
        // The form is there already, at the same place.
        stage.click(260.0, 291.0);
        stage.key("!");
        assert!(editor.get_name().contains('!'));
        assert_eq!(log.take(), ["edited"]);
        // Nothing to play or to add yet.
        stage.click(500.0, 48.0);
        stage.key(" ");
        stage.key(Key::Return);
        assert_eq!(log.take(), [""; 0]);
        editor.set_total_seconds(4.3);
        editor.set_stage(EditorStage::Ready);
        stage.wait(600);
        assert_eq!(stage.step(16), 0, "no frames at rest");
        stage.key(" ");
        stage.key(Key::Return);
        assert_eq!(log.take(), ["play", "accept"]);
        editor.set_error("Нет звука".into());
        editor.set_stage(EditorStage::Failed);
        stage.wait(300);
        assert_eq!(stage.step(16), 0, "no frames at rest");
        stage.key(" ");
        stage.key(Key::Return);
        assert_eq!(log.take(), ["add"], "Enter goes for another file");
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["cancel"]);
    }),
    ("editor: a queue of files", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        editor.set_queue_index(2);
        editor.set_queue_total(7);
        stage.wait(50);
        for (x, call) in [(60.0, "cancel"), (487.0, "skip"), (663.0, "accept-all"), (850.0, "accept")] {
            stage.click(x, 557.0);
            assert_eq!(log.take(), [call]);
        }
    }),
    ("editor: 640 x 420, everything can be reached", || {
        let stage = Stage::new((640, 420), common::pads());
        let editor = stage.editor();
        // The buttons stay, the form scrolls under them by the wheel and after the focus.
        let start = editor.get_looped();
        for _ in 0..20 {
            stage.send(WindowEvent::PointerScrolled {
                position: point(300.0, 260.0),
                delta_x: 0.0,
                delta_y: -40.0,
            });
        }
        stage.wait(300);
        stage.click(290.0, 337.0);
        assert_ne!(editor.get_looped(), start);
        for _ in 0..30 {
            stage.key(Key::Tab);
        }
    }),
    ("лист не выпускает Tab к экрану под ним", || {
        let (stage, log) = stage();
        stage.editor();
        for _ in 0..60 {
            stage.key(Key::Tab);
            stage.key(" ");
            // Закрыть список, если пробел его открыл; сам лист от этого только зовёт cancel.
            stage.key(Key::Escape);
        }
        let calls = log.take();
        for outside in ["add", "view", "mic", "stop-all", "search", "group-picked", "monitor-changed"] {
            assert!(!calls.contains(&outside.to_string()), "{outside}: {calls:?}");
        }
        assert!(calls.iter().filter(|c| *c == "accept").count() >= 2, "круг не замкнулся: {calls:?}");
        assert!(!stage.ui.global::<Prefs>().get_open());
    }),
    ("настройки: Esc закрывает и после смены раздела", || {
        let (stage, _log) = stage();
        stage.settings(SettingsPage::Devices);
        // Фокус внутри раздела, который сейчас исчезнет.
        for _ in 0..12 {
            stage.key(Key::Tab);
        }
        stage.click(80.0, 134.0);
        let prefs = stage.ui.global::<Prefs>();
        assert!(prefs.get_page() == SettingsPage::Loudness);
        stage.key(Key::Escape);
        assert!(!prefs.get_open());
        // Клавиатура снова у главного экрана.
        stage.key("ж");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж");
    }),
    ("settings: arrows go through the pages, Tab goes round", || {
        let (stage, _log) = stage();
        let prefs = stage.ui.global::<Prefs>();
        stage.settings(SettingsPage::Devices);
        // At once, before anything has the focus.
        stage.key(Key::DownArrow);
        assert!(prefs.get_page() == SettingsPage::Loudness);
        // The first Tab comes to the column of the pages, and there the arrows work too.
        stage.key(Key::Tab);
        stage.key(Key::UpArrow);
        stage.key(Key::UpArrow);
        assert!(prefs.get_page() == SettingsPage::Devices, "the first page has nothing above it");
        stage.key(Key::End);
        assert!(prefs.get_page() == SettingsPage::App);
        // Back from the column is the last thing of the sheet, its cross.
        stage.key(Key::Backtab);
        stage.key(" ");
        assert!(!prefs.get_open());

        // In a narrow window the column is icons with tips, and a tip does not take the press.
        let stage = Stage::new((640, 420), common::pads());
        stage.settings(SettingsPage::Devices);
        stage.hover(36.0, 184.0);
        stage.wait(900);
        stage.click(36.0, 184.0);
        assert!(stage.ui.global::<Prefs>().get_page() == SettingsPage::Ducking);
    }),
    ("settings: a theme is chosen by a card, with the mouse and with the arrows", || {
        let (stage, log) = stage();
        let prefs = stage.ui.global::<Prefs>();
        let colors = stage.ui.global::<Theme>().get_dark_colors();
        let night = FoundTheme { name: "Night".into(), colors };
        prefs.set_themes(Rc::new(slint::VecModel::from(vec![night])).into());
        stage.settings(SettingsPage::Look);
        stage.click(440.0, 130.0);
        assert!(prefs.get_theme() == ThemeMode::Dark && prefs.get_custom_theme() == -1);
        assert_eq!(log.take(), ["committed"]);
        stage.key(Key::Tab);
        stage.key(Key::Tab);
        stage.key(Key::RightArrow);
        assert!(prefs.get_theme() == ThemeMode::Light);
        stage.click(260.0, 212.0);
        assert_eq!(prefs.get_custom_theme(), 0, "a theme of the person stands after ours");
        stage.key(Key::UpArrow);
        assert!(prefs.get_custom_theme() == -1 && prefs.get_theme() == ThemeMode::System);
    }),
    ("first setup: one press of the large button installs", || {
        let (stage, log) = stage();
        let setup = stage.ui.global::<Setup>();
        setup.set_kind(MicSetup::Driver);
        setup.set_open(true);
        stage.wait(300);
        stage.click(730.0, 360.0);
        assert_eq!(log.take(), ["install"]);
        stage.ui.global::<Prefs>().set_driver(DriverState::Ready);
        stage.wait(300);
        stage.click(730.0, 360.0);
        assert_eq!(log.take(), [""; 0], "nothing to press any more");
        stage.click(730.0, 564.0);
        assert_eq!(log.take(), ["finish"]);
    }),
    ("поле клавиши: фокус начинает захват, уход отменяет", || {
        let (stage, log) = stage();
        let weak = stage.ui.as_weak();
        let l = log.clone();
        stage.ui.global::<Hotkeys>().on_capture(move |target| {
            l.add(format!("capture {target}"));
            weak.unwrap().global::<Hotkeys>().set_capturing(target);
        });
        stage.editor();
        stage.click(260.0, 391.0);
        assert_eq!(log.take(), ["capture editor"]);
        stage.click(500.0, 48.0);
        assert_eq!(log.take(), ["capture-cancel"]);
    }),
    (
        "строки контроллера: число, имена и причины на своих местах",
        || {
            let (stage, _log) = stage();
            let tr = stage.ui.global::<Tr>();
            assert_eq!(tr.invoke_sounds_added(21), "Добавлен 21 звук");
            for (count, text) in
                [(1, "восстановлен 1 звук"), (3, "восстановлено 3 звука"), (25, "восстановлено 25 звуков")]
            {
                let line = tr.invoke_library_broken(count, "/a/b.json".into());
                assert_eq!(line, format!("Список звуков был повреждён, {text}. Прежний файл: /a/b.json"));
            }
            assert_eq!(
                tr.invoke_not_readable("а.mp3".into(), "нет доступа".into()),
                "Не удалось открыть «а.mp3»: нет доступа"
            );
        },
    ),
    (
        "500 звуков: колесо доводит до конца, строк в дереве мало",
        || {
            let pads: Vec<Pad> = (0..500).map(|i| common::pad(i, &format!("Звук {i}"), 1.0, "")).collect();
            let (stage, log) = with(pads);
            let started = std::time::Instant::now();
            let mut frames = 0;
            for _ in 0..400 {
                stage.send(WindowEvent::PointerScrolled {
                    position: point(400.0, 300.0),
                    delta_x: 0.0,
                    delta_y: -40.0,
                });
                stage.wait(16);
                frames += 1;
            }
            println!(
                "    кадр прокрутки: {:.1} мс",
                started.elapsed().as_secs_f64() * 1000.0 / frames as f64
            );
            stage.wait(500);
            // Последний ряд: 500 = 100 рядов по 5, внизу поле 12 px над панелью.
            stage.click(820.0, 500.0);
            assert_eq!(log.take(), ["down 499", "up 499"]);
            stage.key(Key::DownArrow);
            stage.key(Key::Home);
            stage.wait(300);
            stage.click(100.0, 90.0);
            assert_eq!(log.take(), ["down 0", "up 0"]);
        },
    ),
    ("шапка: пустое место таскает окно, кнопки и поля нет", || {
        let (stage, log) = stage();
        let blank = (630.0, 6.0);
        stage.click(blank.0, blank.1);
        assert_eq!(log.take(), [""; 0], "просто щелчок ничего не двигает");
        double_click(&stage, blank.0, blank.1);
        assert_eq!(log.take(), ["double-clicked"]);
        for _ in 0..2 {
            pull(&stage, blank.0, blank.1);
            assert_eq!(log.take(), ["drag"]);
        }
        // Отпускания не было, а плитка всё равно нажимается с первого раза.
        stage.click(100.0, 90.0);
        assert_eq!(log.take(), ["down 1", "up 1"]);
        pull(&stage, 100.0, 30.0);
        stage.release(120.0, 30.0, PointerEventButton::Left);
        pull(&stage, 830.0, 30.0);
        stage.release(850.0, 30.0, PointerEventButton::Left);
        assert!(!log.take().contains(&"drag".to_string()));

        for open in
            [|s: &Stage| s.settings(SettingsPage::App), |s: &Stage| s.ui.global::<Setup>().set_open(true)]
        {
            let (stage, log) = with(common::pads());
            open(&stage);
            stage.wait(300);
            pull(&stage, 600.0, 26.0);
            assert_eq!(log.take(), ["drag"]);
            double_click(&stage, 60.0, 14.0);
            assert_eq!(log.take(), ["double-clicked"]);
        }
        let (stage, log) = with(common::pads());
        stage.editor();
        pull(&stage, 600.0, 8.0);
        assert_eq!(log.take(), ["drag"], "и над листом звука");
    }),
    ("нижняя и верхняя строки: даккинг и мини-панель", || {
        let (stage, log) = stage();
        stage.click(250.0, 564.0);
        assert!(!stage.ui.global::<Mixer>().get_duck_on());
        stage.click(711.0, 30.0);
        assert_eq!(log.take(), ["duck", "mini"]);
    }),
    ("первая настройка: кнопки, Enter, Esc, язык", || {
        let (stage, log) = stage();
        let setup = stage.ui.global::<Setup>();
        setup.set_kind(MicSetup::Driver);
        setup.set_open(true);
        stage.wait(300);
        // Лист не выпускает Tab, пробел нажимает всё, до чего дошёл.
        for _ in 0..24 {
            stage.key(Key::Tab);
            stage.key(" ");
            stage.key(Key::Escape);
        }
        let calls = log.take();
        for call in ["test-output", "install", "finish"] {
            assert!(calls.iter().filter(|c| *c == call).count() >= 2, "{call}: {calls:?}");
        }
        assert!(
            calls.iter().all(|c| ["test-output", "install", "finish"].contains(&c.as_str())),
            "{calls:?}"
        );
        assert_eq!(stage.ui.global::<Pads>().get_query(), "");

        // Первый запуск: Esc ничего не пропускает. Повторный: закрывает.
        let (stage, log) = with(common::pads());
        let setup = stage.ui.global::<Setup>();
        setup.set_open(true);
        stage.wait(300);
        stage.key(Key::Escape);
        assert_eq!(log.take(), [""; 0]);
        stage.key(Key::Return);
        assert_eq!(log.take(), ["finish"]);
        setup.set_starter_available(false);
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["finish"]);
        setup.set_open(false);
        stage.wait(50);
        stage.key("ж");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж", "клавиатура снова у окна");
    }),
    (
        "первая настройка из настроек: клавиатура переходит к ней",
        || {
            let (stage, log) = stage();
            let weak = stage.ui.as_weak();
            let l = log.clone();
            stage.ui.global::<Setup>().on_opened(move || {
                l.add("opened");
                weak.unwrap().global::<Setup>().set_open(true);
            });
            stage.settings(SettingsPage::App);
            stage.click(805.0, 184.0);
            assert_eq!(log.take(), ["opened"]);
            assert!(!stage.ui.global::<Prefs>().get_open());
            stage.wait(300);
            stage.key(Key::Return);
            assert_eq!(log.take(), ["finish"]);
        },
    ),
    ("мини-панель: свои глобалы, нажатия, пин, Esc", || {
        let (app, app_log) = stage();
        let (stage, log) = mini(common::pads());
        // Имена типов общие, экземпляры разные: одно окно другого не видит.
        app.ui.global::<Pads>().set_query("в окне".into());
        stage.ui.global::<Pads>().set_query("в панели".into());
        assert_eq!(app.ui.global::<Pads>().get_query(), "в окне");
        assert_eq!(app.ui.global::<Pads>().get_items().row_data(0).unwrap().id, 1);
        assert_eq!(stage.ui.global::<Pads>().get_items().row_data(0).unwrap().id, 3);

        stage.press(80.0, 90.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["down 3"]);
        stage.release(80.0, 440.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["up 3"]);
        // Правая кнопка: меню звука в панели нет.
        stage.press(80.0, 90.0, PointerEventButton::Right);
        stage.release(80.0, 90.0, PointerEventButton::Right);
        stage.click(110.0, 80.0);
        assert_eq!(log.take(), ["down 3", "up 3"]);

        stage.key(Key::DownArrow);
        stage.key(Key::RightArrow);
        stage.key(Key::Return);
        for key in [Key::F2, Key::Delete] {
            stage.key(key);
        }
        assert_eq!(log.take(), ["down 7", "up 7"]);
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["close"]);

        pull(&stage, 60.0, 30.0);
        assert_eq!(log.take(), [""; 0], "незакреплённую не таскают");
        stage.release(80.0, 30.0, PointerEventButton::Left);
        stage.click(214.0, 30.0);
        assert!(stage.ui.global::<Mini>().get_pinned());
        stage.key(Key::Escape);
        pull(&stage, 60.0, 30.0);
        stage.click(252.0, 30.0);
        assert_eq!(log.take(), ["pin", "drag", "open-main"]);

        // Меню: настройки и выход.
        for (y, call) in [(68.0, "open-settings"), (102.0, "quit")] {
            stage.click(290.0, 30.0);
            stage.wait(400);
            stage.click(220.0, y);
            assert_eq!(log.take(), [call]);
        }

        stage.click(30.0, 400.0);
        stage.click(133.0, 400.0);
        stage.click(240.0, 400.0);
        assert_eq!(log.take(), ["mic", "duck"], "«Стоп» в тишине не нажимается");
        stage.ui.global::<Mixer>().set_playing(true);
        stage.click(240.0, 400.0);
        stage.click(200.0, 350.0);
        assert_eq!(log.take(), ["stop-all", "out-released"]);
        assert_eq!(app_log.take(), [""; 0], "в большое окно ничего не попало");
    }),
    ("мини-панель: высота идёт за списком", || {
        let (stage, _log) = mini(common::pads().drain(..2).collect());
        let one_row = stage.ui.get_tall();
        for id in 100..103 {
            stage.data.pads.push(common::pad(id, "Ещё", 1.0, ""));
            stage.data.progress.push(0.0);
        }
        stage.wait(50);
        assert_eq!(stage.ui.get_tall(), one_row + 2.0 * 64.0);
        for id in 200..260 {
            stage.data.pads.push(common::pad(id, "Ещё", 1.0, ""));
        }
        stage.wait(50);
        assert_eq!(stage.ui.get_tall(), 436.0);
    }),
    (
        "перерисовка мини-панели: таймер трогает только своё",
        || {
            let (stage, _log) = mini(common::pads());
            let total = 320 * 436 * 4;
            stage.play(2, 0.5, |_| {});
            stage.wait(300);
            assert_eq!(stage.draw(), 0, "в покое кадров нет");
            stage.data.progress.set_row_data(2, 0.52);
            let tile = stage.step(16) as f32 / total as f32;
            stage.ui.global::<Live>().set_mic(0.6);
            let meter = stage.step(16) as f32 / total as f32;
            println!("    ход звука: {:.2}% панели, уровень: {:.2}%", tile * 100.0, meter * 100.0);
            assert!(tile > 0.0 && tile < 0.06 && meter > 0.0 && meter < 0.01, "{tile} {meter}");
        },
    ),
    ("перерисовка: таймер трогает только своё", || {
        let (stage, _log) = stage();
        let total = SIZE.0 * SIZE.1 * 4;
        let share = |pixels: u32| pixels as f32 / total as f32;
        stage.play(2, 0.5, |_| {});
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "в покое кадров нет");

        stage.data.progress.set_row_data(2, 0.52);
        let painted = share(stage.step(16));
        println!("    ход звука: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.03, "{painted}");

        stage.ui.global::<Live>().set_mic(0.5);
        let painted = share(stage.step(16));
        println!("    уровень микрофона: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.005, "{painted}");

        let editor = stage.editor();
        editor.set_position(0.3);
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "в покое кадров нет");
        editor.set_position(0.31);
        let painted = share(stage.step(16));
        println!("    курсор на волне: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.02, "{painted}");
        // The least step of the cursor that is not seen draws nothing but the clock.
        editor.set_position(0.3105);
        println!("    курсор на волне, меньше столбика: {:.2}% окна", share(stage.step(16)) * 100.0);
        editor.set_position(-1.0);
        stage.wait(300);
        stage.press(wave_x(0.14) - 8.0, 150.0, PointerEventButton::Left);
        for (what, by) in [("1 px", 1.0), ("12 px", 13.0)] {
            stage.send(WindowEvent::PointerMoved { position: point(wave_x(0.14) - 8.0 + by, 150.0) });
            println!("    ручка обрезки, {what}: {:.2}% окна", share(stage.step(16)) * 100.0);
        }
        stage.release(wave_x(0.14) + 5.0, 150.0, PointerEventButton::Left);
        editor.set_gain_db(3.0);
        let painted = share(stage.step(16));
        println!("    ползунок в редакторе: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.1, "{painted}");
        editor.set_stage(EditorStage::Preparing);
        editor.set_prepared(0.4);
        stage.wait(600);
        let painted = share(stage.step(16));
        println!("    файл готовится: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.05, "{painted}");
        editor.set_stage(EditorStage::Ready);
        editor.set_open(false);

        stage.settings(SettingsPage::Devices);
        stage.ui.global::<Live>().set_mic(0.7);
        let painted = share(stage.step(16));
        println!("    уровень в настройках: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.01, "{painted}");
        stage.ui.global::<Prefs>().set_mic_gain_db(3.0);
        println!("    ползунок в настройках: {:.2}% окна", share(stage.step(16)) * 100.0);

        stage.settings(SettingsPage::Ducking);
        let ticks = stage.speak(8000);
        let worst = share(*ticks.iter().max().unwrap());
        let mean = share(ticks.iter().sum::<u32>() / ticks.len() as u32);
        println!("    график даккинга: {:.2}% окна, хуже всего {:.2}%", mean * 100.0, worst * 100.0);
        assert!(mean > 0.0 && mean < 0.01 && worst < 0.05, "{mean} {worst}");
        // The voice is over: the graph stands, though the noise of the room still moves the level.
        stage.ui.global::<Live>().set_duck_db(0.0);
        stage.ui.global::<Live>().set_mic(0.05);
        stage.wait(1200);
        let noise = (0..60).map(|i| {
            stage.ui.global::<Live>().set_mic(0.04 + 0.001 * (i % 7) as f32);
            stage.step(33)
        });
        assert_eq!(noise.sum::<u32>(), 0, "в тишине кадров нет");
    }),
];

fn main() {
    let _first = stage::start();
    slint::select_bundled_translation("ru").unwrap();
    let filter = std::env::args().nth(1).unwrap_or_default();
    let mut failed = 0;
    for (name, check) in CHECKS.iter().filter(|(name, _)| name.contains(&filter)) {
        let passed = std::panic::catch_unwind(check).is_ok();
        println!("{} {name}", if passed { "ok  " } else { "FAIL" });
        failed += !passed as i32;
    }
    std::process::exit(failed.min(1));
}

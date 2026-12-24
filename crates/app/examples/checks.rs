//! Проверки поведения без окна: `cargo run --example checks`, они же в `cargo test`.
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

fn with(pads: Vec<Pad>) -> (Stage, Log) {
    let stage = Stage::new(SIZE, pads);
    let log = Log::default();
    macro_rules! record {
        ($global:ty: $($on:ident $name:literal ($($arg:ident),*);)*) => {
            let global = stage.ui.global::<$global>();
            $( let l = log.clone();
               global.$on(move |$($arg),*| l.add([$name.to_string(), $($arg.to_string()),*].join(" "))); )*
        };
    }
    record!(Pads:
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
    );
    record!(Mixer:
        on_mic_toggled "mic" ();
        on_monitor_changed "monitor-changed" ();
        on_monitor_released "monitor-released" ();
        on_out_changed "out-changed" ();
        on_out_released "out-released" ();
        on_stop_all "stop-all" ();
    );
    record!(Editor:
        on_trim_changed "trim-changed" ();
        on_trim_released "trim-released" ();
        on_fades_changed "fades-changed" ();
        on_edited "edited" ();
        on_play_toggled "play" ();
        on_cancel "cancel" ();
        on_accept "accept" ();
    );
    record!(Hotkeys:
        on_capture "capture" (target);
        on_cancel "capture-cancel" ();
    );
    (stage, log)
}

fn point(x: f32, y: f32) -> LogicalPosition {
    LogicalPosition::new(x, y)
}

fn chord(stage: &Stage, modifier: Key, text: &str) {
    stage.send(WindowEvent::KeyPressed { text: modifier.into() });
    stage.key(text);
    stage.send(WindowEvent::KeyReleased { text: modifier.into() });
    stage.wait(50);
}

type Check = (&'static str, fn());

const CHECKS: &[Check] = &[
    ("плитка: нажали и увели указатель, up всё равно пришёл", || {
        let (stage, log) = stage();
        stage.press(100.0, 90.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["down 1"]);
        stage.hover(500.0, 560.0);
        assert_eq!(log.take(), [""; 0]);
        stage.release(500.0, 560.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["up 1"]);
    }),
    ("плитка с клавиатуры: Enter держит, автоповтор не срабатывает", || {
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
    }),
    ("поиск: Ctrl+F на обеих раскладках, Enter играет первый, Esc чистит", || {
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
    }),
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
    ("новая группа: Enter создаёт, клавиатура возвращается окну", || {
        let (stage, log) = stage();
        stage.click(566.0, 26.0);
        stage.key("Я");
        stage.key(Key::Return);
        assert_eq!(log.take(), ["group-created Я"]);
        stage.key("ж");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж");
        // Esc: ничего не создано, клавиатура снова у окна.
        let (stage, log) = with(common::pads());
        stage.click(566.0, 26.0);
        stage.key("Я");
        stage.key(Key::Escape);
        stage.key("ж");
        assert_eq!(log.take(), ["search"]);
    }),
    ("ползунок: changed на движение, released один раз, двойной щелчок возвращает", || {
        let (stage, log) = stage();
        let mixer = stage.ui.global::<Mixer>();
        stage.press(326.0, 570.0, PointerEventButton::Left);
        for x in [320.0, 300.0, 280.0] {
            stage.hover(x, 570.0);
        }
        stage.release(280.0, 570.0, PointerEventButton::Left);
        let calls = log.take();
        assert!(calls.iter().filter(|c| *c == "monitor-changed").count() >= 3, "{calls:?}");
        assert_eq!(calls.iter().filter(|c| *c == "monitor-released").count(), 1, "{calls:?}");
        assert_eq!(calls.last().unwrap(), "monitor-released");
        assert!(mixer.get_monitor_volume() < 0.6);
        for _ in 0..2 {
            stage.send(WindowEvent::PointerPressed { position: point(280.0, 570.0), button: PointerEventButton::Left });
            stage.send(WindowEvent::PointerReleased {
                position: point(280.0, 570.0),
                button: PointerEventButton::Left,
            });
        }
        stage.wait(50);
        assert_eq!(mixer.get_monitor_volume(), 1.0);
    }),
    ("редактор: пробел играет, Enter подтверждает, Esc закрывает", || {
        let (stage, log) = stage();
        stage.editor();
        stage.key(" ");
        stage.key(Key::Return);
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["play", "accept", "cancel"]);
        // В поле имени пробел: просто пробел.
        stage.click(260.0, 297.0);
        stage.key(" ");
        assert_eq!(log.take(), ["edited"]);
        assert!(stage.ui.global::<Editor>().get_name().contains(' '));
        stage.key(Key::Return);
        assert_eq!(log.take(), ["accept"]);
    }),
    ("редактор: ручки обрезки и фейда", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        // Захват в 7 px от линии: зона не меньше 16 px.
        stage.press(164.0, 170.0, PointerEventButton::Left);
        stage.hover(264.0, 170.0);
        stage.release(264.0, 170.0, PointerEventButton::Left);
        let start = editor.get_start();
        assert!((start - (0.14 + 100.0 / 812.0)).abs() < 0.004, "{start}");
        let calls = log.take();
        assert_eq!(calls.last().unwrap(), "trim-released");
        assert!(calls.contains(&"trim-changed".to_string()));

        let before = editor.get_fade_out_ms();
        stage.press(663.0, 92.0, PointerEventButton::Left);
        stage.hover(613.0, 92.0);
        stage.release(613.0, 92.0, PointerEventButton::Left);
        assert!(editor.get_fade_out_ms() > before + 200, "{before} -> {}", editor.get_fade_out_ms());
        assert!(log.take().contains(&"fades-changed".to_string()));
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
        stage.click(80.0, 104.0);
        let prefs = stage.ui.global::<Prefs>();
        assert!(prefs.get_page() == SettingsPage::Loudness);
        stage.key(Key::Escape);
        assert!(!prefs.get_open());
        // Клавиатура снова у главного экрана.
        stage.key("ж");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж");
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
        stage.click(260.0, 377.0);
        assert_eq!(log.take(), ["capture editor"]);
        stage.click(450.0, 52.0);
        assert_eq!(log.take(), ["capture-cancel"]);
    }),
    ("строки контроллера: число, имена и причины на своих местах", || {
        let (stage, _log) = stage();
        let tr = stage.ui.global::<Tr>();
        assert_eq!(tr.invoke_sounds_added(21), "Добавлен 21 звук");
        for (count, text) in [(1, "восстановлен 1 звук"), (3, "восстановлено 3 звука"), (25, "восстановлено 25 звуков")] {
            let line = tr.invoke_library_broken(count, "/a/b.json".into());
            assert_eq!(line, format!("Список звуков был повреждён, {text}. Прежний файл: /a/b.json"));
        }
        assert_eq!(tr.invoke_not_readable("а.mp3".into(), "нет доступа".into()), "Не удалось открыть «а.mp3»: нет доступа");
    }),
    ("500 звуков: колесо доводит до конца, строк в дереве мало", || {
        let pads: Vec<Pad> = (0..500).map(|i| common::pad(i, &format!("Звук {i}"), 1.0, "")).collect();
        let (stage, log) = with(pads);
        let started = std::time::Instant::now();
        let mut frames = 0;
        for _ in 0..400 {
            stage.send(WindowEvent::PointerScrolled { position: point(400.0, 300.0), delta_x: 0.0, delta_y: -40.0 });
            stage.wait(16);
            frames += 1;
        }
        println!("    кадр прокрутки: {:.1} мс", started.elapsed().as_secs_f64() * 1000.0 / frames as f64);
        stage.wait(500);
        // Последний ряд: 500 = 100 рядов по 5, внизу поле 12 px над панелью.
        stage.click(820.0, 500.0);
        assert_eq!(log.take(), ["down 499", "up 499"]);
        stage.key(Key::DownArrow);
        stage.key(Key::Home);
        stage.wait(300);
        stage.click(100.0, 90.0);
        assert_eq!(log.take(), ["down 0", "up 0"]);
    }),
    ("перерисовка: таймер трогает только своё", || {
        let (stage, _log) = stage();
        let total = SIZE.0 * SIZE.1 * 4;
        let share = |pixels: u32| pixels as f32 / total as f32;
        stage.play(2, 0.5, |_| {});
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "в покое кадров нет");

        stage.data.progress.set_row_data(2, 0.52);
        let painted = share(stage.draw());
        println!("    ход звука: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.03, "{painted}");

        stage.ui.global::<Live>().set_mic(0.5);
        let painted = share(stage.draw());
        println!("    уровень микрофона: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.005, "{painted}");

        let editor = stage.editor();
        editor.set_position(0.3);
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "в покое кадров нет");
        editor.set_position(0.31);
        let painted = share(stage.draw());
        println!("    курсор на волне: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.02, "{painted}");
        editor.set_gain_db(3.0);
        let painted = share(stage.draw());
        println!("    ползунок в редакторе: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.1, "{painted}");
        editor.set_open(false);

        stage.settings(SettingsPage::Devices);
        stage.ui.global::<Live>().set_mic(0.7);
        let painted = share(stage.draw());
        println!("    уровень в настройках: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.01, "{painted}");
        stage.ui.global::<Prefs>().set_mic_gain_db(3.0);
        println!("    ползунок в настройках: {:.2}% окна", share(stage.draw()) * 100.0);

        stage.settings(SettingsPage::Ducking);
        stage.ui.global::<Live>().set_voice_graph("M0 100 L0 50 L100 40 L100 100 Z".into());
        stage.ui.global::<Live>().set_duck_graph("M0 10 L100 40".into());
        let painted = share(stage.draw());
        println!("    график даккинга: {:.2}% окна", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.15, "{painted}");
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

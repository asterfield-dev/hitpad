//! Данные-пустышки для preview и shots. Здесь же видно, как контроллеру
//! заполнять глобалы.

pub mod wave;

use crate::*;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;

pub struct Data {
    pub pads: Rc<VecModel<Pad>>,
    pub progress: Rc<VecModel<f32>>,
}

const NAMES: [(&str, f32, &str); 24] = [
    ("Барабанная дробь", 4.2, "⌘1"),
    ("Сверчки", 6.8, "⌘2"),
    ("Грустный тромбон", 3.1, "⌘3"),
    ("Аплодисменты", 7.4, ""),
    ("Гудок", 1.2, "⌘⇧H"),
    ("Вжух", 0.6, ""),
    ("Airhorn", 1.9, "F9"),
    ("Bruh", 0.8, "F10"),
    ("Windows XP, выключение", 3.4, ""),
    ("Стекло разбилось", 1.4, ""),
    ("Звонок в дверь", 2.3, ""),
    ("Кот требует еды", 5.0, "⌥K"),
    ("Скрип двери", 2.7, ""),
    ("Музыка из лифта", 84.0, "⌘⇧L"),
    ("Смех за кадром", 3.9, ""),
    ("Пауза перед ответом", 12.5, ""),
    ("Record scratch", 1.1, "F8"),
    ("Запись включена", 0.9, ""),
    ("Фанфары", 5.6, "⌘4"),
    ("Гром", 8.2, ""),
    ("Шёпот", 2.0, ""),
    ("Выстрел из пробки", 0.5, ""),
    ("Печатная машинка", 11.0, ""),
    ("Финальный аккорд", 6.1, "⌘0"),
];

pub fn pad(id: i32, name: &str, seconds: f32, hotkey: &str) -> Pad {
    Pad {
        id,
        name: name.into(),
        hotkey: hotkey.into(),
        seconds,
        gain_db: 0.0,
        mode: PlayMode::Restart,
        looped: false,
        favorite: false,
        playing: false,
        paused: false,
        preview: false,
    }
}

pub fn pads() -> Vec<Pad> {
    let mut list: Vec<Pad> =
        NAMES.iter().enumerate().map(|(i, (name, sec, key))| pad(i as i32 + 1, name, *sec, key)).collect();
    list[1].looped = true;
    list[1].mode = PlayMode::Toggle;
    list[2].favorite = true;
    list[2].gain_db = -4.5;
    list[6].favorite = true;
    list[6].gain_db = 3.0;
    list[11].mode = PlayMode::Hold;
    list[13].looped = true;
    list[13].favorite = true;
    list[13].mode = PlayMode::Pause;
    list
}

pub fn strings(list: &[&str]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(list.iter().map(|s| SharedString::from(*s)).collect::<Vec<_>>()))
}

fn hotkey(text: &str, conflict: &str) -> Hotkey {
    Hotkey { text: text.into(), conflict: conflict.into() }
}

/// Заполняет все глобалы и возвращает модели, которые дальше меняются на ходу.
pub fn fill(ui: &AppWindow, list: Vec<Pad>) -> Data {
    let data =
        Data { progress: Rc::new(VecModel::from(vec![0.0; list.len()])), pads: Rc::new(VecModel::from(list)) };
    let tr = ui.global::<Tr>();

    let pads = ui.global::<Pads>();
    pads.set_items(data.pads.clone().into());
    pads.set_progress(data.progress.clone().into());
    pads.set_total(data.pads.row_count() as i32);
    pads.set_groups(ModelRc::new(VecModel::from(vec![
        Group { id: 0, name: "Мемы".into() },
        Group { id: 1, name: "Игры".into() },
        Group { id: 2, name: "Стрим".into() },
    ])));

    let live = ui.global::<Live>();
    live.set_mic(0.46);
    live.set_threshold(0.42);
    live.set_speaking(true);
    live.set_duck_db(-12.0);
    let (voice, duck) = graphs();
    live.set_voice_graph(voice);
    live.set_duck_graph(duck);

    let prefs = ui.global::<Prefs>();
    prefs.set_mics(strings(&[
        &tr.invoke_system_device("MacBook Pro".into()),
        "MacBook Pro",
        "Rode NT-USB Mini",
        "AirPods Pro",
        &tr.invoke_device_off(),
    ]));
    prefs.set_outputs(strings(&[
        &tr.invoke_system_device("Sennheiser HD 560S".into()),
        "Sennheiser HD 560S",
        "Динамики MacBook Pro",
        &tr.invoke_device_off(),
    ]));
    prefs.set_languages(strings(&[&tr.invoke_system_language(), "Русский", "English"]));
    prefs.set_data_dir("~/Library/Application Support/kvak".into());
    prefs.set_data_mb(212.0);
    prefs.set_memory_mb(38.0);
    prefs.set_version("0.1.0-alpha.1".into());
    prefs.set_key_stop_all(hotkey("⌘⇧.", ""));
    prefs.set_key_mic(hotkey("⌘⇧M", ""));
    prefs.set_key_show(hotkey("", ""));
    prefs.set_key_duck(hotkey("F9", "Airhorn"));
    let keys: Vec<SoundHotkey> = data
        .pads
        .iter()
        .filter(|p| !p.hotkey.is_empty())
        .map(|p| SoundHotkey {
            id: p.id,
            hotkey: hotkey(&p.hotkey, if p.hotkey == "F9" { "Даккинг" } else { "" }),
            name: p.name,
        })
        .collect();
    prefs.set_sound_keys(ModelRc::new(VecModel::from(keys)));

    let editor = ui.global::<Editor>();
    editor.set_groups(strings(&[&tr.invoke_no_group(), "Мемы", "Игры", "Стрим"]));
    editor.set_group(1);
    editor.set_name("Грустный тромбон".into());
    editor.set_hotkey(hotkey("⌘3", ""));
    editor.set_total_seconds(4.3);
    editor.set_start(0.14);
    editor.set_end(0.86);
    editor.set_fade_in_ms(5);
    editor.set_fade_out_ms(420);
    editor.set_measured(true);
    editor.set_lufs_was(-9.3);
    editor.set_lufs_will(-18.0);
    let weak = ui.as_weak();
    editor.on_wave_resized(move |width, height| {
        let ui = weak.unwrap();
        let scale = ui.window().scale_factor();
        let image = wave::render(&wave::sample(), (width * scale) as u32, (height * scale) as u32, scale);
        ui.global::<Editor>().set_wave(image);
    });
    data
}

/// Последние секунды голоса и приглушения как команды SVG path в поле 100×100.
fn graphs() -> (SharedString, SharedString) {
    use std::fmt::Write;
    let voice = |x: f32| {
        let phrase = ((x * 0.085).sin() * 1.6).clamp(0.0, 1.0);
        let syllables = 0.72 + 0.28 * (x * 1.7).sin() * (x * 0.63).cos();
        (0.06 + 0.66 * phrase * syllables).clamp(0.0, 1.0)
    };
    let mut fill = String::from("M0 100");
    let mut line = String::new();
    let mut gain = 0.0f32;
    for i in 0..=150 {
        let x = i as f32 / 1.5;
        let level = voice(x);
        let _ = write!(fill, " L{x:.1} {:.1}", 100.0 - level * 100.0);
        gain += (if level > 0.42 { 1.0 - gain } else { -gain }) * if level > 0.42 { 0.35 } else { 0.08 };
        let _ = write!(line, "{}{x:.1} {:.1}", if i == 0 { 'M' } else { 'L' }, gain * 45.0);
    }
    fill.push_str(" L100 100 Z");
    (fill.into(), line.into())
}

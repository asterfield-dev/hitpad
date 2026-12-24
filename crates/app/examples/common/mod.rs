//! Данные-пустышки для preview и shots. Здесь же видно, как контроллеру
//! заполнять глобалы.
#![allow(dead_code)] // модуль общий, каждому примеру нужна своя часть

pub mod wave;

use crate::*;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;

pub struct Data {
    pub pads: Rc<VecModel<Pad>>,
    pub progress: Rc<VecModel<f32>>,
}

impl Data {
    fn new(list: Vec<Pad>) -> Self {
        Self { progress: Rc::new(VecModel::from(vec![0.0; list.len()])), pads: Rc::new(VecModel::from(list)) }
    }

    /// Глобалы у каждого окна свои, поэтому модели отдаём каждому.
    fn show(&self, pads: &Pads, live: &Live) {
        pads.set_items(self.pads.clone().into());
        pads.set_progress(self.progress.clone().into());
        pads.set_total(self.pads.row_count() as i32);
        pads.set_favorites(self.pads.iter().filter(|pad| pad.favorite).count() as i32);
        live.set_mic(0.46);
    }

    pub fn play(&self, index: usize, progress: f32, change: impl FnOnce(&mut Pad)) {
        let mut pad = self.pads.row_data(index).unwrap();
        pad.playing = true;
        change(&mut pad);
        self.pads.set_row_data(index, pad);
        self.progress.set_row_data(index, progress);
    }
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

/// Мини-панель: избранные первыми.
pub fn fill_mini(ui: &MiniWindow, mut list: Vec<Pad>) -> Data {
    list.sort_by_key(|pad| !pad.favorite);
    let data = Data::new(list);
    data.show(&ui.global(), &ui.global());
    data
}

/// Заполняет все глобалы и возвращает модели, которые дальше меняются на ходу.
pub fn fill(ui: &AppWindow, list: Vec<Pad>) -> Data {
    let data = Data::new(list);
    data.show(&ui.global(), &ui.global());
    let tr = ui.global::<Tr>();

    let pads = ui.global::<Pads>();
    pads.set_groups(ModelRc::new(VecModel::from(vec![
        Group { id: 0, name: "Мемы".into(), count: 9 },
        Group { id: 1, name: "Игры".into(), count: 5 },
        Group { id: 2, name: "Стрим".into(), count: 12 },
    ])));

    let live = ui.global::<Live>();
    live.set_threshold(0.42);
    live.set_speaking(true);
    live.set_duck_db(-12.0);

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
    prefs.set_language_name("Русский".into());
    prefs.set_data_dir("~/Library/Application Support/kvak".into());
    prefs.set_data_mb(212.0);
    prefs.set_memory_mb(38.0);
    prefs.set_version("0.1.0-alpha.1".into());
    prefs.set_key_stop_all(hotkey("⌘⇧.", ""));
    prefs.set_key_mic(hotkey("⌘⇧M", ""));
    prefs.set_key_show(hotkey("", ""));
    prefs.set_key_mini(hotkey("⌥Space", ""));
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

    let weak = ui.as_weak();
    ui.global::<Dots>().on_placed(move |width, height| {
        let ui = weak.unwrap();
        let scale = ui.window().scale_factor();
        let px = |length: f32| (length * scale).round() as u32;
        ui.global::<Dots>().set_still(dots(px(width), px(height), scale, false));
    });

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
    editor.on_bars_wanted(move |count| show_bars(&weak.unwrap(), wave::sample(count as usize)));
    data
}

/// Stands in for src/dots.rs, which needs the whole program: the same step, dots smaller to the edges.
pub fn dots(width: u32, height: u32, scale: f32, rings: bool) -> slint::Image {
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(width, height);
    let step = (12.0 * scale).round();
    // What does not fill a whole step is left empty on both sides.
    let start = |size: u32| (size as f32 % step / 2.0).floor();
    let start = (start(width), start(height));
    let middle = (width as f32 / 2.0, height as f32 / 2.0);
    for (at, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((at as u32 % width.max(1)) as f32 + 0.5, (at as u32 / width.max(1)) as f32 + 0.5);
        let dot = (
            start.0 + (((x - start.0) / step).floor() + 0.5) * step,
            start.1 + (((y - start.1) / step).floor() + 0.5) * step,
        );
        let away = (dot.0 - middle.0).hypot(dot.1 - middle.1) / scale;
        let near = (1.0 - away / 620.0).max(0.0);
        let wave = if rings {
            ((away / 150.0 * std::f32::consts::TAU).cos() * 0.5 + 0.5).powi(2)
        } else {
            0.55 * near
        };
        let radius = (1.0 + 3.6 * wave * near) * scale;
        let a = ((radius - (x - dot.0).hypot(y - dot.1) + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
        *pixel = slint::Rgba8Pixel::new(a, a, a, a);
    }
    slint::Image::from_rgba8_premultiplied(buffer)
}

pub fn show_bars(ui: &AppWindow, bars: Vec<f32>) {
    ui.global::<Editor>().set_bars(ModelRc::new(VecModel::from(bars)));
}

/// How loud the voice is at the second `t`: a phrase of a second and a half, then a second of silence.
pub fn voice(t: f32) -> f32 {
    let phase = t % 2.6;
    let phrase = if phase < 1.5 { (phase / 1.5 * std::f32::consts::PI).sin().powf(0.35) } else { 0.0 };
    let syllables = 0.74 + 0.26 * (t * 17.0).sin() * (t * 7.3).cos();
    0.12 + 0.03 * (t * 31.0).sin() + 0.62 * phrase * syllables
}

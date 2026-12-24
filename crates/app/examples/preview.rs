// SPDX-License-Identifier: Apache-2.0
//! A real window with mock data: `cargo run --example preview`.
//! No sound, no files are touched; the rest behaves as in the app.

mod common;

use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

const TICK: Duration = Duration::from_millis(33);

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    slint::select_bundled_translation("ru").expect("Russian is built in");
    let data = common::fill(&ui, common::pads());
    connect_pads(&ui, &data);
    connect_editor(&ui);
    connect_hotkeys(&ui);
    let clock = Timer::default();
    clock.start(TimerMode::Repeated, TICK, tick(&ui, &data));
    ui.run()
}

fn connect_pads(ui: &AppWindow, data: &common::Data) {
    let pads = ui.global::<Pads>();
    // A press turns on and off: the modes of a repeated press live in the engine.
    let (weak, list, progress) = (ui.as_weak(), data.pads.clone(), data.progress.clone());
    pads.on_down(move |id| {
        let Some(row) = list.iter().position(|p| p.id == id) else { return };
        let mut pad = list.row_data(row).unwrap();
        pad.playing = !pad.playing;
        list.set_row_data(row, pad);
        progress.set_row_data(row, 0.0);
        weak.unwrap().global::<Mixer>().set_playing(list.iter().any(|p| p.playing));
    });
    let (weak, list) = (ui.as_weak(), data.pads.clone());
    ui.global::<Mixer>().on_stop_all(move || {
        for (row, mut pad) in list.iter().enumerate().filter(|(_, p)| p.playing).collect::<Vec<_>>() {
            pad.playing = false;
            list.set_row_data(row, pad);
        }
        weak.unwrap().global::<Mixer>().set_playing(false);
    });

    let (weak, list, progress) = (ui.as_weak(), data.pads.clone(), data.progress.clone());
    let refill = move || {
        let ui = weak.unwrap();
        let pads = ui.global::<Pads>();
        let query = pads.get_query().to_lowercase();
        let found: Vec<Pad> = common::pads()
            .into_iter()
            .filter(|p| p.name.to_lowercase().contains(&query))
            .filter(|p| pads.get_group() != -2 || p.favorite)
            .collect();
        progress.set_vec(vec![0.0; found.len()]);
        list.set_vec(found);
    };
    pads.on_search(refill.clone());
    pads.on_group_picked(refill);

    let (weak, list) = (ui.as_weak(), data.pads.clone());
    pads.on_edit(move |id| {
        let ui = weak.unwrap();
        let editor = ui.global::<Editor>();
        editor.set_name(list.iter().find(|p| p.id == id).map(|p| p.name).unwrap_or_default());
        editor.set_is_new(false);
        editor.set_open(true);
    });
    let weak = ui.as_weak();
    pads.on_add(move || {
        let ui = weak.unwrap();
        ui.global::<Editor>().set_is_new(true);
        ui.global::<Editor>().set_open(true);
    });
    let (weak, list, progress) = (ui.as_weak(), data.pads.clone(), data.progress.clone());
    pads.on_remove(move |id| {
        let Some(row) = list.iter().position(|p| p.id == id) else { return };
        let ui = weak.unwrap();
        let tr = ui.global::<Tr>();
        let pad = list.remove(row);
        progress.remove(row);
        let toast = Toast {
            id,
            text: tr.invoke_sound_removed(pad.name),
            action: tr.invoke_undo(),
            error: false,
            leaving: false,
        };
        ui.global::<Toasts>().set_items(ModelRc::new(VecModel::from(vec![toast])));
    });
    let weak = ui.as_weak();
    let hide = move |_| weak.unwrap().global::<Toasts>().set_items(ModelRc::default());
    ui.global::<Toasts>().on_act(hide.clone());
    ui.global::<Toasts>().on_dismiss(hide);
}

fn connect_editor(ui: &AppWindow) {
    let editor = ui.global::<Editor>();
    let weak = ui.as_weak();
    let close = move || weak.unwrap().global::<Editor>().set_open(false);
    editor.on_cancel(close.clone());
    editor.on_accept(close);
    let weak = ui.as_weak();
    editor.on_play_toggled(move || {
        let ui = weak.unwrap();
        let editor = ui.global::<Editor>();
        let playing = !editor.get_playing();
        editor.set_playing(playing);
        if playing && editor.get_position() < 0.0 {
            editor.set_position(editor.get_start());
        }
    });
    let weak = ui.as_weak();
    editor.on_seek(move |at| weak.unwrap().global::<Editor>().set_position(at));
}

fn connect_hotkeys(ui: &AppWindow) {
    let keys = ui.global::<Hotkeys>();
    let weak = ui.as_weak();
    keys.on_capture(move |target| weak.unwrap().global::<Hotkeys>().set_capturing(target));
    let weak = ui.as_weak();
    keys.on_cancel(move || weak.unwrap().global::<Hotkeys>().set_capturing("".into()));
}

/// The progress of sounds, the microphone level and the cursor on the wave.
fn tick(ui: &AppWindow, data: &common::Data) -> impl FnMut() + 'static {
    let weak = ui.as_weak();
    let (list, progress) = (Rc::clone(&data.pads), Rc::clone(&data.progress));
    let mut time = 0.0f32;
    move || {
        let ui = weak.unwrap();
        let step = TICK.as_secs_f32();
        time += step;
        for (row, pad) in list.iter().enumerate().filter(|(_, p)| p.playing && !p.paused) {
            let part = progress.row_data(row).unwrap_or(0.0) + step / pad.seconds;
            progress.set_row_data(row, part.fract());
        }
        let voice = (time * 0.9).sin().max(0.0) * (0.6 + 0.3 * (time * 11.0).sin());
        ui.global::<Live>().set_mic(voice);

        let editor = ui.global::<Editor>();
        if editor.get_playing() {
            let at = editor.get_position() + step / editor.get_total_seconds();
            let ended = at >= editor.get_end();
            editor.set_position(if ended { -1.0 } else { at });
            editor.set_playing(!ended);
        }
    }
}

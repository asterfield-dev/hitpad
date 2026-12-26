// SPDX-License-Identifier: Apache-2.0
//! How the window behaves, without a window: `cargo run -p hitpad --example checks [part of a name]`.
//! Each check presses the mouse and the keys as a person does, and looks at what reaches Rust.

mod common;
#[cfg(target_os = "macos")]
#[path = "../src/keys/layout.rs"]
mod layout;
#[path = "common/stage.rs"]
mod stage;

use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model};
use stage::Stage;
use std::cell::RefCell;
use std::rc::Rc;

slint::include_modules!();

const SIZE: (u32, u32) = (900, 600);

/// Writes down the callbacks in the order they come.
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

/// A stage where each callback writes its name into the log.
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
        on_inline_install "inline" ();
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
        on_tap "tap" (id);
        on_pick "pick" (id);
        on_placed "placed" (id, at);
        on_moved "moved" (id, group);
        on_favorite_toggled "favorite" (id);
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
        on_reset "reset" ();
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
        on_unbind_others "unbind-others" (target);
    );
    record!(stage log Toasts:
        on_act "act" (id);
        on_held "held" (id, on);
    );
    (stage, log)
}

/// The handle of the first tile, and of the first row of the list.
const GRIP: (f32, f32) = (172.0, 74.0);

/// Takes the sound by its handle and leads it there in steps, as a hand does.
fn carry(stage: &Stage, from: (f32, f32), to: (f32, f32)) {
    stage.press(from.0, from.1, PointerEventButton::Left);
    for step in 1..=5 {
        let part = step as f32 / 5.0;
        stage.hover(from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
    }
}

fn wheel(stage: &Stage, x: f32, y: f32, by: f32) {
    stage.send(WindowEvent::PointerScrolled { position: point(x, y), delta_x: 0.0, delta_y: by });
    stage.wait(50);
}

/// The field answers a capture as Rust does.
fn answer_capture(stage: &Stage, log: &Log) {
    let (weak, l) = (stage.ui.as_weak(), log.clone());
    stage.ui.global::<Hotkeys>().on_capture(move |target| {
        l.add(format!("capture {target}"));
        weak.unwrap().global::<Hotkeys>().set_capturing(target);
    });
    let (weak, l) = (stage.ui.as_weak(), log.clone());
    stage.ui.global::<Hotkeys>().on_cancel(move || {
        l.add("capture-cancel");
        weak.unwrap().global::<Hotkeys>().set_capturing("".into());
    });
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

/// Pulls and lets go as the system does: from there on it moves the window, and no release comes.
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

/// What stands on these keys in a layout of the system. Nothing is switched on or off.
#[cfg(target_os = "macos")]
fn letters(layout: &std::ffi::CStr, keys: &[&str]) -> Vec<String> {
    use std::ffi::{c_char, c_void};
    type Ref = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyInputSourceID: Ref;
        fn TISCreateInputSourceList(properties: Ref, all: u8) -> Ref;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: [usize; 6];
        static kCFTypeDictionaryValueCallBacks: [usize; 5];
        fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
        fn CFDictionaryCreate(
            allocator: Ref,
            keys: *const Ref,
            values: *const Ref,
            count: isize,
            of_keys: *const [usize; 6],
            of_values: *const [usize; 5],
        ) -> Ref;
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    }
    // SAFETY: the checks run in the main thread. The objects are never released, so they live.
    unsafe {
        let none = std::ptr::null();
        let id = CFStringCreateWithCString(none, layout.as_ptr(), UTF8);
        let (of_keys, of_values) =
            (&raw const kCFTypeDictionaryKeyCallBacks, &raw const kCFTypeDictionaryValueCallBacks);
        let wanted = CFDictionaryCreate(none, &kTISPropertyInputSourceID, &id, 1, of_keys, of_values);
        let found = TISCreateInputSourceList(wanted, 1);
        assert!(!found.is_null() && CFArrayGetCount(found) == 1, "no layout {layout:?}");
        let layout = CFArrayGetValueAtIndex(found, 0);
        keys.iter().map(|key| layout::system::letter_in(layout, key).unwrap_or_default()).collect()
    }
}

type Check = (&'static str, fn());

const CHECKS: &[Check] = &[
    ("tile: pressed, the pointer led away, up still comes", || {
        let (stage, log) = stage();
        stage.press(100.0, 90.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["down 1"]);
        stage.hover(500.0, 560.0);
        assert_eq!(log.take(), [""; 0]);
        stage.release(500.0, 560.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["up 1"]);
    }),
    ("tile with Shift: chosen and not played, with the mouse and with Enter", || {
        let (stage, log) = stage();
        stage.send(WindowEvent::KeyPressed { text: Key::Shift.into() });
        stage.click(100.0, 90.0);
        stage.click(300.0, 90.0);
        stage.key(Key::DownArrow);
        stage.key(Key::Return);
        assert_eq!(log.take(), ["pick 1", "pick 2", "pick 2"]);
        stage.send(WindowEvent::KeyReleased { text: Key::Shift.into() });
        stage.click(100.0, 90.0);
        assert_eq!(log.take(), ["down 1", "up 1"]);
    }),
    ("tile carried by its handle: to another place, to a group, given up", || {
        let (stage, log) = stage();
        let drop = |to: (f32, f32)| {
            carry(&stage, GRIP, to);
            stage.release(to.0, to.1, PointerEventButton::Left);
            log.take()
        };
        assert_eq!(drop((400.0, 90.0)), ["placed 1 2"], "the left half of the third tile");
        assert_eq!(drop((500.0, 90.0)), ["placed 1 3"], "the right half of it");
        assert_eq!(drop((850.0, 510.0)), ["placed 1 24"], "beyond the last one");
        assert_eq!(drop((260.0, 30.0)), ["moved 1 0"]);
        assert_eq!(drop((150.0, 30.0)), ["favorite 1"]);
        assert_eq!(drop((40.0, 30.0)), [""; 0], "all sounds are shown, there is nothing to leave");
        assert_eq!(drop((600.0, 564.0)), [""; 0], "the bottom bar takes nothing");
        stage.ui.global::<Pads>().set_group(0);
        assert_eq!(drop((260.0, 30.0)), [""; 0], "it is in this group already");
        assert_eq!(drop((40.0, 30.0)), ["moved 1 -1"], "out of the group");

        carry(&stage, GRIP, (500.0, 90.0));
        stage.key(Key::Escape);
        stage.release(500.0, 90.0, PointerEventButton::Left);
        assert_eq!(log.take(), [""; 0]);
        // A mere click plays, and the rest of the tile plays at the press.
        stage.click(GRIP.0, GRIP.1);
        assert_eq!(log.take(), ["tap 1"]);
        carry(&stage, (100.0, 110.0), (500.0, 110.0));
        assert_eq!(log.take(), ["down 1"]);
        stage.release(500.0, 110.0, PointerEventButton::Left);
        log.take();
        // Found sounds have an order of their own: there is no handle.
        stage.ui.global::<Pads>().set_query("a".into());
        stage.click(GRIP.0, GRIP.1);
        assert_eq!(log.take(), ["down 1", "up 1"]);
    }),
    ("row carried by its handle, the list scrolls at its edge", || {
        let (stage, log) = stage();
        stage.ui.global::<Pads>().set_as_list(true);
        stage.wait(300);
        // The first row has a key of its own, and the handle stands before it.
        stage.hover(300.0, 80.0);
        let grip = (830.0, 80.0);
        carry(&stage, grip, (300.0, 160.0));
        stage.release(300.0, 160.0, PointerEventButton::Left);
        let calls = log.take();
        assert!(calls == ["placed 1 2"] || calls == ["placed 1 3"], "{calls:?}");
        carry(&stage, grip, (300.0, 520.0));
        stage.wait(3000);
        stage.release(300.0, 520.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["placed 1 24"], "the last row has come up");
    }),
    ("key of a tile: a press asks for a new one, any other gives up", || {
        let (stage, log) = stage();
        answer_capture(&stage, &log);
        let key = (178.0, 143.0);
        stage.click(key.0, key.1);
        assert_eq!(log.take(), ["capture sound:1"]);
        stage.click(key.0, key.1);
        assert_eq!(log.take(), ["capture-cancel"], "once more on the same key");
        stage.click(key.0, key.1);
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["capture sound:1", "capture-cancel"]);
        // The window has the keyboard again.
        stage.key("ж");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж");
        stage.ui.global::<Pads>().set_query("".into());
        log.take();
        // Rust has caught a key.
        stage.click(key.0, key.1);
        stage.ui.global::<Hotkeys>().set_capturing("".into());
        stage.wait(50);
        stage.key("ж");
        assert_eq!(log.take(), ["capture sound:1", "search"]);
        // Another tile plays and ends the waiting.
        stage.click(key.0, key.1);
        stage.click(300.0, 90.0);
        assert_eq!(log.take(), ["capture sound:1", "capture-cancel", "down 2", "up 2"]);
    }),
    ("tile at the end of its sound: full to the edge, and then it fades", || {
        let (stage, _log) = stage();
        let (left, right) = (|| stage.pixel(20.0, 100.0), || stage.pixel(184.0, 100.0));
        let empty = right();
        stage.play(0, 0.9, |_| {});
        stage.wait(100);
        let solid = left();
        assert!(right() == empty && solid != empty);
        stage.data.progress.set_row_data(0, 1.0);
        stage.step(33);
        assert_eq!(right(), solid, "the last piece");
        stage.play(0, 0.0, |pad| pad.playing = false);
        stage.step(33);
        assert!(right() == left() && right() != empty, "all of it fades, and not only a part");
        stage.wait(300);
        assert_eq!((left(), right()), (empty, empty));
    }),
    ("tile by the keyboard: Enter holds, the repeat of the key does nothing", || {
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
    ("search: Ctrl+F in both layouts, Enter plays the first one, Esc clears", || {
        for letter in ["f", "а"] {
            let (stage, log) = stage();
            let pads = stage.ui.global::<Pads>();
            chord(&stage, Key::Control, letter);
            assert_eq!(pads.get_query(), "", "the combination itself does not get into the field");
            stage.key("ы");
            assert_eq!(pads.get_query(), "ы");
            assert_eq!(log.take(), ["search"]);
            stage.key(Key::Return);
            assert_eq!(log.take(), ["tap 1"]);
            stage.key(Key::Escape);
            assert_eq!(pads.get_query(), "");
            assert_eq!(log.take(), ["search"]);
            // An empty field gives the keyboard back to the tiles.
            stage.key(Key::Escape);
            stage.key(Key::Return);
            assert_eq!(log.take(), ["down 1", "up 1"]);
        }
    }),
    ("search: typing without the focus, Esc on the tiles clears the query", || {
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
    ("fewer sounds found: Enter does not press the one that is gone", || {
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
    ("new group: Enter makes it, the keyboard goes back to the window", || {
        let (stage, log) = stage();
        stage.click(464.0, 30.0);
        stage.key("Я");
        stage.key(Key::Return);
        assert_eq!(log.take(), ["group-created Я"]);
        stage.key("ж");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж");
        // Esc: nothing is made, the window has the keyboard again.
        let (stage, log) = with(common::pads());
        stage.click(464.0, 30.0);
        stage.key("Я");
        stage.key(Key::Escape);
        stage.key("ж");
        assert_eq!(log.take(), ["search"]);
    }),
    ("slider: changed as it moves, released once, a double click puts it back", || {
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
    }),
    ("editor: space plays, Enter accepts, Esc closes", || {
        let (stage, log) = stage();
        stage.editor();
        stage.key(" ");
        stage.key(Key::Return);
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["play", "accept", "cancel"]);
        // In the field of the name a space is just a space.
        stage.click(260.0, 291.0);
        stage.key(" ");
        assert_eq!(log.take(), ["edited"]);
        assert!(stage.ui.global::<Editor>().get_name().contains(' '));
        stage.key(Key::Return);
        assert_eq!(log.take(), ["accept"]);
    }),
    ("editor: space plays wherever the focus is", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        let (looped, solo) = (editor.get_looped(), editor.get_solo());
        for _ in 0..60 {
            stage.key(Key::Tab);
            stage.key(" ");
        }
        let calls = log.take();
        let plays = calls.iter().filter(|c| *c == "play").count();
        // Only the name takes it, once in every round.
        assert!(plays >= 54 && calls.iter().all(|c| c == "play" || c == "edited"), "{plays}: {calls:?}");
        assert_eq!((editor.get_looped(), editor.get_solo()), (looped, solo));
    }),
    ("a number: the wheel and a pull change it, a click is for typing", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        let (x, y) = (640.0, 391.0);
        stage.hover(x, y);
        wheel(&stage, x, y, 60.0);
        assert_eq!(editor.get_fade_in_ms(), 25);
        wheel(&stage, x, y, -30.0);
        assert_eq!(editor.get_fade_in_ms(), 15);
        for _ in 0..3 {
            wheel(&stage, x, y, -60.0);
        }
        assert_eq!(editor.get_fade_in_ms(), 0, "the limits hold");
        log.take();
        stage.press(x, y, PointerEventButton::Left);
        for (dx, dy, value) in
            [(2.0, 0.0, 0), (20.0, 0.0, 50), (20.0, -20.0, 100), (-30.0, 0.0, 0), (8.0, 0.0, 20)]
        {
            stage.hover(x + dx, y + dy);
            assert_eq!(editor.get_fade_in_ms(), value);
        }
        stage.release(x + 8.0, y, PointerEventButton::Left);
        assert_eq!(log.take(), ["fades-changed"; 4]);
        // The pull has not left the field open for typing, and a click does.
        stage.key("7");
        assert_eq!(editor.get_fade_in_ms(), 20);
        stage.click(x, y);
        stage.key("7");
        assert_eq!(editor.get_fade_in_ms(), 7);
        wheel(&stage, x, y, 60.0);
        assert_eq!(editor.get_fade_in_ms(), 27, "the wheel works while it is typed too");
        editor.set_open(false);
        log.take();

        let prefs = stage.ui.global::<Prefs>();
        stage.settings(SettingsPage::Playback);
        stage.press(770.0, 366.0, PointerEventButton::Left);
        stage.hover(790.0, 366.0);
        stage.hover(810.0, 366.0);
        assert_eq!(prefs.get_new_fade_out_ms(), 130);
        assert_eq!(log.take(), [""; 0], "nothing is written while it is pulled");
        stage.release(810.0, 366.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["committed"]);
    }),
    ("a page that scrolls does not turn the numbers it brings under the pointer", || {
        // The numbers of the fades stand below what is seen, and go up through the pointer.
        let stage = Stage::new((640, 420), common::pads());
        let editor = stage.editor();
        let (x, y) = (275.0, 300.0);
        stage.hover(x, y);
        for pause in [16, 400].repeat(20) {
            stage.send(WindowEvent::PointerScrolled { position: point(x, y), delta_x: 0.0, delta_y: -10.0 });
            stage.wait(pause);
            assert_eq!((editor.get_fade_in_ms(), editor.get_fade_out_ms()), (5, 420));
        }
    }),
    ("a message at the bottom knows that the pointer is over it, also over its button", || {
        let (stage, log) = stage();
        let toast = Toast { id: 5, text: "Text".into(), action: "Undo".into(), error: false, leaving: false };
        stage.ui.global::<Toasts>().set_items(Rc::new(slint::VecModel::from(vec![toast])).into());
        stage.wait(300);
        stage.hover(400.0, 500.0);
        assert_eq!(log.take(), ["held 5 true"]);
        stage.hover(455.0, 500.0);
        assert_eq!(log.take(), [""; 0], "over the button it is still over the message");
        stage.click(455.0, 500.0);
        assert_eq!(log.take(), ["act 5"]);
        stage.hover(400.0, 300.0);
        assert_eq!(log.take(), ["held 5 false"]);
    }),
    ("a hotkey used twice: the link in the sheet and the button in the settings", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        editor.set_hotkey(Hotkey { text: "F9".into(), conflict: "Airhorn".into() });
        stage.wait(50);
        stage.click(395.0, 412.0);
        assert_eq!(log.take(), ["unbind-others editor"]);
        editor.set_open(false);
        stage.settings(SettingsPage::Hotkeys);
        // The ducking and a sound share F9 here.
        stage.click(540.0, 381.0);
        assert_eq!(log.take(), ["unbind-others duck"]);
    }),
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
    ("editor: the next file shows its own mode, though the last one was pressed by hand", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        let hold = (827.0, 452.0);
        stage.click(hold.0, hold.1);
        assert!(editor.get_mode() == PlayMode::Hold);
        // The sheet stays, Rust fills it for the next file.
        editor.set_mode(PlayMode::Restart);
        stage.wait(300);
        log.take();
        stage.click(hold.0, hold.1);
        assert!(editor.get_mode() == PlayMode::Hold, "the cell only looked chosen");
        assert_eq!(log.take(), ["edited"]);
    }),
    ("settings: a choice pressed by hand still follows a command", || {
        let (stage, _log) = stage();
        let prefs = stage.ui.global::<Prefs>();
        stage.settings(SettingsPage::Look);
        for _ in 0..2 {
            stage.click(787.0, 280.0);
            assert!(prefs.get_compact());
            stage.click(440.0, 126.0);
            assert!(prefs.get_theme() == ThemeMode::Dark);
            prefs.set_compact(false);
            prefs.set_theme(ThemeMode::Light);
            stage.wait(300);
        }
        stage.settings(SettingsPage::Playback);
        for _ in 0..2 {
            prefs.set_new_mode(PlayMode::Restart);
            stage.wait(50);
            stage.click(700.0, 216.0);
            stage.key(Key::DownArrow);
            stage.key(Key::Return);
            assert!(prefs.get_new_mode() == PlayMode::Overlap, "the list began at another row");
        }
    }),
    ("a typed number applies at once and stays with its file", || {
        let (stage, log) = stage();
        let editor = stage.editor();
        let fade_in = (640.0, 391.0);
        stage.click(fade_in.0, fade_in.1);
        // Nothing jumps under the fingers: every next digit goes after the last one.
        for (digit, value) in [("2", 2), ("5", 25), ("0", 250)] {
            stage.key(digit);
            assert_eq!(editor.get_fade_in_ms(), value);
        }
        assert_eq!(log.take(), ["fades-changed"; 3]);
        // The button does not take the focus from the field.
        stage.click(832.0, 557.0);
        assert_eq!(log.take(), ["accept"]);
        assert_eq!(editor.get_fade_in_ms(), 250);
        // The next file comes to the same sheet, and the field is left only now.
        editor.set_fade_in_ms(5);
        stage.wait(50);
        stage.key(Key::Tab);
        assert_eq!(editor.get_fade_in_ms(), 5);
        assert_eq!(log.take(), [""; 0]);

        // More than there is room for: the most there is, and what is typed after that still counts.
        stage.click(fade_in.0, fade_in.1);
        let most =
            ((editor.get_end() - editor.get_start()) * 4300.0).round() as i32 - editor.get_fade_out_ms();
        for digit in "99999".chars() {
            stage.key(digit.to_string());
        }
        assert_eq!(editor.get_fade_in_ms(), most);
        stage.key(Key::UpArrow);
        assert_eq!(editor.get_fade_in_ms(), most);
        stage.key(Key::DownArrow);
        assert_eq!(editor.get_fade_in_ms(), most - 10);
        for _ in 0..5 {
            stage.key(Key::Backspace);
        }
        assert_eq!(editor.get_fade_in_ms(), 0);
        editor.set_open(false);
        log.take();

        // The settings close with the field still in use.
        let prefs = stage.ui.global::<Prefs>();
        stage.settings(SettingsPage::Playback);
        stage.click(770.0, 366.0);
        stage.key("7");
        stage.key("0");
        stage.key(Key::Escape);
        assert!(!prefs.get_open());
        assert_eq!(prefs.get_new_fade_out_ms(), 70);
        assert_eq!(log.take().last().unwrap(), "committed");
    }),
    ("editor: the keyboard comes back when the sheet over it closes", || {
        let (stage, log) = stage();
        stage.editor();
        stage.settings(SettingsPage::Devices);
        stage.key(Key::Escape);
        assert!(!stage.ui.global::<Prefs>().get_open());
        stage.key(" ");
        assert_eq!(log.take(), ["play"]);
        let setup = stage.ui.global::<Setup>();
        setup.set_open(true);
        stage.wait(300);
        setup.set_open(false);
        stage.wait(50);
        stage.key(Key::Escape);
        assert_eq!(log.take(), ["cancel"]);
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
    ("sheet: Tab does not get out to the screen under it", || {
        let (stage, log) = stage();
        stage.editor();
        for _ in 0..60 {
            stage.key(Key::Tab);
            stage.key(Key::Return);
            // Close the list if Enter opened it. The sheet itself only calls cancel.
            stage.key(Key::Escape);
        }
        let calls = log.take();
        for outside in ["add", "view", "mic", "stop-all", "search", "group-picked", "monitor-changed"] {
            assert!(!calls.contains(&outside.to_string()), "{outside}: {calls:?}");
        }
        assert!(calls.iter().filter(|c| *c == "reset").count() >= 2, "Tab has not come round: {calls:?}");
        assert!(!stage.ui.global::<Prefs>().get_open());
    }),
    ("settings: Esc closes them, also after another page", || {
        let (stage, _log) = stage();
        stage.settings(SettingsPage::Devices);
        // The focus is inside a page that goes away now.
        for _ in 0..12 {
            stage.key(Key::Tab);
        }
        stage.click(80.0, 134.0);
        let prefs = stage.ui.global::<Prefs>();
        assert!(prefs.get_page() == SettingsPage::Loudness);
        stage.key(Key::Escape);
        assert!(!prefs.get_open());
        // The main screen has the keyboard again.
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
        assert!(prefs.get_page() == SettingsPage::News);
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
    ("field of a hotkey: the focus starts listening, leaving it cancels", || {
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
    #[cfg(target_os = "macos")]
    ("keys: the label has the letter of the keyboard, the shortcut its place", || {
        use slint::winit_030::winit::keyboard::KeyCode;
        let keys = ["KeyY", "KeyZ", "Semicolon", "Minus"];
        assert_eq!(letters(c"com.apple.keylayout.German", &keys), ["Z", "Y", "Ö", "ß"]);
        assert_eq!(letters(c"com.apple.keylayout.US", &keys), ["Y", "Z", ";", "-"]);
        let keys = ["KeyQ", "KeyA", "Semicolon", "BracketLeft"];
        assert_eq!(letters(c"com.apple.keylayout.French", &keys), ["A", "Q", "M", "^"]);
        // Carbon takes the place of a key, so that is what is kept.
        assert_eq!(layout::name(KeyCode::KeyY).as_deref(), Some("KeyY"));
        // With any layout switched on there is one with Latin letters.
        assert!(layout::letter("KeyY").is_some_and(|letter| letter.is_ascii()));
        assert_eq!(["F5", "Digit1", "Space", "Numpad1"].map(layout::letter), [const { None }; 4]);
    }),
    ("strings of the controller: numbers, names and reasons in their places", || {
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
    }),
    ("500 sounds: the wheel gets to the end, few rows are in the tree", || {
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
            "    a frame of scrolling: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0 / frames as f64
        );
        stage.wait(500);
        // The last row: 500 is 100 rows of 5, with 12 px of the field above the bar.
        stage.click(820.0, 500.0);
        assert_eq!(log.take(), ["down 499", "up 499"]);
        stage.key(Key::DownArrow);
        stage.key(Key::Home);
        stage.wait(300);
        stage.click(100.0, 90.0);
        assert_eq!(log.take(), ["down 0", "up 0"]);
    }),
    ("header: an empty place drags the window, buttons and fields do not", || {
        let (stage, log) = stage();
        let blank = (630.0, 6.0);
        stage.click(blank.0, blank.1);
        assert_eq!(log.take(), [""; 0], "a mere click moves nothing");
        double_click(&stage, blank.0, blank.1);
        assert_eq!(log.take(), ["double-clicked"]);
        for _ in 0..2 {
            pull(&stage, blank.0, blank.1);
            assert_eq!(log.take(), ["drag"]);
        }
        // There was no release, and still a tile takes the first press.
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
        assert_eq!(log.take(), ["drag"], "above the sheet of a sound too");
    }),
    ("bottom and top rows: the ducking and the mini panel", || {
        let (stage, log) = stage();
        stage.click(250.0, 564.0);
        assert!(!stage.ui.global::<Mixer>().get_duck_on());
        stage.click(711.0, 30.0);
        assert_eq!(log.take(), ["duck", "mini"]);
    }),
    ("first setup: buttons, Enter, Esc, language", || {
        let (stage, log) = stage();
        let setup = stage.ui.global::<Setup>();
        setup.set_kind(MicSetup::Driver);
        setup.set_open(true);
        stage.wait(300);
        // Tab does not get out of the sheet, the space presses all it comes to.
        for _ in 0..24 {
            stage.key(Key::Tab);
            stage.key(" ");
            stage.key(Key::Escape);
        }
        let calls = log.take();
        // "committed" is the switch of the updates.
        let known = ["test-output", "install", "committed", "finish"];
        for call in known {
            assert!(calls.iter().filter(|c| *c == call).count() >= 2, "{call}: {calls:?}");
        }
        assert!(calls.iter().all(|c| known.contains(&c.as_str())), "{calls:?}");
        assert_eq!(stage.ui.global::<Pads>().get_query(), "");

        // At the first start Esc skips nothing. Later it closes.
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
        assert_eq!(stage.ui.global::<Pads>().get_query(), "ж", "the window has the keyboard again");
    }),
    ("a list: as wide as its names, and it leaves in motion", || {
        let (stage, log) = stage();
        let prefs = stage.ui.global::<Prefs>();
        let names = ["Off", "A pair of headphones with a name that is far too long", "Speakers"];
        prefs.set_outputs(common::strings(&names));
        prefs.set_mics(common::strings(&names));
        prefs.set_output(0);
        prefs.set_mic(0);
        stage.ui.global::<Setup>().set_open(true);
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "no frames at rest");

        // Beside the field, over "Test": the list has grown to the right.
        let (headphones, second_row) = ((700.0, 216.0), 327.0);
        stage.click(headphones.0, headphones.1);
        stage.wait(100);
        assert_eq!(stage.step(16), 0, "an open list stands still");
        stage.click(870.0, second_row);
        assert_eq!(prefs.get_output(), 1);
        assert_eq!(log.take(), ["committed"]);

        // The microphone ends at the edge of the page: there the list grows to the left.
        stage.click(700.0, 88.0);
        stage.click(555.0, 175.0);
        assert_eq!(prefs.get_mic(), 1);
        assert_eq!(log.take(), ["committed"]);

        // A press beside the list only closes it, whatever lies there.
        stage.click(headphones.0, headphones.1);
        stage.click(750.0, 564.0);
        assert_eq!(log.take(), [""; 0]);
        assert_eq!(stage.draw(), 0, "no frames at rest");
        stage.click(750.0, 564.0);
        assert_eq!(log.take(), ["finish"], "the window hears the mouse again");

        // In the first frame the list is not down yet: a press where its second row will be is beside it.
        let press = |x, y| {
            let (position, button) = (point(x, y), PointerEventButton::Left);
            stage.send(WindowEvent::PointerMoved { position });
            stage.send(WindowEvent::PointerPressed { position, button });
            stage.send(WindowEvent::PointerReleased { position, button });
        };
        prefs.set_output(0);
        press(headphones.0, headphones.1);
        stage.step(16);
        press(headphones.0, second_row);
        stage.wait(200);
        assert_eq!(prefs.get_output(), 0, "the list opened without motion");
        // A little later the row is there, before the motion ends.
        press(headphones.0, headphones.1);
        stage.wait(112);
        press(headphones.0, second_row);
        stage.wait(200);
        assert_eq!(prefs.get_output(), 1);
        assert_eq!(log.take(), ["committed"]);

        // A long list opens at the chosen row: it is the last of the eight in sight.
        let many: Vec<String> = (0..12).map(|index| format!("Device {index}")).collect();
        prefs.set_outputs(common::strings(&many.iter().map(String::as_str).collect::<Vec<_>>()));
        prefs.set_output(10);
        stage.click(headphones.0, headphones.1);
        stage.click(headphones.0, second_row);
        assert_eq!(prefs.get_output(), 4);
        assert_eq!(log.take(), ["committed"]);

        // A press in the gap between two rows does nothing: the list still stands for the next one.
        prefs.set_output(0);
        stage.click(headphones.0, headphones.1);
        stage.click(headphones.0, second_row + 20.0);
        stage.click(headphones.0, second_row);
        assert_eq!(prefs.get_output(), 1);
        assert_eq!(log.take(), ["committed"]);

        // While the list leaves, its rows and keys are silent.
        stage.click(headphones.0, headphones.1);
        for text in [slint::SharedString::from(Key::Escape), Key::DownArrow.into(), Key::Return.into()] {
            stage.send(WindowEvent::KeyPressed { text });
        }
        stage.wait(200);
        assert_eq!(prefs.get_output(), 1);
        assert_eq!(log.take(), [""; 0]);
    }),
    ("settings: the details of a row unfold and fold", || {
        let (stage, _log) = stage();
        let prefs = stage.ui.global::<Prefs>();
        stage.settings(SettingsPage::Ducking);
        let press = |x, y| {
            let (position, button) = (point(x, y), PointerEventButton::Left);
            stage.send(WindowEvent::PointerMoved { position });
            stage.send(WindowEvent::PointerPressed { position, button });
            stage.send(WindowEvent::PointerReleased { position, button });
        };
        // The row, and the depth that comes right under it.
        let (row, depth) = ((500.0, 501.0), (800.0, 551.0));
        let usual = prefs.get_duck_depth_db();
        press(row.0, row.1);
        stage.step(0);
        press(depth.0, depth.1);
        stage.wait(300);
        assert_eq!(prefs.get_duck_depth_db(), usual, "the details came without motion");
        assert_eq!(stage.step(16), 0, "unfolded details stand still");
        stage.click(depth.0, depth.1);
        assert!(prefs.get_duck_depth_db() > usual);

        // At the end of the page the row stands higher. Folded, the page is short again and comes back.
        prefs.set_duck_depth_db(usual);
        let position = point(row.0, row.1);
        stage.send(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -2000.0 });
        stage.wait(300);
        stage.click(row.0, 314.0);
        stage.wait(100);
        assert_eq!(stage.step(16), 0, "no frames at rest");
        stage.click(depth.0, depth.1);
        assert_eq!(prefs.get_duck_depth_db(), usual, "folded details are not pressed");
        stage.click(row.0, row.1);
        stage.wait(100);
        stage.click(depth.0, depth.1);
        assert!(prefs.get_duck_depth_db() > usual, "the row is not in its place");
    }),
    ("first setup from the settings: it takes the keyboard", || {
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
    }),
    ("mini panel: globals of its own, presses, pin, Esc", || {
        let (app, app_log) = stage();
        let (stage, log) = mini(common::pads());
        // The types are the same, the instances are not: one window does not see the other.
        app.ui.global::<Pads>().set_query("in the window".into());
        stage.ui.global::<Pads>().set_query("in the panel".into());
        assert_eq!(app.ui.global::<Pads>().get_query(), "in the window");
        assert_eq!(app.ui.global::<Pads>().get_items().row_data(0).unwrap().id, 1);
        assert_eq!(stage.ui.global::<Pads>().get_items().row_data(0).unwrap().id, 3);

        stage.press(80.0, 90.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["down 3"]);
        stage.release(80.0, 440.0, PointerEventButton::Left);
        assert_eq!(log.take(), ["up 3"]);
        // The right button: there is no menu of a sound in the panel.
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
        assert_eq!(log.take(), [""; 0], "one that is not pinned is not dragged");
        stage.release(80.0, 30.0, PointerEventButton::Left);
        stage.click(214.0, 30.0);
        assert!(stage.ui.global::<Mini>().get_pinned());
        stage.key(Key::Escape);
        pull(&stage, 60.0, 30.0);
        stage.click(252.0, 30.0);
        assert_eq!(log.take(), ["pin", "drag", "open-main"]);

        // The menu: the window, the settings, quit. After a right click in the tray Rust opens it.
        for (y, call) in [(68.0, "open-main"), (102.0, "open-settings"), (136.0, "quit")] {
            if call == "open-main" {
                stage.ui.invoke_open_menu();
            } else {
                stage.click(290.0, 30.0);
            }
            stage.wait(400);
            stage.click(220.0, y);
            assert_eq!(log.take(), [call]);
        }

        stage.click(30.0, 400.0);
        stage.click(133.0, 400.0);
        stage.click(240.0, 400.0);
        assert_eq!(log.take(), ["mic", "duck"], "Stop cannot be pressed in silence");
        stage.ui.global::<Mixer>().set_playing(true);
        stage.click(240.0, 400.0);
        stage.click(200.0, 350.0);
        assert_eq!(log.take(), ["stop-all", "out-released"]);
        assert_eq!(app_log.take(), [""; 0], "nothing got into the large window");
    }),
    ("mini panel: its height follows the list", || {
        let (stage, _log) = mini(common::pads().drain(..2).collect());
        let one_row = stage.ui.get_tall();
        for id in 100..103 {
            stage.data.pads.push(common::pad(id, "More", 1.0, ""));
            stage.data.progress.push(0.0);
        }
        stage.wait(50);
        assert_eq!(stage.ui.get_tall(), one_row + 2.0 * 64.0);
        for id in 200..260 {
            stage.data.pads.push(common::pad(id, "More", 1.0, ""));
        }
        stage.wait(50);
        assert_eq!(stage.ui.get_tall(), 436.0);
    }),
    ("redrawing of the mini panel: the timer touches only its own", || {
        let (stage, _log) = mini(common::pads());
        let total = 320 * 436 * 4;
        stage.play(2, 0.5, |_| {});
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "no frames at rest");
        stage.data.progress.set_row_data(2, 0.52);
        let tile = stage.step(16) as f32 / total as f32;
        stage.ui.global::<Live>().set_mic(0.6);
        let meter = stage.step(16) as f32 / total as f32;
        println!("    progress of a sound: {:.2}% of the panel, level: {:.2}%", tile * 100.0, meter * 100.0);
        assert!(tile > 0.0 && tile < 0.06 && meter > 0.0 && meter < 0.01, "{tile} {meter}");
    }),
    ("redrawing: the timer touches only its own", || {
        let (stage, _log) = stage();
        let total = SIZE.0 * SIZE.1 * 4;
        let share = |pixels: u32| pixels as f32 / total as f32;
        stage.play(2, 0.5, |_| {});
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "no frames at rest");

        stage.data.progress.set_row_data(2, 0.52);
        let painted = share(stage.step(16));
        println!("    progress of a sound: {:.2}% of the window", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.03, "{painted}");

        stage.ui.global::<Live>().set_mic(0.5);
        let painted = share(stage.step(16));
        println!("    level of the microphone: {:.2}% of the window", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.005, "{painted}");

        let editor = stage.editor();
        editor.set_position(0.3);
        stage.wait(300);
        assert_eq!(stage.draw(), 0, "no frames at rest");
        editor.set_position(0.31);
        let painted = share(stage.step(16));
        println!("    cursor on the wave: {:.2}% of the window", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.02, "{painted}");
        // The least step of the cursor that is not seen draws nothing but the clock.
        editor.set_position(0.3105);
        println!(
            "    cursor on the wave, less than a bar: {:.2}% of the window",
            share(stage.step(16)) * 100.0
        );
        editor.set_position(-1.0);
        stage.wait(300);
        stage.press(wave_x(0.14) - 8.0, 150.0, PointerEventButton::Left);
        for (what, by) in [("1 px", 1.0), ("12 px", 13.0)] {
            stage.send(WindowEvent::PointerMoved { position: point(wave_x(0.14) - 8.0 + by, 150.0) });
            println!("    handle of the trim, {what}: {:.2}% of the window", share(stage.step(16)) * 100.0);
        }
        stage.release(wave_x(0.14) + 5.0, 150.0, PointerEventButton::Left);
        editor.set_gain_db(3.0);
        let painted = share(stage.step(16));
        println!("    slider in the editor: {:.2}% of the window", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.1, "{painted}");
        editor.set_stage(EditorStage::Preparing);
        editor.set_prepared(0.4);
        stage.wait(600);
        let painted = share(stage.step(16));
        println!("    file being prepared: {:.2}% of the window", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.05, "{painted}");
        editor.set_stage(EditorStage::Ready);
        editor.set_open(false);

        stage.settings(SettingsPage::Devices);
        stage.ui.global::<Live>().set_mic(0.7);
        let painted = share(stage.step(16));
        println!("    level in the settings: {:.2}% of the window", painted * 100.0);
        assert!(painted > 0.0 && painted < 0.01, "{painted}");
        stage.ui.global::<Prefs>().set_mic_gain_db(3.0);
        println!("    slider in the settings: {:.2}% of the window", share(stage.step(16)) * 100.0);

        stage.settings(SettingsPage::Ducking);
        let ticks = stage.speak(8000);
        let worst = share(*ticks.iter().max().unwrap());
        let mean = share(ticks.iter().sum::<u32>() / ticks.len() as u32);
        println!(
            "    chart of the ducking: {:.2}% of the window, {:.2}% at worst",
            mean * 100.0,
            worst * 100.0
        );
        assert!(mean > 0.0 && mean < 0.01 && worst < 0.05, "{mean} {worst}");
        // The voice is over: the graph stands, though the noise of the room still moves the level.
        stage.ui.global::<Live>().set_duck_db(0.0);
        stage.ui.global::<Live>().set_mic(0.05);
        stage.wait(1200);
        let noise = (0..60).map(|i| {
            stage.ui.global::<Live>().set_mic(0.04 + 0.001 * (i % 7) as f32);
            stage.step(33)
        });
        assert_eq!(noise.sum::<u32>(), 0, "no frames in silence");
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

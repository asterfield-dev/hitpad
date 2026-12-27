// SPDX-License-Identifier: Apache-2.0
//! Live checks of the keys on a real X server.
//!
//! Every test starts an Xvfb of its own and runs in a process of its own: the keyboard and the
//! layout of the person at this computer are left alone. Without Xvfb the tests are skipped.
#![cfg(target_os = "linux")]

use hitpad_platform::hotkeys::{Action, Error, Manager};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AutoRepeatMode, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ChangeKeyboardControlAux, ConnectionExt as _,
    CreateWindowAux, EventMask, GrabMode, GrabStatus, InputFocus, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
    ModMask, Window, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;
use x11rb::{CURRENT_TIME, NONE};

const SERVER: &str = "HITPAD_TEST_X_SERVER";
const PATIENCE: Duration = Duration::from_secs(5);
/// Longer than the pause of the server before the first repeat.
const A_WHILE: Duration = Duration::from_millis(600);

// The numbers of the keys in X11.
const CTRL: u8 = 37;
const ALT: u8 = 64;
const A: u8 = 38;
const K: u8 = 45;
const CAPS_LOCK: u8 = 66;
const NUM_LOCK: u8 = 77;
const F13: u8 = 191;
const F14: u8 = 192;
const F15: u8 = 193;

/// The side buttons of the mouse are called 4 and 5 by people, and 4 is the wheel here.
const BACK: u8 = 8;
const FORWARD: u8 = 9;
const WHEEL: u8 = 4;

struct Server(Child);

impl Server {
    /// The server and its `DISPLAY`.
    fn start() -> Option<(Server, String)> {
        let server = Command::new("Xvfb")
            .args(["-displayfd", "1", "-nolisten", "tcp", "-noreset", "-screen", "0", "64x64x24"])
            .args(["-ardelay", "200", "-arinterval", "30"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut server = Server(server.ok()?);
        let mut number = String::new();
        BufReader::new(server.0.stdout.take().unwrap()).read_line(&mut number).unwrap();
        assert!(!number.trim().is_empty(), "Xvfb did not start");
        Some((server, format!(":{}", number.trim())))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Not `Child::kill`: the server removes its files in /tmp only when asked to end.
        stop(&self.0.id().to_string());
        let _ = self.0.wait();
    }
}

fn stop(pid: &str) {
    let _ = Command::new("kill").arg(pid).stderr(Stdio::null()).status();
}

/// `name` is the name of the test: a second process runs only it, with the new server.
fn on_a_server(name: &str, body: fn(Keyboard)) {
    if std::env::var_os(SERVER).is_some() {
        return body(Keyboard::connect());
    }
    let Some((server, display)) = Server::start() else {
        return eprintln!("{name}: skipped, there is no Xvfb");
    };
    let status = Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture"])
        .env(SERVER, server.0.id().to_string())
        .env("DISPLAY", display)
        .env("XDG_SESSION_TYPE", "x11")
        .env_remove("WAYLAND_DISPLAY")
        .status()
        .unwrap();
    assert!(status.success(), "{name} failed on the server");
}

/// The fingers: another client of the same server.
struct Keyboard {
    conn: RustConnection,
    root: Window,
}

impl Keyboard {
    fn connect() -> Keyboard {
        let (conn, screen) = RustConnection::connect(None).unwrap();
        conn.xkb_use_extension(1, 0).unwrap().reply().unwrap();
        let root = conn.setup().roots[screen].root;
        Keyboard { conn, root }
    }

    fn send(&self, kind: u8, key: u8) {
        self.conn.xtest_fake_input(kind, key, CURRENT_TIME, NONE, 0, 0, 0).unwrap().check().unwrap();
    }

    fn down(&self, key: u8) {
        self.send(KEY_PRESS_EVENT, key);
    }

    fn up(&self, key: u8) {
        self.send(KEY_RELEASE_EVENT, key);
    }

    fn tap(&self, key: u8) {
        self.down(key);
        self.up(key);
    }

    fn click(&self, button: u8) {
        self.send(BUTTON_PRESS_EVENT, button);
        self.send(BUTTON_RELEASE_EVENT, button);
    }

    /// A window under the pointer that hears its buttons.
    fn window_with_buttons(&self) -> Window {
        let window = self.conn.generate_id().unwrap();
        let events = CreateWindowAux::new().event_mask(EventMask::BUTTON_PRESS).override_redirect(1);
        let class = WindowClass::INPUT_OUTPUT;
        self.conn.create_window(0, window, self.root, 0, 0, 64, 64, 0, class, 0, &events).unwrap();
        self.conn.map_window(window).unwrap().check().unwrap();
        window
    }

    /// The modifiers that are on now, as the server sees them.
    fn modifiers(&self) -> u16 {
        u16::from(self.conn.query_pointer(self.root).unwrap().reply().unwrap().mask) & 0xff
    }

    fn grab(&self, key: u8, mods: ModMask) -> Result<(), ErrorKind> {
        let free = GrabMode::ASYNC;
        let request = self.conn.grab_key(false, self.root, mods, key, free, free).unwrap();
        request.check().map_err(|error| match error {
            x11rb::errors::ReplyError::X11Error(error) => error.error_kind,
            other => panic!("{other}"),
        })
    }

    fn ungrab(&self, key: u8, mods: ModMask) {
        self.conn.ungrab_key(key, self.root, mods).unwrap().check().unwrap();
    }

    /// Whether other programs get the keys.
    fn is_free(&self) -> bool {
        let free = GrabMode::ASYNC;
        let request = self.conn.grab_keyboard(false, self.root, CURRENT_TIME, free, free).unwrap();
        let status = request.reply().unwrap().status;
        self.conn.ungrab_keyboard(CURRENT_TIME).unwrap().check().unwrap();
        status == GrabStatus::SUCCESS
    }

    fn set_repeat(&self, mode: AutoRepeatMode) {
        let values = ChangeKeyboardControlAux::new().auto_repeat_mode(mode);
        self.conn.change_keyboard_control(&values).unwrap().check().unwrap();
    }

    /// The first symbol of a key.
    fn symbol(&self, key: u8) -> u32 {
        self.conn.get_keyboard_mapping(key, 1).unwrap().reply().unwrap().keysyms[0]
    }

    /// How many presses of a held key an ordinary window gets.
    fn presses_in_a_window(&self, key: u8) -> usize {
        let window = self.conn.generate_id().unwrap();
        let events = CreateWindowAux::new().event_mask(EventMask::KEY_PRESS).override_redirect(1);
        let class = WindowClass::INPUT_OUTPUT;
        self.conn.create_window(0, window, self.root, 0, 0, 9, 9, 0, class, 0, &events).unwrap();
        self.conn.map_window(window).unwrap();
        self.conn.set_input_focus(InputFocus::PARENT, window, CURRENT_TIME).unwrap().check().unwrap();
        self.down(key);
        std::thread::sleep(A_WHILE);
        self.up(key);
        let events = std::iter::from_fn(|| self.conn.poll_for_event().unwrap());
        let count = events.filter(|event| matches!(event, Event::KeyPress(_))).count();
        self.conn.destroy_window(window).unwrap().check().unwrap();
        count
    }
}

type Seen = Receiver<(Action, bool, Instant)>;

fn manager() -> (Manager, Seen) {
    let (sender, seen) = channel();
    let manager = Manager::new(move |action, down| {
        let _ = sender.send((action, down, Instant::now()));
    });
    (manager.unwrap(), seen)
}

/// Sound 0 gets the first shortcut, sound 1 the second.
fn with(shortcuts: &[&str]) -> (Manager, Seen) {
    let (mut manager, seen) = manager();
    assert_eq!(manager.set(sounds(shortcuts)), []);
    (manager, seen)
}

fn sounds(shortcuts: &[&str]) -> Vec<(Action, hitpad_platform::hotkeys::Combo)> {
    let sound = |(id, text): (usize, &&str)| (Action::PlaySound(id as u32), text.parse().unwrap());
    shortcuts.iter().enumerate().map(sound).collect()
}

/// The next event is this one.
#[track_caller]
fn expect(seen: &Seen, sound: u32, down: bool) -> Instant {
    let (action, was_down, at) = seen.recv_timeout(PATIENCE).expect("no event");
    assert_eq!((action, was_down), (Action::PlaySound(sound), down));
    at
}

#[track_caller]
fn expect_nothing(seen: &Seen) {
    match seen.recv_timeout(Duration::from_millis(100)) {
        Err(RecvTimeoutError::Timeout) => {}
        other => panic!("{other:?}"),
    }
}

/// The name of every thread of this process and how often it has gone to sleep by itself.
fn threads() -> Vec<(String, String, u64)> {
    let mut threads = Vec::new();
    for entry in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else { continue };
        let field = |name: &str| {
            let line = status.lines().find_map(|line| line.strip_prefix(name)).unwrap_or_default();
            line.trim().to_owned()
        };
        let switches = field("voluntary_ctxt_switches:").parse().unwrap();
        threads.push((entry.file_name().to_string_lossy().into(), field("Name:"), switches));
    }
    threads
}

fn listeners() -> usize {
    threads().iter().filter(|(_, name, _)| name == "hitpad-keys").count()
}

#[test]
fn a_key_comes_at_once() {
    on_a_server("a_key_comes_at_once", |keyboard| {
        let (_manager, seen) = with(&["F13"]);
        let mut delays = Vec::new();
        for turn in 0..60 {
            // Uneven pauses: a program that looks at fixed times is not to be lucky.
            std::thread::sleep(Duration::from_millis(20 + turn * 7 % 50));
            let pressed = Instant::now();
            keyboard.down(F13);
            delays.push(expect(&seen, 0, true) - pressed);
            keyboard.up(F13);
            expect(&seen, 0, false);
        }
        delays.sort();
        let median = delays[delays.len() / 2];
        println!("from the press to the callback: median {median:?}, longest {:?}", delays[delays.len() - 1]);
        assert!(median < Duration::from_millis(10));
    });
}

#[test]
fn an_idle_thread_does_not_wake() {
    on_a_server("an_idle_thread_does_not_wake", |_keyboard| {
        let (_manager, _seen) = with(&["F13", "Ctrl+Alt+KeyK"]);
        std::thread::sleep(Duration::from_millis(200));
        let seconds = std::env::var("HITPAD_TEST_IDLE").map_or(1, |text| text.parse().unwrap());
        let before = threads();
        std::thread::sleep(Duration::from_secs(seconds));
        for (id, name, switches) in threads() {
            let (.., earlier) = before.iter().find(|(old, ..)| *old == id).unwrap();
            println!("{name}: woke {} times in {seconds} s", switches - earlier);
            assert!(name != "hitpad-keys" || switches == *earlier);
        }
        assert_eq!(listeners(), 1);
    });
}

#[test]
fn a_held_key_is_one_press() {
    on_a_server("a_held_key_is_one_press", |keyboard| {
        let repeats = keyboard.presses_in_a_window(F13);
        println!("a window gets {repeats} presses of a held key");
        assert!(repeats > 5, "the server does not repeat");
        let (_manager, seen) = with(&["F13"]);
        keyboard.down(F13);
        expect(&seen, 0, true);
        std::thread::sleep(A_WHILE);
        expect_nothing(&seen);
        keyboard.up(F13);
        expect(&seen, 0, false);
        expect_nothing(&seen);
    });
}

#[test]
fn the_release_comes_after_the_modifiers_are_up() {
    on_a_server("the_release_comes_after_the_modifiers_are_up", |keyboard| {
        let (_manager, seen) = with(&["Ctrl+Alt+KeyK", "Alt+KeyK"]);
        keyboard.down(CTRL);
        keyboard.down(ALT);
        keyboard.down(K);
        expect(&seen, 0, true);
        // The repeats go on with Alt alone: the second shortcut is not to begin.
        keyboard.up(CTRL);
        std::thread::sleep(A_WHILE);
        keyboard.up(ALT);
        expect_nothing(&seen);
        keyboard.up(K);
        expect(&seen, 0, false);
        expect_nothing(&seen);
        keyboard.tap(K);
        expect_nothing(&seen);
    });
}

#[test]
fn locks_do_not_matter() {
    on_a_server("locks_do_not_matter", |keyboard| {
        let (_manager, seen) = with(&["F13", "Ctrl+KeyK"]);
        let try_both = |modifiers: u16| {
            assert_eq!(keyboard.modifiers(), modifiers);
            keyboard.tap(F13);
            expect(&seen, 0, true);
            expect(&seen, 0, false);
            keyboard.down(CTRL);
            keyboard.tap(K);
            keyboard.up(CTRL);
            expect(&seen, 1, true);
            expect(&seen, 1, false);
        };
        try_both(0);
        keyboard.tap(CAPS_LOCK);
        try_both(ModMask::LOCK.into());
        keyboard.tap(NUM_LOCK);
        try_both((ModMask::LOCK | ModMask::M2).into());
        keyboard.tap(CAPS_LOCK);
        try_both(ModMask::M2.into());
        keyboard.tap(NUM_LOCK);

        // NumLock moves from Mod2 to Mod3 while the manager runs.
        let mut rows = keyboard.conn.get_modifier_mapping().unwrap().reply().unwrap().keycodes;
        let width = rows.len() / 8;
        rows[4 * width..6 * width].fill(0);
        rows[5 * width] = NUM_LOCK;
        keyboard.conn.set_modifier_mapping(&rows).unwrap().reply().unwrap();
        keyboard.tap(NUM_LOCK);
        std::thread::sleep(Duration::from_millis(100));
        try_both(ModMask::M3.into());
        // What is not needed any more is given back.
        assert_eq!(keyboard.grab(F13, ModMask::M3), Err(ErrorKind::Access));
        assert_eq!(keyboard.grab(F13, ModMask::M2), Ok(()));
    });
}

#[test]
fn a_key_of_another_program_is_busy() {
    on_a_server("a_key_of_another_program_is_busy", |keyboard| {
        let (mut manager, seen) = manager();
        // Only with NumLock on: the grab without it works and has to be undone.
        assert_eq!(keyboard.grab(F13, ModMask::M2), Ok(()));
        let list = sounds(&["F13", "F14"]);
        assert_eq!(manager.set(list.clone()), [(list[0].0, list[0].1, Error::Busy)]);
        assert_eq!(keyboard.grab(F13, ModMask::default()), Ok(()));
        assert_eq!(keyboard.grab(F14, ModMask::default()), Err(ErrorKind::Access));
        keyboard.tap(F14);
        expect(&seen, 1, true);
        expect(&seen, 1, false);
        // Free again, and the next try gets it.
        keyboard.ungrab(F13, ModMask::M2);
        keyboard.ungrab(F13, ModMask::default());
        assert_eq!(manager.set(list), []);
        keyboard.tap(F13);
        expect(&seen, 0, true);
        expect(&seen, 0, false);
        // While a person records a shortcut, the keys belong to others as soon as `suspend` is back.
        manager.suspend();
        assert_eq!(keyboard.grab(F13, ModMask::default()), Ok(()));
        keyboard.ungrab(F13, ModMask::default());
        assert_eq!(manager.resume(), []);
    });
}

#[test]
fn a_shortcut_is_a_place_in_every_layout() {
    on_a_server("a_shortcut_is_a_place_in_every_layout", |keyboard| {
        if Command::new("setxkbmap").arg("-version").output().is_err() {
            return eprintln!("skipped, there is no setxkbmap");
        }
        let (_manager, seen) = with(&["Ctrl+KeyA"]);
        let layout = |names: &str| {
            let done = Command::new("setxkbmap").args(["-layout", names]).status();
            assert!(done.unwrap().success());
        };
        let try_it = || {
            keyboard.down(CTRL);
            keyboard.tap(A);
            keyboard.up(CTRL);
            expect(&seen, 0, true);
            expect(&seen, 0, false);
        };
        assert_eq!(keyboard.symbol(A), u32::from('a'));
        try_it();
        layout("fr");
        assert_eq!(keyboard.symbol(A), u32::from('q'));
        try_it();
        layout("ru");
        // Cyrillic_ef
        assert_eq!(keyboard.symbol(A), 0x6c6);
        try_it();
        // The usual way: two layouts, the second one is on.
        layout("us,ru");
        let device = xkb::ID::USE_CORE_KBD.into();
        let none = ModMask::default();
        let switch = keyboard.conn.xkb_latch_lock_state(device, none, none, true, 1u8.into(), none, false, 0);
        switch.unwrap().check().unwrap();
        let state = keyboard.conn.xkb_get_state(device).unwrap().reply().unwrap();
        assert_eq!(u8::from(state.group), 1);
        try_it();
        expect_nothing(&seen);
    });
}

#[test]
fn a_second_held_key_reports_its_release() {
    on_a_server("a_second_held_key_reports_its_release", |keyboard| {
        let (_manager, seen) = with(&["F13", "F14", "F15"]);
        // Repeats would hide the mistake: with the next one the server grabs the keyboard again.
        keyboard.set_repeat(AutoRepeatMode::OFF);
        for _ in 0..20 {
            keyboard.down(F13);
            keyboard.down(F14);
            expect(&seen, 0, true);
            expect(&seen, 1, true);
            keyboard.up(F13);
            expect(&seen, 0, false);
            expect_nothing(&seen);
            assert!(!keyboard.is_free());
            keyboard.up(F14);
            expect(&seen, 1, false);
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(keyboard.is_free());

        // Faster than any fingers, in an order that is different every time.
        keyboard.set_repeat(AutoRepeatMode::ON);
        let keys = [F13, F14, F15];
        let mut random = 1u32;
        let (mut sent, mut seen_all) = (0, 0);
        let mut playing = [false; 3];
        for round in 0..300 {
            let mut down = [false; 3];
            for _ in 0..12 {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let key = (random >> 16) as usize % 3;
                down[key] = !down[key];
                keyboard.send(if down[key] { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, keys[key]);
                sent += 1;
            }
            for (key, _) in keys.into_iter().zip(down).filter(|(_, down)| *down) {
                keyboard.up(key);
                sent += 1;
            }
            let deadline = Instant::now() + PATIENCE;
            loop {
                if let Ok((action, down, _)) = seen.recv_timeout(Duration::from_millis(10)) {
                    let Action::PlaySound(sound) = action else { panic!("{action:?}") };
                    assert_ne!(std::mem::replace(&mut playing[sound as usize], down), down);
                    seen_all += 1;
                } else if playing == [false; 3] {
                    break;
                }
                assert!(Instant::now() < deadline, "a key sticks after round {round}: {playing:?}");
            }
        }
        println!("{seen_all} events of {sent} random presses and releases");
        assert!(keyboard.is_free());
        for (sound, key) in keys.into_iter().enumerate() {
            keyboard.tap(key);
            expect(&seen, sound as u32, true);
            expect(&seen, sound as u32, false);
        }
    });
}

#[test]
fn side_buttons_play_and_still_reach_the_window() {
    on_a_server("side_buttons_play_and_still_reach_the_window", |keyboard| {
        keyboard.window_with_buttons();
        let (mut manager, seen) = with(&["Mouse4", "Ctrl+Mouse5", "F13"]);
        keyboard.send(BUTTON_PRESS_EVENT, BACK);
        expect(&seen, 0, true);
        expect_nothing(&seen);
        keyboard.send(BUTTON_RELEASE_EVENT, BACK);
        expect(&seen, 0, false);
        // A click under the pointer still goes to the program there.
        let got = keyboard.conn.wait_for_event().unwrap();
        assert!(matches!(&got, Event::ButtonPress(press) if press.detail == BACK), "{got:?}");

        // Ctrl goes up first.
        keyboard.down(CTRL);
        keyboard.send(BUTTON_PRESS_EVENT, FORWARD);
        expect(&seen, 1, true);
        keyboard.up(CTRL);
        keyboard.send(BUTTON_RELEASE_EVENT, FORWARD);
        expect(&seen, 1, false);
        // Without Ctrl it is another shortcut, and the rest of the mouse is none at all.
        for button in [FORWARD, 1, 2, 3, WHEEL, WHEEL + 1] {
            keyboard.click(button);
        }
        expect_nothing(&seen);

        // A game keeps the pointer to itself.
        let mask = EventMask::BUTTON_PRESS;
        let free = GrabMode::ASYNC;
        let grab =
            keyboard.conn.grab_pointer(false, keyboard.root, mask, free, free, NONE, NONE, CURRENT_TIME);
        assert_eq!(grab.unwrap().reply().unwrap().status, GrabStatus::SUCCESS);
        keyboard.click(BACK);
        expect(&seen, 0, true);
        expect(&seen, 0, false);

        // Taken off while it is down: the sound ends. Then nobody listens, and it can come again.
        keyboard.send(BUTTON_PRESS_EVENT, BACK);
        expect(&seen, 0, true);
        assert_eq!(manager.set(sounds(&["F14", "F15"])), []);
        expect(&seen, 0, false);
        keyboard.send(BUTTON_RELEASE_EVENT, BACK);
        keyboard.click(BACK);
        expect_nothing(&seen);
        assert_eq!(manager.set(sounds(&["Mouse4", "F13"])), []);
        keyboard.click(BACK);
        expect(&seen, 0, true);
        expect(&seen, 0, false);
        keyboard.tap(F13);
        expect(&seen, 1, true);
        expect(&seen, 1, false);
    });
}

#[test]
fn the_mouse_wakes_nobody_without_a_shortcut_on_it() {
    on_a_server("the_mouse_wakes_nobody_without_a_shortcut_on_it", |keyboard| {
        let (mut manager, seen) = with(&["Mouse4"]);
        keyboard.click(BACK);
        expect(&seen, 0, true);
        expect(&seen, 0, false);
        assert_eq!(manager.set(sounds(&["F13"])), []);
        keyboard.tap(F13);
        expect(&seen, 0, true);
        expect(&seen, 0, false);
        let naps = || threads().iter().filter(|(_, name, _)| name == "hitpad-keys").map(|t| t.2).sum::<u64>();
        std::thread::sleep(Duration::from_millis(50));
        let before = naps();
        for _ in 0..20 {
            keyboard.click(BACK);
            keyboard.click(1);
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(naps(), before);
    });
}

#[test]
fn dropping_ends_the_thread() {
    on_a_server("dropping_ends_the_thread", |keyboard| {
        for _ in 0..10 {
            let (manager, seen) = with(&["F13"]);
            assert_eq!(listeners(), 1);
            keyboard.down(F13);
            expect(&seen, 0, true);
            drop(manager);
            assert_eq!(listeners(), 0);
            expect(&seen, 0, false);
            assert_eq!(seen.recv_timeout(Duration::ZERO), Err(RecvTimeoutError::Disconnected));
            keyboard.up(F13);
            assert_eq!(keyboard.grab(F13, ModMask::default()), Ok(()));
            keyboard.ungrab(F13, ModMask::default());
        }
    });
}

#[test]
fn a_lost_server_ends_the_thread() {
    on_a_server("a_lost_server_ends_the_thread", |keyboard| {
        let (mut manager, seen) = with(&["F13"]);
        keyboard.down(F13);
        expect(&seen, 0, true);
        stop(&std::env::var(SERVER).unwrap());
        // The sound that was held ends.
        expect(&seen, 0, false);
        let deadline = Instant::now() + PATIENCE;
        while listeners() > 0 {
            assert!(Instant::now() < deadline, "the thread is still there");
            std::thread::sleep(Duration::from_millis(5));
        }
        let errors = manager.set(sounds(&["F14"]));
        println!("without a server: {errors:?}");
        assert!(matches!(errors[..], [(.., Error::Os(_))]));
    });
}

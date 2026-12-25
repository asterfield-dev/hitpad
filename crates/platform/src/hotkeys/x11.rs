// SPDX-License-Identifier: Apache-2.0
//! Global hotkeys of X11.
//!
//! `global-hotkey` looks at its connection every 50 ms: an idle program wakes for ever and a key
//! waits for the next look. Here a thread sleeps in the connection until the server has
//! something to say.

use super::mouse::{Buttons, Mods};
use super::{Backend, Combo, Error, Events, Key, lock};
use global_hotkey::hotkey::Code;
use std::fmt::Display;
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use x11rb::CURRENT_TIME;
use x11rb::connection::{Connection, SequenceNumber};
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    ConnectionExt as _, GrabMode, GrabStatus, KeyPressEvent, KeyReleaseEvent, Keycode, ModMask, Window,
};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// The keys by the numbers of the Linux kernel (`input-event-codes.h`): the number of the first
/// one and those that follow it. The keycode of X11 is that number and [`OFFSET`].
///
/// A shortcut means a place on the keyboard, and its number is the same in every layout. The
/// symbol is not: the key of A types `ф` in Russian and `q` in French. winit reads the number too
/// when a person records a shortcut, so both tables have to agree.
const KEYS: &[(u8, &[Code])] = {
    use Code::*;
    &[
        (1, &[Escape, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0]),
        (12, &[Minus, Equal, Backspace, Tab]),
        (16, &[KeyQ, KeyW, KeyE, KeyR, KeyT, KeyY, KeyU, KeyI, KeyO, KeyP, BracketLeft, BracketRight, Enter]),
        (30, &[KeyA, KeyS, KeyD, KeyF, KeyG, KeyH, KeyJ, KeyK, KeyL, Semicolon, Quote, Backquote]),
        (43, &[Backslash, KeyZ, KeyX, KeyC, KeyV, KeyB, KeyN, KeyM, Comma, Period, Slash]),
        (55, &[NumpadMultiply]),
        (57, &[Space, CapsLock, F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, NumLock, ScrollLock]),
        (71, &[Numpad7, Numpad8, Numpad9, NumpadSubtract, Numpad4, Numpad5, Numpad6, NumpadAdd]),
        (79, &[Numpad1, Numpad2, Numpad3, Numpad0, NumpadDecimal]),
        (85, &[Lang5, IntlBackslash, F11, F12, IntlRo, Lang3, Lang4, Convert, KanaMode, NonConvert]),
        (96, &[NumpadEnter]),
        (98, &[NumpadDivide, PrintScreen]),
        (102, &[Home, ArrowUp, PageUp, ArrowLeft, ArrowRight, End, ArrowDown, PageDown, Insert, Delete]),
        (113, &[AudioVolumeMute, AudioVolumeDown, AudioVolumeUp, Power, NumpadEqual]),
        (119, &[Pause]),
        (121, &[NumpadComma, Lang1, Lang2, IntlYen]),
        (127, &[ContextMenu, BrowserStop, Again, Props, Undo]),
        (133, &[Copy, Open, Paste, Find, Cut, Help]),
        (140, &[LaunchApp2]),
        (142, &[Sleep, WakeUp]),
        (155, &[LaunchMail, BrowserFavorites, LaunchApp1, BrowserBack, BrowserForward]),
        (161, &[Eject]),
        (163, &[MediaTrackNext, MediaPlayPause, MediaTrackPrevious, MediaStop]),
        (172, &[BrowserHome, BrowserRefresh]),
        (183, &[F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24]),
        (200, &[MediaPlay, MediaPause]),
        (217, &[BrowserSearch]),
        (226, &[MediaSelect]),
    ]
};

/// Keycodes of X11 begin with 8, numbers of the kernel with 0.
const OFFSET: u8 = 8;

fn keycode(code: Code) -> Option<Keycode> {
    KEYS.iter().find_map(|(first, run)| {
        let place = run.iter().position(|known| *known == code)?;
        Some(first + place as u8 + OFFSET)
    })
}

/// The modifiers a shortcut can have. Mod1 is Alt and Mod4 is Super in the keymaps of today, winit
/// counts on it too.
fn chosen() -> ModMask {
    ModMask::CONTROL | ModMask::SHIFT | ModMask::M1 | ModMask::M4
}

/// The side buttons of X11. 4 to 7 are the wheel here.
fn side_button(detail: u32) -> Option<u8> {
    match detail {
        8 => Some(4),
        9 => Some(5),
        _ => None,
    }
}

fn modifiers(combo: Combo) -> ModMask {
    [
        (combo.ctrl, ModMask::CONTROL),
        (combo.shift, ModMask::SHIFT),
        (combo.alt, ModMask::M1),
        (combo.super_key, ModMask::M4),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(ModMask::default(), |all, (_, one)| all | one)
}

fn os(error: impl Display) -> Error {
    Error::Os(error.to_string())
}

pub(super) struct Keys {
    link: Arc<Link>,
    /// The socket of the connection once more: closing it wakes the thread for the last time.
    socket: UnixStream,
    thread: Option<JoinHandle<()>>,
}

/// The connection. The thread waits in it for events while others send requests and read the
/// answers: x11rb lets whoever waits read for all.
struct Link {
    conn: RustConnection,
    root: Window,
    table: Mutex<Table>,
}

struct Table {
    /// Every set of CapsLock, NumLock and ScrollLock that can be on while a key is pressed. The
    /// server compares modifiers exactly, so a shortcut takes a grab for each.
    locks: Vec<ModMask>,
    grabs: Vec<Grab>,
    /// How many shortcuts are on the mouse. While there is none the server does not tell of it.
    on_mouse: usize,
}

struct Grab {
    id: u32,
    keycode: Keycode,
    mods: ModMask,
}

pub(super) fn connect(events: Arc<Events>) -> Result<Keys, Error> {
    let (conn, screen) = RustConnection::connect(None).map_err(os)?;
    let root = conn.setup().roots[screen].root;
    let socket = conn.stream().as_fd().try_clone_to_owned().map_err(os)?.into();
    // Before the locks are read: a change after that will be reported.
    let whole_repeats = set_up_xkb(&conn).unwrap_or(false);
    let locks = read_locks(&conn).map_err(os)?;
    let link =
        Arc::new(Link { conn, root, table: Mutex::new(Table { locks, grabs: Vec::new(), on_mouse: 0 }) });
    let thread = {
        let link = link.clone();
        let body = move || Watch::new(&link, &events, !whole_repeats).run();
        thread::Builder::new().name("hitpad-keys".into()).spawn(body).map_err(os)?
    };
    Ok(Keys { link, socket, thread: Some(thread) })
}

impl Drop for Keys {
    fn drop(&mut self) {
        // It fails only when the server has closed the connection already. The grabs go with it.
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Backend for Keys {
    fn register(&self, combo: Combo) -> Result<(), Error> {
        let mut table = lock(&self.link.table);
        let Key::Board(code) = combo.key else {
            if table.on_mouse == 0 {
                self.link.hear_mouse(true).map_err(os)?;
            }
            table.on_mouse += 1;
            return Ok(());
        };
        let keycode =
            keycode(code).ok_or_else(|| Error::Os(format!("X11 has no number for the key {code}")))?;
        let mods = modifiers(combo);
        if let Err(error) = self.link.grab(keycode, mods, &table.locks) {
            self.link.ungrab(keycode, mods, &table.locks);
            return Err(match error {
                ReplyError::X11Error(error) if error.error_kind == ErrorKind::Access => Error::Busy,
                other => os(other),
            });
        }
        table.grabs.push(Grab { id: combo.id(), keycode, mods });
        Ok(())
    }

    fn unregister(&self, combo: Combo) {
        let id = combo.id();
        let mut table = lock(&self.link.table);
        if let Key::Mouse(_) = combo.key {
            table.on_mouse = table.on_mouse.saturating_sub(1);
            if table.on_mouse == 0 {
                // It fails only without a connection, and then there is nothing to hear.
                let _ = self.link.hear_mouse(false);
            }
        }
        if let Some(at) = table.grabs.iter().position(|grab| grab.id == id) {
            let grab = table.grabs.swap_remove(at);
            self.link.ungrab(grab.keycode, grab.mods, &table.locks);
        }
    }
}

/// Asks for held keys without a release before every repeat, and for news of the keymap: a client
/// that has turned XKB on is not told about a new layout by the core protocol any more. Returns
/// whether the repeats will be whole.
fn set_up_xkb(conn: &RustConnection) -> Result<bool, ReplyError> {
    if !conn.xkb_use_extension(1, 0)?.reply()?.supported {
        return Ok(false);
    }
    let keyboard = xkb::ID::USE_CORE_KBD.into();
    let parts = xkb::MapPart::KEY_SYMS | xkb::MapPart::MODIFIER_MAP;
    conn.xkb_select_events(
        keyboard,
        xkb::EventType::default(),
        xkb::EventType::NEW_KEYBOARD_NOTIFY | xkb::EventType::MAP_NOTIFY,
        parts,
        parts,
        &xkb::SelectEventsAux::new(),
    )?
    .check()?;
    let whole = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
    let none = xkb::BoolCtrl::default();
    let reply = conn.xkb_per_client_flags(keyboard, whole, whole, none, none, none)?.reply()?;
    Ok(reply.value.contains(whole))
}

/// The symbols of the keys whose modifier is up to the keymap. CapsLock always has its own.
const NUM_LOCK: u32 = 0xff7f;
const SCROLL_LOCK: u32 = 0xff14;

fn read_locks(conn: &RustConnection) -> Result<Vec<ModMask>, ReplyError> {
    let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let rows = conn.get_modifier_mapping()?;
    let symbols = conn.get_keyboard_mapping(first, last - first + 1)?.reply()?;
    let keys: Vec<Keycode> = (first..=last)
        .zip(symbols.keysyms.chunks(symbols.keysyms_per_keycode.max(1).into()))
        .filter(|(_, symbols)| symbols.contains(&NUM_LOCK) || symbols.contains(&SCROLL_LOCK))
        .map(|(keycode, _)| keycode)
        .collect();
    Ok(lock_sets(&rows.reply()?.keycodes, &keys))
}

/// `rows`: the keys of each of the eight modifiers one after another, all of one length.
fn lock_sets(rows: &[Keycode], lock_keys: &[Keycode]) -> Vec<ModMask> {
    let mut locks = u16::from(ModMask::LOCK);
    for (modifier, keys) in rows.chunks((rows.len() / 8).max(1)).enumerate() {
        if keys.iter().any(|key| lock_keys.contains(key)) {
            locks |= 1 << modifier;
        }
    }
    locks &= !u16::from(chosen());
    (0..=locks).filter(|set| set & !locks == 0).map(ModMask::from).collect()
}

impl Link {
    fn grab(&self, keycode: Keycode, mods: ModMask, locks: &[ModMask]) -> Result<(), ReplyError> {
        let free = GrabMode::ASYNC;
        let grab = |set: &ModMask| self.conn.grab_key(false, self.root, mods | *set, keycode, free, free);
        let sent = locks.iter().map(grab).collect::<Result<Vec<_>, _>>()?;
        // All answers are read: an error left behind would wake the thread.
        sent.into_iter().map(|request| request.check()).fold(Ok(()), Result::and)
    }

    /// Returns when the server has done it, so that the key goes to others from here on. Without a
    /// connection there is nothing to take off.
    fn ungrab(&self, keycode: Keycode, mods: ModMask, locks: &[ModMask]) {
        for set in locks {
            if let Ok(request) = self.conn.ungrab_key(keycode, self.root, mods | *set) {
                request.ignore_error();
            }
        }
        let _ = self.conn.sync();
    }

    /// Raw events are a copy: a grab of a button would take it from all other programs, and only the
    /// first one to ask would get it.
    fn hear_mouse(&self, on: bool) -> Result<(), ReplyError> {
        // The server gives raw events during a grab only to those who know of version 2.1.
        self.conn.xinput_xi_query_version(2, 2)?.reply()?;
        let presses = xinput::XIEventMask::RAW_BUTTON_PRESS | xinput::XIEventMask::RAW_BUTTON_RELEASE;
        let mask = if on { presses } else { xinput::XIEventMask::default() };
        let masks = [xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![mask] }];
        self.conn.xinput_xi_select_events(self.root, &masks)?.check()
    }

    /// The modifiers now: a raw event does not have them.
    fn mods(&self) -> Mods {
        let pointer = self.conn.query_pointer(self.root).ok().and_then(|request| request.reply().ok());
        let state = pointer.map_or_else(ModMask::default, |pointer| u16::from(pointer.mask).into());
        Mods {
            ctrl: state.contains(ModMask::CONTROL),
            alt: state.contains(ModMask::M1),
            shift: state.contains(ModMask::SHIFT),
            super_key: state.contains(ModMask::M4),
        }
    }

    fn find(&self, press: &KeyPressEvent) -> Option<u32> {
        let mods = ModMask::from(u16::from(press.state)) & chosen();
        let table = lock(&self.table);
        table.grabs.iter().find(|grab| grab.keycode == press.detail && grab.mods == mods).map(|grab| grab.id)
    }

    /// After a change of the keymap: NumLock may be another modifier now. The keys stay.
    fn renew_locks(&self) -> Result<(), ReplyError> {
        let locks = read_locks(&self.conn)?;
        let mut table = lock(&self.table);
        let gone: Vec<_> = table.locks.iter().copied().filter(|set| !locks.contains(set)).collect();
        if gone.is_empty() && locks.len() == table.locks.len() {
            return Ok(());
        }
        for Grab { keycode, mods, .. } in &table.grabs {
            // Repeating a grab of our own is allowed. If somebody has one of the new sets, the
            // key still works with the others.
            let _ = self.grab(*keycode, *mods, &locks);
            self.ungrab(*keycode, *mods, &gone);
        }
        table.locks = locks;
        Ok(())
    }
}

/// The thread.
struct Watch<'a> {
    link: &'a Link,
    events: &'a Events,
    /// The server sends a release and a press for every repeat of a held key.
    split_repeats: bool,
    /// Keys of ours that are down and the ids of their shortcuts.
    held: Vec<(Keycode, u32)>,
    buttons: Buttons,
    /// We hold the keyboard by request, see `make_sure`.
    kept: bool,
    /// The number of the last request that took the keyboard or gave it back.
    turn: SequenceNumber,
}

impl<'a> Watch<'a> {
    fn new(link: &'a Link, events: &'a Events, split_repeats: bool) -> Self {
        Watch {
            link,
            events,
            split_repeats,
            held: Vec::new(),
            buttons: Buttons::default(),
            kept: false,
            turn: 0,
        }
    }

    fn run(mut self) {
        let conn = &self.link.conn;
        let mut next = None;
        loop {
            let (event, sequence) = match next.take().map_or_else(|| conn.wait_for_event_with_sequence(), Ok)
            {
                Ok(event) => event,
                // One event that makes no sense is not the end of the connection.
                Err(ConnectionError::ParseError(_)) => continue,
                // `Keys` is being dropped, or the server is gone.
                Err(_) => break,
            };
            // A failure in an arm is a lost connection: the next wait will say so.
            match event {
                Event::KeyPress(press) => {
                    self.press(&press);
                    // Sent before our request took effect: the grab that brought this press is
                    // over, and the release may have gone to somebody else.
                    if sequence < self.turn {
                        let _ = self.make_sure();
                    }
                }
                Event::KeyRelease(release) => {
                    if self.split_repeats {
                        // The answer comes after the other half, if there is one.
                        let _ = conn.sync();
                        next = conn.poll_for_event_with_sequence().ok().flatten();
                        if next.as_ref().is_some_and(|(next, _)| is_repeat(&release, next)) {
                            continue;
                        }
                    }
                    self.release(release.detail);
                    if !self.kept || self.held.is_empty() {
                        let _ = self.make_sure();
                    }
                }
                Event::XinputRawButtonPress(press) => self.button(press.detail, true),
                Event::XinputRawButtonRelease(release) => self.button(release.detail, false),
                Event::MappingNotify(_) | Event::XkbMapNotify(_) | Event::XkbNewKeyboardNotify(_) => {
                    let _ = self.link.renew_locks();
                }
                _ => {}
            }
        }
        // No release will come any more, and a sound played while held has to end.
        for id in self.held.iter().map(|(_, id)| *id).chain(self.buttons.held()) {
            self.events.handle(id, false);
        }
    }

    fn button(&mut self, detail: u32, down: bool) {
        let Some(button) = side_button(detail) else { return };
        if let Some((id, down)) = self.buttons.turn(button, down, || self.link.mods()) {
            self.events.handle(id, down);
        }
    }

    fn press(&mut self, press: &KeyPressEvent) {
        // A press of a key that is down is a repeat, also when the modifiers are others by now.
        if self.held.iter().any(|(keycode, _)| *keycode == press.detail) {
            return;
        }
        if let Some(id) = self.link.find(press) {
            self.held.push((press.detail, id));
            self.events.handle(id, true);
        }
    }

    /// The modifiers are not looked at: they may be up already.
    fn release(&mut self, keycode: Keycode) {
        if let Some(at) = self.held.iter().position(|(held, _)| *held == keycode) {
            self.events.handle(self.held.swap_remove(at).1, false);
        }
    }

    /// Makes sure that every held key will report its release.
    ///
    /// The server gives us the whole keyboard with the first shortcut and takes it back when that
    /// key goes up. The release of a second one, still held, would go to another program and its
    /// sound would never end. So we ask for the keyboard until the last of them is up.
    fn make_sure(&mut self) -> Result<(), ReplyError> {
        let conn = &self.link.conn;
        if !self.held.is_empty() {
            if !self.kept {
                let free = GrabMode::ASYNC;
                let request = conn.grab_keyboard(false, self.link.root, CURRENT_TIME, free, free)?;
                self.turn = request.sequence_number();
                self.kept = request.reply()?.status == GrabStatus::SUCCESS;
            }
            // A key that went up before the grab was reported to somebody else.
            let down = conn.query_keymap()?.reply()?.keys;
            self.held.retain(|(keycode, id)| {
                let stays = self.kept && down[usize::from(keycode / 8)] & (1 << (keycode % 8)) != 0;
                if !stays {
                    self.events.handle(*id, false);
                }
                stays
            });
        }
        if self.held.is_empty() && self.kept {
            let request = conn.ungrab_keyboard(CURRENT_TIME)?;
            self.turn = request.sequence_number();
            self.kept = false;
            request.check()?;
        }
        Ok(())
    }
}

/// For a server without XKB: it reports both halves of a repeat at the same moment.
fn is_repeat(release: &KeyReleaseEvent, next: &Event) -> bool {
    matches!(next, Event::KeyPress(press) if press.detail == release.detail && press.time == release.time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xproto::{KEY_PRESS_EVENT, KEY_RELEASE_EVENT, KeyButMask};

    #[test]
    fn keys_have_the_numbers_of_the_kernel() {
        // From `input-event-codes.h`, at least one of every run.
        for (code, number) in [
            (Code::Escape, 1),
            (Code::Digit0, 11),
            (Code::Tab, 15),
            (Code::KeyQ, 16),
            (Code::Enter, 28),
            (Code::KeyA, 30),
            (Code::Backquote, 41),
            (Code::Slash, 53),
            (Code::NumpadMultiply, 55),
            (Code::Space, 57),
            (Code::F10, 68),
            (Code::ScrollLock, 70),
            (Code::NumpadAdd, 78),
            (Code::NumpadDecimal, 83),
            (Code::F12, 88),
            (Code::NonConvert, 94),
            (Code::NumpadEnter, 96),
            (Code::PrintScreen, 99),
            (Code::Delete, 111),
            (Code::NumpadEqual, 117),
            (Code::Pause, 119),
            (Code::IntlYen, 124),
            (Code::Undo, 131),
            (Code::Help, 138),
            (Code::LaunchApp2, 140),
            (Code::WakeUp, 143),
            (Code::BrowserForward, 159),
            (Code::Eject, 161),
            (Code::MediaStop, 166),
            (Code::BrowserRefresh, 173),
            (Code::F13, 183),
            (Code::F24, 194),
            (Code::MediaPause, 201),
            (Code::BrowserSearch, 217),
            (Code::MediaSelect, 226),
        ] {
            assert_eq!(keycode(code), Some(number + 8), "{code}");
        }
        assert_eq!(keycode(Code::F25), None);
    }

    #[test]
    fn no_key_is_there_twice() {
        let mut codes: Vec<Code> = KEYS.iter().flat_map(|(_, run)| run.iter().copied()).collect();
        let mut keycodes: Vec<Keycode> = codes.iter().map(|code| keycode(*code).unwrap()).collect();
        let count = codes.len();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), count);
        // A run that is too long would reach into the next one.
        assert!(keycodes.is_sorted());
        keycodes.dedup();
        assert_eq!(keycodes.len(), count);
    }

    #[test]
    fn locks_are_found_in_the_keymap() {
        let sets = |rows: &[Keycode], keys: &[Keycode]| -> Vec<u16> {
            lock_sets(rows, keys).into_iter().map(u16::from).collect()
        };
        // Shift, Lock, Control, Mod1 .. Mod5, two keys each.
        let usual = [50, 62, 66, 0, 37, 105, 64, 0, 77, 0, 0, 0, 133, 134, 92, 0];
        assert_eq!(sets(&usual, &[77, 78]), [0, 2, 16, 18]);
        let moved = [50, 62, 66, 0, 37, 105, 64, 0, 0, 0, 77, 0, 133, 134, 78, 0];
        assert_eq!(sets(&moved, &[77, 78]), [0, 2, 32, 34, 128, 130, 160, 162]);
        // Super is chosen by a person, whatever else is on it.
        let shared = [50, 0, 37, 64, 0, 0, 77, 0];
        assert_eq!(sets(&shared, &[77]), [0, 2]);
        assert_eq!(sets(&[], &[]), [0, 2]);
    }

    #[test]
    fn a_repeat_is_a_release_and_a_press_at_once() {
        let key = |response_type, detail, time| KeyPressEvent {
            response_type,
            detail,
            sequence: 0,
            time,
            root: 0,
            event: 0,
            child: 0,
            root_x: 0,
            root_y: 0,
            event_x: 0,
            event_y: 0,
            state: KeyButMask::default(),
            same_screen: true,
        };
        let release = key(KEY_RELEASE_EVENT, 191, 1000);
        let press = |detail, time| Event::KeyPress(key(KEY_PRESS_EVENT, detail, time));
        assert!(is_repeat(&release, &press(191, 1000)));
        assert!(!is_repeat(&release, &press(191, 1001)));
        assert!(!is_repeat(&release, &press(192, 1000)));
        assert!(!is_repeat(&release, &Event::KeyRelease(release)));
    }
}

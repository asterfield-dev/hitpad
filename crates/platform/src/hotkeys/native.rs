// SPDX-License-Identifier: Apache-2.0
//! Global hotkeys of macOS and Windows.

use super::mouse::Listener;
use super::{Backend, Combo, Error, Events, Key, lock};
use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

pub(super) struct Keys {
    manager: GlobalHotKeyManager,
    events: Arc<Events>,
    /// How many shortcuts are on the mouse, and who listens to it while there is one.
    on_mouse: Cell<usize>,
    listener: RefCell<Option<Listener>>,
}

/// `global-hotkey` takes a handler once for the whole process, so there is one for all and it
/// looks who gets the events now.
static CURRENT: Mutex<Option<Arc<Events>>> = Mutex::new(None);

pub(super) fn connect(events: Arc<Events>) -> Result<Keys, Error> {
    let manager = GlobalHotKeyManager::new().map_err(|error| Error::Os(error.to_string()))?;
    *lock(&CURRENT) = Some(events.clone());
    GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
        let events = lock(&CURRENT).clone();
        if let Some(events) = events {
            events.handle(event.id, event.state == HotKeyState::Pressed);
        }
    }));
    Ok(Keys { manager, events, on_mouse: Cell::new(0), listener: RefCell::default() })
}

fn hotkey(combo: Combo, code: Code) -> HotKey {
    HotKey::new(Some(combo.modifiers()), code)
}

impl Backend for Keys {
    fn register(&self, combo: Combo) -> Result<(), Error> {
        let Key::Board(code) = combo.key else {
            let mut listener = self.listener.borrow_mut();
            if listener.is_none() {
                *listener = Some(Listener::start(self.events.clone())?);
            }
            self.on_mouse.set(self.on_mouse.get() + 1);
            return Ok(());
        };
        self.manager.register(hotkey(combo, code)).map_err(|error| match error {
            global_hotkey::Error::AlreadyRegistered(_) => Error::Busy,
            other => Error::Os(other.to_string()),
        })
    }

    fn unregister(&self, combo: Combo) {
        let Key::Board(code) = combo.key else {
            self.on_mouse.set(self.on_mouse.get().saturating_sub(1));
            if self.on_mouse.get() == 0 {
                self.listener.take();
            }
            return;
        };
        // Nothing can be done when it fails: the event will find no action anyway.
        let _ = self.manager.unregister(hotkey(combo, code));
    }
}

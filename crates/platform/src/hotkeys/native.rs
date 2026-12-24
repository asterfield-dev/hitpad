// SPDX-License-Identifier: Apache-2.0
//! Global hotkeys of macOS and Windows.

use super::{Backend, Combo, Error, Events, lock};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, Mutex};

pub(super) type Keys = GlobalHotKeyManager;

/// `global-hotkey` takes a handler once for the whole process, so there is one for all and it
/// looks who gets the events now.
static CURRENT: Mutex<Option<Arc<Events>>> = Mutex::new(None);

pub(super) fn connect(events: Arc<Events>) -> Result<Keys, Error> {
    let keys = GlobalHotKeyManager::new().map_err(|error| Error::Os(error.to_string()))?;
    *lock(&CURRENT) = Some(events);
    GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
        let events = lock(&CURRENT).clone();
        if let Some(events) = events {
            events.handle(event.id, event.state == HotKeyState::Pressed);
        }
    }));
    Ok(keys)
}

impl Backend for Keys {
    fn register(&self, combo: Combo) -> Result<(), Error> {
        GlobalHotKeyManager::register(self, combo.hotkey()).map_err(|error| match error {
            global_hotkey::Error::AlreadyRegistered(_) => Error::Busy,
            other => Error::Os(other.to_string()),
        })
    }

    fn unregister(&self, combo: Combo) {
        // Nothing can be done when it fails: the event will find no action anyway.
        let _ = GlobalHotKeyManager::unregister(self, combo.hotkey());
    }
}

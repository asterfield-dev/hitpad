// SPDX-License-Identifier: Apache-2.0
//! Global hotkeys.

mod combo;
mod mouse;
#[cfg(any(target_os = "macos", windows))]
#[path = "native.rs"]
mod system;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "x11.rs"]
mod system;

pub use combo::{Combo, ComboError, Key, SIDE_BUTTONS};

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    PlaySound(u32),
    StopAll,
    ToggleMic,
    ShowWindow,
    ToggleDuck,
    ToggleMini,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Full,
    /// Wayland lets no program listen to the keys: the commands `hitpad play …` are to be
    /// assigned in the settings of the desktop.
    WaylandNeedsCli,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the shortcut is taken by another program")]
    Busy,
    #[error("the shortcut is already used in hitpad")]
    Duplicate(Action),
    #[error(transparent)]
    Invalid(#[from] ComboError),
    #[error("global shortcuts do not work on this system")]
    Unsupported,
    #[error("the system refused the shortcut: {0}")]
    Os(String),
}

pub fn support() -> Support {
    if cfg!(all(unix, not(target_os = "macos"))) {
        support_from(|name| std::env::var(name).ok())
    } else {
        Support::Full
    }
}

/// Under XWayland a grab of X11 works only over windows of X11, so it is not global.
fn support_from(env: impl Fn(&str) -> Option<String>) -> Support {
    let wayland = env("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || env("XDG_SESSION_TYPE").is_some_and(|v| v.eq_ignore_ascii_case("wayland"));
    if wayland { Support::WaylandNeedsCli } else { Support::Full }
}

type Callback = dyn Fn(Action, bool) + Send + Sync;

/// Who gets the presses now.
struct Events {
    callback: Box<Callback>,
    /// The id of a shortcut → the action.
    bound: Mutex<HashMap<u32, Action>>,
    /// Those held down: the release has to go to the same action as the press.
    held: Mutex<HashMap<u32, Action>>,
}

/// The mutexes here guard plain tables: a panic in the callback leaves them whole.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Events {
    fn handle(&self, id: u32, down: bool) {
        let action = {
            let mut held = lock(&self.held);
            match (down, held.entry(id)) {
                (false, Entry::Occupied(entry)) => Some(entry.remove()),
                // A press of a key that is held already is an auto-repeat.
                (true, Entry::Vacant(entry)) => lock(&self.bound).get(&id).map(|a| *entry.insert(*a)),
                _ => None,
            }
        };
        // The locks are free by now: the callback may call the manager.
        if let Some(action) = action {
            (self.callback)(action, down);
        }
    }
}

/// What the manager needs from the system. A key that is taken comes to nobody else, while a press of
/// a button of the mouse still reaches the program under the pointer as well. Apart, for the sake of tests without real keys.
trait Backend {
    fn register(&self, combo: Combo) -> Result<(), Error>;
    fn unregister(&self, combo: Combo);
}

struct Core<B: Backend> {
    backend: B,
    events: Arc<Events>,
    wanted: Vec<(Action, Combo)>,
    registered: Vec<Combo>,
    suspended: bool,
}

impl<B: Backend> Core<B> {
    fn new(backend: B, events: Arc<Events>) -> Self {
        Core { backend, events, wanted: Vec::new(), registered: Vec::new(), suspended: false }
    }

    fn set(&mut self, list: Vec<(Action, Combo)>) -> Vec<(Action, Combo, Error)> {
        let mut errors = Vec::new();
        self.wanted.clear();
        for (action, combo) in list {
            if let Err(error) = combo.check() {
                errors.push((action, combo, error.into()));
            } else if let Some((owner, _)) = self.wanted.iter().find(|(_, c)| *c == combo) {
                errors.push((action, combo, Error::Duplicate(*owner)));
            } else {
                self.wanted.push((action, combo));
            }
        }
        errors.extend(self.apply());
        errors
    }

    /// Brings the system to `wanted` and touches only the difference.
    fn apply(&mut self) -> Vec<(Action, Combo, Error)> {
        let target: &[(Action, Combo)] = if self.suspended { &[] } else { &self.wanted };
        let mut released = Vec::new();
        self.registered.retain(|combo| {
            let keep = target.iter().any(|(_, c)| c == combo);
            if !keep {
                self.backend.unregister(*combo);
                released.push(combo.id());
            }
            keep
        });

        let mut errors = Vec::new();
        for (action, combo) in target {
            if !self.registered.contains(combo) {
                match self.backend.register(*combo) {
                    Ok(()) => self.registered.push(*combo),
                    Err(error) => errors.push((*action, *combo, error)),
                }
            }
        }

        *lock(&self.events.bound) = target
            .iter()
            .filter(|(_, combo)| self.registered.contains(combo))
            .map(|(action, combo)| (combo.id(), *action))
            .collect();
        // A key taken off will not report its release: a sound played while held would stick.
        for id in released {
            self.events.handle(id, false);
        }
        errors
    }
}

/// Owns what is registered and takes it all off when dropped.
///
/// On macOS create and change it only in the main thread with a running event loop, on Windows
/// in a thread with a message loop. With X11 any thread will do.
pub struct Manager {
    core: Core<system::Keys>,
}

impl Manager {
    /// `callback(action, pressed)` is called without auto-repeats, with X11 and for the mouse on
    /// Windows in a thread of its own. There is to be only one manager at a time.
    pub fn new(callback: impl Fn(Action, bool) + Send + Sync + 'static) -> Result<Manager, Error> {
        let no_display = cfg!(all(unix, not(target_os = "macos"))) && std::env::var_os("DISPLAY").is_none();
        if support() != Support::Full || no_display {
            return Err(Error::Unsupported);
        }
        let events = Arc::new(Events {
            callback: Box::new(callback),
            bound: Mutex::default(),
            held: Mutex::default(),
        });
        let backend = system::connect(events.clone())?;
        Ok(Manager { core: Core::new(backend, events) })
    }

    /// Replaces the whole set. Returns what could not be assigned.
    pub fn set(&mut self, list: Vec<(Action, Combo)>) -> Vec<(Action, Combo, Error)> {
        self.core.set(list)
    }

    /// Gives all keys back to the system for a while: a person is pressing a new shortcut.
    pub fn suspend(&mut self) {
        self.core.suspended = true;
        self.core.apply();
    }

    pub fn resume(&mut self) -> Vec<(Action, Combo, Error)> {
        self.core.suspended = false;
        self.core.apply()
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.suspend();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        log: RefCell<Vec<String>>,
        busy: Option<Combo>,
    }

    impl Backend for Fake {
        fn register(&self, combo: Combo) -> Result<(), Error> {
            if self.busy == Some(combo) {
                return Err(Error::Busy);
            }
            self.log.borrow_mut().push(format!("+{combo}"));
            Ok(())
        }

        fn unregister(&self, combo: Combo) {
            self.log.borrow_mut().push(format!("-{combo}"));
        }
    }

    type Seen = Arc<Mutex<Vec<(Action, bool)>>>;

    fn core(busy: Option<&str>) -> (Core<Fake>, Seen) {
        let seen = Seen::default();
        let sink = seen.clone();
        let events = Arc::new(Events {
            callback: Box::new(move |action, down| lock(&sink).push((action, down))),
            bound: Mutex::default(),
            held: Mutex::default(),
        });
        let backend = Fake { busy: busy.map(c), ..Fake::default() };
        (Core::new(backend, events), seen)
    }

    fn c(text: &str) -> Combo {
        text.parse().unwrap()
    }

    fn take(core: &Core<Fake>) -> Vec<String> {
        core.backend.log.take()
    }

    #[test]
    fn only_the_difference_touches_the_system() {
        let (mut core, _) = core(None);
        assert!(core.set(vec![(Action::StopAll, c("F13")), (Action::ToggleMic, c("F14"))]).is_empty());
        assert_eq!(take(&core), ["+F13", "+F14"]);
        assert!(core.set(vec![(Action::PlaySound(1), c("F13")), (Action::ToggleDuck, c("F15"))]).is_empty());
        assert_eq!(take(&core), ["-F14", "+F15"]);
    }

    #[test]
    fn errors_are_per_item() {
        let (mut core, _) = core(Some("F14"));
        let errors = core.set(vec![
            (Action::StopAll, c("F13")),
            (Action::ToggleMic, c("F14")),
            (Action::ShowWindow, c("F13")),
            (Action::ToggleDuck, c("KeyA")),
        ]);
        let kinds: Vec<_> = errors.into_iter().map(|(a, _, e)| (a, e)).collect();
        assert_eq!(
            kinds,
            [
                (Action::ShowWindow, Error::Duplicate(Action::StopAll)),
                (Action::ToggleDuck, Error::Invalid(ComboError::NeedsModifier)),
                (Action::ToggleMic, Error::Busy),
            ]
        );
    }

    #[test]
    fn repeat_is_swallowed_and_release_follows_press() {
        let (mut core, seen) = core(None);
        core.set(vec![(Action::PlaySound(7), c("F13"))]);
        let id = c("F13").id();
        core.events.handle(id, true);
        core.events.handle(id, true);
        core.set(vec![(Action::StopAll, c("F13"))]);
        core.events.handle(id, false);
        core.events.handle(id, false);
        assert_eq!(*lock(&seen), [(Action::PlaySound(7), true), (Action::PlaySound(7), false)]);
    }

    #[test]
    fn suspend_releases_and_resume_restores() {
        let (mut core, seen) = core(None);
        core.set(vec![(Action::PlaySound(1), c("F13"))]);
        core.events.handle(c("F13").id(), true);
        take(&core);
        core.suspended = true;
        core.apply();
        assert_eq!(take(&core), ["-F13"]);
        assert_eq!(*lock(&seen), [(Action::PlaySound(1), true), (Action::PlaySound(1), false)]);
        // While suspended the system is left alone.
        assert!(core.set(vec![(Action::StopAll, c("F14"))]).is_empty());
        assert!(take(&core).is_empty());
        core.suspended = false;
        core.apply();
        assert_eq!(take(&core), ["+F14"]);
    }

    #[test]
    fn wayland_detection() {
        let with = |key: &'static str, value: &'static str| {
            support_from(move |name| (name == key).then(|| value.to_string()))
        };
        assert_eq!(with("WAYLAND_DISPLAY", "wayland-0"), Support::WaylandNeedsCli);
        assert_eq!(with("XDG_SESSION_TYPE", "wayland"), Support::WaylandNeedsCli);
        assert_eq!(with("XDG_SESSION_TYPE", "x11"), Support::Full);
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The buttons at the side of the mouse as shortcuts.
//!
//! No system has a call for them such as there is for keys, so we listen to the mouse, and only while
//! one of them is a shortcut. We only listen: the press reaches the program under the pointer too.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub(super) use self::macos::Listener;
#[cfg(windows)]
pub(super) use self::windows::Listener;

use super::{Combo, Key};

/// The modifiers that are down.
#[derive(Clone, Copy, Default)]
pub(super) struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
}

/// The side buttons that are down, with the shortcuts they were pressed for.
#[derive(Default)]
pub(super) struct Buttons(Vec<(u8, u32)>);

impl Buttons {
    /// A button went down or up. Returns what to tell [`Events::handle`](super::Events::handle): the
    /// modifiers may be up before the button is, so a release goes where its press went.
    pub fn turn(&mut self, button: u8, down: bool, mods: impl FnOnce() -> Mods) -> Option<(u32, bool)> {
        let before = self.0.iter().position(|(held, _)| *held == button).map(|at| self.0.swap_remove(at).1);
        if !down {
            return before.map(|id| (id, false));
        }
        // A button does not repeat. If it was down already, it went up while nobody listened.
        let Mods { ctrl, alt, shift, super_key } = mods();
        let id = Combo { ctrl, alt, shift, super_key, key: Key::Mouse(button) }.id();
        self.0.push((button, id));
        Some((id, true))
    }

    /// The shortcuts of those that are down.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn held(&self) -> impl Iterator<Item = u32> {
        self.0.iter().map(|(_, id)| *id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_goes_where_its_press_went() {
        let id = |text: &str| text.parse::<Combo>().unwrap().id();
        let mut buttons = Buttons::default();
        let ctrl = || Mods { ctrl: true, ..Mods::default() };
        assert_eq!(buttons.turn(4, true, ctrl), Some((id("Ctrl+Mouse4"), true)));
        assert_eq!(buttons.turn(5, true, Mods::default), Some((id("Mouse5"), true)));
        assert_eq!(buttons.turn(4, false, Mods::default), Some((id("Ctrl+Mouse4"), false)));
        assert_eq!(buttons.turn(4, false, Mods::default), None);
        assert_eq!(buttons.turn(5, false, ctrl), Some((id("Mouse5"), false)));
        // The release of this one was not told.
        buttons.turn(4, true, ctrl);
        assert_eq!(buttons.turn(4, true, Mods::default), Some((id("Mouse4"), true)));
        assert_eq!(buttons.turn(4, false, Mods::default), Some((id("Mouse4"), false)));
        assert_eq!(buttons.turn(4, false, Mods::default), None);
    }
}

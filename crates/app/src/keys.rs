// SPDX-License-Identifier: Apache-2.0
//! Keys: the global ones and recording a new shortcut in a field.

mod layout;

use std::collections::HashMap;
use std::str::FromStr;

use hitpad_library::model::SoundId;
use hitpad_platform::hotkeys::{self, Action, Combo, ComboError, Manager, Support};
use slint::winit_030::winit::event::{ElementState, KeyEvent};
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::App;
use crate::{post, ui, with};

#[derive(Default)]
pub struct Keys {
    manager: Option<Manager>,
    /// Which field waits for a shortcut.
    capturing: Option<Target>,
    pub mods: ModifiersState,
    /// Keys of our own window that are down, with what they have begun.
    held: HashMap<KeyCode, Action>,
}

/// Whose key it is. As text it is the same as in `Hotkeys.capture(target)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Editor,
    Sound(SoundId),
    StopAll,
    Mic,
    Show,
    Duck,
    Mini,
}

impl Target {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "editor" => Self::Editor,
            "stop-all" => Self::StopAll,
            "mic" => Self::Mic,
            "show" => Self::Show,
            "duck" => Self::Duck,
            "mini" => Self::Mini,
            _ => Self::Sound(text.strip_prefix("sound:")?.parse().ok()?),
        })
    }
}

impl Keys {
    pub fn start(&mut self) {
        if hotkeys::support() == Support::Full {
            match Manager::new(|action, down| post(move |a| a.act(action, down))) {
                Ok(manager) => self.manager = Some(manager),
                Err(e) => eprintln!("hitpad: global shortcuts are not available: {e}"),
            }
        }
    }

    /// The shortcut of this key and of the modifiers held now.
    fn combo(&self, code: KeyCode) -> Result<Combo, ComboError> {
        let m = self.mods;
        // The empty name is no key either.
        let name = layout::name(code).unwrap_or_default();
        Combo::from_winit(&name, m.control_key(), m.alt_key(), m.shift_key(), m.super_key())
    }
}

/// The shortcut to show. Empty if there is none.
pub fn shown(combo: Option<&str>) -> SharedString {
    combo.and_then(|c| Combo::from_str(c).ok()).map(label).unwrap_or_default().into()
}

/// The label of a shortcut with the letter that stands on this keyboard.
fn label(combo: Combo) -> String {
    let text = combo.display();
    let key = Combo { ctrl: false, alt: false, shift: false, super_key: false, ..combo }.display();
    match (layout::letter(&combo.code.to_string()), text.strip_suffix(&key)) {
        (Some(letter), Some(modifiers)) => format!("{modifiers}{letter}"),
        _ => text,
    }
}

/// The shortcut of a sound that has just got it, if the system did not give it.
pub fn refused(new: Option<&str>, old: Option<&str>, refused: &[Combo]) -> Option<Combo> {
    let combo = new.filter(|new| Some(*new) != old).and_then(|new| Combo::from_str(new).ok())?;
    refused.contains(&combo).then_some(combo)
}

impl App {
    pub fn bind_keys(&self, window: &ui::AppWindow) {
        let keys = window.global::<ui::Hotkeys>();
        keys.on_capture(|target| with(move |a| a.start_capture(&target)));
        keys.on_cancel(|| with(|a| a.end_capture()));
        keys.on_clear(|target| {
            with(move |a| {
                a.end_capture();
                if let Some(target) = Target::parse(&target) {
                    a.assign(target, None);
                }
            });
        });
    }

    // ---- Global keys ----

    /// All shortcuts that are set, with names for the messages.
    pub fn bindings(&self) -> Vec<(Action, Combo)> {
        let s = &self.lib.settings;
        let actions = [
            (Action::StopAll, &s.hotkey_stop_all),
            (Action::ToggleMic, &s.hotkey_mic),
            (Action::ShowWindow, &s.hotkey_show),
            (Action::ToggleDuck, &s.hotkey_duck),
            (Action::ToggleMini, &s.hotkey_mini),
        ];
        let sounds = self.lib.sounds().iter().map(|x| (Action::PlaySound(x.id), &x.hotkey));
        actions
            .into_iter()
            .chain(sounds)
            .filter_map(|(action, combo)| Some((action, Combo::from_str(combo.as_deref()?).ok()?)))
            .collect()
    }

    /// `loud`: the person has just set something, so a refusal of the system has to be shown.
    /// Returns the keys the system has refused.
    pub fn apply_hotkeys(&mut self, loud: bool) -> Vec<Combo> {
        let list = if self.lib.settings.hotkeys_on { self.bindings() } else { Vec::new() };
        let Some(manager) = &mut self.keys.manager else { return Vec::new() };
        let mut refused = Vec::new();
        for (_, combo, error) in manager.set(list) {
            // Repeats inside hitpad are seen in the fields as clashes.
            if !matches!(error, hotkeys::Error::Busy | hotkeys::Error::Os(_)) {
                continue;
            }
            refused.push(combo);
            if loud {
                self.tell_taken(combo);
            }
        }
        refused
    }

    pub fn tell_taken(&mut self, combo: Combo) {
        self.toast_error(|tr| tr.invoke_hotkey_taken(label(combo).into()));
    }

    // ---- Recording ----

    fn start_capture(&mut self, target: &str) {
        let Some(parsed) = Target::parse(target) else { return };
        self.keys.capturing = Some(parsed);
        // Else a shortcut that is set already would play its sound and not get to the field.
        if let Some(manager) = &mut self.keys.manager {
            manager.suspend();
        }
        if let Some(ui) = &self.ui {
            let keys = ui.global::<ui::Hotkeys>();
            keys.set_capturing(target.into());
            keys.set_pending(pending(self.keys.mods));
        }
    }

    pub fn end_capture(&mut self) {
        if self.keys.capturing.take().is_none() {
            return;
        }
        if let Some(manager) = &mut self.keys.manager {
            manager.resume();
        }
        if let Some(ui) = &self.ui {
            ui.global::<ui::Hotkeys>().set_capturing(SharedString::default());
        }
    }

    pub fn modifiers_changed(&mut self, mods: ModifiersState) {
        self.keys.mods = mods;
        if self.keys.capturing.is_some()
            && let Some(ui) = &self.ui
        {
            ui.global::<ui::Hotkeys>().set_pending(pending(mods));
        }
    }

    /// A key in the window. Returns true if it must not be passed on.
    pub fn key_event(&mut self, event: &KeyEvent) -> bool {
        let PhysicalKey::Code(code) = event.physical_key else { return self.keys.capturing.is_some() };
        self.key(code, event.state == ElementState::Pressed, event.repeat)
    }

    fn key(&mut self, code: KeyCode, down: bool, repeat: bool) -> bool {
        // The modifiers may be up before the key is: it alone tells whose release this is.
        if !down && let Some(action) = self.keys.held.remove(&code) {
            self.act(action, false);
            return true;
        }
        if repeat && self.keys.held.contains_key(&code) {
            return true;
        }
        let pressed = down && !repeat;
        let Some(target) = self.keys.capturing else { return pressed && self.local_hotkey(code) };
        if !pressed {
            return true;
        }
        let m = self.keys.mods;
        match code {
            KeyCode::Escape if m.is_empty() => {
                self.end_capture();
                return true;
            }
            // Tab moves the focus away, and the field gives up the recording itself.
            KeyCode::Tab if m.is_empty() || m == ModifiersState::SHIFT => return false,
            KeyCode::Backspace | KeyCode::Delete if m.is_empty() => {
                self.end_capture();
                self.assign(target, None);
                return true;
            }
            _ if is_modifier(code) => return true,
            _ => {}
        }
        match self.keys.combo(code).and_then(|c| c.check().map(|()| c)) {
            Ok(combo) => {
                self.end_capture();
                self.assign(target, Some(combo.to_string()));
            }
            // The field goes on waiting: the person will just add a modifier.
            Err(ComboError::NeedsModifier) => self.toast_error(|tr| tr.invoke_hotkey_needs_modifier()),
            Err(_) => {}
        }
        true
    }

    /// Wayland has no global keys: at least they work in our own window.
    fn local_hotkey(&mut self, code: KeyCode) -> bool {
        if self.keys.manager.is_some() || !self.lib.settings.hotkeys_on {
            return false;
        }
        let Ok(combo) = self.keys.combo(code) else { return false };
        let Some((action, _)) = self.bindings().into_iter().find(|(_, c)| *c == combo) else { return false };
        self.keys.held.insert(code, action);
        self.act(action, true);
        true
    }

    /// The releases will go to somebody else: the window has lost the keyboard or closes.
    pub fn release_keys(&mut self) {
        for (_, action) in std::mem::take(&mut self.keys.held) {
            self.act(action, false);
        }
    }

    fn assign(&mut self, target: Target, combo: Option<String>) {
        match target {
            Target::Editor => {
                self.editing.set_hotkey(combo);
                self.show_editor_hotkey();
                return;
            }
            Target::Sound(id) => {
                if let Some(mut sound) = self.lib.get(id).cloned() {
                    sound.hotkey = combo;
                    self.lib.update(sound);
                    self.save();
                }
            }
            Target::StopAll => self.lib.settings.hotkey_stop_all = combo,
            Target::Mic => self.lib.settings.hotkey_mic = combo,
            Target::Show => self.lib.settings.hotkey_show = combo,
            Target::Duck => self.lib.settings.hotkey_duck = combo,
            Target::Mini => self.lib.settings.hotkey_mini = combo,
        }
        self.save_settings();
        self.apply_hotkeys(true);
        self.refresh_pads();
        self.show_hotkeys();
    }

    // ---- Showing ----

    /// What else the shortcut clashes with. Empty if with nothing.
    pub fn conflict(&self, combo: Option<&str>, own: Action) -> SharedString {
        let (Some(combo), Some(ui)) = (combo.and_then(|c| Combo::from_str(c).ok()), &self.ui) else {
            return SharedString::default();
        };
        let other = self.bindings().into_iter().find(|(action, c)| *c == combo && *action != own);
        let tr = ui.global::<ui::Tr>();
        match other.map(|(action, _)| action) {
            Some(Action::PlaySound(id)) => {
                self.lib.get(id).map(|s| s.name.as_str().into()).unwrap_or_default()
            }
            Some(Action::StopAll) => tr.invoke_action_stop_all(),
            Some(Action::ToggleMic) => tr.invoke_action_mic(),
            Some(Action::ShowWindow) => tr.invoke_action_show(),
            Some(Action::ToggleDuck) => tr.invoke_action_duck(),
            Some(Action::ToggleMini) => tr.invoke_action_mini(),
            None => SharedString::default(),
        }
    }

    pub fn show_hotkeys(&self) {
        let Some(ui) = &self.ui else { return };
        let prefs = ui.global::<ui::Prefs>();
        let s = &self.lib.settings;
        let hotkey = |combo: &Option<String>, action| ui::Hotkey {
            text: shown(combo.as_deref()),
            conflict: self.conflict(combo.as_deref(), action),
        };
        prefs.set_key_stop_all(hotkey(&s.hotkey_stop_all, Action::StopAll));
        prefs.set_key_mic(hotkey(&s.hotkey_mic, Action::ToggleMic));
        prefs.set_key_show(hotkey(&s.hotkey_show, Action::ShowWindow));
        prefs.set_key_duck(hotkey(&s.hotkey_duck, Action::ToggleDuck));
        prefs.set_key_mini(hotkey(&s.hotkey_mini, Action::ToggleMini));
        let sounds: Vec<ui::SoundHotkey> = self
            .lib
            .sounds()
            .iter()
            .filter(|x| x.hotkey.is_some())
            .map(|x| ui::SoundHotkey {
                id: x.id as i32,
                name: x.name.as_str().into(),
                hotkey: hotkey(&x.hotkey, Action::PlaySound(x.id)),
            })
            .collect();
        prefs.set_sound_keys(ModelRc::new(VecModel::from(sounds)));
    }
}

fn is_modifier(code: KeyCode) -> bool {
    use KeyCode::*;
    matches!(
        code,
        ControlLeft
            | ControlRight
            | AltLeft
            | AltRight
            | ShiftLeft
            | ShiftRight
            | SuperLeft
            | SuperRight
            | Fn
    )
}

/// The modifiers held while we wait for the key itself.
fn pending(m: ModifiersState) -> SharedString {
    let names: [(bool, &str); 4] = if cfg!(target_os = "macos") {
        [(m.control_key(), "⌃"), (m.alt_key(), "⌥"), (m.shift_key(), "⇧"), (m.super_key(), "⌘")]
    } else {
        [
            (m.control_key(), "Ctrl+"),
            (m.alt_key(), "Alt+"),
            (m.shift_key(), "Shift+"),
            (m.super_key(), "Win+"),
        ]
    };
    names.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<String>().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::tests::{Home, app, tone};
    use hitpad_library::model::{PlayMode, Sound};

    #[test]
    fn a_sound_ends_with_its_key_and_not_with_the_modifiers() {
        let home = Home::new();
        let mut a = app(&home);
        let sound = Sound { hotkey: Some("Ctrl+KeyH".into()), mode: PlayMode::Hold, ..Sound::default() };
        let id = a.lib.add(tone(&home, "horn"), sound).unwrap();
        let down = |a: &App| a.keys.held.get(&KeyCode::KeyH).copied();

        a.modifiers_changed(ModifiersState::CONTROL);
        assert!(a.key(KeyCode::KeyH, true, false));
        assert_eq!(down(&a), Some(Action::PlaySound(id)));
        assert!(a.key(KeyCode::KeyH, true, true), "a repeat is not for the window either");
        // Ctrl goes up first.
        a.modifiers_changed(ModifiersState::empty());
        assert!(a.key(KeyCode::KeyH, false, false), "the release has found its press");
        assert_eq!(down(&a), None);
        assert!(!a.key(KeyCode::KeyH, false, false));

        // The window loses the keyboard, and the release goes to somebody else.
        a.modifiers_changed(ModifiersState::CONTROL);
        a.key(KeyCode::KeyH, true, false);
        a.release_keys();
        assert_eq!(down(&a), None);
        // Without its modifiers the key belongs to the window.
        a.modifiers_changed(ModifiersState::empty());
        assert!(!a.key(KeyCode::KeyH, true, false));
    }

    #[test]
    fn only_the_new_key_of_a_sound_is_told_about() {
        let combo = |text: &str| Combo::from_str(text).unwrap();
        let taken = [combo("Ctrl+KeyH"), combo("Ctrl+KeyJ")];
        assert_eq!(refused(Some("Ctrl+KeyH"), None, &taken), Some(taken[0]));
        assert_eq!(refused(Some("Ctrl+KeyJ"), Some("Ctrl+KeyH"), &taken), Some(taken[1]));
        assert_eq!(refused(Some("Ctrl+KeyH"), Some("Ctrl+KeyH"), &taken), None, "that was known before");
        assert_eq!(refused(Some("Ctrl+KeyK"), None, &taken), None);
        assert_eq!(refused(None, Some("Ctrl+KeyH"), &taken), None);
    }
}

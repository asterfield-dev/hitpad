// SPDX-License-Identifier: Apache-2.0
//! Keys: the global ones and recording a new shortcut in a field.

mod layout;

use std::collections::HashMap;
use std::str::FromStr;

use hitpad_library::model::SoundId;
use hitpad_platform::hotkeys::{self, Action, Combo, ComboError, Key, Manager, Support};
use slint::winit_030::winit::event::{ElementState, KeyEvent, MouseButton};
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::App;
use crate::toasts::Act;
use crate::{post, ui, with};

#[derive(Default)]
pub struct Keys {
    manager: Option<Manager>,
    /// Which field waits for a shortcut.
    capturing: Option<Target>,
    pub mods: ModifiersState,
    /// Keys of our own window that are down, with what they have begun.
    held: HashMap<Pressed, Action>,
    /// A button of the mouse that was pressed for a field, and what the field will get.
    clicked: Option<(u8, Target, Combo)>,
}

/// What of our own window is down.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Pressed {
    Key(KeyCode),
    /// By the number that [`Key::Mouse`] has.
    Mouse(u8),
}

/// Whose key it is. As text it is the same as in `Hotkeys.capture(target)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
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

    fn mouse_combo(&self, button: u8) -> Combo {
        let m = self.mods;
        Combo {
            ctrl: m.control_key(),
            alt: m.alt_key(),
            shift: m.shift_key(),
            super_key: m.super_key(),
            key: Key::Mouse(button),
        }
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
    match (layout::letter(&combo.key.to_string()), text.strip_suffix(&key)) {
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
        keys.on_unbind_others(|target| {
            with(move |a| {
                if let Some(target) = Target::parse(&target) {
                    a.unbind_others(target);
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

    /// Every key of both windows. `real`: a person did it, and not the system that tidies up after a
    /// window that loses the keyboard.
    pub fn shift_event(&mut self, event: &KeyEvent, real: bool) {
        let shift = matches!(event.physical_key, PhysicalKey::Code(KeyCode::ShiftLeft | KeyCode::ShiftRight));
        if shift && real && event.state == ElementState::Released {
            self.play_picked();
        }
    }

    /// A key in the window. Returns true if it must not be passed on.
    pub fn key_event(&mut self, event: &KeyEvent) -> bool {
        let PhysicalKey::Code(code) = event.physical_key else { return self.keys.capturing.is_some() };
        self.key(code, event.state == ElementState::Pressed, event.repeat)
    }

    fn key(&mut self, code: KeyCode, down: bool, repeat: bool) -> bool {
        // The modifiers may be up before the key is: it alone tells whose release this is.
        let key = Pressed::Key(code);
        if !down && let Some(action) = self.keys.held.remove(&key) {
            self.act(action, false);
            return true;
        }
        if repeat && self.keys.held.contains_key(&key) {
            return true;
        }
        let pressed = down && !repeat;
        let Some(target) = self.keys.capturing else {
            let combo = self.keys.combo(code).ok();
            return pressed && combo.is_some_and(|combo| self.local_hotkey(key, combo));
        };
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
            Ok(combo) => self.caught(target, combo),
            // The field goes on waiting: the person will just add a modifier.
            Err(ComboError::NeedsModifier) => self.toast_error(|tr| tr.invoke_hotkey_needs_modifier()),
            Err(_) => {}
        }
        true
    }

    /// The field has got what it waited for.
    fn caught(&mut self, target: Target, combo: Combo) {
        self.end_capture();
        self.assign(target, Some(combo.to_string()));
        if let Target::Sound(id) = target {
            self.tell_shared(id);
        }
    }

    /// A button of the mouse in the window. Returns true if it must not be passed on.
    pub fn mouse_event(&mut self, button: MouseButton, state: ElementState) -> bool {
        let button = match button {
            MouseButton::Back => 4,
            MouseButton::Forward => 5,
            _ => return false,
        };
        let key = Pressed::Mouse(button);
        let combo = self.keys.mouse_combo(button);
        if state == ElementState::Pressed {
            // Its release may have gone to another window, so nothing is left of the press before.
            self.keys.clicked = self.keys.capturing.map(|target| (button, target, combo));
            if self.keys.clicked.is_none() {
                return self.local_hotkey(key, combo);
            }
            if let Some(ui) = &self.ui {
                ui.global::<ui::Hotkeys>().set_pending(label(combo).into());
            }
            return true;
        }
        if let Some(action) = self.keys.held.remove(&key) {
            self.act(action, false);
            return true;
        }
        // Only now: the system tells the listener of this very press apart from us, and a sound that has
        // got the button already would begin to play.
        let Some((_, target, combo)) = self.keys.clicked.take_if(|(clicked, ..)| *clicked == button) else {
            return false;
        };
        if self.keys.capturing == Some(target) {
            self.caught(target, combo);
        }
        true
    }

    /// Wayland has no global keys: at least they work in our own window.
    fn local_hotkey(&mut self, key: Pressed, combo: Combo) -> bool {
        if self.keys.manager.is_some() || !self.lib.settings.hotkeys_on {
            return false;
        }
        let Some((action, _)) = self.bindings().into_iter().find(|(_, c)| *c == combo) else { return false };
        self.keys.held.insert(key, action);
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
        if target == Target::Editor {
            self.editing.set_hotkey(combo);
            return self.show_editor_hotkey();
        }
        self.bind(self.owner(target), combo);
        self.hotkeys_changed();
    }

    /// Whose shortcut the field sets.
    fn owner(&self, target: Target) -> Action {
        match target {
            Target::Editor => Action::PlaySound(self.editing.id()),
            Target::Sound(id) => Action::PlaySound(id),
            Target::StopAll => Action::StopAll,
            Target::Mic => Action::ToggleMic,
            Target::Show => Action::ShowWindow,
            Target::Duck => Action::ToggleDuck,
            Target::Mini => Action::ToggleMini,
        }
    }

    fn bound(&self, action: Action) -> Option<&str> {
        let s = &self.lib.settings;
        let combo = match action {
            Action::PlaySound(id) => &self.lib.get(id)?.hotkey,
            Action::StopAll => &s.hotkey_stop_all,
            Action::ToggleMic => &s.hotkey_mic,
            Action::ShowWindow => &s.hotkey_show,
            Action::ToggleDuck => &s.hotkey_duck,
            Action::ToggleMini => &s.hotkey_mini,
        };
        combo.as_deref()
    }

    /// Only writes it down. After the last one call `hotkeys_changed`.
    fn bind(&mut self, action: Action, combo: Option<String>) {
        let s = &mut self.lib.settings;
        match action {
            Action::PlaySound(id) => {
                // The sheet of this sound writes all of it when it is saved.
                if self.editing.edits(id) {
                    self.editing.set_hotkey(combo.clone());
                }
                if let Some(mut sound) = self.lib.get(id).cloned() {
                    sound.hotkey = combo;
                    self.lib.update(sound);
                }
            }
            Action::StopAll => s.hotkey_stop_all = combo,
            Action::ToggleMic => s.hotkey_mic = combo,
            Action::ShowWindow => s.hotkey_show = combo,
            Action::ToggleDuck => s.hotkey_duck = combo,
            Action::ToggleMini => s.hotkey_mini = combo,
        }
    }

    fn hotkeys_changed(&mut self) {
        self.save();
        self.save_settings();
        self.apply_hotkeys(true);
        self.refresh_pads();
        self.show_hotkeys();
        self.show_editor_hotkey();
    }

    /// Whoever else has the shortcut of this field loses it. "Undo" gives it back.
    pub fn unbind_others(&mut self, target: Target) {
        let own = self.owner(target);
        let combo = match target {
            Target::Editor => self.editing.hotkey(),
            _ => self.bound(own),
        };
        let Some(combo) = combo.and_then(|c| Combo::from_str(c).ok()) else { return };
        let others = self.bindings().into_iter().filter(|(action, c)| *c == combo && *action != own);
        let lost: Vec<(Action, String)> =
            others.filter_map(|(action, _)| Some((action, self.bound(action)?.to_owned()))).collect();
        if lost.is_empty() {
            return;
        }
        for (action, _) in &lost {
            self.bind(*action, None);
        }
        self.hotkeys_changed();
        self.toast_act(|tr| tr.invoke_hotkey_freed(label(combo).into()), Act::Keys(lost));
    }

    /// Gives back what [`Self::unbind_others`] took, but not to those who have got another one since.
    pub fn rebind(&mut self, lost: Vec<(Action, String)>) {
        for (action, combo) in lost {
            if self.bound(action).is_none() {
                self.bind(action, Some(combo));
            }
        }
        self.hotkeys_changed();
    }

    /// A tile has no room to say that its new shortcut is used elsewhere too, and a field says it itself.
    fn tell_shared(&mut self, id: SoundId) {
        if self.ui.as_ref().is_some_and(|ui| ui.global::<ui::Prefs>().get_open()) {
            return;
        }
        let name = self.conflict(self.bound(Action::PlaySound(id)), Action::PlaySound(id));
        if !name.is_empty() {
            self.toast_act(move |tr| tr.invoke_hotkey_shared(name), Act::Unbind(id));
        }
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
        let down = |a: &App| a.keys.held.get(&Pressed::Key(KeyCode::KeyH)).copied();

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

    #[test]
    fn a_side_button_is_caught_when_it_goes_up() {
        let home = Home::new();
        let mut a = app(&home);
        let id = a.lib.add(tone(&home, "horn"), Sound { name: "horn".into(), ..Sound::default() }).unwrap();
        let hotkey = |a: &App| a.lib.get(id).unwrap().hotkey.clone();
        let (down, up) = (ElementState::Pressed, ElementState::Released);

        assert!(!a.mouse_event(MouseButton::Back, down), "it goes to the window as before");
        assert!(!a.mouse_event(MouseButton::Back, up));

        let field = format!("sound:{id}");
        a.start_capture(&field);
        a.modifiers_changed(ModifiersState::CONTROL);
        assert!(!a.mouse_event(MouseButton::Left, down), "the others click");
        assert!(a.mouse_event(MouseButton::Back, down));
        assert_eq!(hotkey(&a), None);
        a.modifiers_changed(ModifiersState::empty());
        assert!(a.mouse_event(MouseButton::Back, up));
        assert_eq!(hotkey(&a).as_deref(), Some("Ctrl+Mouse4"));
        assert_eq!(a.keys.capturing, None);

        // Given up while the button was down.
        a.start_capture(&field);
        assert!(a.mouse_event(MouseButton::Forward, down));
        a.end_capture();
        assert!(a.mouse_event(MouseButton::Forward, up));
        assert_eq!(hotkey(&a).as_deref(), Some("Ctrl+Mouse4"));

        // Without global keys it plays in our own window.
        a.modifiers_changed(ModifiersState::CONTROL);
        assert!(a.mouse_event(MouseButton::Back, down));
        assert_eq!(a.keys.held.get(&Pressed::Mouse(4)), Some(&Action::PlaySound(id)));
        a.modifiers_changed(ModifiersState::empty());
        assert!(a.mouse_event(MouseButton::Back, up));
        assert!(a.keys.held.is_empty());
    }

    #[test]
    fn the_others_lose_the_key_and_get_it_back() {
        let home = Home::new();
        let mut a = app(&home);
        let mut add = |name: &str, key: &str| {
            let sound = Sound { name: name.into(), hotkey: Some(key.into()), ..Sound::default() };
            a.lib.add(tone(&home, name), sound).unwrap()
        };
        let (horn, drums, frog) = (add("horn", "F9"), add("drums", "F9"), add("frog", "F8"));
        a.lib.settings.hotkey_duck = Some("F9".into());
        a.refresh_pads();
        let keys = |a: &App| {
            let sound = |id| a.lib.get(id).unwrap().hotkey.clone().unwrap_or_default();
            [sound(horn), sound(drums), sound(frog), a.lib.settings.hotkey_duck.clone().unwrap_or_default()]
        };

        a.unbind_others(Target::Sound(horn));
        assert_eq!(keys(&a), ["F9", "", "F8", ""]);
        assert!(a.conflict(Some("F9"), Action::PlaySound(horn)).is_empty());
        // The ducking has got another one meanwhile: "Undo" leaves it.
        a.assign(Target::Duck, Some("F7".into()));
        a.rebind(vec![(Action::PlaySound(drums), "F9".into()), (Action::ToggleDuck, "F9".into())]);
        assert_eq!(keys(&a), ["F9", "F9", "F8", "F7"]);

        // On the sheet the key is not in the library yet.
        a.edit_sound(frog);
        a.assign(Target::Editor, Some("F9".into()));
        a.unbind_others(Target::Editor);
        assert_eq!(keys(&a), ["", "", "F8", "F7"]);
        assert_eq!(a.editing.hotkey(), Some("F9"));
    }
}

//! Клавиши: общие для системы и захват новой комбинации в поле.

use std::str::FromStr;

use kvak_library::model::SoundId;
use kvak_platform::hotkeys::{self, Action, Combo, ComboError, Manager, Support};
use slint::winit_030::winit::event::{ElementState, KeyEvent};
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::App;
use crate::{post, ui, with};

#[derive(Default)]
pub struct Keys {
    manager: Option<Manager>,
    /// Какое поле ждёт комбинацию.
    capturing: Option<Target>,
    pub mods: ModifiersState,
}

/// Чья это клавиша. Строковый вид тот же, что в `Hotkeys.capture(target)`.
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
                Err(e) => eprintln!("kvak: global shortcuts are not available: {e}"),
            }
        }
    }
}

/// Комбинация для показа. Пустая строка, если клавиши нет.
pub fn shown(combo: Option<&str>) -> SharedString {
    combo.and_then(|c| Combo::from_str(c).ok()).map(|c| c.display()).unwrap_or_default().into()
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

    // ---- Общие клавиши ----

    /// Все назначенные комбинации вместе с именами для сообщений.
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

    /// `loud`: человек только что что-то назначил, отказ системы надо показать.
    /// Returns the keys the system has refused.
    pub fn apply_hotkeys(&mut self, loud: bool) -> Vec<Combo> {
        let list = if self.lib.settings.hotkeys_on { self.bindings() } else { Vec::new() };
        let Some(manager) = &mut self.keys.manager else { return Vec::new() };
        let mut refused = Vec::new();
        for (_, combo, error) in manager.set(list) {
            // Повторы внутри kvak видны в полях как пересечения.
            if !matches!(error, hotkeys::Error::Busy | hotkeys::Error::Os(_)) {
                continue;
            }
            refused.push(combo);
            if loud {
                self.toast_error(|tr| tr.invoke_hotkey_taken(combo.display().into()));
            }
        }
        refused
    }

    // ---- Захват ----

    fn start_capture(&mut self, target: &str) {
        let Some(parsed) = Target::parse(target) else { return };
        self.keys.capturing = Some(parsed);
        // Иначе уже назначенная комбинация сыграла бы звук и не дошла до поля.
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

    /// Клавиша в окне. Возвращает true, если дальше её передавать не надо.
    pub fn key_event(&mut self, event: &KeyEvent) -> bool {
        let PhysicalKey::Code(code) = event.physical_key else { return self.keys.capturing.is_some() };
        let Some(target) = self.keys.capturing else { return self.local_hotkey(code, event) };
        if event.state != ElementState::Pressed || event.repeat {
            return true;
        }
        let m = self.keys.mods;
        match code {
            KeyCode::Escape if m.is_empty() => {
                self.end_capture();
                return true;
            }
            // Tab уводит фокус, поле отменит захват само.
            KeyCode::Tab if m.is_empty() || m == ModifiersState::SHIFT => return false,
            KeyCode::Backspace | KeyCode::Delete if m.is_empty() => {
                self.end_capture();
                self.assign(target, None);
                return true;
            }
            _ if is_modifier(code) => return true,
            _ => {}
        }
        let name = format!("{code:?}");
        let combo = Combo::from_winit(&name, m.control_key(), m.alt_key(), m.shift_key(), m.super_key())
            .and_then(|c| c.check().map(|()| c));
        match combo {
            Ok(combo) => {
                self.end_capture();
                self.assign(target, Some(combo.to_string()));
            }
            // Поле остаётся ждать: человек просто добавит модификатор.
            Err(ComboError::NeedsModifier) => self.toast_error(|tr| tr.invoke_hotkey_needs_modifier()),
            Err(_) => {}
        }
        true
    }

    /// На Wayland общих клавиш нет: хотя бы в своём окне они работают.
    fn local_hotkey(&mut self, code: KeyCode, event: &KeyEvent) -> bool {
        if self.keys.manager.is_some() || !self.lib.settings.hotkeys_on || event.repeat {
            return false;
        }
        let m = self.keys.mods;
        let name = format!("{code:?}");
        let Ok(combo) = Combo::from_winit(&name, m.control_key(), m.alt_key(), m.shift_key(), m.super_key())
        else {
            return false;
        };
        let Some((action, _)) = self.bindings().into_iter().find(|(_, c)| *c == combo) else { return false };
        self.act(action, event.state == ElementState::Pressed);
        true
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

    // ---- Показ ----

    /// С кем ещё пересекается комбинация. Пусто, если ни с кем.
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

/// Зажатые модификаторы, пока ждём саму клавишу.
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

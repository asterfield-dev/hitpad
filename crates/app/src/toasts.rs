// SPDX-License-Identifier: Apache-2.0
//! Short messages at the bottom of the window, and what their button does.

use std::rc::Rc;
use std::time::{Duration, Instant};

use hitpad_library::Trash;
use hitpad_library::model::{Group, SoundId};
use hitpad_platform::hotkeys::Action;
use slint::{ComponentHandle, Model, SharedString, Timer, VecModel};

use crate::app::App;
use crate::keys::Target;
use crate::{ui, with};

/// How long a card goes out of sight, a little more than its motion in the window.
const LEAVE: Duration = Duration::from_millis(200);

/// How long a message stays after the pointer has left it.
const LINGER: Duration = Duration::from_secs(2);

/// A person does not read more than three messages.
const MAX: usize = 3;

pub enum Act {
    /// "Undo".
    Sound(Box<Trash>),
    Group {
        group: Group,
        at: usize,
        members: Vec<SoundId>,
    },
    /// "Undo" for hotkeys taken away: whose they were.
    Keys(Vec<(Action, String)>),
    /// "Unbind the others": this sound keeps its hotkey.
    Unbind(SoundId),
    /// "What's new": a page of the settings.
    News,
}

#[derive(Default)]
pub struct ToastList {
    items: Rc<VecModel<ui::Toast>>,
    meta: Vec<Meta>,
    next_id: i32,
}

struct Meta {
    id: i32,
    until: Instant,
    /// The pointer is over it: it waits.
    held: bool,
    act: Option<Act>,
}

impl App {
    pub fn bind_toasts(&self, window: &ui::AppWindow) {
        let toasts = window.global::<ui::Toasts>();
        toasts.set_items(self.toasts.items.clone().into());
        toasts.on_act(|id| with(move |a| a.toast_acted(id)));
        toasts.on_dismiss(|id| with(move |a| drop(a.toasts.take(id))));
        toasts.on_held(|id, on| with(move |a| a.toasts.hold(id, on)));
    }

    pub fn toast(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString) {
        self.push_toast(text, None, false);
    }

    pub fn toast_error(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString) {
        self.push_toast(text, None, true);
    }

    pub fn toast_undo(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString, undo: Act) {
        self.push_toast(text, Some(undo), false);
    }

    /// About a new version, with the page that tells what is in it.
    pub fn toast_news(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString) {
        self.push_toast(text, Some(Act::News), false);
    }

    /// Something was done that a button of the message can take further.
    pub fn toast_act(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString, act: Act) {
        self.push_toast(text, Some(act), false);
    }

    fn push_toast(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString, act: Option<Act>, error: bool) {
        // No window: nowhere to show it, and we do not bother the tray with small things.
        let Some(window) = &self.ui else { return };
        let tr = window.global::<ui::Tr>();
        let text = text(&tr);
        if self.toasts.items.iter().any(|t| t.text == text && !t.leaving && act.is_none()) {
            return;
        }
        let action = match &act {
            Some(Act::Sound(_) | Act::Group { .. } | Act::Keys(_)) => tr.invoke_undo(),
            Some(Act::Unbind(_)) => tr.invoke_unbind_others(),
            Some(Act::News) => tr.invoke_whats_new(),
            None => SharedString::default(),
        };
        while self.toasts.meta.len() >= MAX {
            let oldest = self.toasts.meta[0].id;
            self.toasts.take(oldest);
        }
        let id = self.toasts.next_id;
        self.toasts.next_id += 1;
        let seconds = if act.is_some() || error { 7 } else { 4 };
        self.toasts.meta.push(Meta {
            id,
            until: Instant::now() + Duration::from_secs(seconds),
            held: false,
            act,
        });
        self.toasts.items.push(ui::Toast { id, text, action, error, leaving: false });
        self.wake_live();
    }

    fn toast_acted(&mut self, id: i32) {
        match self.toasts.take(id).and_then(|m| m.act) {
            Some(Act::Sound(trash)) => self.restore_sound(*trash),
            Some(Act::Group { group, at, members }) => self.restore_group(group, at, members),
            Some(Act::Keys(list)) => self.rebind(list),
            Some(Act::Unbind(id)) => self.unbind_others(Target::Sound(id)),
            Some(Act::News) => self.open_prefs(ui::SettingsPage::News),
            None => {}
        }
    }
}

impl ToastList {
    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    pub fn expire(&mut self) {
        let now = Instant::now();
        while let Some(id) = self.meta.iter().find(|m| m.until <= now && !m.held).map(|m| m.id) {
            self.take(id);
        }
    }

    /// Nobody can press a button that has just gone from under the pointer.
    fn hold(&mut self, id: i32, on: bool) {
        if let Some(meta) = self.meta.iter_mut().find(|m| m.id == id) {
            meta.held = on;
            meta.until = meta.until.max(Instant::now() + LINGER);
        }
    }

    pub fn clear(&mut self) {
        self.meta.clear();
        self.items.set_vec(Vec::new());
    }

    fn take(&mut self, id: i32) -> Option<Meta> {
        let at = self.meta.iter().position(|m| m.id == id)?;
        if let Some((row, mut toast)) = self.items.iter().enumerate().find(|(_, t)| t.id == id) {
            toast.leaving = true;
            self.items.set_row_data(row, toast);
        }
        let items = self.items.clone();
        Timer::single_shot(LEAVE, move || {
            if let Some(row) = items.iter().position(|t| t.id == id) {
                items.remove(row);
            }
        });
        Some(self.meta.remove(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::tests::{Home, app};

    #[test]
    fn a_message_under_the_pointer_waits() {
        let home = Home::new();
        let mut a = app(&home);
        a.toast(|_| "read me".into());
        a.toast(|_| "gone".into());
        let (read, now) = (a.toasts.meta[0].id, Instant::now());
        a.toasts.hold(read, true);
        for meta in &mut a.toasts.meta {
            meta.until = now;
        }
        a.toasts.expire();
        assert_eq!(a.toasts.meta.iter().map(|m| m.id).collect::<Vec<_>>(), [read]);
        // The pointer has left: there is still a moment to come back.
        a.toasts.hold(read, false);
        a.toasts.expire();
        assert!(!a.toasts.is_empty());
        a.toasts.meta[0].until = now;
        a.toasts.expire();
        assert!(a.toasts.is_empty());
    }
}

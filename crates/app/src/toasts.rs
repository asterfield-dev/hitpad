// SPDX-License-Identifier: Apache-2.0
//! Short messages at the bottom of the window, and what their button does.

use std::rc::Rc;
use std::time::{Duration, Instant};

use hitpad_library::Trash;
use hitpad_library::model::{Group, SoundId};
use slint::{ComponentHandle, Model, SharedString, Timer, VecModel};

use crate::app::App;
use crate::{ui, with};

/// How long a card goes out of sight, a little more than its motion in the window.
const LEAVE: Duration = Duration::from_millis(200);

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
    /// "What's new": a page in the browser.
    Page(String),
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
    act: Option<Act>,
}

impl App {
    pub fn bind_toasts(&self, window: &ui::AppWindow) {
        let toasts = window.global::<ui::Toasts>();
        toasts.set_items(self.toasts.items.clone().into());
        toasts.on_act(|id| with(move |a| a.toast_acted(id)));
        toasts.on_dismiss(|id| with(move |a| drop(a.toasts.take(id))));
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
    pub fn toast_link(&mut self, text: impl FnOnce(&ui::Tr) -> SharedString, url: String) {
        self.push_toast(text, Some(Act::Page(url)), false);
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
            Some(Act::Sound(_) | Act::Group { .. }) => tr.invoke_undo(),
            Some(Act::Page(_)) => tr.invoke_whats_new(),
            None => SharedString::default(),
        };
        while self.toasts.meta.len() >= MAX {
            let oldest = self.toasts.meta[0].id;
            self.toasts.take(oldest);
        }
        let id = self.toasts.next_id;
        self.toasts.next_id += 1;
        let seconds = if act.is_some() || error { 7 } else { 4 };
        self.toasts.meta.push(Meta { id, until: Instant::now() + Duration::from_secs(seconds), act });
        self.toasts.items.push(ui::Toast { id, text, action, error, leaving: false });
        self.wake_live();
    }

    fn toast_acted(&mut self, id: i32) {
        match self.toasts.take(id).and_then(|m| m.act) {
            Some(Act::Sound(trash)) => self.restore_sound(*trash),
            Some(Act::Group { group, at, members }) => self.restore_group(group, at, members),
            Some(Act::Page(url)) => self.open_page(&url),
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
        while let Some(id) = self.meta.iter().find(|m| m.until <= now).map(|m| m.id) {
            self.take(id);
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

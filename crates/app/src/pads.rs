// SPDX-License-Identifier: Apache-2.0
//! The tiles of the main screen: the selection, the groups, what is playing.

use std::collections::HashMap;
use std::rc::Rc;

use hitpad_engine::{Playing, Press};
use hitpad_library::model::{Group, GroupId, Sound, SoundId, View};
use hitpad_library::{Library, Trash};
use hitpad_platform::hotkeys::Combo;
use hitpad_platform::system;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::app::{App, mode_to_ui};
use crate::keys::shown;
use crate::toasts::Undo;
use crate::{ui, with};

/// The values of Pads.group for "All" and "Favorites".
const ALL: i32 = -1;
const FAVORITES: i32 = -2;

#[derive(Default)]
pub struct PadList {
    items: Rc<VecModel<ui::Pad>>,
    progress: Rc<VecModel<f32>>,
    /// Where in `items` a sound is.
    rows: HashMap<SoundId, usize>,
    /// Who played in the last frame: only they and the new ones are updated.
    active: Vec<SoundId>,
}

impl App {
    pub fn bind_pads(&self, window: &ui::AppWindow) {
        let pads = window.global::<ui::Pads>();
        self.pads.bind(&pads);
        pads.set_as_list(self.lib.settings.view == View::List);
        pads.set_compact(self.lib.settings.compact);
        let id = |id: i32| id as SoundId;

        pads.on_search(|| with(|a| a.refresh_pads()));
        pads.on_group_picked(|| with(|a| a.refresh_pads()));
        pads.on_view_changed(|| with(|a| a.view_changed()));
        pads.on_group_created(|name| with(move |a| a.create_group(&name)));
        pads.on_group_renamed(move |group, name| {
            with(move |a| {
                if a.lib.rename_group(id(group), name.trim()) {
                    a.groups_changed();
                }
            });
        });
        pads.on_group_removed(move |group| with(move |a| a.remove_group(id(group))));

        bind_presses(&pads);
        pads.on_mini(|| with(|a| a.toggle_mini(None)));
        pads.on_preview(move |s| with(move |a| a.listen(id(s))));
        pads.on_edit(move |s| with(move |a| a.edit_sound(id(s))));
        pads.on_favorite_toggled(move |s| with(move |a| a.change(id(s), |x| x.favorite = !x.favorite)));
        pads.on_moved(move |s, group| {
            with(move |a| a.change(id(s), move |x| x.group = (group >= 0).then_some(group as GroupId)));
        });
        pads.on_reveal(move |s| {
            with(move |a| {
                let result = system::reveal(&a.lib.wav_path(id(s)));
                a.report(result);
            });
        });
        pads.on_remove(move |s| with(move |a| a.remove_sound(id(s))));
        pads.on_add(crate::import::pick_files);
    }

    fn change(&mut self, id: SoundId, f: impl FnOnce(&mut Sound)) {
        let Some(mut sound) = self.lib.get(id).cloned() else { return };
        f(&mut sound);
        self.lib.update(sound);
        self.save();
        self.refresh_pads();
    }

    fn view_changed(&mut self) {
        let Some(ui) = &self.ui else { return };
        self.lib.settings.view = if ui.global::<ui::Pads>().get_as_list() { View::List } else { View::Tiles };
        self.save_settings();
    }

    /// Builds the selection anew: the query, the group or the library itself has changed.
    pub fn refresh_pads(&mut self) {
        self.tell_saved();
        self.refresh_mini();
        let Some(window) = &self.ui else { return };
        let pads = window.global::<ui::Pads>();
        let (group, query) = (pads.get_group(), pads.get_query());
        let mut found: Vec<(u8, &Sound)> = self
            .lib
            .sounds()
            .iter()
            .filter(|s| match group {
                ALL => true,
                FAVORITES => s.favorite,
                g => s.group == Some(g as GroupId),
            })
            .filter_map(|s| crate::search::rank(&s.name, &query).map(|rank| (rank, s)))
            .collect();
        // The sort is stable: equal ones stay in the order of the library.
        found.sort_by_key(|(rank, _)| *rank);
        self.pads.fill(found.into_iter().map(|(_, sound)| sound));

        pads.set_total(self.lib.sounds().len() as i32);
        pads.set_favorites(self.lib.sounds().iter().filter(|s| s.favorite).count() as i32);
        let groups = pads.get_groups();
        for (row, mut group) in groups.iter().enumerate() {
            let count = self.members(group.id as GroupId);
            if group.count != count {
                group.count = count;
                groups.set_row_data(row, group);
            }
        }
        let current = pads.get_current();
        if current >= self.pads.items.row_count() as i32 || !query.is_empty() {
            pads.set_current(0);
        }
        self.pads.play(&self.lib, &self.engine.snapshot().voices);
    }

    // ---- Groups ----

    fn members(&self, id: GroupId) -> i32 {
        self.lib.sounds().iter().filter(|s| s.group == Some(id)).count() as i32
    }

    pub fn show_groups(&self) {
        let Some(window) = &self.ui else { return };
        let groups: Vec<ui::Group> = self
            .lib
            .groups()
            .iter()
            .map(|g| ui::Group { id: g.id as i32, name: g.name.as_str().into(), count: self.members(g.id) })
            .collect();
        window.global::<ui::Pads>().set_groups(ModelRc::new(VecModel::from(groups)));
        let mut names: Vec<SharedString> = vec![window.global::<ui::Tr>().invoke_no_group()];
        names.extend(self.lib.groups().iter().map(|g| SharedString::from(g.name.as_str())));
        window.global::<ui::Editor>().set_groups(ModelRc::new(VecModel::from(names)));
        // The sheet of a sound knows its group by the place in this list.
        self.show_editor_group();
    }

    pub fn groups_changed(&mut self) {
        self.save();
        self.show_groups();
        self.refresh_pads();
    }

    fn create_group(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let same = self.lib.groups().iter().find(|g| g.name == name).map(|g| g.id);
        let id = same.unwrap_or_else(|| self.lib.add_group(name));
        if let Some(ui) = &self.ui {
            ui.global::<ui::Pads>().set_group(id as i32);
        }
        self.groups_changed();
    }

    pub fn remove_group(&mut self, id: GroupId) {
        let Some(at) = self.lib.groups().iter().position(|g| g.id == id) else { return };
        let group: Group = self.lib.groups()[at].clone();
        let members: Vec<SoundId> =
            self.lib.sounds().iter().filter(|s| s.group == Some(id)).map(|s| s.id).collect();
        self.lib.remove_group(id);
        if let Some(ui) = &self.ui
            && ui.global::<ui::Pads>().get_group() == id as i32
        {
            ui.global::<ui::Pads>().set_group(ALL);
        }
        self.groups_changed();
        let name = group.name.clone();
        self.toast_undo(|tr| tr.invoke_group_removed(name.into()), Undo::Group { group, at, members });
    }

    pub fn restore_group(&mut self, group: Group, at: usize, members: Vec<SoundId>) {
        let id = self.lib.add_group(group.name);
        self.lib.move_group(id, at);
        for member in members {
            if let Some(mut sound) = self.lib.get(member).cloned() {
                sound.group = Some(id);
                self.lib.update(sound);
            }
        }
        self.groups_changed();
    }

    // ---- Deleting ----

    fn remove_sound(&mut self, id: SoundId) {
        self.engine.stop(id);
        match self.lib.remove(id) {
            Ok(Some(trash)) => {
                self.library_changed();
                let name = trash.sound.name.clone();
                self.toast_undo(|tr| tr.invoke_sound_removed(name.into()), Undo::Sound(Box::new(trash)));
            }
            Ok(None) => {}
            Err(e) => self.report(Err(e)),
        }
    }

    pub fn restore_sound(&mut self, trash: Trash) {
        let result = self.lib.restore(trash);
        self.report(result);
        self.library_changed();
    }

    /// Sounds have come, gone or changed their keys.
    /// Returns the keys the system has refused.
    pub fn library_changed(&mut self) -> Vec<Combo> {
        self.refresh_pads();
        self.apply_hotkeys(false)
    }
}

impl PadList {
    pub fn bind(&self, pads: &ui::Pads) {
        pads.set_items(self.items.clone().into());
        pads.set_progress(self.progress.clone().into());
    }

    pub fn fill<'a>(&mut self, sounds: impl Iterator<Item = &'a Sound>) {
        let list: Vec<ui::Pad> = sounds.map(pad).collect();
        self.rows = list.iter().enumerate().map(|(row, pad)| (pad.id as SoundId, row)).collect();
        self.active.clear();
        self.progress.set_vec(vec![0.0; list.len()]);
        self.items.set_vec(list);
    }

    /// Updates what is playing and how far. Called up to 30 times a second, so it touches only
    /// the rows where something has changed.
    pub fn play(&mut self, lib: &Library, voices: &[Playing]) {
        // A sound in several layers is shown by the last one.
        let last: HashMap<SoundId, &Playing> = voices.iter().map(|v| (v.id, v)).collect();
        for id in self.active.iter().filter(|id| !last.contains_key(id)) {
            if let Some(&row) = self.rows.get(id) {
                self.mark(row, None);
                self.progress.set_row_data(row, 0.0);
            }
        }
        for (id, voice) in &last {
            let (Some(&row), Some(sound)) = (self.rows.get(id), lib.get(*id)) else { continue };
            self.mark(row, Some(voice));
            let length = sound.end.saturating_sub(sound.start).max(1) as f32;
            let part = (voice.frame.saturating_sub(sound.start) as f32 / length).clamp(0.0, 1.0);
            // Less than a pixel of a tile is not worth drawing.
            if self.progress.row_data(row).is_some_and(|old| (old - part).abs() > 0.002) {
                self.progress.set_row_data(row, part);
            }
        }
        self.active = last.into_keys().collect();
    }

    fn mark(&self, row: usize, voice: Option<&Playing>) {
        let Some(mut pad) = self.items.row_data(row) else { return };
        let state = voice.map_or((false, false, false), |v| (true, v.paused, v.only_me));
        if (pad.playing, pad.paused, pad.preview) != state {
            (pad.playing, pad.paused, pad.preview) = state;
            self.items.set_row_data(row, pad);
        }
    }
}

/// A press on a tile is the same in both windows.
pub fn bind_presses(pads: &ui::Pads) {
    pads.on_down(|id| with(move |a| a.press(id as SoundId, Press::Down)));
    pads.on_up(|id| with(move |a| a.press(id as SoundId, Press::Up)));
    pads.on_tap(|id| with(move |a| a.tap(id as SoundId)));
}

fn pad(s: &Sound) -> ui::Pad {
    ui::Pad {
        id: s.id as i32,
        name: s.name.as_str().into(),
        hotkey: shown(s.hotkey.as_deref()),
        seconds: s.seconds(),
        gain_db: s.gain_db,
        mode: mode_to_ui(s.mode),
        looped: s.looped,
        favorite: s.favorite,
        playing: false,
        paused: false,
        preview: false,
    }
}

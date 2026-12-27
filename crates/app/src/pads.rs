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
use crate::toasts::Act;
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
        pads.on_placed(move |s, at| with(move |a| a.place_sound(id(s), at.max(0) as usize)));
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

    /// A tile was carried in front of row `at` of what is shown. The sounds that are not shown keep
    /// their places.
    fn place_sound(&mut self, id: SoundId, at: usize) {
        let all: Vec<SoundId> = self.lib.sounds().iter().map(|s| s.id).collect();
        let shown: Vec<SoundId> = self.pads.items.iter().map(|p| p.id as SoundId).collect();
        if let Some(to) = place(&all, &shown, id, at) {
            self.lib.move_sound(id, to);
            self.save();
            self.refresh_pads();
        }
    }

    pub fn show_picked(&self) {
        self.pads.pick(&self.picked);
        if let Some(mini) = &self.mini {
            mini.list.pick(&self.picked);
        }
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
        self.pads.pick(&self.picked);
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
        self.toast_undo(|tr| tr.invoke_group_removed(name.into()), Act::Group { group, at, members });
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
                self.toast_undo(|tr| tr.invoke_sound_removed(name.into()), Act::Sound(Box::new(trash)));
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

    pub fn pick(&self, picked: &[SoundId]) {
        for (row, mut pad) in self.items.iter().enumerate() {
            let on = picked.contains(&(pad.id as SoundId));
            if pad.picked != on {
                pad.picked = on;
                self.items.set_row_data(row, pad);
            }
        }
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
            // Less than a pixel of a tile is not worth drawing, unless it is the last one.
            let far = |old: f32| (old - part).abs() > 0.002 || part == 1.0 && old < 1.0;
            if self.progress.row_data(row).is_some_and(far) {
                self.progress.set_row_data(row, part);
            }
        }
        self.active = last.into_keys().collect();
    }

    /// Whether it plays and how full its tile is.
    #[cfg(test)]
    pub fn shown(&self, id: SoundId) -> (bool, f32) {
        let row = self.rows[&id];
        (self.items.row_data(row).unwrap().playing, self.progress.row_data(row).unwrap())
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
    pads.on_pick(|id| with(move |a| a.pick(id as SoundId)));
}

/// Where in `all` the sound goes, counted without it, to stand in front of `shown[at]` or behind the
/// last of them. `None`: it stands there already.
fn place(all: &[SoundId], shown: &[SoundId], id: SoundId, at: usize) -> Option<usize> {
    let from = shown.iter().position(|&s| s == id)?;
    if at == from || at == from + 1 {
        return None;
    }
    let index = |other| all.iter().filter(|&&s| s != id).position(|&s| s == other);
    match shown.get(at) {
        Some(&next) => index(next),
        None => shown.iter().rfind(|&&s| s != id).and_then(|&last| Some(index(last)? + 1)),
    }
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
        picked: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::tests::{Home, app, tone};
    use slint::winit_030::winit::keyboard::ModifiersState;

    #[test]
    fn a_carried_sound_passes_those_that_are_not_shown() {
        let all = [1, 2, 3, 4, 5, 6];
        let moved = |shown: &[SoundId], id, at| {
            let to = place(&all, shown, id, at)?;
            let mut all: Vec<_> = all.into_iter().filter(|&s| s != id).collect();
            all.insert(to, id);
            Some(all)
        };
        assert_eq!(moved(&all, 5, 1), Some(vec![1, 5, 2, 3, 4, 6]));
        assert_eq!(moved(&all, 2, 4), Some(vec![1, 3, 4, 2, 5, 6]));
        assert_eq!(moved(&all, 1, 6), Some(vec![2, 3, 4, 5, 6, 1]));
        // Only a group is on the screen.
        assert_eq!(moved(&[2, 4, 5], 5, 1), Some(vec![1, 2, 3, 5, 4, 6]));
        assert_eq!(moved(&[2, 4, 5], 2, 3), Some(vec![1, 3, 4, 5, 2, 6]));
        assert_eq!((moved(&all, 3, 2), moved(&all, 3, 3)), (None, None), "it stands there already");
        assert_eq!(moved(&[2, 4], 5, 0), None);
    }

    #[test]
    fn sounds_chosen_with_shift_wait_for_it() {
        let home = Home::new();
        let mut a = app(&home);
        let mut add = |name| a.lib.add(tone(&home, name), Sound::default()).unwrap();
        let (horn, drums) = (add("horn"), add("drums"));
        a.refresh_pads();
        let shown = |a: &App| a.pads.items.iter().map(|p| p.picked).collect::<Vec<_>>();

        a.modifiers_changed(ModifiersState::SHIFT);
        a.pick(horn);
        a.pick(drums);
        a.pick(horn);
        assert_eq!((a.picked.as_slice(), shown(&a)), (&[drums][..], vec![false, true]));
        a.refresh_pads();
        assert_eq!(shown(&a), [false, true], "the list was built anew");
        a.play_picked();
        assert_eq!((a.picked.len(), shown(&a)), (0, vec![false, false]));

        // Shift went up while another program had the keyboard.
        a.modifiers_changed(ModifiersState::empty());
        a.pick(horn);
        assert!(a.picked.is_empty());
    }
}

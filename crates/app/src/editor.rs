// SPDX-License-Identifier: Apache-2.0
//! The sheet of a sound: adding a new one and changing an old one.
//!
//! The draft (`Draft`) lives apart from the library, so "Cancel" has nothing to roll back:
//! it just throws the draft away.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use hitpad_dsp::{FLOOR_DB, RATE};
use hitpad_engine::{PlayMode, Playing, Press, Route, Voice};
use hitpad_library::model::{Sound, SoundId};
use hitpad_library::{ImportError, Loudness, Peaks, Prepared};
use hitpad_platform::hotkeys::Action;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::{App, mode_from_ui, mode_to_ui};
use crate::import::Queue;
use crate::keys::{refused, shown};
use crate::{post, ui, wave, with};

/// The engine plays the draft under this number: it has none of its own yet.
const PREVIEW: u32 = u32::MAX;
/// Silence at the edges shorter than this is not worth a word.
const MIN_SILENCE: u64 = RATE as u64 / 20;

#[derive(Default)]
pub struct Editing {
    pub queue: Queue,
    draft: Option<Draft>,
    /// The file that the thread in the background is reading now.
    preparing: Option<Preparing>,
    /// The other files are added by themselves with these settings.
    batch: Option<Batch>,
    turn: u32,
    /// How many bars the wave has room for.
    pub bars: usize,
}

struct Preparing {
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    /// The sheet is open while the file is read, and all but the trim can be set already.
    sound: Sound,
}

struct Batch {
    template: Sound,
    added: i32,
}

struct Draft {
    sound: Sound,
    wav: PathBuf,
    peaks: Peaks,
    /// Only for a new sound.
    prepared: Option<Prepared>,
    /// Where the sound is without the silence at the edges, if there is any.
    trimmed: Option<Range<u64>>,
    /// The part whose loudness was measured.
    measured: Option<Range<u64>>,
}

impl Editing {
    pub fn is_idle(&self) -> bool {
        self.draft.is_none() && self.preparing.is_none()
    }

    pub fn is_open(&self) -> bool {
        !self.is_idle() && self.batch.is_none()
    }

    /// The sheet of this sound is open, and its Save writes the sound as it was taken.
    pub fn edits(&self, id: SoundId) -> bool {
        self.is_stored() && self.sound().is_some_and(|sound| sound.id == id)
    }

    /// A sound from the library is on the sheet, not a file from the queue.
    fn is_stored(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.prepared.is_none())
    }

    pub fn set_hotkey(&mut self, combo: Option<String>) {
        if let Some(sound) = self.sound_mut() {
            sound.hotkey = combo;
        }
    }

    pub fn hotkey(&self) -> Option<&str> {
        self.sound()?.hotkey.as_deref()
    }

    /// Zero while the sound is not in the library yet.
    pub fn id(&self) -> SoundId {
        self.sound().map_or(0, |sound| sound.id)
    }

    /// The sound on the sheet, ready or not.
    fn sound(&self) -> Option<&Sound> {
        let draft = self.draft.as_ref().map(|d| &d.sound);
        draft.or(self.preparing.as_ref().map(|p| &p.sound))
    }

    fn sound_mut(&mut self) -> Option<&mut Sound> {
        let draft = self.draft.as_mut().map(|d| &mut d.sound);
        draft.or(self.preparing.as_mut().map(|p| &mut p.sound))
    }
}

impl App {
    pub fn bind_editor(&self, window: &ui::AppWindow) {
        let e = window.global::<ui::Editor>();
        e.on_bars_wanted(|count| {
            with(move |a| {
                a.editing.bars = count.max(0) as usize;
                a.show_bars();
            });
        });
        e.on_trim_changed(|| with(|a| a.trim_changed(false)));
        e.on_trim_released(|| with(|a| a.trim_changed(true)));
        e.on_fades_changed(|| with(|a| a.draft_edited()));
        e.on_edited(|| with(|a| a.draft_edited()));
        e.on_gain_changed(|| with(|a| a.draft_edited()));
        e.on_gain_released(|| with(|a| a.draft_edited()));
        e.on_play_toggled(|| with(|a| a.play_draft()));
        e.on_seek(|at| with(move |a| a.seek_draft(at)));
        e.on_silence_toggled(|| with(|a| a.toggle_silence()));
        e.on_reset(|| with(|a| a.reset_draft()));
        e.on_cancel(|| with(|a| a.cancel_editing()));
        e.on_accept(|| with(|a| a.accept(false)));
        e.on_accept_all(|| with(|a| a.accept(true)));
        e.on_skip(|| with(|a| a.next_file()));
    }

    // ---- The queue and reading ----

    /// Takes the next file from the queue or closes the sheet.
    pub fn next_file(&mut self) {
        self.drop_draft();
        let Some(path) = self.editing.queue.next() else {
            self.finish_queue();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.editing.turn += 1;
        let turn = self.editing.turn;
        let sound = Sound { name: stem(&path), ..self.blank_sound() };
        self.editing.preparing = Some(Preparing { path: path.clone(), cancel: cancel.clone(), sound });
        if self.editing.batch.is_none() {
            self.show_preparing();
        }
        let tmp = self.lib.tmp_dir();
        std::thread::spawn(move || {
            let result = hitpad_library::prepare(&path, &tmp, &mut |part| {
                post(move |a| a.show_progress(turn, part));
                !cancel.load(Relaxed)
            });
            post(move |a| a.prepared(turn, result));
        });
    }

    fn finish_queue(&mut self) {
        if let Some(batch) = self.editing.batch.take()
            && batch.added > 0
        {
            self.toast(|tr| tr.invoke_sounds_added(batch.added));
        }
        if let Some(ui) = &self.ui {
            ui.global::<ui::Editor>().set_open(false);
        }
    }

    fn prepared(&mut self, turn: u32, result: Result<Prepared, ImportError>) {
        if turn != self.editing.turn {
            // The file was skipped already: nobody needs the result.
            if let Ok(prepared) = result {
                prepared.discard();
            }
            return;
        }
        let Some(preparing) = self.editing.preparing.take() else { return };
        let prepared = match result {
            Ok(prepared) => prepared,
            Err(ImportError::Cancelled) => return,
            Err(e) => return self.preparation_failed(&preparing.path, &e),
        };
        // What the person has set while the file was read stays. The name from the file itself is
        // better than the one of the file, unless somebody typed a third one.
        let own = self.new_sound(&prepared);
        let early = preparing.sound;
        let sound = Sound {
            name: if early.name == stem(&preparing.path) { own.name } else { early.name.clone() },
            frames: own.frames,
            channels: own.channels,
            start: own.start,
            end: own.end,
            ..early
        };
        let trimmed = trimmed(prepared.sound.clone(), prepared.frames);
        self.editing.draft = Some(Draft {
            sound,
            wav: prepared.wav.clone(),
            peaks: prepared.peaks.clone(),
            prepared: Some(prepared),
            trimmed,
            measured: None,
        });
        if self.editing.batch.is_some() {
            self.add_from_batch();
        } else {
            self.show_draft();
            self.measure_draft();
        }
    }

    fn preparation_failed(&mut self, path: &Path, error: &ImportError) {
        // One file: explain right in the sheet. In a queue: tell and go on.
        if self.editing.batch.is_some() || self.editing.queue.total > 1 || self.ui.is_none() {
            self.import_failed(path, error);
            self.next_file();
            return;
        }
        self.editing.queue.clear();
        let Some(ui) = &self.ui else { return };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let e = ui.global::<ui::Editor>();
        e.set_error(explain(&ui.global::<ui::Tr>(), error, &name));
        e.set_stage(ui::EditorStage::Failed);
    }

    pub fn new_sound(&self, prepared: &Prepared) -> Sound {
        let whole = 0..prepared.frames;
        let range = if self.lib.settings.new_trim_silence { prepared.sound.clone() } else { whole };
        Sound {
            name: prepared.name.clone(),
            frames: prepared.frames,
            channels: prepared.channels,
            start: range.start,
            end: range.end,
            ..self.blank_sound()
        }
    }

    /// What a new sound is like before anything is known about its file.
    fn blank_sound(&self) -> Sound {
        let s = &self.lib.settings;
        let group = self.ui.as_ref().map(|ui| ui.global::<ui::Pads>().get_group()).filter(|g| *g >= 0);
        Sound {
            mode: s.new_mode,
            fade_in_ms: s.new_fade_in_ms,
            fade_out_ms: s.new_fade_out_ms,
            // People usually add to where they are looking now.
            group: group.map(|g| g as u32),
            ..Sound::default()
        }
    }

    // ---- Changing an old sound ----

    pub fn edit_sound(&mut self, id: SoundId) {
        if !self.editing.is_idle() {
            return;
        }
        let Some(sound) = self.lib.get(id).cloned() else { return };
        let wav = self.lib.wav_path(id);
        let peaks = match self.lib.peaks(id) {
            Ok(peaks) => peaks,
            Err(_) => {
                self.toast_error(|tr| tr.invoke_file_missing(sound.name.into()));
                return;
            }
        };
        self.engine.stop(id);
        let measured = (sound.lufs > FLOOR_DB).then_some(sound.start..sound.end);
        self.editing.turn += 1;
        self.editing.draft =
            Some(Draft { sound, wav: wav.clone(), peaks, prepared: None, trimmed: None, measured });
        self.show_draft();
        self.measure_draft();
        // The library does not keep the edges of the silence: look for them again.
        let turn = self.editing.turn;
        std::thread::spawn(move || {
            let Ok(range) = hitpad_library::find_sound(&wav) else { return };
            post(move |a| {
                if turn == a.editing.turn
                    && let Some(draft) = &mut a.editing.draft
                {
                    draft.trimmed = trimmed(range, draft.sound.frames);
                    a.show_silence();
                }
            });
        });
    }

    /// The sheet of a stored sound, to draw it: nothing plays and nothing is measured.
    pub fn sheet_of(&self, sound: &Sound) -> Option<Editing> {
        let (id, sound) = (sound.id, sound.clone());
        let measured = (sound.lufs > FLOOR_DB).then_some(sound.start..sound.end);
        let (wav, peaks) = (self.lib.wav_path(id), self.lib.peaks(id).ok()?);
        let draft = Draft { sound, wav, peaks, prepared: None, trimmed: None, measured };
        Some(Editing { draft: Some(draft), ..Editing::default() })
    }

    // ---- Changes of the draft ----

    fn draft_edited(&mut self) {
        self.read_draft();
        self.retune_draft();
        self.show_loudness();
    }

    fn trim_changed(&mut self, released: bool) {
        self.read_draft();
        self.retune_draft();
        self.show_silence();
        if released {
            self.measure_draft();
        }
    }

    fn read_draft(&mut self) {
        let (Some(ui), Some(s)) = (&self.ui, self.editing.sound_mut()) else { return };
        let e = ui.global::<ui::Editor>();
        let frame = |part: f32| ((part as f64 * s.frames as f64).round() as u64).min(s.frames);
        // The part is kept as f32: in a long file counting back would move an edge that nobody
        // touched by a few frames.
        let moved = |old: u64, new: u64| if old.abs_diff(new) > s.frames >> 20 { new } else { old };
        let start = moved(s.start, frame(e.get_start()));
        let end = moved(s.end, frame(e.get_end()));
        (s.start, s.end) = (start.min(end), end);
        s.name = e.get_name().trim().to_string();
        s.group = match e.get_group() {
            0 => None,
            i => self.lib.groups().get(i as usize - 1).map(|g| g.id),
        };
        s.fade_in_ms = e.get_fade_in_ms().max(0) as u32;
        s.fade_out_ms = e.get_fade_out_ms().max(0) as u32;
        s.mode = mode_from_ui(e.get_mode());
        s.looped = e.get_looped();
        s.solo = e.get_solo();
        s.gain_db = e.get_gain_db();
        s.normalize = e.get_normalize();
    }

    fn toggle_silence(&mut self) {
        let Some(draft) = &mut self.editing.draft else { return };
        let Some(range) = draft.trimmed.clone() else { return };
        let applied = draft.sound.start == range.start && draft.sound.end == range.end;
        let range = if applied { 0..draft.sound.frames } else { range };
        (draft.sound.start, draft.sound.end) = (range.start, range.end);
        self.range_changed();
    }

    fn reset_draft(&mut self) {
        let settings = &self.lib.settings;
        let Some(draft) = &mut self.editing.draft else { return };
        (draft.sound.start, draft.sound.end) = (0, draft.sound.frames);
        draft.sound.fade_in_ms = settings.new_fade_in_ms;
        draft.sound.fade_out_ms = settings.new_fade_out_ms;
        self.range_changed();
    }

    fn range_changed(&mut self) {
        self.show_range();
        self.show_silence();
        self.retune_draft();
        self.measure_draft();
    }

    /// Loudness is measured over the trimmed part, in the background: for a long file it takes
    /// tenths of a second.
    fn measure_draft(&mut self) {
        let Some(draft) = &self.editing.draft else { return };
        let range = draft.sound.start..draft.sound.end;
        if draft.measured.as_ref() == Some(&range) {
            return self.show_loudness();
        }
        let (turn, wav) = (self.editing.turn, draft.wav.clone());
        std::thread::spawn(move || {
            let Ok(loudness) = hitpad_library::measure(&wav, range.clone()) else { return };
            post(move |a| a.draft_measured(turn, range, loudness));
        });
        self.show_loudness();
    }

    fn draft_measured(&mut self, turn: u32, range: Range<u64>, loudness: Loudness) {
        let Some(draft) = &mut self.editing.draft else { return };
        // The edges may have moved in the meantime: then another measurement runs already.
        if turn != self.editing.turn || range != (draft.sound.start..draft.sound.end) {
            return;
        }
        (draft.sound.lufs, draft.sound.peak_db) = (loudness.lufs, loudness.peak_db);
        draft.measured = Some(range);
        self.show_loudness();
        self.retune_draft();
    }

    // ---- Listening ----

    fn draft_voice(&self) -> Option<Voice> {
        let draft = self.editing.draft.as_ref()?;
        let voice = self.voice(&draft.sound, Route::OnlyMe);
        Some(Voice { id: PREVIEW, path: draft.wav.clone(), mode: PlayMode::Pause, solo: true, ..voice })
    }

    fn play_draft(&mut self) {
        if let Some(voice) = self.draft_voice() {
            self.engine.trigger(voice, Press::Down);
            self.wake_live();
        }
    }

    fn seek_draft(&mut self, at: f32) {
        let Some(voice) = self.draft_voice() else { return };
        let frames = self.editing.draft.as_ref().map_or(0, |d| d.sound.frames);
        let frame = ((at as f64 * frames as f64) as u64).clamp(voice.start, voice.end.saturating_sub(1));
        let state = self.engine.snapshot().voices.into_iter().find(|v| v.id == PREVIEW);
        if state.is_none_or(|v| v.paused) {
            self.engine.trigger(voice, Press::Down);
        }
        self.engine.seek(PREVIEW, frame);
        self.wake_live();
    }

    fn retune_draft(&self) {
        if let Some(voice) = self.draft_voice() {
            self.engine.update(voice);
        }
    }

    /// The sound of the open sheet, if this is the number it plays under.
    pub fn draft_played(&self, id: u32) -> Option<&Sound> {
        self.editing.draft.as_ref().filter(|_| id == PREVIEW).map(|draft| &draft.sound)
    }

    pub fn show_draft_playing(&self, voices: &[Playing]) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let e = ui.global::<ui::Editor>();
        let voice = voices.iter().find(|v| v.id == PREVIEW);
        e.set_playing(voice.is_some_and(|v| !v.paused));
        e.set_position(voice.map_or(-1.0, |v| v.frame as f32 / draft.sound.frames.max(1) as f32));
    }

    // ---- The end ----

    fn accept(&mut self, all: bool) {
        // A field that waits for a key keeps all of them off. The new one is to be tried below.
        self.end_capture();
        self.read_draft();
        let Some(mut draft) = self.editing.draft.take() else { return };
        self.engine.stop(PREVIEW);
        if draft.measured.as_ref() != Some(&(draft.sound.start..draft.sound.end)) {
            // It was not measured in time: the library will do it.
            draft.sound.lufs = FLOOR_DB;
        }
        let template = draft.sound.clone();
        let hotkey = template.hotkey.clone();
        let old_hotkey = self.lib.get(template.id).and_then(|sound| sound.hotkey.clone());
        match draft.prepared.take() {
            Some(prepared) => {
                if let Err(e) = self.lib.add(prepared, draft.sound) {
                    self.report(Err(e));
                }
            }
            None => {
                if draft.sound.lufs <= FLOOR_DB
                    && let Ok(l) = hitpad_library::measure(&draft.wav, draft.sound.start..draft.sound.end)
                {
                    (draft.sound.lufs, draft.sound.peak_db) = (l.lufs, l.peak_db);
                }
                if draft.sound.name.is_empty()
                    && let Some(old) = self.lib.get(draft.sound.id)
                {
                    draft.sound.name = old.name.clone();
                }
                self.lib.update(draft.sound);
                self.save();
            }
        }
        if all {
            self.editing.batch = Some(Batch { template, added: 1 });
            if let Some(ui) = &self.ui {
                ui.global::<ui::Editor>().set_open(false);
            }
        }
        let taken = self.library_changed();
        if let Some(combo) = refused(hotkey.as_deref(), old_hotkey.as_deref(), &taken) {
            self.tell_taken(combo);
        }
        self.next_file();
    }

    /// The settings are shared, the name and the trim are of each file.
    fn add_from_batch(&mut self) {
        let (Some(draft), Some(batch)) = (self.editing.draft.take(), &mut self.editing.batch) else { return };
        let Some(prepared) = draft.prepared else { return };
        let own = draft.sound;
        let sound = Sound {
            name: own.name,
            start: own.start,
            end: own.end,
            frames: own.frames,
            channels: own.channels,
            hotkey: None,
            lufs: FLOOR_DB,
            peak_db: FLOOR_DB,
            added: 0,
            id: 0,
            ..batch.template.clone()
        };
        match self.lib.add(prepared, sound) {
            Ok(_) => batch.added += 1,
            Err(e) => self.report(Err(e)),
        }
        self.refresh_pads();
        self.next_file();
    }

    pub fn cancel_editing(&mut self) {
        // The files that came meanwhile are not what was cancelled.
        if self.editing.is_stored() {
            return self.next_file();
        }
        self.editing.queue.clear();
        self.drop_draft();
        self.finish_queue();
    }

    fn drop_draft(&mut self) {
        self.end_capture();
        if let Some(preparing) = self.editing.preparing.take() {
            preparing.cancel.store(true, Relaxed);
            // The answer will come with the old number and will be thrown away.
            self.editing.turn += 1;
        }
        if let Some(draft) = self.editing.draft.take() {
            self.engine.stop(PREVIEW);
            if let Some(prepared) = draft.prepared {
                prepared.discard();
            }
        }
    }

    // ---- Showing ----

    /// A window that was opened again: shows the sheet if the change is not finished.
    pub fn show_editor(&mut self) {
        if self.editing.batch.is_some() {
            return;
        }
        if self.editing.draft.is_some() {
            self.show_draft();
        } else if self.editing.preparing.is_some() {
            self.show_preparing();
        } else {
            self.start_queue();
        }
    }

    fn show_preparing(&self) {
        let Some(ui) = &self.ui else { return };
        let e = ui.global::<ui::Editor>();
        e.set_is_new(true);
        e.set_stage(ui::EditorStage::Preparing);
        e.set_prepared(0.0);
        e.set_total_seconds(0.0);
        e.set_start(0.0);
        e.set_end(1.0);
        e.set_bars(ModelRc::default());
        e.set_silence(ui::Silence::None);
        e.set_measured(false);
        self.show_form();
        e.set_open(true);
    }

    /// What does not depend on the file being ready.
    fn show_form(&self) {
        let (Some(ui), Some(s)) = (&self.ui, self.editing.sound()) else { return };
        let e = ui.global::<ui::Editor>();
        e.set_error(SharedString::default());
        // The file may get ready in the middle of a word: a space typed last must not go.
        if e.get_name().trim() != s.name {
            e.set_name(s.name.as_str().into());
        }
        self.show_editor_group();
        e.set_fade_in_ms(s.fade_in_ms as i32);
        e.set_fade_out_ms(s.fade_out_ms as i32);
        e.set_mode(mode_to_ui(s.mode));
        e.set_looped(s.looped);
        e.set_solo(s.solo);
        e.set_gain_db(s.gain_db);
        e.set_normalize(s.normalize);
        e.set_normalize_available(self.lib.settings.normalize);
        e.set_position(-1.0);
        e.set_playing(false);
        self.show_editor_hotkey();
        self.show_queue();
    }

    pub fn show_editor_group(&self) {
        let (Some(ui), Some(sound)) = (&self.ui, self.editing.sound()) else { return };
        let group = sound.group.and_then(|id| self.lib.groups().iter().position(|g| g.id == id));
        ui.global::<ui::Editor>().set_group(group.map_or(0, |i| i as i32 + 1));
    }

    pub fn show_queue(&self) {
        let Some(ui) = &self.ui else { return };
        let queue = &self.editing.queue;
        // A stored sound is not one of the files that wait behind it.
        let (index, total) = if self.editing.is_stored() { (0, 0) } else { (queue.index, queue.total) };
        let e = ui.global::<ui::Editor>();
        e.set_queue_index(index as i32);
        e.set_queue_total(total as i32);
    }

    fn show_progress(&self, turn: u32, part: f32) {
        if turn == self.editing.turn
            && let Some(ui) = &self.ui
        {
            ui.global::<ui::Editor>().set_prepared(part);
        }
    }

    fn show_draft(&self) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let e = ui.global::<ui::Editor>();
        e.set_is_new(draft.prepared.is_some());
        e.set_total_seconds(draft.sound.frames as f32 / RATE as f32);
        self.show_form();
        self.show_range();
        self.show_silence();
        self.show_loudness();
        self.show_bars();
        e.set_stage(ui::EditorStage::Ready);
        e.set_open(true);
    }

    pub fn show_editor_hotkey(&self) {
        let (Some(ui), Some(sound)) = (&self.ui, self.editing.sound()) else { return };
        let combo = sound.hotkey.as_deref();
        ui.global::<ui::Editor>().set_hotkey(ui::Hotkey {
            text: shown(combo),
            conflict: self.conflict(combo, Action::PlaySound(sound.id)),
        });
    }

    fn show_range(&self) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let e = ui.global::<ui::Editor>();
        let s = &draft.sound;
        let part = |frame: u64| (frame as f64 / s.frames.max(1) as f64) as f32;
        e.set_start(part(s.start));
        e.set_end(part(s.end));
        e.set_fade_in_ms(s.fade_in_ms as i32);
        e.set_fade_out_ms(s.fade_out_ms as i32);
    }

    fn show_silence(&self) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let e = ui.global::<ui::Editor>();
        let Some(range) = &draft.trimmed else { return e.set_silence(ui::Silence::None) };
        let applied = draft.sound.start == range.start && draft.sound.end == range.end;
        e.set_silence(if applied { ui::Silence::Removed } else { ui::Silence::Kept });
        e.set_silence_seconds((draft.sound.frames - (range.end - range.start)) as f32 / RATE as f32);
    }

    fn show_loudness(&self) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let e = ui.global::<ui::Editor>();
        let s = &draft.sound;
        let fresh = draft.measured.as_ref() == Some(&(s.start..s.end));
        e.set_measured(fresh && s.lufs > FLOOR_DB);
        e.set_lufs_was(s.lufs);
        e.set_lufs_will(s.lufs + s.playback_gain_db(self.target_lufs()));
    }

    fn show_bars(&self) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let bars = wave::bars(&draft.peaks, draft.sound.frames, self.editing.bars);
        ui.global::<ui::Editor>().set_bars(ModelRc::new(VecModel::from(bars)));
    }
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().trim().to_owned()
}

fn trimmed(range: Range<u64>, frames: u64) -> Option<Range<u64>> {
    (frames - (range.end - range.start) >= MIN_SILENCE).then_some(range)
}

/// Why a file was not added, in the language of the window.
pub fn explain(tr: &ui::Tr, error: &ImportError, name: &str) -> SharedString {
    match error {
        ImportError::NoAudio => tr.invoke_not_audio(name.into()),
        ImportError::Unsupported => tr.invoke_not_supported(name.into()),
        ImportError::TooLong => tr.invoke_too_long(name.into()),
        ImportError::Io(e) => tr.invoke_not_readable(name.into(), e.to_string().into()),
        ImportError::Damaged | ImportError::Cancelled => tr.invoke_damaged(name.into()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::mic::VirtualMic;
    use hitpad_engine::{DeviceChoice, Engine, EngineConfig, MixParams, VirtualOut};
    use hitpad_library::Library;
    use slint::PlatformError;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter};
    use std::fs;
    use std::rc::Rc;
    use std::sync::atomic::AtomicU32;

    /// The folder of a test, gone with it.
    pub struct Home(PathBuf);

    impl Home {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("hitpad-app-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
            let path = std::env::temp_dir().join(name);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(format!("{name}.wav"));
            fs::write(&path, wav()).unwrap();
            path
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Half a second of a tone.
    fn wav() -> Vec<u8> {
        let tone = |i: u32| ((i as f32 * 0.13).sin() * 16_000.0) as i16;
        let data: Vec<u8> = (0..RATE / 2).flat_map(|i| tone(i).to_le_bytes()).collect();
        let size = data.len() as u32;
        let words = [16, 0x0001_0001, RATE, RATE * 2, 0x0010_0002].map(u32::to_le_bytes).concat();
        let head = [&b"RIFF"[..], &(36 + size).to_le_bytes(), b"WAVEfmt ", &words, b"data"].concat();
        [head, size.to_le_bytes().to_vec(), data].concat()
    }

    pub fn tone(home: &Home, name: &str) -> Prepared {
        hitpad_library::prepare(&home.file(name), &home.0.join("tmp"), &mut |_| true).unwrap()
    }

    struct Headless;

    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer))
        }
    }

    /// hitpad with a window that is nowhere and without a single device. What its threads send comes
    /// to nobody: there is no loop of events.
    pub fn app(home: &Home) -> App {
        // Every test has a thread of its own, and Slint a platform for each.
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        let mut lib = Library::open(home.0.join("library")).unwrap();
        lib.settings.setup_done = true;
        let silence = EngineConfig {
            mic: DeviceChoice::Off,
            monitor: DeviceChoice::Off,
            virtual_out: VirtualOut::None,
            mix: MixParams::default(),
        };
        let mut app = App::with(lib, VirtualMic::new(None), Engine::start(silence)).unwrap();
        app.open_window().unwrap();
        app
    }

    /// What stands in the head of the sheet: the number of the file and how many there are.
    fn queue(a: &App) -> (i32, i32) {
        let editor = a.ui.as_ref().unwrap().global::<ui::Editor>();
        (editor.get_queue_index(), editor.get_queue_total())
    }

    fn reading(a: &App) -> Option<String> {
        a.editing.preparing.as_ref().map(|p| stem(&p.path))
    }

    #[test]
    fn files_come_out_from_under_the_settings() {
        let home = Home::new();
        let mut a = app(&home);
        a.open_prefs(ui::SettingsPage::Look);
        a.import(vec![home.file("a"), home.file("b")]);
        let ui = a.ui.as_ref().unwrap();
        assert!(!ui.global::<ui::Prefs>().get_open() && ui.global::<ui::Editor>().get_open());
        assert_eq!((reading(&a).as_deref(), queue(&a)), (Some("a"), (1, 2)));
    }

    #[test]
    fn files_wait_for_the_end_of_the_first_setup() {
        let home = Home::new();
        let mut a = app(&home);
        a.lib.settings.setup_done = false;
        let setup = a.ui.as_ref().unwrap().as_weak().unwrap();
        let setup = setup.global::<ui::Setup>();
        setup.set_open(true);
        a.import(vec![home.file("a")]);
        assert!(a.editing.is_idle());
        // The button of the setup, as the window presses it.
        crate::APP.with(|cell| *cell.borrow_mut() = Some(a));
        setup.set_starter_available(false);
        setup.invoke_finish();
        let mut a = crate::APP.with(|cell| cell.borrow_mut().take()).unwrap();
        assert_eq!(reading(&a).as_deref(), Some("a"));

        // The window was closed in the middle of a setup that was opened once more.
        a.cancel_editing();
        setup.set_open(true);
        a.import(vec![home.file("b")]);
        assert!(a.editing.is_idle());
        a.ui = None;
        a.open_window().unwrap();
        assert_eq!(reading(&a).as_deref(), Some("b"));
    }

    #[test]
    fn cancel_of_a_stored_sound_goes_on_to_the_files() {
        let home = Home::new();
        let mut a = app(&home);
        let id = a.lib.add(tone(&home, "horn"), Sound::default()).unwrap();
        a.edit_sound(id);
        a.import(vec![home.file("a"), home.file("b")]);
        assert!(a.editing.edits(id));
        assert_eq!(queue(&a), (0, 0), "the sound on the sheet is not one of the files");
        a.cancel_editing();
        assert_eq!((reading(&a).as_deref(), queue(&a)), (Some("a"), (1, 2)));
        // This is about the files.
        a.cancel_editing();
        assert!(a.editing.is_idle() && a.editing.queue.is_empty());
        assert!(!a.ui.as_ref().unwrap().global::<ui::Editor>().get_open());
    }

    #[test]
    fn a_sound_on_the_sheet_keeps_its_group_when_others_go() {
        let home = Home::new();
        let mut a = app(&home);
        let [memes, music] = ["memes", "music"].map(|name| a.lib.add_group(name));
        a.show_groups();
        let sound = Sound { group: Some(music), ..Sound::default() };
        let id = a.lib.add(tone(&home, "horn"), sound).unwrap();
        a.edit_sound(id);
        a.remove_group(memes);
        a.accept(false);
        assert_eq!(a.lib.get(id).unwrap().group, Some(music));

        a.edit_sound(id);
        a.remove_group(music);
        a.lib.add_group("another");
        a.groups_changed();
        a.accept(false);
        assert_eq!(a.lib.get(id).unwrap().group, None);
    }
}

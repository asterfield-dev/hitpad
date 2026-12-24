//! Лист звука: добавление нового и правка готового.
//!
//! Черновик (`Draft`) живёт отдельно от библиотеки, поэтому «Отмена» ничего не
//! откатывает: просто выбрасывает черновик.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use kvak_dsp::{FLOOR_DB, RATE};
use kvak_engine::{PlayMode, Playing, Press, Route, Voice};
use kvak_library::model::{Sound, SoundId};
use kvak_library::{ImportError, Loudness, Peaks, Prepared};
use kvak_platform::hotkeys::Action;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::app::{App, mode_from_ui, mode_to_ui};
use crate::import::Queue;
use crate::keys::shown;
use crate::{post, ui, wave, with};

/// Под этим номером движок играет черновик: у него ещё нет своего.
const PREVIEW: u32 = u32::MAX;
/// Короче этого тишина по краям не стоит упоминания.
const MIN_SILENCE: u64 = RATE as u64 / 20;

#[derive(Default)]
pub struct Editing {
    pub queue: Queue,
    draft: Option<Draft>,
    /// Файл, который сейчас разбирает фоновый поток.
    preparing: Option<Preparing>,
    /// Остальные файлы добавляются сами с этими настройками.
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
    /// Только у нового звука.
    prepared: Option<Prepared>,
    /// Где звук без тишины по краям, если тишина есть.
    trimmed: Option<Range<u64>>,
    /// Для какого куска посчитана громкость.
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
        self.draft.as_ref().is_some_and(|draft| draft.prepared.is_none() && draft.sound.id == id)
    }

    pub fn set_hotkey(&mut self, combo: Option<String>) {
        if let Some(sound) = self.sound_mut() {
            sound.hotkey = combo;
        }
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

    // ---- Очередь и подготовка ----

    /// Берёт следующий файл из очереди или закрывает лист.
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
            let result = kvak_library::prepare(&path, &tmp, &mut |part| {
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
            // Файл уже пропустили: результат никому не нужен.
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
        // Один файл: объясняем прямо в листе. В очереди сообщаем и идём дальше.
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
            // Добавляют обычно туда, куда сейчас смотрят.
            group: group.map(|g| g as u32),
            ..Sound::default()
        }
    }

    // ---- Правка готового ----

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
        // У готового звука границы тишины не хранятся: ищем заново.
        let turn = self.editing.turn;
        std::thread::spawn(move || {
            let Ok(range) = kvak_library::find_sound(&wav) else { return };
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

    // ---- Изменения черновика ----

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
        // Долю храним в f32: на длинном файле обратный пересчёт сдвинул бы
        // нетронутую границу на несколько кадров.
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

    /// Громкость считается по обрезанному куску, в фоне: на длинном файле это
    /// десятые доли секунды.
    fn measure_draft(&mut self) {
        let Some(draft) = &self.editing.draft else { return };
        let range = draft.sound.start..draft.sound.end;
        if draft.measured.as_ref() == Some(&range) {
            return self.show_loudness();
        }
        let (turn, wav) = (self.editing.turn, draft.wav.clone());
        std::thread::spawn(move || {
            let Ok(loudness) = kvak_library::measure(&wav, range.clone()) else { return };
            post(move |a| a.draft_measured(turn, range, loudness));
        });
        self.show_loudness();
    }

    fn draft_measured(&mut self, turn: u32, range: Range<u64>, loudness: Loudness) {
        let Some(draft) = &mut self.editing.draft else { return };
        // Пока считали, границы могли сдвинуть: тогда уже идёт новый расчёт.
        if turn != self.editing.turn || range != (draft.sound.start..draft.sound.end) {
            return;
        }
        (draft.sound.lufs, draft.sound.peak_db) = (loudness.lufs, loudness.peak_db);
        draft.measured = Some(range);
        self.show_loudness();
        self.retune_draft();
    }

    // ---- Прослушивание ----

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

    pub fn show_draft_playing(&self, voices: &[Playing]) {
        let (Some(ui), Some(draft)) = (&self.ui, &self.editing.draft) else { return };
        let e = ui.global::<ui::Editor>();
        let voice = voices.iter().find(|v| v.id == PREVIEW);
        e.set_playing(voice.is_some_and(|v| !v.paused));
        e.set_position(voice.map_or(-1.0, |v| v.frame as f32 / draft.sound.frames.max(1) as f32));
    }

    // ---- Завершение ----

    fn accept(&mut self, all: bool) {
        self.read_draft();
        let Some(mut draft) = self.editing.draft.take() else { return };
        self.engine.stop(PREVIEW);
        if draft.measured.as_ref() != Some(&(draft.sound.start..draft.sound.end)) {
            // Не успели посчитать: библиотека измерит сама.
            draft.sound.lufs = FLOOR_DB;
        }
        let template = draft.sound.clone();
        match draft.prepared.take() {
            Some(prepared) => {
                if let Err(e) = self.lib.add(prepared, draft.sound) {
                    self.report(Err(e));
                }
            }
            None => {
                if draft.sound.lufs <= FLOOR_DB
                    && let Ok(l) = kvak_library::measure(&draft.wav, draft.sound.start..draft.sound.end)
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
        self.library_changed();
        self.next_file();
    }

    /// Настройки общие, имя и обрезка у каждого файла свои.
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
        self.editing.queue.clear();
        self.drop_draft();
        self.finish_queue();
    }

    fn drop_draft(&mut self) {
        self.end_capture();
        if let Some(preparing) = self.editing.preparing.take() {
            preparing.cancel.store(true, Relaxed);
            // Ответ придёт со старым номером и будет выброшен.
            self.editing.turn += 1;
        }
        if let Some(draft) = self.editing.draft.take() {
            self.engine.stop(PREVIEW);
            if let Some(prepared) = draft.prepared {
                prepared.discard();
            }
        }
    }

    // ---- Показ ----

    /// Заново открытое окно: показывает лист, если правка не закончена.
    pub fn show_editor(&self) {
        if self.editing.batch.is_some() {
            return;
        }
        if self.editing.draft.is_some() {
            self.show_draft();
        } else if self.editing.preparing.is_some() {
            self.show_preparing();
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
        let group = s.group.and_then(|id| self.lib.groups().iter().position(|g| g.id == id));
        e.set_group(group.map_or(0, |i| i as i32 + 1));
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

    pub fn show_queue(&self) {
        let Some(ui) = &self.ui else { return };
        let e = ui.global::<ui::Editor>();
        e.set_queue_index(self.editing.queue.index as i32);
        e.set_queue_total(self.editing.queue.total as i32);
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

/// Почему файл не добавился, словами на языке интерфейса.
pub fn explain(tr: &ui::Tr, error: &ImportError, name: &str) -> SharedString {
    match error {
        ImportError::NoAudio => tr.invoke_not_audio(name.into()),
        ImportError::Unsupported => tr.invoke_not_supported(name.into()),
        ImportError::TooLong => tr.invoke_too_long(name.into()),
        ImportError::Io(e) => tr.invoke_not_readable(name.into(), e.to_string().into()),
        ImportError::Damaged | ImportError::Cancelled => tr.invoke_damaged(name.into()),
    }
}

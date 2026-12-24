//! Библиотека на диске: `library.json`, `settings.json`, `sounds/`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::Prepared;
use crate::model::{Group, GroupId, Settings, Sound, SoundId};
use crate::peaks::{Peaks, PeaksBuilder};
use crate::wav::{self, WavReader};

const VERSION: u64 = 1;

/// О чём стоит сказать человеку после открытия.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// `library.json` не читался; список восстановлен по файлам.
    LibraryBroken { backup: PathBuf, recovered: usize },
    /// `settings.json` не читался; настройки по умолчанию.
    SettingsBroken { backup: PathBuf },
    /// Часть записей или полей испорчена; прежний файл сохранён.
    Damaged { backup: PathBuf },
}

/// Почему библиотека не открылась.
#[derive(Debug)]
pub enum OpenError {
    /// С этой папкой уже работает другая копия программы.
    Busy,
    Io(io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("already running with the same data folder"),
            Self::Io(e) => write!(f, "cannot open the library: {e}"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Busy => None,
            Self::Io(e) => Some(e),
        }
    }
}

impl From<io::Error> for OpenError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Удалённый звук, который ещё можно вернуть. Когда его уничтожают, файлы
/// стираются: «Отменить» исчезло, и место больше держать незачем.
#[derive(Debug)]
pub struct Trash {
    pub sound: Sound,
    index: usize,
    extra: Option<Map<String, Value>>,
    /// Что стереть. Пусто, если звук вернули.
    files: Vec<PathBuf>,
}

impl Drop for Trash {
    fn drop(&mut self) {
        for file in &self.files {
            // Не вышло: уберёт следующий запуск.
            let _ = fs::remove_file(file);
        }
    }
}

pub struct Library {
    /// Вторая копия с той же папкой стёрла бы временные файлы первой и выдала
    /// бы новым звукам те же номера.
    _lock: File,
    dir: PathBuf,
    sounds: Vec<Sound>,
    groups: Vec<Group>,
    next_id: SoundId,
    version: u64,
    /// Поля из более новых версий: храним и пишем обратно.
    extra: Map<String, Value>,
    sound_extra: HashMap<SoundId, Map<String, Value>>,
    group_extra: HashMap<GroupId, Map<String, Value>>,
    settings_extra: Map<String, Value>,
    pub settings: Settings,
    pub notices: Vec<Notice>,
}

impl Library {
    /// Открывает или создаёт библиотеку. Ошибка возвращается, только если папка
    /// занята или диск не даёт читать или писать: испорченное содержимое чинится
    /// и попадает в [`Library::notices`].
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, OpenError> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let mut library = Self {
            _lock: lock(&dir)?,
            dir,
            sounds: Vec::new(),
            groups: Vec::new(),
            next_id: 1,
            version: VERSION,
            extra: Map::new(),
            sound_extra: HashMap::new(),
            group_extra: HashMap::new(),
            settings_extra: Map::new(),
            settings: Settings::default(),
            notices: Vec::new(),
        };
        fs::create_dir_all(library.sounds_dir())?;
        library.load_settings()?;
        library.load_library()?;
        // Удалённое в прошлый раз и брошенные импорты больше никому не нужны. Но
        // только после чтения списка: удаление могло оборваться на полпути, и
        // тогда файлы из корзины уже вернулись на место. Не стёрлось, значит
        // останется до следующего раза: мусор не повод не запускаться.
        let _ = fs::remove_dir_all(library.trash_dir());
        let _ = fs::remove_dir_all(library.tmp_dir());
        Ok(library)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Куда класть временные файлы импорта: тот же том, что и библиотека.
    /// Папку создаёт тот, кто кладёт.
    pub fn tmp_dir(&self) -> PathBuf {
        self.dir.join("tmp")
    }

    pub fn wav_path(&self, id: SoundId) -> PathBuf {
        self.sounds_dir().join(format!("{id}.wav"))
    }

    /// Файлы звука: где лежат и куда уходят при удалении.
    fn files(&self, id: SoundId) -> [(PathBuf, PathBuf); 2] {
        [self.wav_path(id), self.peaks_path(id)].map(|path| {
            let trash = self.trash_dir().join(path.file_name().unwrap_or_default());
            (path, trash)
        })
    }

    fn peaks_path(&self, id: SoundId) -> PathBuf {
        self.sounds_dir().join(format!("{id}.peaks"))
    }

    fn sounds_dir(&self) -> PathBuf {
        self.dir.join("sounds")
    }

    fn trash_dir(&self) -> PathBuf {
        self.dir.join("trash")
    }

    /// Звуки в порядке показа.
    pub fn sounds(&self) -> &[Sound] {
        &self.sounds
    }

    pub fn get(&self, id: SoundId) -> Option<&Sound> {
        self.sounds.iter().find(|s| s.id == id)
    }

    fn index(&self, id: SoundId) -> Option<usize> {
        self.sounds.iter().position(|s| s.id == id)
    }

    /// Забирает подготовленный файл в библиотеку и сразу сохраняет список.
    /// `id`, `frames` и `channels` берутся из файла; пустое имя, конец обрезки,
    /// громкость и дата добавления заполняются, если не заданы.
    pub fn add(&mut self, prepared: Prepared, sound: Sound) -> io::Result<SoundId> {
        let id = self.next_id;
        let added = self.try_add(id, prepared, sound);
        if added.is_err() {
            self.sounds.retain(|s| s.id != id);
            for (path, _) in self.files(id) {
                let _ = fs::remove_file(path);
            }
        }
        added.map(|()| id)
    }

    fn try_add(&mut self, id: SoundId, prepared: Prepared, mut sound: Sound) -> io::Result<()> {
        let target = self.wav_path(id);
        if let Err(e) = move_file(&prepared.wav, &target) {
            prepared.discard();
            return Err(e);
        }
        write_atomic(&self.peaks_path(id), &prepared.peaks.to_bytes())?;
        sound.id = id;
        sound.frames = prepared.frames;
        sound.channels = prepared.channels;
        sound.missing = false;
        if sound.name.is_empty() {
            sound.name = prepared.name;
        }
        if sound.end == 0 {
            sound.end = sound.frames;
        }
        clamp_range(&mut sound);
        if sound.lufs <= kvak_dsp::FLOOR_DB {
            let loudness = wav::measure(&target, sound.start..sound.end)?;
            (sound.lufs, sound.peak_db) = (loudness.lufs, loudness.peak_db);
        }
        if sound.added == 0 {
            sound.added = now();
        }
        self.next_id += 1;
        self.sounds.push(sound);
        self.save()
    }

    /// Заменяет запись с тем же `id`. На диск попадёт после [`Library::save`].
    pub fn update(&mut self, sound: Sound) -> bool {
        let Some(i) = self.index(sound.id) else { return false };
        let mut sound = sound;
        clamp_range(&mut sound);
        self.sounds[i] = sound;
        true
    }

    /// Переносит файлы в корзину и сохраняет список. При ошибке всё остаётся
    /// как было.
    pub fn remove(&mut self, id: SoundId) -> io::Result<Option<Trash>> {
        let Some(index) = self.index(id) else { return Ok(None) };
        fs::create_dir_all(self.trash_dir())?;
        let files = self.files(id);
        let moved = files.iter().try_for_each(|(path, trash)| move_if_exists(path, trash));
        let sound = self.sounds.remove(index);
        let extra = self.sound_extra.remove(&id);
        let result = moved.and_then(|()| self.save());
        let trash = Trash { sound, index, extra, files: files.map(|(_, trash)| trash).into() };
        match result {
            Ok(()) => Ok(Some(trash)),
            Err(e) => {
                let _ = self.put_back(trash);
                Err(e)
            }
        }
    }

    /// Возвращает удалённое на прежнее место.
    pub fn restore(&mut self, trash: Trash) -> io::Result<()> {
        if self.index(trash.sound.id).is_some() {
            return Ok(());
        }
        let moved = self.put_back(trash);
        self.save().and(moved)
    }

    /// Запись возвращается, даже если не вернулись файлы: тогда за ними в корзину
    /// сходит следующий запуск.
    fn put_back(&mut self, mut trash: Trash) -> io::Result<()> {
        trash.files.clear();
        let mut sound = std::mem::take(&mut trash.sound);
        let id = sound.id;
        let moved = self.take_from_trash(id);
        sound.missing = !self.wav_path(id).is_file();
        if sound.group.is_some_and(|g| !self.groups.iter().any(|x| x.id == g)) {
            sound.group = None;
        }
        self.sounds.insert(trash.index.min(self.sounds.len()), sound);
        if let Some(extra) = trash.extra.take() {
            self.sound_extra.insert(id, extra);
        }
        moved
    }

    fn take_from_trash(&self, id: SoundId) -> io::Result<()> {
        let mut result = Ok(());
        for (path, trash) in self.files(id) {
            // Файл на месте главнее копии в корзине.
            if !path.exists() {
                result = result.and(move_if_exists(&trash, &path));
            }
        }
        result
    }

    /// Ставит звук на место `to` в общем порядке.
    pub fn move_sound(&mut self, id: SoundId, to: usize) -> bool {
        let Some(from) = self.index(id) else { return false };
        let sound = self.sounds.remove(from);
        self.sounds.insert(to.min(self.sounds.len()), sound);
        true
    }

    pub fn sort_by(&mut self, compare: impl FnMut(&Sound, &Sound) -> Ordering) {
        let mut compare = compare;
        self.sounds.sort_by(|a, b| compare(a, b));
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn add_group(&mut self, name: impl Into<String>) -> GroupId {
        let id = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        self.groups.push(Group { id, name: name.into() });
        id
    }

    pub fn rename_group(&mut self, id: GroupId, name: impl Into<String>) -> bool {
        let group = self.groups.iter_mut().find(|g| g.id == id);
        group.map(|g| g.name = name.into()).is_some()
    }

    /// Звуки удалённой группы остаются без группы.
    pub fn remove_group(&mut self, id: GroupId) {
        self.groups.retain(|g| g.id != id);
        self.group_extra.remove(&id);
        for sound in self.sounds.iter_mut().filter(|s| s.group == Some(id)) {
            sound.group = None;
        }
    }

    pub fn move_group(&mut self, id: GroupId, to: usize) -> bool {
        let Some(from) = self.groups.iter().position(|g| g.id == id) else { return false };
        let group = self.groups.remove(from);
        self.groups.insert(to.min(self.groups.len()), group);
        true
    }

    /// Пики звука; потерянный или испорченный файл строится заново из WAV.
    pub fn peaks(&self, id: SoundId) -> io::Result<Peaks> {
        let path = self.peaks_path(id);
        if let Some(peaks) = fs::read(&path).ok().and_then(|b| Peaks::from_bytes(&b)) {
            return Ok(peaks);
        }
        let mut reader = WavReader::open(&self.wav_path(id))?;
        let mut builder = PeaksBuilder::new();
        let mut block = Vec::new();
        let mut at = 0;
        while at < reader.frames {
            reader.read(at..at + 4096, &mut block)?;
            for frame in block.chunks_exact(usize::from(reader.channels)) {
                builder.push(frame);
            }
            at += 4096;
        }
        let peaks = builder.finish();
        write_atomic(&path, &peaks.to_bytes())?;
        Ok(peaks)
    }

    /// Сколько байт занимают звуки.
    pub fn disk_usage(&self) -> u64 {
        let Ok(entries) = fs::read_dir(self.sounds_dir()) else { return 0 };
        entries.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
    }

    pub fn save(&self) -> io::Result<()> {
        let mut root = self.extra.clone();
        root.insert("version".into(), json!(self.version));
        root.insert("next_id".into(), json!(self.next_id));
        let groups = self.groups.iter().map(|g| merged(g, self.group_extra.get(&g.id)));
        root.insert("groups".into(), Value::Array(groups.collect::<io::Result<_>>()?));
        let sounds = self.sounds.iter().map(|s| merged(s, self.sound_extra.get(&s.id)));
        root.insert("sounds".into(), Value::Array(sounds.collect::<io::Result<_>>()?));
        write_json(&self.dir.join("library.json"), &Value::Object(root))
    }

    pub fn save_settings(&self) -> io::Result<()> {
        let value = merged(&self.settings, Some(&self.settings_extra))?;
        write_json(&self.dir.join("settings.json"), &value)
    }

    fn load_settings(&mut self) -> io::Result<()> {
        let path = self.dir.join("settings.json");
        let Some(bytes) = read_optional(&path)? else { return Ok(()) };
        let Ok(Value::Object(map)) = serde_json::from_slice(&bytes) else {
            let backup = backup_name(&path);
            fs::rename(&path, &backup)?;
            self.notices.push(Notice::SettingsBroken { backup });
            return Ok(());
        };
        let (settings, extra, damaged) = salvage::<Settings>(map);
        (self.settings, self.settings_extra) = (settings, extra);
        if damaged {
            self.note_damage(&path)?;
            // Иначе каждый запуск находил бы ту же порчу и делал новую копию. Не
            // записалось: ошибку покажет следующее сохранение.
            let _ = self.save_settings();
        }
        Ok(())
    }

    fn load_library(&mut self) -> io::Result<()> {
        let path = self.dir.join("library.json");
        let bytes = read_optional(&path)?;
        let root = match bytes.as_deref().map(serde_json::from_slice::<Value>) {
            Some(Ok(Value::Object(root)))
                if ["sounds", "groups"].iter().all(|k| root.get(*k).is_none_or(Value::is_array)) =>
            {
                Some(root)
            }
            _ => None,
        };
        let mut changed = false;
        match root {
            Some(root) => {
                if self.parse_library(root) {
                    self.note_damage(&path)?;
                    // См. load_settings.
                    changed = true;
                }
                for sound in &self.sounds {
                    let _ = self.take_from_trash(sound.id);
                }
                self.check_files();
                // Программа упала между записью файла и списка, или список вернули
                // из старой копии. Стирать чужой звук молча нельзя.
                changed |= self.recover() > 0;
            }
            None => {
                let backup = match bytes {
                    Some(_) => {
                        let backup = backup_name(&path);
                        fs::rename(&path, &backup)?;
                        Some(backup)
                    }
                    None => None,
                };
                // Без списка файлы на диске остаются единственным свидетельством.
                let recovered = self.recover();
                if let Some(backup) = backup {
                    self.notices.push(Notice::LibraryBroken { backup, recovered });
                }
                changed = recovered > 0;
            }
        }
        if changed {
            let _ = self.save();
        }
        Ok(())
    }

    /// Возвращает `true`, если что-то пришлось выбросить или заменить.
    fn parse_library(&mut self, mut root: Map<String, Value>) -> bool {
        let mut damaged = false;
        self.version = root.remove("version").and_then(|v| v.as_u64()).unwrap_or(VERSION).max(VERSION);
        let next_id = root.remove("next_id").and_then(|v| v.as_u64());
        let mut take = |key: &str| match root.remove(key) {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        };
        let (groups, sounds) = (take("groups"), take("sounds"));
        self.extra = root;

        let mut seen = HashSet::new();
        for item in groups {
            let Value::Object(map) = item else {
                damaged = true;
                continue;
            };
            let (group, extra, bad) = salvage::<Group>(map);
            damaged |= bad;
            if group.id == 0 || !seen.insert(group.id) {
                damaged = true;
                continue;
            }
            if !extra.is_empty() {
                self.group_extra.insert(group.id, extra);
            }
            self.groups.push(group);
        }

        let mut seen = HashSet::new();
        for item in sounds {
            let Value::Object(map) = item else {
                damaged = true;
                continue;
            };
            let (mut sound, extra, bad) = salvage::<Sound>(map);
            damaged |= bad;
            if sound.id == 0 || !seen.insert(sound.id) {
                damaged = true;
                continue;
            }
            if sound.group.is_some_and(|g| !self.groups.iter().any(|x| x.id == g)) {
                sound.group = None;
            }
            if !extra.is_empty() {
                self.sound_extra.insert(sound.id, extra);
            }
            self.sounds.push(sound);
        }
        let max_id = seen.into_iter().max().unwrap_or(0);
        let stored = next_id.and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
        self.next_id = stored.max(max_id.saturating_add(1));
        damaged
    }

    /// Сверяет записи с файлами: пропавший файл помечается, а не удаляется.
    fn check_files(&mut self) {
        for i in 0..self.sounds.len() {
            let path = self.wav_path(self.sounds[i].id);
            let sound = &mut self.sounds[i];
            match WavReader::open(&path) {
                Ok(wav) => (sound.frames, sound.channels) = (wav.frames, wav.channels),
                Err(_) => sound.missing = true,
            }
            clamp_range(sound);
        }
    }

    fn file_ids(&self) -> Vec<SoundId> {
        let Ok(entries) = fs::read_dir(self.sounds_dir()) else { return Vec::new() };
        let mut ids: Vec<SoundId> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".wav")?.parse().ok())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Возвращает в список файлы, которых в нём нет, и говорит, сколько их.
    /// Нечитаемые остаются на диске, а их номера заново не выдаются.
    fn recover(&mut self) -> usize {
        let known: HashSet<SoundId> = self.sounds.iter().map(|s| s.id).collect();
        for id in self.file_ids() {
            self.next_id = self.next_id.max(id.saturating_add(1));
            // Ноль номером не бывает: такую запись выбросил бы разбор списка.
            if id == 0 || known.contains(&id) {
                continue;
            }
            let path = self.wav_path(id);
            let Ok(wav) = WavReader::open(&path) else { continue };
            let Ok(loudness) = wav::measure(&path, 0..wav.frames) else { continue };
            let added = fs::metadata(&path).and_then(|m| m.modified()).ok();
            self.sounds.push(Sound {
                id,
                name: format!("Sound {id}"),
                frames: wav.frames,
                channels: wav.channels,
                end: wav.frames,
                lufs: loudness.lufs,
                peak_db: loudness.peak_db,
                added: added.map_or(0, unix_seconds),
                ..Sound::default()
            });
        }
        self.sounds.len() - known.len()
    }

    /// Копия файла до того, как мы перезапишем его без испорченного.
    fn note_damage(&mut self, path: &Path) -> io::Result<()> {
        let backup = backup_name(path);
        fs::copy(path, &backup)?;
        self.notices.push(Notice::Damaged { backup });
        Ok(())
    }
}

/// Разбирает объект, не теряя целое из-за одного плохого поля. Возвращает
/// значение, незнакомые поля и признак порчи.
fn salvage<T>(map: Map<String, Value>) -> (T, Map<String, Value>, bool)
where
    T: Default + Serialize + DeserializeOwned,
{
    let mut good = match serde_json::to_value(T::default()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let mut extra = Map::new();
    let mut damaged = false;
    for (key, value) in map {
        if !good.contains_key(&key) {
            extra.insert(key, value);
            continue;
        }
        let mut one = Map::new();
        one.insert(key.clone(), value.clone());
        if serde_json::from_value::<T>(Value::Object(one)).is_ok() {
            good.insert(key, value);
        } else {
            damaged = true;
        }
    }
    let value = serde_json::from_value(Value::Object(good)).unwrap_or_default();
    (value, extra, damaged)
}

fn merged(value: &impl Serialize, extra: Option<&Map<String, Value>>) -> io::Result<Value> {
    let mut value = serde_json::to_value(value)?;
    if let (Value::Object(map), Some(extra)) = (&mut value, extra) {
        for (k, v) in extra {
            map.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Ok(value)
}

fn clamp_range(sound: &mut Sound) {
    sound.end = sound.end.min(sound.frames);
    sound.start = sound.start.min(sound.end);
    if sound.start == sound.end {
        (sound.start, sound.end) = (0, sound.frames);
    }
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

/// Либо старое содержимое, либо новое, даже если выключили питание.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // На Windows `rename` тоже заменяет существующий файл.
        fs::rename(&tmp, path)?;
        sync_parent(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Без этого переименование может не пережить сбой питания.
#[cfg(unix)]
fn sync_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) => File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn sync_parent(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Переименование, а между томами копирование.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    // Windows сбрасывает на диск только открытое на запись.
    OpenOptions::new().write(true).open(from)?.sync_all()?;
    if fs::rename(from, to).is_err() {
        let part = to.with_extension("part");
        let copied = fs::copy(from, &part)
            .and_then(|_| OpenOptions::new().write(true).open(&part)?.sync_all())
            .and_then(|()| fs::rename(&part, to));
        if let Err(e) = copied {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
        fs::remove_file(from)?;
    }
    sync_parent(to)
}

fn move_if_exists(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Держится, пока жив файл; после падения программы снимается сама.
fn lock(dir: &Path) -> Result<File, OpenError> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("library.lock"))?;
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => Err(OpenError::Busy),
        // Сетевые диски бывают без блокировок. Это не повод не работать.
        _ => Ok(file),
    }
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn now() -> u64 {
    unix_seconds(SystemTime::now())
}

/// Свободное имя `<файл>.broken-<время>`: прежние копии не затираем.
fn backup_name(path: &Path) -> PathBuf {
    let base = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let time = now();
    let mut backup = path.with_file_name(format!("{base}.broken-{time}"));
    let mut n = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{base}.broken-{time}-{n}"));
        n += 1;
    }
    backup
}

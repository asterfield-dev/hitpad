// SPDX-License-Identifier: Apache-2.0
mod common;

use std::fs;
use std::path::PathBuf;

use common::Dir;
use hitpad_library::model::{Settings, Sound};
use hitpad_library::{Library, Notice, OpenError, Peaks, prepare};

/// A mono 48 kHz WAV with a tone. ffmpeg is not needed here.
fn source(dir: &Dir, name: &str, frames: u32) -> PathBuf {
    let data: Vec<u8> = (0..frames)
        .flat_map(|i| {
            let a = 2.0 * std::f64::consts::PI * 1000.0 * f64::from(i) / common::RATE;
            ((a.sin() * 16_000.0) as i16).to_le_bytes()
        })
        .collect();
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt ");
    for word in [16u32, 0x0001_0001, 48_000, 96_000, 0x0010_0002] {
        file.extend(word.to_le_bytes());
    }
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    let path = dir.path(name);
    fs::write(&path, file).unwrap();
    path
}

fn add(library: &mut Library, dir: &Dir, name: &str) -> u32 {
    let src = source(dir, &format!("{name}.wav"), 48_000);
    let prepared = prepare(&src, &library.tmp_dir(), &mut |_| true).unwrap();
    library.add(prepared, Sound::default()).unwrap()
}

fn open(dir: &Dir) -> Library {
    Library::open(dir.path("lib")).unwrap()
}

fn names(dir: &Dir, folder: &str) -> Vec<String> {
    let entries = fs::read_dir(dir.path(folder)).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries.map(|e| e.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn add_save_reopen() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    assert!(lib.sounds().is_empty() && lib.notices.is_empty());
    let a = add(&mut lib, &dir, "one");
    let b = add(&mut lib, &dir, "one");
    let group = lib.add_group("memes");
    let mut sound = lib.get(b).unwrap().clone();
    assert_eq!((sound.name.as_str(), sound.frames, sound.channels, sound.end), ("one", 48_000, 1, 48_000));
    assert!(sound.lufs > -20.0 && sound.lufs < 0.0 && sound.added > 0, "{sound:?}");
    sound.group = Some(group);
    sound.start = 100;
    assert!(lib.update(sound));
    assert!(lib.move_sound(b, 0));
    lib.settings.target_lufs = -23.0;
    lib.save().unwrap();
    lib.save_settings().unwrap();
    assert!(lib.disk_usage() > 2 * 96_000);

    drop(lib);
    let lib = open(&dir);
    assert_eq!(lib.sounds().iter().map(|s| s.id).collect::<Vec<_>>(), [b, a]);
    assert_eq!((lib.get(b).unwrap().start, lib.get(b).unwrap().group), (100, Some(group)));
    assert_eq!(lib.groups()[0].name, "memes");
    assert_eq!(lib.settings.target_lufs, -23.0);
    assert!(lib.notices.is_empty());
}

#[test]
fn trash_restore_and_purge() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let a = add(&mut lib, &dir, "a");
    let b = add(&mut lib, &dir, "b");
    let trash = lib.remove(a).unwrap().unwrap();
    assert!(!lib.wav_path(a).exists() && lib.get(a).is_none());
    lib.restore(trash).unwrap();
    assert!(lib.wav_path(a).exists() && !lib.get(a).unwrap().missing);
    assert_eq!(lib.sounds()[0].id, a);
    assert_eq!(lib.peaks(a).unwrap().len(), 750);

    let trash = lib.remove(b).unwrap().unwrap();
    assert_eq!(names(&dir, "lib/trash"), [format!("{b}.peaks"), format!("{b}.wav")]);
    // "Undo" is gone: the space is freed right away, not at the next start.
    drop(trash);
    assert!(names(&dir, "lib/trash").is_empty());
    drop(lib);
    let mut lib = open(&dir);
    assert!(!dir.path("lib/trash").exists());
    // The id of a deleted sound is not handed out again.
    assert!(add(&mut lib, &dir, "c") > b);
}

#[test]
fn a_removed_group_leaves_no_trace() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let old = lib.add_group("memes");
    lib.remove_group(old);
    let next = lib.add_group("music");
    assert_ne!(next, old, "whoever remembers the old id would get into another group");
    lib.remove_group(next);
    lib.save().unwrap();
    drop(lib);
    let mut lib = open(&dir);
    let last = lib.add_group("after a start");
    assert!(![old, next].contains(&last));

    // A sound can come with a group that is gone: files are added with the settings of an earlier one.
    let src = source(&dir, "late.wav", 48_000);
    let prepared = prepare(&src, &lib.tmp_dir(), &mut |_| true).unwrap();
    let id = lib.add(prepared, Sound { group: Some(old), ..Sound::default() }).unwrap();
    assert_eq!(lib.get(id).unwrap().group, None);
    assert!(lib.update(Sound { group: Some(next), ..lib.get(id).unwrap().clone() }));
    assert_eq!(lib.get(id).unwrap().group, None);
}

#[test]
fn a_file_from_before_the_ids_of_groups() {
    let dir = Dir::new();
    fs::create_dir_all(dir.path("lib")).unwrap();
    let json = r#"{"version": 1, "next_id": 1, "sounds": [],
        "groups": [{"id": 3, "name": "c"}, {"id": 1, "name": "a"}]}"#;
    fs::write(dir.path("lib/library.json"), json).unwrap();
    let mut lib = open(&dir);
    assert!(lib.notices.is_empty());
    assert_eq!(lib.groups().iter().map(|g| g.id).collect::<Vec<_>>(), [3, 1]);
    assert_eq!(lib.add_group("d"), 4);
}

#[test]
fn missing_file_and_bad_range() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let a = add(&mut lib, &dir, "a");
    let b = add(&mut lib, &dir, "b");
    fs::remove_file(lib.wav_path(a)).unwrap();
    let json = dir.path("lib/library.json");
    let text = fs::read_to_string(&json).unwrap().replace("\"end\": 48000", "\"end\": 999999");
    fs::write(&json, text).unwrap();
    drop(lib);
    let lib = open(&dir);
    assert!(lib.get(a).unwrap().missing && !lib.get(b).unwrap().missing);
    assert!(lib.sounds().iter().all(|s| s.end == 48_000));
}

#[test]
fn broken_library_is_recovered() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let a = add(&mut lib, &dir, "a");
    let b = add(&mut lib, &dir, "b");
    drop(lib);
    // One unreadable file does not stop the others from coming back.
    fs::create_dir(dir.path("lib/sounds/3.wav")).unwrap();
    for garbage in ["{\"sounds\": [", "[1,2]", "{\"sounds\": 5}", ""] {
        fs::write(dir.path("lib/library.json"), garbage).unwrap();
        let mut lib = open(&dir);
        assert!(
            matches!(&lib.notices[..], [Notice::LibraryBroken { backup, recovered: 2 }] if backup.exists())
        );
        assert_eq!(lib.sounds().iter().map(|s| s.id).collect::<Vec<_>>(), [a, b]);
        assert_eq!(lib.get(a).unwrap().end, 48_000);
        let c = add(&mut lib, &dir, "c");
        assert_eq!(c, 4);
        lib.remove(c).unwrap();
    }
}

#[test]
fn bad_record_does_not_take_others_and_unknown_fields_survive() {
    let dir = Dir::new();
    fs::create_dir_all(dir.path("lib")).unwrap();
    let json = r#"{"version": 9, "next_id": 10, "future": {"x": 1},
        "groups": [{"id": 1, "name": "g", "color": "red"}, 7],
        "sounds": [
            {"id": 1, "name": "ok", "frames": 10, "end": 10, "stars": 5},
            "rubbish",
            {"id": 2, "name": "bad field", "gain_db": "loud", "favorite": true},
            {"name": "no id"}
        ]}"#;
    fs::write(dir.path("lib/library.json"), json).unwrap();
    fs::write(dir.path("lib/settings.json"), r#"{"mic_gain_db": 3.0, "theme": "neon", "new_thing": [1]}"#)
        .unwrap();
    let lib = open(&dir);
    assert_eq!(lib.sounds().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["ok", "bad field"]);
    assert!(lib.get(2).unwrap().favorite);
    assert_eq!(lib.settings, Settings { mic_gain_db: 3.0, ..Settings::default() });
    assert_eq!(lib.notices.len(), 2);
    drop(lib);
    // The damaged file is set aside and replaced: a second start is silent and makes no copies.
    let copies = || names(&dir, "lib").iter().filter(|n| n.contains(".broken-")).count();
    assert_eq!(copies(), 2);
    let lib = open(&dir);
    assert!(lib.notices.is_empty());
    assert_eq!(copies(), 2);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path("lib/library.json")).unwrap()).unwrap();
    assert_eq!(saved["future"]["x"], 1);
    assert_eq!(saved["version"], 9);
    assert_eq!(saved["next_id"], 10);
    assert_eq!(saved["sounds"][0]["stars"], 5);
    assert_eq!(saved["groups"][0]["color"], "red");
    assert!(fs::read_to_string(dir.path("lib/settings.json")).unwrap().contains("new_thing"));
}

#[test]
fn second_copy_is_refused() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let a = add(&mut lib, &dir, "a");
    let trash = lib.remove(a).unwrap().unwrap();
    assert!(matches!(Library::open(dir.path("lib")), Err(OpenError::Busy)));
    // The second copy touched nothing.
    lib.restore(trash).unwrap();
    assert!(!lib.get(a).unwrap().missing);
}

/// A folder in place of `library.json.tmp`: the list cannot be written, the rest works.
fn block_saving(dir: &Dir, on: bool) {
    let tmp = dir.path("lib/library.json.tmp");
    if on { fs::create_dir(tmp).unwrap() } else { fs::remove_dir(tmp).unwrap() }
}

#[test]
fn failed_save_changes_nothing() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let a = add(&mut lib, &dir, "a");
    let b = add(&mut lib, &dir, "b");
    let files = names(&dir, "lib/sounds");
    let before = lib.sounds().to_vec();

    block_saving(&dir, true);
    lib.remove(a).unwrap_err();
    assert_eq!(lib.sounds(), before);
    assert_eq!(names(&dir, "lib/sounds"), files);

    let src = source(&dir, "c.wav", 48_000);
    let prepared = prepare(&src, &lib.tmp_dir(), &mut |_| true).unwrap();
    lib.add(prepared, Sound::default()).unwrap_err();
    assert_eq!(lib.sounds(), before);
    assert_eq!(names(&dir, "lib/sounds"), files);
    assert!(names(&dir, "lib/tmp").is_empty());

    block_saving(&dir, false);
    drop(lib);
    let lib = open(&dir);
    assert!([a, b].iter().all(|&id| !lib.get(id).unwrap().missing));
}

/// The program crashed in the middle of a deletion or an addition.
#[test]
fn interrupted_work_is_finished_on_open() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    let a = add(&mut lib, &dir, "a");
    let b = add(&mut lib, &dir, "b");
    drop(lib);
    // The files went to the trash, and the list was not written in time.
    fs::create_dir_all(dir.path("lib/trash")).unwrap();
    for file in [format!("{a}.wav"), format!("{a}.peaks")] {
        fs::rename(dir.path("lib/sounds").join(&file), dir.path("lib/trash").join(&file)).unwrap();
    }
    // The file was written and the list was not. Next to it is something unreadable.
    fs::copy(dir.path(&format!("lib/sounds/{b}.wav")), dir.path("lib/sounds/7.wav")).unwrap();
    fs::write(dir.path("lib/sounds/9.wav"), "not a sound").unwrap();
    for _ in 0..2 {
        let mut lib = open(&dir);
        assert_eq!(
            lib.sounds().iter().map(|s| (s.id, s.missing)).collect::<Vec<_>>(),
            [(a, false), (b, false), (7, false)]
        );
        assert!(lib.notices.is_empty() && !dir.path("lib/trash").exists());
        assert_eq!(lib.get(7).unwrap().name, "Sound 7");
        assert!(dir.path("lib/sounds/9.wav").exists());
        let c = add(&mut lib, &dir, "c");
        assert!(c > 9);
        lib.remove(c).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn stubborn_garbage_does_not_stop_the_start() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new();
    drop(open(&dir));
    let locked = dir.path("lib/trash");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("1.wav"), "").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    open(&dir);
    // Permissions do not stop root: root just removes the folder.
    let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o700));
}

#[test]
fn broken_settings() {
    let dir = Dir::new();
    fs::create_dir_all(dir.path("lib")).unwrap();
    fs::write(dir.path("lib/settings.json"), "{oops").unwrap();
    let lib = open(&dir);
    assert_eq!(lib.settings, Settings::default());
    assert!(matches!(&lib.notices[..], [Notice::SettingsBroken { backup }] if backup.exists()));
}

#[test]
fn peaks_for_any_length() {
    let dir = Dir::new();
    for (frames, columns) in [(10, 1), (64, 1), (65, 2), (65_536, 1024), (65_600, 513), (500_000, 977)] {
        let src = source(&dir, "p.wav", frames);
        let p = prepare(&src, &dir.path("tmp"), &mut |_| true).unwrap();
        assert_eq!(p.peaks.len(), columns, "{frames}");
        let shown = p.peaks.columns(0..p.frames, p.frames, 100);
        assert_eq!(shown.len(), 100);
        if frames > 1000 {
            assert!(shown.iter().all(|c| c.0 < -0.4 && c.1 > 0.4), "{frames}: {shown:?}");
        }
        p.discard();
    }
    assert_eq!(Peaks::default().columns(0..10, 10, 3), vec![(0.0, 0.0); 3]);
}

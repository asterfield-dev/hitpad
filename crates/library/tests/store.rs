mod common;

use std::fs;
use std::path::PathBuf;

use common::Dir;
use kvak_library::model::{Settings, Sound};
use kvak_library::{Library, Notice, Peaks, prepare};

/// Моно WAV 48 кГц с тоном; ffmpeg тут не нужен.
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

#[test]
fn add_save_reopen() {
    let dir = Dir::new();
    let mut lib = open(&dir);
    assert!(lib.sounds().is_empty() && lib.notices.is_empty());
    let a = add(&mut lib, &dir, "один");
    let b = add(&mut lib, &dir, "один");
    let group = lib.add_group("мемы");
    let mut sound = lib.get(b).unwrap().clone();
    assert_eq!((sound.name.as_str(), sound.frames, sound.channels, sound.end), ("один", 48_000, 1, 48_000));
    assert!(sound.lufs > -20.0 && sound.lufs < 0.0 && sound.added > 0, "{sound:?}");
    sound.group = Some(group);
    sound.start = 100;
    assert!(lib.update(sound));
    assert!(lib.move_sound(b, 0));
    lib.settings.target_lufs = -23.0;
    lib.save().unwrap();
    lib.save_settings().unwrap();
    assert!(lib.disk_usage() > 2 * 96_000);

    let lib = open(&dir);
    assert_eq!(lib.sounds().iter().map(|s| s.id).collect::<Vec<_>>(), [b, a]);
    assert_eq!((lib.get(b).unwrap().start, lib.get(b).unwrap().group), (100, Some(group)));
    assert_eq!(lib.groups()[0].name, "мемы");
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

    lib.remove(b).unwrap().unwrap();
    drop(lib);
    let mut lib = open(&dir);
    assert!(!dir.path("lib/trash").exists());
    // Номер удалённого не выдаётся заново.
    assert!(add(&mut lib, &dir, "c") > b);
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
    for garbage in ["{\"sounds\": [", "[1,2]", "{\"sounds\": 5}", ""] {
        fs::write(dir.path("lib/library.json"), garbage).unwrap();
        let mut lib = open(&dir);
        assert!(
            matches!(&lib.notices[..], [Notice::LibraryBroken { backup, recovered: 2 }] if backup.exists())
        );
        assert_eq!(lib.sounds().iter().map(|s| s.id).collect::<Vec<_>>(), [a, b]);
        assert_eq!(lib.get(a).unwrap().end, 48_000);
        assert!(add(&mut lib, &dir, "c") > b);
        lib.remove(b + 1).unwrap();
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
            "мусор",
            {"id": 2, "name": "битое поле", "gain_db": "громко", "favorite": true},
            {"name": "без номера"}
        ]}"#;
    fs::write(dir.path("lib/library.json"), json).unwrap();
    fs::write(dir.path("lib/settings.json"), r#"{"mic_gain_db": 3.0, "theme": "neon", "new_thing": [1]}"#)
        .unwrap();
    let lib = open(&dir);
    assert_eq!(lib.sounds().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["ok", "битое поле"]);
    assert!(lib.get(2).unwrap().favorite);
    assert_eq!(lib.settings, Settings { mic_gain_db: 3.0, ..Settings::default() });
    assert_eq!(lib.notices.len(), 2);
    lib.save().unwrap();
    lib.save_settings().unwrap();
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

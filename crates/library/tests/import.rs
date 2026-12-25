// SPDX-License-Identifier: Apache-2.0
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Dir, ffmpeg, has_ffmpeg, read_wav, tone, tone_at};
use hitpad_library::{ImportError, Prepared, measure, prepare};

fn import(src: &Path, dir: &Dir) -> Result<Prepared, ImportError> {
    prepare(src, &dir.path("tmp"), &mut |_| true)
}

fn leftovers(dir: &Dir) -> usize {
    fs::read_dir(dir.path("tmp")).map_or(0, |d| d.count())
}

/// By how many frames old ffmpeg versions are off: they do not record how much silence
/// the encoder added at the end, and for aac in mkv at the start too.
const TAIL: u64 = 2400;

/// A tone of two seconds must remain a tone of two seconds in its place.
fn check_tone(label: &str, p: &Prepared, channels: u8, amplitude: f64) -> Result<(), String> {
    let data = read_wav(&p.wav);
    let fail = |what: String| Err(format!("{label}: {what}"));
    let channels = if channels == 0 { p.channels } else { channels };
    if p.channels != channels || data.len() != usize::from(channels) {
        return fail(format!("{} channels, expected {channels}", p.channels));
    }
    if data[0].len() as u64 != p.frames || p.frames.abs_diff(96_000) > TAIL {
        return fail(format!("{} frames", p.frames));
    }
    for ch in &data {
        let (amp, _) = tone_at(ch, 24_000, 48_000, 1000.0);
        if (amp / amplitude - 1.0).abs() > 0.06 {
            return fail(format!("amplitude {amp:.4}, expected {amplitude}"));
        }
        // The sound starts at once, with no shift: the first 20 ms have the phase of the source.
        let (head, phase) = tone_at(ch, 0, 960, 1000.0);
        if label.ends_with(".mkv") && head < 0.01 && p.sound.start < TAIL {
            continue;
        }
        if (head / amplitude - 1.0).abs() > 0.2 || phase.abs() > 0.45 {
            return fail(format!("start: amplitude {head:.4}, phase {phase:.3}"));
        }
        let slope = amplitude * 2.0 * std::f64::consts::PI * 1000.0 / common::RATE;
        let jump = ch[..960].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        if jump > slope * 1.5 {
            return fail(format!("a click at the start: jump {jump:.4}, normal is {slope:.4}"));
        }
    }
    if p.sound.start > if label.ends_with(".mkv") { TAIL } else { 480 } || p.frames - p.sound.end > TAIL + 480
    {
        return fail(format!("bounds {:?} of {}", p.sound, p.frames));
    }
    Ok(())
}

/// ffmpeg 9.1 writes a wrong encoder delay into an mp3 of a low rate, 47 in place of 576, and
/// then starts 24 ms late itself. The delay of LAME is always the same, so put it there.
fn mend_mp3_delay(path: &Path) {
    let mut data = fs::read(path).unwrap();
    // The delay is 12 bits, 21 bytes after the start of the name of the encoder in the tag.
    let tag = data.windows(4).position(|w| w == b"Info" || w == b"Xing").unwrap();
    let name = tag + data[tag..].windows(4).position(|w| w == b"Lavc" || w == b"LAME").unwrap();
    let field = &mut data[name + 21..name + 23];
    field[0] = (576 >> 4) as u8;
    field[1] = (field[1] & 0x0f) | ((576 & 0x0f) << 4) as u8;
    fs::write(path, data).unwrap();
}

#[test]
fn formats() {
    if !has_ffmpeg() {
        return;
    }
    // (name, source rate, channels, encoder parameters, expected channels)
    let cases: &[(&str, u32, usize, &[&str], u8)] = &[
        ("cbr.mp3", 44_100, 1, &["-c:a", "libmp3lame", "-b:a", "128k"], 1),
        ("vbr.mp3", 44_100, 2, &["-c:a", "libmp3lame", "-q:a", "2"], 1),
        ("low.mp3", 22_050, 1, &["-c:a", "libmp3lame", "-b:a", "64k"], 1),
        ("aac.m4a", 44_100, 2, &["-c:a", "aac", "-b:a", "160k"], 0),
        ("aac48.m4a", 48_000, 1, &["-c:a", "aac", "-b:a", "128k"], 1),
        ("a.flac", 96_000, 2, &[], 1),
        ("vorbis.ogg", 44_100, 2, &["-c:a", "vorbis", "-strict", "-2"], 1),
        ("tg.ogg", 48_000, 1, &["-c:a", "libopus", "-b:a", "24k", "-application", "voip"], 1),
        ("tg16.oga", 48_000, 1, &["-c:a", "libopus", "-b:a", "16k"], 1),
        ("stereo.opus", 48_000, 2, &["-c:a", "libopus", "-b:a", "96k"], 0),
        ("long_frames.ogg", 48_000, 1, &["-c:a", "libopus", "-frame_duration", "60"], 1),
        // 3840 bytes in a packet.
        (
            "large_packets.opus",
            48_000,
            2,
            &["-c:a", "libopus", "-b:a", "256k", "-vbr", "off", "-frame_duration", "120"],
            0,
        ),
        ("opus.webm", 48_000, 1, &["-c:a", "libopus", "-b:a", "32k"], 1),
        ("opus.mkv", 48_000, 2, &["-c:a", "libopus"], 0),
        ("aac.mkv", 44_100, 1, &["-c:a", "aac"], 1),
        ("opus.mp4", 48_000, 1, &["-c:a", "libopus"], 1),
        ("flac.mkv", 44_100, 1, &["-c:a", "flac"], 1),
        ("u8.wav", 8_000, 1, &["-c:a", "pcm_u8"], 1),
        ("s16.wav", 22_050, 1, &["-c:a", "pcm_s16le"], 1),
        ("s24.wav", 44_100, 2, &["-c:a", "pcm_s24le"], 1),
        ("s32.wav", 48_000, 1, &["-c:a", "pcm_s32le"], 1),
        ("f32.wav", 96_000, 1, &["-c:a", "pcm_f32le"], 1),
        ("a.aiff", 44_100, 1, &[], 1),
        ("s16.caf", 44_100, 2, &["-c:a", "pcm_s16le"], 1),
        ("alac.caf", 48_000, 1, &["-c:a", "alac"], 1),
    ];
    let dir = Dir::new();
    let mut failures = Vec::new();
    for &(name, rate, channels, args, expected) in cases {
        let src = dir.path(name);
        let source = tone(rate, 2.0, channels);
        ffmpeg(&[&["-f", "lavfi", "-i", source.as_str()], args].concat(), &src);
        if name.ends_with(".mp3") {
            mend_mp3_delay(&src);
        }
        match import(&src, &dir) {
            Ok(p) => {
                failures.extend(check_tone(name, &p, expected, 0.5).err());
                p.discard();
            }
            Err(e) => failures.push(format!("{name}: {e:?}")),
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    assert_eq!(leftovers(&dir), 0);
}

#[test]
fn video_takes_first_audio_track() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let audio = tone(44_100, 2.0, 1);
    for name in ["v.mp4", "v.mov", "v.mkv"] {
        let src = dir.path(name);
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=d=2:s=160x120:r=25",
                "-f",
                "lavfi",
                "-i",
                &audio,
                "-f",
                "lavfi",
                "-i",
                "sine=f=3000:d=2",
                "-map",
                "0",
                "-map",
                "1",
                "-map",
                "2",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
            ],
            &src,
        );
        let p = import(&src, &dir).unwrap();
        // The tail of aac in mkv is not described: up to one extra encoder frame.
        if name == "v.mkv" {
            assert!(p.frames.abs_diff(96_000) <= TAIL, "{}", p.frames);
            let (amp, phase) = tone_at(&read_wav(&p.wav)[0], 0, 960, 1000.0);
            let late = amp < 0.01 && p.sound.start < TAIL;
            assert!(late || (amp - 0.5).abs() < 0.03 && phase.abs() < 0.3, "{amp} {phase}");
        } else {
            check_tone(name, &p, 1, 0.5).unwrap();
        }
    }
}

#[test]
fn distinct_stereo_stays_stereo() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let src = dir.path("lr.wav");
    ffmpeg(&["-f", "lavfi", "-i", "aevalsrc=0.5*sin(2*PI*1000*t)|0.25*sin(2*PI*500*t):s=44100:d=2"], &src);
    let p = import(&src, &dir).unwrap();
    assert_eq!(p.channels, 2);
    let data = read_wav(&p.wav);
    assert!((tone_at(&data[0], 24_000, 48_000, 1000.0).0 - 0.5).abs() < 0.01);
    assert!((tone_at(&data[1], 24_000, 48_000, 500.0).0 - 0.25).abs() < 0.01);
}

#[test]
fn surround_is_downmixed() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    // FL FR FC LFE BL BR: each channel has its own frequency.
    let exprs: Vec<String> =
        [300, 500, 700, 90, 1100, 1300].iter().map(|f| format!("0.5*sin(2*PI*{f}*t)")).collect();
    let source = format!("aevalsrc={}:s=48000:d=2:c=5.1", exprs.join("|"));
    let norm = 1.0 + std::f64::consts::SQRT_2;
    for name in ["s.wav", "s.flac"] {
        let src = dir.path(name);
        ffmpeg(&["-f", "lavfi", "-i", &source], &src);
        let p = import(&src, &dir).unwrap();
        assert_eq!(p.channels, 2, "{name}");
        let data = read_wav(&p.wav);
        let level = |ch: usize, f: f64| tone_at(&data[ch], 24_000, 48_000, f).0 / 0.5 * norm;
        let half = std::f64::consts::FRAC_1_SQRT_2;
        for (ch, freq, want) in [
            (0, 300.0, 1.0),
            (0, 500.0, 0.0),
            (0, 700.0, half),
            (0, 90.0, 0.0),
            (0, 1100.0, half),
            (0, 1300.0, 0.0),
            (1, 500.0, 1.0),
            (1, 700.0, half),
            (1, 1300.0, half),
            (1, 300.0, 0.0),
        ] {
            let got = level(ch, freq);
            assert!((got - want).abs() < 0.01, "{name} channel {ch}, {freq} Hz: {got}");
        }
    }
}

#[test]
fn opus_surround() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let src = dir.path("s.webm");
    let source = format!("aevalsrc={}:s=48000:d=2:c=5.1", ["0.3*sin(2*PI*1000*t)"; 6].join("|"));
    ffmpeg(&["-f", "lavfi", "-i", &source, "-c:a", "libopus", "-b:a", "256k"], &src);
    let p = import(&src, &dir).unwrap();
    assert!(p.frames.abs_diff(96_000) <= 960, "{}", p.frames);
    let amp = tone_at(&read_wav(&p.wav)[0], 24_000, 48_000, 1000.0).0;
    assert!((amp - 0.3).abs() < 0.03, "{amp}");
}

#[test]
fn apple_m4a() {
    if !has_ffmpeg() || !Path::new("/usr/bin/afconvert").exists() {
        return;
    }
    let dir = Dir::new();
    let (wav, m4a) = (dir.path("in.wav"), dir.path("apple.m4a"));
    ffmpeg(&["-f", "lavfi", "-i", &tone(44_100, 2.0, 1), "-c:a", "pcm_s16le"], &wav);
    let status = Command::new("/usr/bin/afconvert")
        .args(["-f", "m4af", "-d", "aac"])
        .args([&wav, &m4a])
        .status()
        .unwrap();
    assert!(status.success());
    check_tone("apple.m4a", &import(&m4a, &dir).unwrap(), 1, 0.5).unwrap();
}

#[test]
fn silence_is_trimmed() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let src = dir.path("gap.wav");
    let expr = "aevalsrc=between(t\\,0.5\\,1.5)*0.5*sin(2*PI*1000*t):s=48000:d=3";
    ffmpeg(&["-f", "lavfi", "-i", expr], &src);
    let p = import(&src, &dir).unwrap();
    // 10 ms of margin before, 60 ms after, plus up to 5 ms for the window and the zero.
    assert!(p.sound.start.abs_diff(24_000 - 480) <= 240, "{:?}", p.sound);
    assert!(p.sound.end.abs_diff(72_000 + 2880) <= 240, "{:?}", p.sound);

    let silent = dir.path("silent.wav");
    ffmpeg(&["-f", "lavfi", "-i", "aevalsrc=0:s=48000:d=1"], &silent);
    let p = import(&silent, &dir).unwrap();
    assert_eq!(p.sound, 0..p.frames);
}

#[test]
fn progress_and_cancel() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let src = dir.path("long.mp3");
    ffmpeg(&["-f", "lavfi", "-i", &tone(44_100, 300.0, 2), "-c:a", "libmp3lame"], &src);

    let mut seen = Vec::new();
    let start = std::time::Instant::now();
    let p = prepare(&src, &dir.path("tmp"), &mut |f| {
        seen.push(f);
        true
    })
    .unwrap();
    assert!(seen.len() as f64 <= start.elapsed().as_secs_f64() * 31.0 + 3.0, "{}", seen.len());
    assert!(seen.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(seen.last(), Some(&1.0));
    p.discard();

    for stop_after in [1, 2] {
        let mut calls = 0;
        let result = prepare(&src, &dir.path("tmp"), &mut |_| {
            calls += 1;
            calls < stop_after
        });
        assert!(matches!(result, Err(ImportError::Cancelled)), "{result:?}");
        assert_eq!(leftovers(&dir), 0);
    }
}

#[test]
fn bad_files() {
    let dir = Dir::new();
    let mut seed = 1u32;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    })
    .take(200_000)
    .collect();
    let text = "This is just text and not music.\n".repeat(2000);
    for (name, bytes) in [
        ("noise.bin", noise.as_slice()),
        ("noise.mp3", noise.as_slice()),
        ("empty.mp3", &[]),
        ("text.mp3", text.as_bytes()),
        ("head.wav", b"RIFF\0\0\0\0WAVEfmt "),
        ("head.ogg", b"OggS\0\x02"),
    ] {
        let src = dir.path(name);
        fs::write(&src, bytes).unwrap();
        match import(&src, &dir) {
            Err(e) => eprintln!("{name}: {} ({e})", e.code()),
            // Random bytes with an mp3 extension may pass for a frame.
            Ok(p) => {
                assert_eq!(name, "noise.mp3", "{name} was accepted");
                p.discard();
            }
        }
        assert_eq!(leftovers(&dir), 0, "{name}");
    }
    assert!(matches!(import(&dir.path("missing"), &dir), Err(ImportError::Io(_))));
}

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}

/// symphonia panics on these files: one byte is damaged in the mp4, the vorbis codebook in the ogg.
#[test]
fn decoder_panic_is_a_damaged_file() {
    let dir = Dir::new();
    for name in ["one-byte.mp4", "broken-codebook.ogg"] {
        let result = import(&sample(name), &dir);
        assert!(matches!(result, Err(ImportError::Damaged)), "{name}: {result:?}");
        assert_eq!(leftovers(&dir), 0, "{name}");
    }
}

/// Two segments of 0.1 s: the second used to be lost in silence.
#[test]
fn edited_m4a_keeps_every_piece() {
    let dir = Dir::new();
    let p = import(&sample("two-edits.m4a"), &dir).unwrap();
    assert!(p.frames >= 9_600, "{}", p.frames);
}

#[test]
fn truncated_and_damaged() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    for (name, codec) in
        [("a.mp3", "libmp3lame"), ("a.ogg", "libopus"), ("a.m4a", "aac"), ("a.wav", "pcm_s16le")]
    {
        let src = dir.path(name);
        let mut args = vec!["-f", "lavfi", "-i"];
        let source = tone(48_000, 4.0, 1);
        args.extend([source.as_str(), "-c:a", codec]);
        if name == "a.m4a" {
            args.extend(["-movflags", "+faststart"]);
        }
        ffmpeg(&args, &src);
        let mut bytes = fs::read(&src).unwrap();
        bytes.truncate(bytes.len() / 2);
        fs::write(&src, &bytes).unwrap();
        let p = import(&src, &dir).unwrap_or_else(|e| panic!("truncated {name}: {e:?}"));
        assert!((48_000..150_000).contains(&p.frames), "{name}: {}", p.frames);
        assert_eq!(read_wav(&p.wav)[0].len() as u64, p.frames, "{name}");
        p.discard();

        // A hole of rubbish in the middle must not bring down the import.
        let n = bytes.len();
        bytes[n / 2..n / 2 + n / 20].fill(0xa5);
        fs::write(&src, &bytes).unwrap();
        match import(&src, &dir) {
            Ok(p) => assert!(p.frames > 24_000, "{name}: {}", p.frames),
            Err(e) => panic!("damaged {name}: {e:?}"),
        }
    }
}

#[test]
fn names() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let source = tone(48_000, 0.2, 1);
    for (file, title, want) in [
        ("  my__cool_ sound .wav", None, "my cool sound"),
        ("0001.mp3", Some("Ква"), "Ква"),
        ("frog.mp3", Some("Другое"), "frog"),
        ("42.wav", None, "42"),
    ] {
        let src = dir.path(file);
        let meta = title.map(|t| format!("title={t}"));
        let mut args = vec!["-f", "lavfi", "-i", &source];
        if let Some(meta) = &meta {
            args.extend(["-metadata", meta]);
        }
        ffmpeg(&args, &src);
        assert_eq!(import(&src, &dir).unwrap().name, want, "{file}");
    }
}

#[test]
fn loudness_matches_ffmpeg() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let cases = [
        ("pink.wav", "anoisesrc=color=pink:amplitude=0.3:seed=7:d=20:r=48000"),
        (
            "steps.wav",
            "aevalsrc=(0.05+0.4*between(t\\,5\\,12))*sin(2*PI*440*t)|0.1*sin(2*PI*3000*t):s=48000:d=18",
        ),
        ("mono.wav", "aevalsrc=0.2*sin(2*PI*200*t)+0.1*sin(2*PI*5000*t):s=48000:d=10"),
    ];
    for (name, source) in cases {
        let src = dir.path(name);
        ffmpeg(&["-f", "lavfi", "-i", source, "-c:a", "pcm_s16le"], &src);
        let p = import(&src, &dir).unwrap();
        let ours = measure(&p.wav, 0..p.frames).unwrap();
        // ffmpeg counts mono as one channel, we count it as two (it plays in both ears).
        let filter = if p.channels == 1 { "ebur128=dualmono=true" } else { "ebur128" };
        let log = ffmpeg(&["-i", p.wav.to_str().unwrap(), "-af", filter, "-f", "null"], Path::new("-"));
        let summary = &log[log.rfind("Integrated loudness:").unwrap()..];
        let theirs: f32 = summary
            .lines()
            .find_map(|l| l.trim().strip_prefix("I:")?.trim().strip_suffix("LUFS")?.trim().parse().ok())
            .unwrap();
        eprintln!("{name}: hitpad {:.2} LUFS, ffmpeg {theirs:.1} LUFS", ours.lufs);
        assert!((ours.lufs - theirs).abs() <= 0.1 + 1e-3, "{name}: {} and {theirs}", ours.lufs);
    }
}

/// A check against libopus: the same sound sample for sample, pre-skip and tail included.
#[test]
fn opus_matches_libopus() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    let noise = "anoisesrc=color=pink:amplitude=0.3:seed=3:d=3:r=48000";
    let surround = format!(
        "aevalsrc={}:s=48000:d=2:c=5.1",
        ["300", "500", "700", "90", "1100", "1300"].map(|f| format!("0.3*sin(2*PI*{f}*t)")).join("|")
    );
    let cases: &[(&str, &str, &[&str])] = &[
        ("silk.ogg", noise, &["-b:a", "12k", "-application", "voip"]),
        ("hybrid.ogg", noise, &["-b:a", "24k", "-application", "voip"]),
        ("celt.ogg", noise, &["-b:a", "96k"]),
        ("stereo.ogg", noise, &["-b:a", "96k", "-ac", "2"]),
        ("short.ogg", noise, &["-frame_duration", "2.5"]),
        ("long.ogg", noise, &["-frame_duration", "120"]),
        ("pad.webm", noise, &["-b:a", "32k"]),
        ("surround.webm", &surround, &["-b:a", "256k"]),
    ];
    let mut failures = Vec::new();
    for &(name, source, args) in cases {
        let src = dir.path(name);
        ffmpeg(&[&["-f", "lavfi", "-i", source, "-c:a", "libopus"], args].concat(), &src);
        let p = import(&src, &dir).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let reference = dir.path(&format!("{name}.ref.wav"));
        let pan = "pan=stereo|c0=0.414214*c0+0.292893*c2+0.292893*c4|c1=0.414214*c1+0.292893*c2+0.292893*c5";
        let mut decode = vec!["-c:a", "libopus", "-i", src.to_str().unwrap()];
        if name == "surround.webm" {
            decode.extend(["-af", pan]);
        }
        decode.extend(["-c:a", "pcm_s16le"]);
        ffmpeg(&decode, &reference);
        let (ours, theirs) = (read_wav(&p.wav), read_reference(&reference));
        // ffmpeg does not apply `DiscardPadding`: the extra tail is its own, not ours.
        let len = ours[0].len();
        let ffmpeg_len = theirs[0].len();
        let (mut noise, mut signal) = (0.0, 0.0);
        for (ch, got) in ours.iter().enumerate() {
            for (a, b) in got.iter().zip(&theirs[ch.min(theirs.len() - 1)]) {
                noise += (a - b).powi(2);
                signal += b * b;
            }
        }
        let snr = 10.0 * (signal / noise.max(1e-12)).log10();
        eprintln!("{name}: SNR {snr:.1} dB, {len} and {ffmpeg_len} frames");
        let source_len = if name == "surround.webm" { 96_000 } else { 144_000 };
        let length_ok = (len as u64).abs_diff(source_len) <= TAIL;
        if snr < 40.0 || !length_ok {
            failures.push(format!("{name}: SNR {snr:.1}, {len} and {ffmpeg_len} frames"));
        }
        p.discard();
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Channels of a WAV from ffmpeg: its header is not 44 bytes.
fn read_reference(path: &Path) -> Vec<Vec<f64>> {
    let bytes = fs::read(path).unwrap();
    let channels = usize::from(u16::from_le_bytes([bytes[22], bytes[23]]));
    let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
    let mut out = vec![Vec::new(); channels];
    for (i, b) in bytes[data..].chunks_exact(2).enumerate() {
        out[i % channels].push(f64::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0);
    }
    out
}

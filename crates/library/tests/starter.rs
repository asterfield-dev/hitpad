// SPDX-License-Identifier: Apache-2.0
//! The starter sounds from `assets/starter` (built by `scripts/sounds.py`) must be read
//! by our decoder.

mod common;

use std::fs;
use std::ops::RangeInclusive;
use std::path::Path;

use common::{Dir, ffmpeg, has_ffmpeg, read_wav};
use hitpad_library::{measure, prepare};

/// Name, length in seconds, channels.
const SOUNDS: [(&str, RangeInclusive<f64>, u8); 6] = [
    ("croak", 0.5..=0.75, 1),
    ("airhorn", 1.5..=2.0, 2),
    ("drums", 1.3..=1.6, 2),
    ("wrong", 0.7..=0.9, 1),
    ("right", 0.8..=1.0, 1),
    ("trombone", 2.5..=3.2, 1),
];

fn starter() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/starter")
}

#[test]
fn starter_sounds_import() {
    let dir = Dir::new();
    for (name, seconds, channels) in SOUNDS {
        let src = starter().join(format!("{name}.opus"));
        let p = prepare(&src, &dir.path("tmp"), &mut |_| true).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(p.name, name);
        assert_eq!(p.channels, channels, "{name}");
        let length = p.frames as f64 / common::RATE;
        assert!(seconds.contains(&length), "{name}: length {length:.3} s");
        let loud = measure(&p.wav, p.sound.clone()).unwrap();
        assert!((loud.lufs + 18.0).abs() < 1.0, "{name}: {} LUFS", loud.lufs);
        assert!(loud.peak_db <= -1.0, "{name}: peak {} dBTP", loud.peak_db);
    }
}

/// The decoder must not lose packets or distort the sound: compare with libopus. The Opus
/// decoder built into ffmpeg is no good for this: in hybrid mode it differs from the
/// reference itself.
#[test]
fn starter_sounds_decode_like_libopus() {
    if !has_ffmpeg() {
        return;
    }
    let dir = Dir::new();
    for (name, _, _) in SOUNDS {
        let src = starter().join(format!("{name}.opus"));
        let ours = prepare(&src, &dir.path("tmp"), &mut |_| true).unwrap();
        let reference = dir.path(&format!("{name}.wav"));
        ffmpeg(
            &["-c:a", "libopus", "-i", src.to_str().unwrap(), "-c:a", "pcm_s16le", "-fflags", "+bitexact"],
            &reference,
        );
        let (a, b) = (read_wav(&ours.wav), read_wav(&reference));
        assert_eq!(a.len(), b.len(), "{name}");
        for (a, b) in a.iter().zip(&b) {
            assert!(a.len().abs_diff(b.len()) <= 480, "{name}: {} and {} frames", a.len(), b.len());
            let signal: f64 = b.iter().map(|y| y * y).sum();
            let error: f64 = a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum();
            let snr = 10.0 * (signal / error.max(1e-12)).log10();
            assert!(snr > 30.0, "{name}: differs from libopus, SNR {snr:.1} dB");
        }
    }
}

#[test]
fn starter_sounds_fit_the_budget() {
    let total: u64 = SOUNDS
        .iter()
        .map(|(name, _, _)| fs::metadata(starter().join(format!("{name}.opus"))).unwrap().len())
        .sum();
    assert!(total <= 150 * 1024, "{total} bytes");
}

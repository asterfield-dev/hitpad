// SPDX-License-Identifier: Apache-2.0
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

pub const RATE: f64 = 48_000.0;

/// The folder of a test, cleans up after itself.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("hitpad-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ffmpeg_path() -> Option<&'static str> {
    ["ffmpeg", "/opt/homebrew/bin/ffmpeg"]
        .into_iter()
        .find(|p| Command::new(p).arg("-version").output().is_ok_and(|o| o.status.success()))
}

pub fn has_ffmpeg() -> bool {
    let found = ffmpeg_path().is_some();
    if !found {
        eprintln!("SKIPPED: ffmpeg not found");
    }
    found
}

pub fn ffmpeg(args: &[&str], out: &Path) -> String {
    let output = Command::new(ffmpeg_path().unwrap())
        .args(["-hide_banner", "-nostats", "-y"])
        .args(args)
        .arg(out)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "ffmpeg {args:?}: {log}");
    log
}

/// A source: a 1 kHz tone of amplitude 0.5.
pub fn tone(rate: u32, seconds: f64, channels: usize) -> String {
    let one = "0.5*sin(2*PI*1000*t)";
    format!("aevalsrc={}:s={rate}:d={seconds}", vec![one; channels].join("|"))
}

/// The samples of a library WAV by channel.
pub fn read_wav(path: &Path) -> Vec<Vec<f64>> {
    let bytes = fs::read(path).unwrap();
    let channels = usize::from(u16::from_le_bytes([bytes[22], bytes[23]]));
    let data_len = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    assert_eq!(data_len + 44, bytes.len(), "data length in the header");
    let mut out = vec![Vec::new(); channels];
    for (i, b) in bytes[44..].chunks_exact(2).enumerate() {
        out[i % channels].push(f64::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0);
    }
    out
}

/// Amplitude and phase (relative to a sine from the start of the file) of the `freq` part.
pub fn tone_at(samples: &[f64], from: usize, len: usize, freq: f64) -> (f64, f64) {
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &v) in samples.iter().enumerate().skip(from).take(len) {
        let a = 2.0 * std::f64::consts::PI * freq * i as f64 / RATE;
        s += v * a.sin();
        c += v * a.cos();
    }
    let k = 2.0 / len as f64;
    ((s * k).hypot(c * k), c.atan2(s))
}

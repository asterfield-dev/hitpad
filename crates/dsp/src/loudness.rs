// SPDX-License-Identifier: Apache-2.0
//! Integrated loudness by ITU-R BS.1770-4 and the true peak.

use crate::biquad::{Biquad, Coeffs};
use crate::resample::kernel_table;
use crate::{FLOOR_DB, RATE, gain_to_db};

/// A step of 100 ms. A measuring block of 400 ms is four steps.
const HOP: usize = RATE as usize / 10;
const BLOCK_HOPS: usize = 4;
const ABS_GATE: f64 = -70.0;
const REL_GATE: f64 = -10.0;

/// The shelf and the high-pass filter of the standard, for 48 kHz.
const SHELF: Coeffs = Coeffs {
    b0: 1.53512485958697,
    b1: -2.69169618940638,
    b2: 1.19839281085285,
    a1: -1.69065929318241,
    a2: 0.73248077421585,
};
const HIGH_PASS: Coeffs = Coeffs { b0: 1.0, b1: -2.0, b2: 1.0, a1: -1.99004745483398, a2: 0.99007225036621 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// Integrated loudness, LUFS. [`FLOOR_DB`] if this is silence.
    pub lufs: f32,
    /// True peak, dBTP.
    pub peak_db: f32,
}

impl Loudness {
    pub const SILENCE: Self = Self { lufs: FLOOR_DB, peak_db: FLOOR_DB };

    pub fn is_silence(&self) -> bool {
        self.lufs <= FLOOR_DB
    }
}

/// Collects a measurement in pieces. The input is always 48 kHz.
pub struct Meter {
    channels: usize,
    filters: [[Biquad; 2]; 2],
    /// The sum of squares of the unfinished step.
    acc: f64,
    in_hop: usize,
    frames: u64,
    hops: Vec<f32>,
    peak: TruePeak,
}

impl Meter {
    /// `seconds`: how much memory to allocate up front. In the audio thread do not measure
    /// longer than that: going further needs an allocation.
    pub fn new(channels: usize, seconds: usize) -> Self {
        assert!((1..=2).contains(&channels));
        Self {
            channels,
            filters: [[Biquad::new(SHELF), Biquad::new(HIGH_PASS)]; 2],
            acc: 0.0,
            in_hop: 0,
            frames: 0,
            hops: Vec::with_capacity(seconds * 10 + 1),
            peak: TruePeak::new(),
        }
    }

    /// Interleaved frames.
    pub fn push(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.channels) {
            for (c, &x) in frame.iter().enumerate() {
                let f = &mut self.filters[c];
                let y = f[0].run(x as f64);
                let y = f[1].run(y);
                self.acc += y * y;
                self.peak.push(c, x);
            }
            self.peak.advance();
            self.frames += 1;
            self.in_hop += 1;
            if self.in_hop == HOP {
                self.hops.push((self.acc / HOP as f64) as f32);
                self.acc = 0.0;
                self.in_hop = 0;
            }
        }
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn finish(&self) -> Loudness {
        let peak_db = gain_to_db(self.peak.value());
        let lufs = match self.integrated() {
            Some(power) => to_lufs(power * self.mono_weight()) as f32,
            None => FLOOR_DB,
        };
        Loudness { lufs, peak_db }
    }

    /// Mono plays in both ears, so it counts as two equal channels.
    fn mono_weight(&self) -> f64 {
        if self.channels == 1 { 2.0 } else { 1.0 }
    }

    fn integrated(&self) -> Option<f64> {
        let w = self.mono_weight();
        if self.hops.len() < BLOCK_HOPS {
            // Shorter than 400 ms: one block padded with silence. A click does not get the
            // same loudness as a long sound, and that is right: it sounds quieter to the
            // ear too.
            let sum: f64 = self.hops.iter().map(|&h| h as f64 * HOP as f64).sum::<f64>() + self.acc;
            let power = sum / (HOP * BLOCK_HOPS) as f64;
            return (to_lufs(power * w) > ABS_GATE).then_some(power);
        }
        let blocks = || {
            self.hops
                .windows(BLOCK_HOPS)
                .map(|b| b.iter().map(|&h| h as f64).sum::<f64>() / BLOCK_HOPS as f64)
        };
        let gated_mean = |gate: f64| {
            let (sum, n) =
                blocks().filter(|p| to_lufs(p * w) > gate).fold((0.0, 0u32), |(s, n), p| (s + p, n + 1));
            (n > 0).then(|| sum / n as f64)
        };
        let first = gated_mean(ABS_GATE)?;
        gated_mean((to_lufs(first * w) + REL_GATE).max(ABS_GATE))
    }
}

fn to_lufs(power: f64) -> f64 {
    if power <= 0.0 { f64::NEG_INFINITY } else { -0.691 + 10.0 * power.log10() }
}

/// How much to change the volume so that the sound lands on `target` LUFS.
///
/// The gain is bounded by the peak: the limiter at the output takes off no more
/// than 3 dB, otherwise short hits turn to mush.
pub fn normalize_gain_db(measured: Loudness, target: f32) -> f32 {
    if measured.is_silence() {
        return 0.0;
    }
    let wanted = target - measured.lufs;
    let headroom = -1.0 - measured.peak_db + 3.0;
    wanted.min(headroom.max(0.0)).clamp(-30.0, 18.0)
}

/// Four times oversampling to find peaks between samples.
struct TruePeak {
    table: Vec<f32>,
    hist: [[f32; Self::TAPS * 2]; 2],
    at: usize,
    max: f32,
}

impl TruePeak {
    const TAPS: usize = 16;
    const OVER: usize = 4;

    fn new() -> Self {
        Self {
            table: kernel_table(Self::TAPS, Self::OVER, 1.0, 6.0),
            hist: [[0.0; Self::TAPS * 2]; 2],
            at: 0,
            max: 0.0,
        }
    }

    #[inline]
    fn push(&mut self, ch: usize, x: f32) {
        let line = &mut self.hist[ch];
        line[self.at] = x;
        line[self.at + Self::TAPS] = x;
        self.max = self.max.max(x.abs());
        let window = &line[self.at + 1..][..Self::TAPS];
        // The kernel looks for a peak between the two middle samples of the window. Between
        // quiet ones there is no new record: the overshoot of a sinc is bounded.
        let near = window[Self::TAPS / 2 - 1].abs().max(window[Self::TAPS / 2].abs());
        if near * 2.0 < self.max {
            return;
        }
        for row in self.table.chunks_exact(Self::TAPS).take(Self::OVER).skip(1) {
            let v: f32 = window.iter().zip(row).map(|(a, b)| a * b).sum();
            self.max = self.max.max(v.abs());
        }
    }

    #[inline]
    fn advance(&mut self) {
        self.at = (self.at + 1) % Self::TAPS;
    }

    fn value(&self) -> f32 {
        self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn stereo_sine(db: f32, freq: f64, secs: f64) -> Vec<f32> {
        let a = crate::db_to_gain(db) as f64;
        (0..(secs * RATE as f64) as usize)
            .flat_map(|i| {
                let v = (a * (2.0 * PI * freq * i as f64 / RATE as f64).sin()) as f32;
                [v, v]
            })
            .collect()
    }

    fn measure(data: &[f32], channels: usize) -> Loudness {
        let mut m = Meter::new(channels, 60);
        m.push(data);
        m.finish()
    }

    /// EBU Tech 3341, cases 1 and 2: 1 kHz stereo at −23 and −33 dBFS.
    #[test]
    fn ebu_reference_tones() {
        for db in [-23.0, -33.0] {
            let l = measure(&stereo_sine(db, 1000.0, 20.0), 2);
            assert!((l.lufs - db).abs() < 0.1, "{db}: {l:?}");
            assert!((l.peak_db - db).abs() < 0.1, "{db}: {l:?}");
        }
    }

    /// EBU Tech 3341, case 3: −36, −23, −36 dBFS. The quiet edges do not count.
    #[test]
    fn ebu_relative_gate() {
        let mut d = stereo_sine(-36.0, 1000.0, 10.0);
        d.extend(stereo_sine(-23.0, 1000.0, 60.0));
        d.extend(stereo_sine(-36.0, 1000.0, 10.0));
        let l = measure(&d, 2);
        assert!((l.lufs + 23.0).abs() < 0.1, "{l:?}");
    }

    #[test]
    fn mono_equals_same_signal_in_both_ears() {
        let st = stereo_sine(-20.0, 440.0, 2.0);
        let mono: Vec<f32> = st.iter().step_by(2).copied().collect();
        assert!((measure(&st, 2).lufs - measure(&mono, 1).lufs).abs() < 0.01);
    }

    #[test]
    fn finds_peak_between_samples() {
        // 12 kHz shifted by 45° and 8 kHz: the samples are no higher than −3 and −1.25 dBFS,
        // the wave reaches 0.
        for (step, shift) in [(PI / 2.0, PI / 4.0), (PI / 3.0, 0.0), (PI / 3.0, PI)] {
            let d: Vec<f32> = (0..RATE as usize).map(|i| (step * i as f64 + shift).sin() as f32).collect();
            let l = measure(&d, 1);
            assert!(l.peak_db.abs() < 0.4, "{step}: {l:?}");
        }
    }

    #[test]
    fn short_and_silent() {
        assert!(measure(&[0.0; 9600], 2).is_silence());
        assert!(measure(&[], 2).is_silence());
        let click = measure(&stereo_sine(-6.0, 1000.0, 0.05), 2);
        assert!(!click.is_silence() && click.lufs < -12.0, "{click:?}");
    }

    #[test]
    fn gain_respects_peaks() {
        let loud = Loudness { lufs: -9.0, peak_db: 0.0 };
        assert_eq!(normalize_gain_db(loud, -18.0), -9.0);
        let spiky = Loudness { lufs: -30.0, peak_db: -3.0 };
        assert_eq!(normalize_gain_db(spiky, -18.0), 5.0);
        // A clipped file is not made louder, and not quieter than needed either.
        let clipped = Loudness { lufs: -18.0, peak_db: 4.0 };
        assert_eq!(normalize_gain_db(clipped, -18.0), 0.0);
        assert_eq!(normalize_gain_db(Loudness::SILENCE, -18.0), 0.0);
    }
}

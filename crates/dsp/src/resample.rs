// SPDX-License-Identifier: Apache-2.0
//! A resampler with a fractional step: polyphase sinc with a Kaiser window.
//!
//! The same code converts files to 48 kHz on import and adapts a stream to the clock of
//! a sound card on the fly (see [`crate::bridge`]).

use std::f64::consts::PI;

const PHASES: usize = 256;
const LANES: usize = 8;

/// The length of the filter. More taps: a wider band and more work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// For real time: 32 taps, a delay of 16 frames.
    Live,
    /// For converting files: 64 taps.
    Offline,
}

pub struct Resampler {
    channels: usize,
    taps: usize,
    /// (PHASES + 1) rows of `taps` coefficients.
    table: Vec<f32>,
    /// 2 * taps cells per channel: each sample is written twice, so the window is always
    /// in one piece.
    hist: Vec<f32>,
    at: usize,
    base_step: f64,
    step: f64,
    /// How many input frames are left before the next output frame.
    phase: f64,
}

impl Resampler {
    pub fn new(channels: usize, in_rate: u32, out_rate: u32, quality: Quality) -> Self {
        assert!(channels > 0 && in_rate > 0 && out_rate > 0);
        let step = in_rate as f64 / out_rate as f64;
        let base = match quality {
            Quality::Live => 32,
            Quality::Offline => 64,
        };
        // When the rate goes down, the filter is stretched by the same factor.
        let taps = ((base as f64 * step.max(1.0)).ceil() as usize).next_multiple_of(LANES);
        let rolloff = match quality {
            Quality::Live => 0.91,
            Quality::Offline => 0.95,
        };
        let cutoff = rolloff / step.max(1.0);
        Self {
            channels,
            taps,
            table: kernel_table(taps, PHASES, cutoff, 8.0),
            hist: vec![0.0; channels * taps * 2],
            at: 0,
            base_step: step,
            step,
            phase: (taps / 2 + 1) as f64,
        }
    }

    /// A speed correction: 1.0 is no change, 1.001 is 0.1% faster.
    #[inline]
    pub fn set_speed(&mut self, speed: f64) {
        self.step = self.base_step * speed;
    }

    /// How many silent input frames to feed at the end so that the whole tail comes out.
    pub fn tail_frames(&self) -> usize {
        self.taps / 2
    }

    pub fn reset(&mut self) {
        self.hist.fill(0.0);
        self.at = 0;
        self.phase = (self.taps / 2 + 1) as f64;
    }

    /// Processes interleaved frames until the input or the room in the output runs out.
    /// Returns (frames eaten, frames produced).
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> (usize, usize) {
        let ch = self.channels;
        let in_frames = input.len() / ch;
        let out_frames = output.len() / ch;
        let (mut used, mut made) = (0, 0);
        while made < out_frames {
            while self.phase >= 1.0 {
                if used == in_frames {
                    return (used, made);
                }
                self.push_frame(&input[used * ch..(used + 1) * ch]);
                used += 1;
                self.phase -= 1.0;
            }
            self.emit(&mut output[made * ch..(made + 1) * ch]);
            made += 1;
            self.phase += self.step;
        }
        (used, made)
    }

    #[inline]
    fn push_frame(&mut self, frame: &[f32]) {
        let n = self.taps;
        for (c, &x) in frame.iter().enumerate() {
            let line = &mut self.hist[c * n * 2..(c + 1) * n * 2];
            line[self.at] = x;
            line[self.at + n] = x;
        }
        self.at = (self.at + 1) % n;
    }

    #[inline]
    fn emit(&self, frame: &mut [f32]) {
        let n = self.taps;
        let p = self.phase * PHASES as f64;
        let i = (p as usize).min(PHASES - 1);
        let t = (p - i as f64) as f32;
        let k0 = &self.table[i * n..(i + 1) * n];
        let k1 = &self.table[(i + 1) * n..(i + 2) * n];
        for (c, out) in frame.iter_mut().enumerate() {
            let window = &self.hist[c * n * 2 + self.at..][..n];
            *out = dot_lerp(window, k0, k1, t);
        }
    }
}

/// A convolution with the kernel taken between two neighbouring phases.
#[inline]
fn dot_lerp(x: &[f32], k0: &[f32], k1: &[f32], t: f32) -> f32 {
    let mut acc = [0.0f32; LANES];
    for ((x, a), b) in x.chunks_exact(LANES).zip(k0.chunks_exact(LANES)).zip(k1.chunks_exact(LANES)) {
        for l in 0..LANES {
            acc[l] += x[l] * (a[l] + (b[l] - a[l]) * t);
        }
    }
    acc.iter().sum()
}

/// A table of sinc kernels. Row `p` is a shift of p / phases.
pub(crate) fn kernel_table(taps: usize, phases: usize, cutoff: f64, beta: f64) -> Vec<f32> {
    let half = taps as f64 / 2.0;
    let norm = bessel_i0(beta);
    let mut table = Vec::with_capacity((phases + 1) * taps);
    for p in 0..=phases {
        let frac = p as f64 / phases as f64;
        let row: Vec<f64> = (0..taps)
            .map(|i| {
                // The window holds frames n-taps+1 ..= n, the output point is n - half + frac.
                let d = i as f64 + 1.0 - half - frac;
                let r = d / half;
                if r.abs() >= 1.0 {
                    return 0.0;
                }
                let x = PI * d * cutoff;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                sinc * cutoff * bessel_i0(beta * (1.0 - r * r).sqrt()) / norm
            })
            .collect();
        // Unity gain for a constant signal in every phase.
        let sum: f64 = row.iter().sum();
        table.extend(row.iter().map(|v| (v / sum) as f32));
    }
    table
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    loop {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        if term < sum * 1e-12 {
            return sum;
        }
        k += 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, frames: usize) -> Vec<f32> {
        (0..frames).map(|i| (2.0 * PI * freq * i as f64 / rate as f64).sin() as f32).collect()
    }

    fn convert(input: &[f32], from: u32, to: u32, q: Quality) -> Vec<f32> {
        let mut r = Resampler::new(1, from, to, q);
        let mut padded = input.to_vec();
        padded.resize(input.len() + r.tail_frames(), 0.0);
        let mut out = vec![0.0; (input.len() as f64 * to as f64 / from as f64) as usize + 64];
        let (_, made) = r.process(&padded, &mut out);
        out.truncate(made);
        out
    }

    /// The error against an ideal sine in the middle of the signal, dB.
    fn error_db(freq: f64, from: u32, to: u32, q: Quality) -> f32 {
        let out = convert(&sine(freq, from, from as usize / 2), from, to, q);
        let ideal = sine(freq, to, out.len());
        let mid = out.len() / 4..out.len() * 3 / 4;
        let err: f32 = mid.clone().map(|i| (out[i] - ideal[i]).powi(2)).sum::<f32>() / mid.len() as f32;
        crate::power_to_db(err * 2.0)
    }

    #[test]
    fn keeps_phase_and_level() {
        for (freq, from, to) in [
            (1000.0, 44_100, 48_000),
            (10_000.0, 44_100, 48_000),
            (1000.0, 96_000, 48_000),
            (1000.0, 8_000, 48_000),
        ] {
            let e = error_db(freq, from, to, Quality::Offline);
            assert!(e < -75.0, "{freq} Hz {from}->{to}: {e} dB");
        }
        let live = error_db(1000.0, 48_000, 44_100, Quality::Live);
        assert!(live < -70.0, "live: {live} dB");
    }

    #[test]
    fn removes_what_does_not_fit() {
        // 30 kHz at 96 kHz does not exist at 48 kHz and must be gone.
        let out = convert(&sine(30_000.0, 96_000, 48_000), 96_000, 48_000, Quality::Offline);
        let mid = &out[out.len() / 4..out.len() * 3 / 4];
        let level = crate::power_to_db(mid.iter().map(|v| v * v).sum::<f32>() / mid.len() as f32);
        assert!(level < -70.0, "{level} dB left");
    }

    #[test]
    fn any_block_size_gives_same_result() {
        let src = sine(440.0, 44_100, 5000);
        let whole = convert(&src, 44_100, 48_000, Quality::Live);
        let mut r = Resampler::new(1, 44_100, 48_000, Quality::Live);
        let (mut got, mut at) = (Vec::new(), 0);
        while at < src.len() {
            let end = (at + 37).min(src.len());
            let mut out = [0.0; 64];
            let (used, made) = r.process(&src[at..end], &mut out);
            at += used;
            got.extend_from_slice(&out[..made]);
        }
        assert!(got.len() > 5000);
        assert!(got.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn length_is_exact_within_a_frame() {
        let out = convert(&vec![0.5; 44_100], 44_100, 48_000, Quality::Offline);
        assert!((out.len() as i64 - 48_000).abs() <= 1, "{}", out.len());
    }
}

// SPDX-License-Identifier: Apache-2.0
//! A limiter with look-ahead: peaks do not go over the ceiling, without crackle.

use crate::{RATE, db_to_gain};

/// A look-ahead of 1.5 ms. It is also the delay of the signal.
const LOOK: usize = RATE as usize * 3 / 2000;

pub struct Limiter {
    ceiling: f32,
    release: f32,
    delay: [[f32; 2]; LOOK],
    /// The minimum of the needed gain in the window, a monotonic queue (value, number).
    queue: [(f32, u32); LOOK],
    q_head: usize,
    q_len: usize,
    held: f32,
    /// The history of `held` for smoothing by the mean.
    box_: [f32; LOOK],
    box_sum: f64,
    at: usize,
    clock: u32,
    /// How many frames in a row the gain has been one.
    calm: usize,
}

impl Limiter {
    pub const LATENCY: usize = LOOK - 1;

    pub fn new(ceiling_db: f32, release_ms: f32) -> Self {
        Self {
            ceiling: db_to_gain(ceiling_db),
            release: 1.0 - (-3.0 / (release_ms * 0.001 * RATE as f32)).exp(),
            delay: [[0.0; 2]; LOOK],
            queue: [(1.0, 0); LOOK],
            q_head: 0,
            q_len: 0,
            held: 1.0,
            box_: [1.0; LOOK],
            box_sum: LOOK as f64,
            at: 0,
            clock: 0,
            calm: LOOK,
        }
    }

    /// Stereo, interleaved frames, in place. Returns the strongest reduction in the
    /// block (1.0 if nothing was touched).
    pub fn process(&mut self, frames: &mut [f32]) -> f32 {
        let mut lowest = 1.0f32;
        for frame in frames.chunks_exact_mut(2) {
            // A NaN from somebody's driver must not break the limiter for good.
            let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
            let r = if frame[1].is_finite() { frame[1] } else { 0.0 };
            let peak = l.abs().max(r.abs());
            let need = if peak > self.ceiling { self.ceiling / peak } else { 1.0 };

            let gain = if need == 1.0 && self.calm >= 2 * LOOK { 1.0 } else { self.track(need) };
            self.calm = if need == 1.0 && self.held == 1.0 { self.calm.saturating_add(1) } else { 0 };

            // The oldest frame is right after the one just written.
            self.delay[self.at] = [l, r];
            let next = (self.at + 1) % LOOK;
            let old = self.delay[next];
            self.at = next;
            self.clock = self.clock.wrapping_add(1);

            // The mean is computed in f64 and may be off by fractions of an ULP.
            frame[0] = (old[0] * gain).clamp(-self.ceiling, self.ceiling);
            frame[1] = (old[1] * gain).clamp(-self.ceiling, self.ceiling);
            lowest = lowest.min(gain);
        }
        lowest
    }

    #[inline]
    fn track(&mut self, need: f32) -> f32 {
        // A sliding minimum over a window of LOOK.
        while self.q_len > 0 {
            let back = (self.q_head + self.q_len - 1) % LOOK;
            if self.queue[back].0 < need {
                break;
            }
            self.q_len -= 1;
        }
        if self.q_len > 0 && self.clock.wrapping_sub(self.queue[self.q_head].1) >= LOOK as u32 {
            self.q_head = (self.q_head + 1) % LOOK;
            self.q_len -= 1;
        }
        self.queue[(self.q_head + self.q_len) % LOOK] = (need, self.clock);
        self.q_len += 1;
        let min = self.queue[self.q_head].0;

        let relaxed = self.held + (1.0 - self.held) * self.release;
        self.held = if relaxed > 0.9999 { min } else { min.min(relaxed) };

        self.box_sum += (self.held - self.box_[self.at]) as f64;
        self.box_[self.at] = self.held;
        (self.box_sum / LOOK as f64) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    #[test]
    fn never_exceeds_ceiling() {
        let mut lim = Limiter::new(-1.0, 80.0);
        let top = db_to_gain(-1.0) + 1e-6;
        let mut seed = 7;
        for block in 0..400 {
            let loud = if block % 7 < 3 { 4.0 } else { 0.3 };
            let mut b: Vec<f32> = (0..256).map(|_| noise(&mut seed) * loud).collect();
            lim.process(&mut b);
            assert!(b.iter().all(|v| v.abs() <= top));
        }
    }

    #[test]
    fn transparent_below_ceiling() {
        let mut lim = Limiter::new(-1.0, 80.0);
        let src: Vec<f32> = (0..4000).map(|i| ((i / 2) as f32 * 0.05).sin() * 0.5).collect();
        let mut out = src.clone();
        assert_eq!(lim.process(&mut out), 1.0);
        let d = Limiter::LATENCY * 2;
        assert_eq!(&out[d..], &src[..src.len() - d]);
    }

    #[test]
    fn recovers_after_peak() {
        let mut lim = Limiter::new(-1.0, 50.0);
        let mut b = vec![0.5f32; 48_000];
        b[2000] = 5.0;
        lim.process(&mut b);
        assert!((b[40_000] - 0.5).abs() < 1e-4, "{}", b[40_000]);
        // Around a peak the volume changes gradually.
        let jump: Vec<f32> = b.chunks_exact(2).skip(Limiter::LATENCY).map(|f| f[1]).collect();
        let max_step = jump.windows(2).map(|w| (w[0] - w[1]).abs()).fold(0.0, f32::max);
        assert!(max_step < 0.02, "{max_step}");
    }

    #[test]
    fn survives_nan() {
        let mut lim = Limiter::new(-1.0, 50.0);
        let mut b = vec![0.2f32; 2000];
        b[100] = f32::NAN;
        b[101] = f32::INFINITY;
        lim.process(&mut b);
        assert!(b.iter().all(|v| v.is_finite()));
    }
}

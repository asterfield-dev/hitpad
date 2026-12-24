// SPDX-License-Identifier: Apache-2.0
//! Smooth changes of volume so that sliders do not click, and a soft cut.

use crate::RATE;

#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    value: f32,
    target: f32,
    k: f32,
}

impl Smooth {
    /// `ms`: the time in which 95% of the way is covered.
    pub fn new(value: f32, ms: f32) -> Self {
        Self { value, target: value, k: Self::coeff(ms) }
    }

    fn coeff(ms: f32) -> f32 {
        1.0 - (-3.0 / (ms.max(0.1) * 0.001 * RATE as f32)).exp()
    }

    #[inline]
    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    pub fn set_time(&mut self, ms: f32) {
        self.k = Self::coeff(ms);
    }

    /// Jump to the value with no transition.
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        let d = self.target - self.value;
        if d.abs() < 1e-5 {
            self.value = self.target;
        } else {
            self.value += d * self.k;
        }
        self.value
    }

    #[inline]
    pub fn value(&self) -> f32 {
        self.value
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        self.value == self.target
    }
}

/// A soft cut. A lack of data shows up when there is nothing left to fade: the previous
/// block went to the device at full volume. So the last sample is brought down to zero
/// on top of what follows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tail {
    last: [f32; 2],
    from: [f32; 2],
    left: u32,
}

impl Tail {
    const LEN: u32 = 64;

    /// Remembers the last frame that was heard.
    #[inline]
    pub fn keep(&mut self, frame: &[f32]) {
        self.last[..frame.len()].copy_from_slice(frame);
    }

    /// The sound broke off right after the remembered frame.
    pub fn cut(&mut self) {
        let rest = self.left as f32 / Self::LEN as f32;
        for (from, last) in self.from.iter_mut().zip(&mut self.last) {
            *from = *from * rest + std::mem::take(last);
        }
        self.left = Self::LEN;
    }

    /// Mixes in the rest of the tail, if there is one.
    #[inline]
    pub fn add(&mut self, out: &mut [f32], channels: usize) {
        if self.left == 0 {
            return;
        }
        for frame in out.chunks_exact_mut(channels).take(self.left as usize) {
            self.left -= 1;
            let g = self.left as f32 / Self::LEN as f32;
            frame.iter_mut().zip(self.from).for_each(|(v, from)| *v += from * g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_goes_to_zero_across_blocks() {
        let mut t = Tail::default();
        t.keep(&[1.0, -1.0]);
        t.cut();
        let mut out = [0.0; 200];
        for block in out.chunks_mut(14) {
            t.add(block, 2);
        }
        // A new cut in the middle of a tail carries it on and does not jump.
        let left: Vec<f32> = [1.0].into_iter().chain(out.iter().step_by(2).copied()).collect();
        assert!(left.windows(2).all(|w| (0.0..0.02).contains(&(w[0] - w[1]))));
        assert_eq!((out[1], out[199]), (-out[0], 0.0));
        t.keep(&[1.0, 1.0]);
        t.cut();
        t.add(&mut [0.0; 64], 2);
        t.cut();
        let mut next = [0.0; 2];
        t.add(&mut next, 2);
        assert!((0.48..0.5).contains(&next[0]), "{next:?}");
    }

    #[test]
    fn reaches_target_in_time() {
        let mut s = Smooth::new(0.0, 10.0);
        s.set(1.0);
        for _ in 0..480 {
            s.tick();
        }
        assert!((s.value() - 0.95).abs() < 0.01, "{}", s.value());
        for _ in 0..4800 {
            s.tick();
        }
        assert!(s.is_settled());
    }
}

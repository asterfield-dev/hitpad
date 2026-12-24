//! Плавное изменение громкости, чтобы ползунки не щёлкали.

use crate::RATE;

#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    value: f32,
    target: f32,
    k: f32,
}

impl Smooth {
    /// `ms`: время, за которое проходится 95% пути.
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

    /// Перескочить к значению без перехода.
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

#[cfg(test)]
mod tests {
    use super::*;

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

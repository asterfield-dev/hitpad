//! CELT FFT for the decoder path.
//!
//! hitpad: this file is ours. The original took a DFT in O(n^2) with a sine and a cosine in the
//! innermost loop. This is a mixed-radix FFT (Stockham, so no bit reversal) with factors that
//! are computed once, when the decoder is made.

use core::f64::consts::PI;

/// The longest transform of CELT: 20 ms at 48 kHz, `n / 4` of an MDCT of 1920.
pub(crate) const MAX_FFT: usize = 480;

/// Complex number used by CELT FFT/MDCT primitives.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Complex32 {
    /// Real component.
    pub re: f32,
    /// Imaginary component.
    pub im: f32,
}

impl Complex32 {
    /// Create a complex value from real and imaginary parts.
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    #[inline(always)]
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }

    #[inline(always)]
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }

    #[inline(always)]
    fn scale(self, k: f32) -> Self {
        Self::new(self.re * k, self.im * k)
    }

    #[inline(always)]
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }

    /// Multiply by `-i`.
    #[inline(always)]
    fn turn(self) -> Self {
        Self::new(self.im, -self.re)
    }
}

/// One pass over the data: `m` groups of `radix` inputs that lie `m * stride` apart.
#[derive(Debug, Clone)]
struct Stage {
    radix: usize,
    m: usize,
    stride: usize,
    /// `exp(-2 pi i p q / (radix * m))` for `p` in `0..m` and `q` in `1..radix`.
    twiddles: Vec<Complex32>,
}

/// Plan of a forward FFT without scaling.
#[derive(Debug, Clone)]
pub(crate) struct KissFft {
    nfft: usize,
    stages: Vec<Stage>,
}

impl KissFft {
    /// Build a plan. `nfft` has no prime factors other than 2, 3 and 5.
    pub fn new(nfft: usize) -> Self {
        assert!((1..=MAX_FFT).contains(&nfft));
        let mut stages = Vec::new();
        let (mut left, mut stride) = (nfft, 1);
        while left > 1 {
            let radix = [4, 5, 3, 2]
                .into_iter()
                .find(|r| left % r == 0)
                .expect("a factor other than 2, 3 and 5");
            let m = left / radix;
            let twiddles = (0..m)
                .flat_map(|p| (1..radix).map(move |q| p * q))
                .map(|k| {
                    let (sin, cos) = (-2.0 * PI * k as f64 / left as f64).sin_cos();
                    Complex32::new(cos as f32, sin as f32)
                })
                .collect();
            stages.push(Stage {
                radix,
                m,
                stride,
                twiddles,
            });
            left = m;
            stride *= radix;
        }
        Self { nfft, stages }
    }

    /// Forward transform in place. `scratch` is as long as `data`, what is in it is lost.
    pub fn forward(&self, data: &mut [Complex32], scratch: &mut [Complex32]) {
        assert!(data.len() == self.nfft && scratch.len() == self.nfft);
        let (mut from, mut to) = (&mut *data, &mut *scratch);
        for stage in &self.stages {
            match stage.radix {
                2 => stage.run(from, to, radix2),
                3 => stage.run(from, to, radix3),
                4 => stage.run(from, to, radix4),
                _ => stage.run(from, to, radix5),
            }
            (from, to) = (to, from);
        }
        if self.stages.len() % 2 == 1 {
            to.copy_from_slice(from);
        }
    }
}

impl Stage {
    #[inline(always)]
    fn run<const R: usize>(
        &self,
        from: &[Complex32],
        to: &mut [Complex32],
        butterfly: impl Fn([Complex32; R]) -> [Complex32; R],
    ) {
        let apart = self.m * self.stride;
        // One slice for each input of the butterfly, so that the bounds are checked once.
        let inputs: [&[Complex32]; R] = core::array::from_fn(|q| &from[q * apart..][..apart]);
        let groups = to.chunks_exact_mut(R * self.stride);
        for ((p, group), tw) in groups.enumerate().zip(self.twiddles.chunks_exact(R - 1)) {
            let x: [&[Complex32]; R] =
                core::array::from_fn(|q| &inputs[q][p * self.stride..][..self.stride]);
            let mut rest = group;
            let y: [&mut [Complex32]; R] = core::array::from_fn(|_| {
                let (head, tail) = core::mem::take(&mut rest).split_at_mut(self.stride);
                rest = tail;
                head
            });
            for k in 0..self.stride {
                let out = butterfly(core::array::from_fn(|q| x[q][k]));
                y[0][k] = out[0];
                for q in 1..R {
                    y[q][k] = out[q].mul(tw[q - 1]);
                }
            }
        }
    }
}

#[inline(always)]
fn radix2([a, b]: [Complex32; 2]) -> [Complex32; 2] {
    [a.add(b), a.sub(b)]
}

#[inline(always)]
fn radix3([a, b, c]: [Complex32; 3]) -> [Complex32; 3] {
    const SIN: f32 = 0.866_025_4; // sin(pi / 3)
    let sum = b.add(c);
    let mid = a.sub(sum.scale(0.5));
    let side = b.sub(c).scale(SIN).turn();
    [a.add(sum), mid.add(side), mid.sub(side)]
}

#[inline(always)]
fn radix4([a, b, c, d]: [Complex32; 4]) -> [Complex32; 4] {
    let (s0, d0) = (a.add(c), a.sub(c));
    let (s1, d1) = (b.add(d), b.sub(d).turn());
    [s0.add(s1), d0.add(d1), s0.sub(s1), d0.sub(d1)]
}

#[inline(always)]
fn radix5([a, b, c, d, e]: [Complex32; 5]) -> [Complex32; 5] {
    const COS1: f32 = 0.309_017; // cos(2 pi / 5)
    const SIN1: f32 = 0.951_056_5;
    const COS2: f32 = -0.809_017; // cos(4 pi / 5)
    const SIN2: f32 = 0.587_785_25;
    let (s1, d1) = (b.add(e), b.sub(e));
    let (s2, d2) = (c.add(d), c.sub(d));
    let m1 = a.add(s1.scale(COS1)).add(s2.scale(COS2));
    let m2 = a.add(s1.scale(COS2)).add(s2.scale(COS1));
    let t1 = d1.scale(SIN1).add(d2.scale(SIN2)).turn();
    let t2 = d1.scale(SIN2).sub(d2.scale(SIN1)).turn();
    [
        a.add(s1).add(s2),
        m1.add(t1),
        m2.add(t2),
        m2.sub(t2),
        m1.sub(t1),
    ]
}

#[cfg(test)]
mod tests {
    use super::{Complex32, KissFft, PI};

    /// The definition of the transform, in f64. It is what the original computed, except that
    /// its pi was a pi of f32.
    fn dft(input: &[Complex32]) -> Vec<(f64, f64)> {
        let n = input.len();
        (0..n)
            .map(|k| {
                input.iter().enumerate().fold((0.0, 0.0), |acc, (j, x)| {
                    let (sin, cos) = (-2.0 * PI * ((k * j) % n) as f64 / n as f64).sin_cos();
                    let (re, im) = (f64::from(x.re), f64::from(x.im));
                    (acc.0 + re * cos - im * sin, acc.1 + re * sin + im * cos)
                })
            })
            .collect()
    }

    #[test]
    fn forward_matches_the_definition() {
        for n in [60, 120, 240, 480] {
            let mut seed = 1u32;
            let mut noise = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as i32) as f32 / 65_536.0
            };
            let mut data: Vec<_> = (0..n).map(|_| Complex32::new(noise(), noise())).collect();
            let want = dft(&data);
            let mut scratch = vec![Complex32::default(); n];
            KissFft::new(n).forward(&mut data, &mut scratch);
            let (mut signal, mut error) = (0.0f64, 0.0f64);
            for (got, want) in data.iter().zip(&want) {
                signal += want.0 * want.0 + want.1 * want.1;
                error +=
                    (f64::from(got.re) - want.0).powi(2) + (f64::from(got.im) - want.1).powi(2);
            }
            let db = 10.0 * (error / signal).log10();
            println!("n = {n}: error {db:.1} dB");
            assert!(db < -130.0, "n = {n}: error {db:.1} dB");
        }
    }
}

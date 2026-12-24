// SPDX-License-Identifier: Apache-2.0
//! Adds a sound to a block of the microphone.
//!
//! Buffers come from outside with any alignment, so samples are read and written unaligned.

use hitpad_dsp::biquad::{Biquad, Coeffs};
use hitpad_dsp::link::{LEVELS_PER_SECOND, Mouth};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    F32,
    I16,
    /// Three bytes.
    I24,
    /// Also 24 bits in the upper part of four bytes.
    I32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub sample: Sample,
    pub channels: usize,
    pub rate: u32,
}

/// One sample of a voice.
trait Voice: Copy {
    /// Full scale is 1.
    fn level(self) -> f32;
    /// Stays inside full scale unless the voice alone was already beyond it.
    fn plus(self, sound: f32) -> Self;
}

impl Voice for f32 {
    #[inline]
    fn level(self) -> f32 {
        self
    }

    #[inline]
    fn plus(self, sound: f32) -> Self {
        // `max` gives 1 for a voice that is not a number, and the sum then stays what it was.
        let top = self.abs().max(1.0);
        let sum = self + sound;
        if sum > top {
            top
        } else if sum < -top {
            -top
        } else {
            sum
        }
    }
}

#[inline]
fn whole(x: f32) -> i64 {
    (x + if x < 0.0 { -0.5 } else { 0.5 }) as i64
}

impl Voice for i16 {
    #[inline]
    fn level(self) -> f32 {
        self as f32 / 32_768.0
    }

    #[inline]
    fn plus(self, sound: f32) -> Self {
        (self as i64).wrapping_add(whole(sound * 32_768.0)).clamp(i16::MIN as i64, i16::MAX as i64) as i16
    }
}

impl Voice for [u8; 3] {
    #[inline]
    fn level(self) -> f32 {
        i32::from_le_bytes([0, self[0], self[1], self[2]]).level()
    }

    #[inline]
    fn plus(self, sound: f32) -> Self {
        let voice = (i32::from_le_bytes([0, self[0], self[1], self[2]]) >> 8) as i64;
        let sum = voice.wrapping_add(whole(sound * 8_388_608.0)).clamp(-0x80_0000, 0x7f_ffff) as i32;
        let [a, b, c, _] = sum.to_le_bytes();
        [a, b, c]
    }
}

impl Voice for i32 {
    #[inline]
    fn level(self) -> f32 {
        self as f32 / 2_147_483_648.0
    }

    #[inline]
    fn plus(self, sound: f32) -> Self {
        let sound = whole(sound * 2_147_483_648.0);
        (self as i64).wrapping_add(sound).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }
}

/// Adds what waits in the queue to `frames` frames at `voice`.
///
/// # Safety
/// `voice` points at `frames` whole frames of `format` that can be read and written.
pub unsafe fn add(format: Format, voice: *mut u8, frames: usize, mouth: &mut Mouth) {
    // SAFETY: the type goes with the format, the rest is up to the caller.
    unsafe {
        match format.sample {
            Sample::F32 => add_as::<f32>(voice.cast(), format.channels, frames, mouth),
            Sample::I16 => add_as::<i16>(voice.cast(), format.channels, frames, mouth),
            Sample::I24 => add_as::<[u8; 3]>(voice.cast(), format.channels, frames, mouth),
            Sample::I32 => add_as::<i32>(voice.cast(), format.channels, frames, mouth),
        }
    }
}

unsafe fn add_as<T: Voice>(voice: *mut T, channels: usize, frames: usize, mouth: &mut Mouth) {
    mouth.pass(frames, |at, [left, right]| {
        for channel in 0..channels {
            // Two channels are a stereo microphone. One, or an array of capsules that the
            // system or a program makes one voice of, gets both sides at once.
            let sound = match (channels, channel) {
                (2, 0) => left,
                (2, _) => right,
                _ => (left + right) * 0.5,
            };
            // SAFETY: `pass` gives `at` below `frames`, and the buffer has that many frames.
            unsafe {
                let sample = voice.add(at * channels + channel);
                sample.write_unaligned(sample.read_unaligned().plus(sound));
            }
        }
    });
}

/// Measures the loudness of the voice, so that hitpad can turn its sounds down while a person
/// speaks and need not open the microphone itself. The band is the one of
/// `hitpad_dsp::ducker`.
pub struct Ear {
    high_pass: Biquad,
    low_pass: Biquad,
    hop: u32,
    in_hop: u32,
    sum: f32,
}

impl Ear {
    pub fn new(rate: u32) -> Self {
        let (hop, rate) = ((rate / LEVELS_PER_SECOND).max(1), rate.max(8_000) as f64);
        Self {
            high_pass: Biquad::new(Coeffs::high_pass(120.0, 0.707, rate)),
            low_pass: Biquad::new(Coeffs::low_pass(3400.0, 0.707, rate)),
            hop,
            in_hop: 0,
            sum: 0.0,
        }
    }

    /// `voice`: null for silence.
    ///
    /// # Safety
    /// `voice` is null or points at `frames` whole frames of `format`.
    pub unsafe fn hear(&mut self, format: Format, voice: *const u8, frames: usize, mouth: &mut Mouth) {
        // SAFETY: as in `add`.
        unsafe {
            match format.sample {
                Sample::F32 => self.hear_as::<f32>(voice.cast(), format.channels, frames, mouth),
                Sample::I16 => self.hear_as::<i16>(voice.cast(), format.channels, frames, mouth),
                Sample::I24 => self.hear_as::<[u8; 3]>(voice.cast(), format.channels, frames, mouth),
                Sample::I32 => self.hear_as::<i32>(voice.cast(), format.channels, frames, mouth),
            }
        }
    }

    unsafe fn hear_as<T: Voice>(
        &mut self,
        voice: *const T,
        channels: usize,
        frames: usize,
        mouth: &mut Mouth,
    ) {
        for at in 0..frames {
            let mut x = 0.0;
            if !voice.is_null() {
                // SAFETY: `at` is below `frames`, and a frame has at least one channel.
                x = unsafe { voice.add(at * channels).read_unaligned() }.level();
                if channels > 1 {
                    // SAFETY: the frame has a second one.
                    x = (x + unsafe { voice.add(at * channels + 1).read_unaligned() }.level()) * 0.5;
                }
            }
            let x = if x.is_finite() { x as f64 } else { 0.0 };
            let y = self.low_pass.run(self.high_pass.run(x)) as f32;
            self.sum += y * y;
            self.in_hop += 1;
            if self.in_hop >= self.hop {
                mouth.say_level(self.sum / self.hop as f32);
                self.sum = 0.0;
                self.in_hop = 0;
            }
        }
        self.high_pass.flush();
        self.low_pass.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hitpad_dsp::link::{Feed, Memory, Place, SIZE, Stream, blank};

    fn memory() -> &'static Memory {
        let words = vec![0u64; SIZE / 8 + 8].leak();
        let start = words.as_mut_ptr().cast::<u8>();
        let start = start.wrapping_add(start.align_offset(64));
        // SAFETY: leaked, and long enough for the image at any alignment.
        unsafe {
            std::ptr::copy_nonoverlapping(blank().as_ptr(), start, SIZE);
            Memory::at(start, SIZE).unwrap()
        }
    }

    fn pair(rate: u32) -> (Mouth<'static>, Feed<'static>) {
        let memory = memory();
        let mouth = Mouth::open(memory, Stream { rate, block: 480, place: Place::Stream });
        (mouth, Feed::find(memory, |_| false).next().unwrap())
    }

    /// Runs one block that starts at an odd address.
    fn run<const N: usize>(
        sample: Sample,
        channels: usize,
        voice: [[u8; N]; 4],
        sound: [f32; 4],
    ) -> Vec<[u8; N]> {
        let format = Format { sample, channels, rate: 48_000 };
        let (mut mouth, mut feed) = pair(48_000);
        feed.push(&sound);
        let mut bytes = vec![0xa5];
        bytes.extend(voice.iter().flatten());
        let frames = voice.len() / channels;
        // SAFETY: four samples stand after the first byte.
        unsafe { add(format, bytes.as_mut_ptr().add(1), frames, &mut mouth) };
        assert_eq!(bytes[0], 0xa5);
        bytes[1..].chunks_exact(N).map(|sample| sample.try_into().unwrap()).collect()
    }

    #[test]
    fn adds_in_every_format() {
        let sound = [0.5, -0.25, 0.0, 0.0];
        let floats = [0.25f32, 0.25, 0.7, -0.7].map(f32::to_le_bytes);
        let sum = [0.75f32, 0.0, 0.7, -0.7].map(f32::to_le_bytes);
        assert_eq!(run(Sample::F32, 2, floats, sound), sum);
        let sum = [16_484i16, -8_292, 7, -7].map(i16::to_le_bytes);
        assert_eq!(run(Sample::I16, 2, [100i16, -100, 7, -7].map(i16::to_le_bytes), sound), sum);
        let sum = [(1 << 30) + 100, -(1 << 29) - 100, 7, -7].map(i32::to_le_bytes);
        assert_eq!(run(Sample::I32, 2, [100i32, -100, 7, -7].map(i32::to_le_bytes), sound), sum);
        let pack = |x: i32| [x as u8, (x >> 8) as u8, (x >> 16) as u8];
        let sum = [(1 << 22) + 100, -(1 << 21) - 100, 7, -7].map(pack);
        assert_eq!(run(Sample::I24, 2, [100, -100, 7, -7].map(pack), sound), sum);
    }

    #[test]
    fn one_channel_and_many_get_both_sides() {
        let sound = [0.5, 0.25, 0.5, -0.5];
        let quiet = [0.0f32; 4].map(f32::to_le_bytes);
        let sum = [0.375f32, 0.0, 0.0, 0.0].map(f32::to_le_bytes);
        assert_eq!(run(Sample::F32, 1, quiet, [0.5, 0.25, 0.0, 0.0])[..2], sum[..2]);
        assert_eq!(run(Sample::F32, 4, quiet, sound), [0.375f32; 4].map(f32::to_le_bytes));
    }

    #[test]
    fn the_sum_does_not_wrap_and_a_loud_voice_stays() {
        assert_eq!(30_000i16.plus(0.5), i16::MAX);
        assert_eq!((-30_000i16).plus(-0.5), i16::MIN);
        assert_eq!(i32::MAX.plus(1.0), i32::MAX);
        assert_eq!([0xff, 0xff, 0x7f].plus(1.0), [0xff, 0xff, 0x7f]);
        assert_eq!([0, 0, 0x80].plus(-1.0), [0, 0, 0x80]);
        assert_eq!(0.9f32.plus(0.5), 1.0);
        // Beyond full scale already: a float microphone may do that, and it is not ours to cut.
        assert_eq!(1.7f32.plus(0.5), 1.7);
        assert_eq!(1.7f32.plus(-0.5), 1.2);
        assert!(f32::NAN.plus(0.5).is_nan());
        assert_eq!(f32::INFINITY.plus(0.5), f32::INFINITY);
    }

    #[test]
    fn loudness_of_a_voice_is_heard_in_any_format() {
        let tone = |i: usize| (i as f32 * 1000.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.5;
        let mut said = Vec::new();
        for sample in [Sample::F32, Sample::I16, Sample::I24, Sample::I32] {
            let (mut mouth, mut feed) = pair(44_100);
            let mut bytes = Vec::new();
            for i in 0..22_050 {
                for x in [tone(i); 2] {
                    match sample {
                        Sample::F32 => bytes.extend(x.to_le_bytes()),
                        Sample::I16 => bytes.extend(0i16.plus(x).to_le_bytes()),
                        Sample::I24 => bytes.extend([0; 3].plus(x)),
                        Sample::I32 => bytes.extend(0i32.plus(x).to_le_bytes()),
                    }
                }
            }
            let format = Format { sample, channels: 2, rate: 44_100 };
            // SAFETY: the vector holds that many frames.
            unsafe { Ear::new(44_100).hear(format, bytes.as_ptr(), 22_050, &mut mouth) };
            let mut last = 0.0;
            feed.levels(|power| last = power);
            // A sine of 0.5 has the mean square 1/8.
            assert!((last - 0.125).abs() < 0.01, "{sample:?} {last}");
            said.push(last);
            // SAFETY: null is silence.
            unsafe { Ear::new(44_100).hear(format, std::ptr::null(), 4410, &mut mouth) };
            feed.levels(|power| last = power);
            assert_eq!(last, 0.0);
        }
    }
}

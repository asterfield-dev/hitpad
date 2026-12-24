// SPDX-License-Identifier: Apache-2.0
//! The field of dots: still on an empty screen, with rings running through it while files are
//! held over the window. Drawn as a white mask, the window gives it a colour.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// From the middle of one dot to the middle of the next, logical px.
const STEP: f32 = 12.0;
/// Radius of a dot: in a trough of a ring and at its crest, logical px.
const SMALL: f32 = 1.0;
const LARGE: f32 = 4.6;
/// From crest to crest, and how far a ring runs in a second, logical px.
const RING: f32 = 150.0;
const SPEED: f32 = 190.0;
/// How far the rings are felt.
const REACH: f32 = 620.0;
/// The first ring opens the field: the dots appear behind it. Logical px in a second.
const FRONT: f32 = 2600.0;
/// Sizes of a dot kept ready. More of them cannot be told apart.
const SIZES: usize = 40;

/// The dots of every size for one scale of the screen.
pub struct Dots {
    pub scale: f32,
    step: usize,
    stamps: Vec<Rgba8Pixel>,
}

impl Dots {
    pub fn new(scale: f32) -> Self {
        let step = (STEP * scale).round().max(4.0) as usize;
        let mut stamps = Vec::with_capacity((SIZES + 1) * step * step);
        let middle = step as f32 / 2.0;
        for size in 0..=SIZES {
            let radius = LARGE * scale * size as f32 / SIZES as f32;
            for y in 0..step {
                for x in 0..step {
                    let away = (x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle);
                    // The smallest are less than a pixel: they fade and do not turn into crosses.
                    let cover = (radius - away + 0.5).clamp(0.0, 1.0) * radius.min(1.0);
                    let a = (cover * 255.0).round() as u8;
                    stamps.push(Rgba8Pixel::new(a, a, a, a));
                }
            }
        }
        Self { scale, step, stamps }
    }

    /// `width` and `height` in physical px, `at` is the middle of the rings in logical ones,
    /// `time` in seconds since the field opened. `None`: a field that stands still.
    pub fn draw(&self, width: u32, height: u32, at: (f32, f32), time: Option<f32>) -> Image {
        self.paint(width, height, |x, y| radius((x - at.0).hypot(y - at.1), time))
    }

    /// Small dots everywhere, and the rings of the hits run through them.
    // The pictures of that window are drawn on Linux too, by the examples.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    pub fn struck(&self, width: u32, height: u32, hits: &[Hit]) -> Image {
        self.paint(width, height, |x, y| {
            SMALL + (LARGE - SMALL) * hits.iter().map(|hit| hit.crest(x, y)).sum::<f32>().min(1.0)
        })
    }

    /// `radius` of the dot whose middle is there, all in logical px.
    fn paint(&self, width: u32, height: u32, radius: impl Fn(f32, f32) -> f32) -> Image {
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let (w, h, step) = (width as usize, height as usize, self.step);
        if w == 0 || h == 0 {
            return Image::from_rgba8_premultiplied(buffer);
        }
        let pixels = buffer.make_mut_slice();
        // What does not divide evenly is left on both sides, so the field stands in the middle.
        let (left, top) = ((w % step) / 2, (h % step) / 2);
        let middle = |n: usize, from: usize| ((from + n * step) as f32 + step as f32 / 2.0) / self.scale;
        for row in 0..h / step {
            for column in 0..w / step {
                let radius = radius(middle(column, left), middle(row, top));
                let size = (radius / LARGE * SIZES as f32).round() as usize;
                let stamp = &self.stamps[size.min(SIZES) * step * step..];
                for y in 0..step {
                    let to = (top + row * step + y) * w + left + column * step;
                    pixels[to..to + step].copy_from_slice(&stamp[y * step..][..step]);
                }
            }
        }
        Image::from_rgba8_premultiplied(buffer)
    }
}

/// A hit on a tile of the window that installs, which Linux does not have: one ring that runs from
/// it and fades.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
#[derive(Clone)]
pub struct Hit {
    pub at: (f32, f32),
    /// In seconds.
    pub age: f32,
    /// How high the ring is, 0..=1.
    pub force: f32,
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
impl Hit {
    /// How far the ring runs in a second and how wide it is, logical px.
    const SPEED: f32 = 620.0;
    const WIDTH: f32 = 52.0;
    /// When nothing is left of it, seconds.
    pub const LIFE: f32 = 1.1;

    /// How high it is in this place now, 0..=1.
    pub fn crest(&self, x: f32, y: f32) -> f32 {
        let from = ((x - self.at.0).hypot(y - self.at.1) - self.age * Self::SPEED) / Self::WIDTH;
        (-from * from).exp() * self.force * (1.0 - self.age / Self::LIFE).max(0.0)
    }
}

fn radius(away: f32, time: Option<f32>) -> f32 {
    let near = (1.0 - away / REACH).max(0.0);
    let Some(time) = time else {
        return SMALL + (LARGE - SMALL) * 0.55 * near * near;
    };
    let open = ((time * FRONT - away) / 90.0).clamp(0.0, 1.0);
    let wave = (std::f32::consts::TAU * (away - time * SPEED) / RING).cos() * 0.5 + 0.5;
    // Squared, a crest is narrow and the troughs between the rings are wide.
    open * (SMALL + (LARGE - SMALL) * wave * wave * near)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weigh(image: &Image, x: usize, y: usize, side: usize) -> u32 {
        let buffer = image.to_rgba8_premultiplied().unwrap();
        let w = buffer.width() as usize;
        (y..y + side)
            .flat_map(|y| (x..x + side).map(move |x| (x, y)))
            .fold(0, |sum, (x, y)| sum + u32::from(buffer.as_slice()[y * w + x].a))
    }

    #[test]
    fn still_field_is_heavier_in_the_middle() {
        let image = Dots::new(1.0).draw(600, 600, (300.0, 300.0), None);
        assert!(weigh(&image, 252, 252, 96) > 2 * weigh(&image, 0, 0, 96));
        assert!(weigh(&image, 0, 0, 96) > 0);
    }

    #[test]
    fn opens_from_the_files() {
        let image = Dots::new(1.0).draw(900, 600, (100.0, 100.0), Some(0.1));
        assert!(weigh(&image, 60, 60, 96) > 0);
        assert_eq!(weigh(&image, 800, 500, 96), 0);
    }

    #[test]
    fn rings_run() {
        let dots = Dots::new(2.0);
        let at = |time| weigh(&dots.draw(1200, 1200, (300.0, 300.0), Some(time)), 720, 600, 24);
        assert!(at(5.0) != at(5.0 + RING / SPEED / 2.0));
        assert_eq!(at(5.0), at(5.0 + RING / SPEED));
    }

    #[test]
    fn a_hit_runs_away_and_fades() {
        let crest = |age, x| Hit { at: (100.0, 100.0), age, force: 1.0 }.crest(x, 100.0);
        assert!(crest(0.0, 100.0) > 0.99 && crest(0.0, 400.0) < 0.01);
        assert!(crest(0.5, 100.0) < 0.01 && crest(0.5, 100.0 + 0.5 * Hit::SPEED) > 0.4);
        assert_eq!(crest(Hit::LIFE, 100.0 + Hit::LIFE * Hit::SPEED), 0.0);
    }

    #[test]
    fn any_size_and_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for (w, h) in [(0, 0), (1, 1), (7, 900), (1333, 5)] {
                let image = Dots::new(scale).draw(w, h, (-50.0, 9e4), Some(0.3));
                assert_eq!((image.size().width, image.size().height), (w, h));
            }
        }
    }
}

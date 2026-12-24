//! The field of dots: still on an empty screen, with rings running through it while files are
//! held over the window. Drawn as a white mask, the window gives it a colour.

use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};

use crate::app::App;
use crate::{shell, ui, with};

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
    scale: f32,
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
                let away = (middle(column, left) - at.0).hypot(middle(row, top) - at.1);
                let size = (radius(away, time) / LARGE * SIZES as f32).round() as usize;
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

/// The rings while files are held over the window.
pub struct Rings {
    since: Instant,
    dots: Option<Dots>,
    at: Option<(f32, f32)>,
    /// Runs as long as it lives.
    _timer: Timer,
}

impl Rings {
    pub fn start() -> Self {
        let timer = Timer::default();
        timer.start(TimerMode::Repeated, Duration::from_millis(33), || with(|a| a.draw_rings()));
        Self { since: Instant::now(), dots: None, at: None, _timer: timer }
    }
}

impl App {
    pub fn draw_rings(&mut self) {
        let (Some(rings), Some(ui)) = (&mut self.rings, &self.ui) else { return };
        let still = self.lib.settings.reduce_motion;
        if still && rings.dots.is_some() {
            return;
        }
        let (size, scale) = (ui.window().size(), ui.window().scale_factor());
        // The system says nothing while the files move, so we ask it where the pointer is.
        let at = shell::pointer(ui.window())
            .or(rings.at)
            .unwrap_or((size.width as f32 / scale / 2.0, size.height as f32 / scale / 2.0));
        // The rings catch up with the files and do not jump after them.
        let at = match rings.at {
            Some(old) => (old.0 + (at.0 - old.0) * 0.3, old.1 + (at.1 - old.1) * 0.3),
            None => at,
        };
        rings.at = Some(at);
        if rings.dots.as_ref().is_none_or(|dots| dots.scale != scale) {
            rings.dots = Some(Dots::new(scale));
        }
        let Some(dots) = &rings.dots else { return };
        let time = (!still).then(|| rings.since.elapsed().as_secs_f32());
        ui.global::<ui::Dots>().set_rings(dots.draw(size.width, size.height, at, time));
    }

    pub fn forget_rings(&self) {
        if let (None, Some(ui)) = (&self.rings, &self.ui) {
            ui.global::<ui::Dots>().set_rings(Image::default());
        }
    }
}

/// The still field is drawn when the window says how much room it has.
pub fn bind(window: &ui::AppWindow) {
    let weak = window.as_weak();
    window.global::<ui::Dots>().on_placed(move |width, height| {
        let Some(ui) = weak.upgrade() else { return };
        let scale = ui.window().scale_factor();
        let px = |length: f32| (length * scale).round().max(0.0) as u32;
        let field = Dots::new(scale).draw(px(width), px(height), (width / 2.0, height / 2.0), None);
        ui.global::<ui::Dots>().set_still(field);
    });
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
    fn any_size_and_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for (w, h) in [(0, 0), (1, 1), (7, 900), (1333, 5)] {
                let image = Dots::new(scale).draw(w, h, (-50.0, 9e4), Some(0.3));
                assert_eq!((image.size().width, image.size().height), (w, h));
            }
        }
    }
}

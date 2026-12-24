// SPDX-License-Identifier: Apache-2.0
//! The dots of the main window: still on an empty screen, rings while files are over it.

use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image, Timer, TimerMode};

use crate::app::App;
use crate::dots::Dots;
use crate::{shell, ui, with};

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

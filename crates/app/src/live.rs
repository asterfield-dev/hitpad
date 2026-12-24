//! Всё, что двигается само: уровни, прогресс, время сообщений.
//!
//! Таймер один и работает, только пока окно видно и есть что обновлять. В трее
//! приложение не просыпается вовсе.

use std::time::Duration;

use kvak_engine::{Link, Snapshot};
use kvak_platform::system;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{App, link_to_ui};
use crate::{ui, with};

pub struct Live {
    timer: Timer,
    /// Окно на экране, а не свёрнуто и не перекрыто целиком.
    pub visible: bool,
    pub focused: bool,
    ticks: u32,
}

impl Default for Live {
    fn default() -> Self {
        Self { timer: Timer::default(), visible: true, focused: true, ticks: 0 }
    }
}

impl App {
    /// Появилось что показывать: таймер мог идти редко или стоять.
    pub fn wake_live(&self) {
        self.tell_pressed();
        if self.watched() {
            self.set_interval(Duration::from_millis(33));
        }
    }

    /// Есть окно, на которое смотрят.
    fn watched(&self) -> bool {
        self.mini.is_some() || self.ui.is_some() && self.live.visible
    }

    pub fn sleep_live(&self) {
        self.live.timer.stop();
    }

    fn set_interval(&self, interval: Duration) {
        if !self.live.timer.running() || self.live.timer.interval() != interval {
            self.live.timer.start(TimerMode::Repeated, interval, || with(|a| a.tick()));
        }
    }

    fn tick(&mut self) {
        if !self.watched() {
            return self.sleep_live();
        }
        self.live.ticks = self.live.ticks.wrapping_add(1);
        let snapshot = self.engine.snapshot();
        self.toasts.expire();
        self.pads.play(&self.lib, &snapshot.voices);
        self.show_mini_playing(&snapshot.voices);
        self.setup_tick(&snapshot);
        self.show_draft_playing(&snapshot.voices);
        self.show_levels(&snapshot);
        self.show_health(&snapshot);
        self.calibrate_tick(&snapshot);
        self.set_interval(self.next_interval(&snapshot));
    }

    /// 30 кадров в секунду, только когда на экране что-то движется.
    fn next_interval(&self, s: &Snapshot) -> Duration {
        let moving = s.voices.iter().any(|v| !v.paused) || self.prefs_live() || self.calibration.is_some();
        Duration::from_millis(match (moving, s.health.mic == Link::Ok, self.live.focused) {
            (true, ..) => 33,
            (_, true, true) => 50,
            (_, true, false) => 100,
            _ => 250,
        })
    }

    fn show_levels(&mut self, s: &Snapshot) {
        let mic = scale(s.mic_db);
        let main = self.ui.iter().map(|w| w.global::<ui::Live>());
        for live in main.chain(self.mini.iter().map(|m| m.window.global::<ui::Live>())) {
            live.set_mic(mic);
            live.set_threshold(scale(s.threshold_db));
            live.set_speaking(s.speaking && s.health.mic == Link::Ok);
            live.set_duck_db(s.duck_db);
        }
        for mixer in self.mixers() {
            mixer.set_playing(!s.voices.is_empty());
            mixer.set_mic_link(link_to_ui(&s.health.mic));
        }

        // Once a second: a number that changes more often only flickers.
        let Some(ui) = self.ui.as_ref().filter(|_| self.live.ticks % 30 == 1) else { return };
        let prefs = ui.global::<ui::Prefs>();
        if prefs.get_open() && prefs.get_page() == ui::SettingsPage::App {
            prefs.set_memory_mb(system::memory_bytes().unwrap_or(0) as f32 / 1e6);
        }
    }

    fn show_health(&mut self, s: &Snapshot) {
        let Some(ui) = &self.ui else { return };
        let mic = link_to_ui(&s.health.mic);
        let prefs = ui.global::<ui::Prefs>();
        prefs.set_mic_link(mic);
        prefs.set_output_link(link_to_ui(&s.health.monitor));
        self.show_banner(&s.health);
    }

    /// Для открытых настроек с индикаторами частота нужна полная.
    fn prefs_live(&self) -> bool {
        self.ui.as_ref().is_some_and(|ui| {
            let prefs = ui.global::<ui::Prefs>();
            ui.global::<ui::Setup>().get_open()
                || prefs.get_open()
                    && matches!(
                        prefs.get_page(),
                        ui::SettingsPage::Devices | ui::SettingsPage::Ducking | ui::SettingsPage::App
                    )
        })
    }
}

/// −60…0 дБ в 0..1: тише человек в разговоре не бывает.
fn scale(db: f32) -> f32 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_clamped() {
        assert_eq!((scale(-100.0), scale(-30.0), scale(6.0)), (0.0, 0.5, 1.0));
    }
}

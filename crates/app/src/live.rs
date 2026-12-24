//! Всё, что двигается само: уровни, прогресс, графики, время сообщений.
//!
//! Таймер один и работает, только пока окно видно и есть что обновлять. В трее
//! приложение не просыпается вовсе.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt::Write;
use std::time::Duration;

use kvak_engine::{Link, Snapshot};
use kvak_platform::system;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{App, link_to_ui};
use crate::{ui, with};

/// Сколько точек на графике даккинга: около 4 секунд.
const POINTS: usize = 120;

pub struct Live {
    timer: Timer,
    /// Окно на экране, а не свёрнуто и не перекрыто целиком.
    pub visible: bool,
    pub focused: bool,
    /// Размер волны в редакторе, логические пиксели.
    pub wave_size: Cell<(f32, f32)>,
    voice: VecDeque<f32>,
    duck: VecDeque<f32>,
    ticks: u32,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            timer: Timer::default(),
            visible: true,
            focused: true,
            wave_size: Cell::new((0.0, 0.0)),
            voice: VecDeque::with_capacity(POINTS),
            duck: VecDeque::with_capacity(POINTS),
            ticks: 0,
        }
    }
}

impl App {
    /// Появилось что показывать: таймер мог идти редко или стоять.
    pub fn wake_live(&self) {
        if self.ui.is_some() && self.live.visible {
            self.set_interval(Duration::from_millis(33));
        }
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
        if self.ui.is_none() || !self.live.visible {
            return self.sleep_live();
        }
        self.live.ticks = self.live.ticks.wrapping_add(1);
        let snapshot = self.engine.snapshot();
        self.toasts.expire();
        self.show_playing(&snapshot.voices);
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
        let Some(ui) = &self.ui else { return };
        let live = ui.global::<ui::Live>();
        let mic = scale(s.mic_db);
        live.set_mic(mic);
        live.set_threshold(scale(s.threshold_db));
        live.set_speaking(s.speaking && s.health.mic == Link::Ok);
        live.set_duck_db(s.duck_db);
        ui.global::<ui::Mixer>().set_playing(!s.voices.is_empty());

        let prefs = ui.global::<ui::Prefs>();
        if !prefs.get_open() {
            return;
        }
        match prefs.get_page() {
            ui::SettingsPage::Ducking => {
                push(&mut self.live.voice, mic);
                push(&mut self.live.duck, (-s.duck_db / 36.0).clamp(0.0, 1.0));
                live.set_voice_graph(graph(&self.live.voice, true).into());
                live.set_duck_graph(graph(&self.live.duck, false).into());
            }
            // Раз в секунду: чаще число только мельтешит.
            ui::SettingsPage::App if self.live.ticks % 30 == 1 => {
                prefs.set_memory_mb(system::memory_bytes().unwrap_or(0) as f32 / 1e6);
            }
            _ => {}
        }
    }

    fn show_health(&mut self, s: &Snapshot) {
        let Some(ui) = &self.ui else { return };
        let mic = link_to_ui(&s.health.mic);
        ui.global::<ui::Mixer>().set_mic_link(mic);
        let prefs = ui.global::<ui::Prefs>();
        prefs.set_mic_link(mic);
        prefs.set_output_link(link_to_ui(&s.health.monitor));
        self.show_banner(&s.health);
    }

    /// Для открытых настроек с индикаторами частота нужна полная.
    fn prefs_live(&self) -> bool {
        self.ui.as_ref().is_some_and(|ui| {
            let prefs = ui.global::<ui::Prefs>();
            prefs.get_open()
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

fn push(line: &mut VecDeque<f32>, value: f32) {
    if line.len() == POINTS {
        line.pop_front();
    }
    line.push_back(value);
}

/// Команды SVG path в поле 100×100. У голоса ноль внизу, у приглушения вверху.
fn graph(line: &VecDeque<f32>, filled: bool) -> String {
    let mut path = String::with_capacity(line.len() * 12);
    let x = |i: usize| 100.0 - (line.len() - 1 - i) as f32 * 100.0 / (POINTS - 1) as f32;
    for (i, &v) in line.iter().enumerate() {
        let y = if filled { 100.0 - v * 100.0 } else { v * 100.0 };
        let command = if i == 0 { 'M' } else { 'L' };
        let _ = write!(path, "{command}{:.1} {y:.1}", x(i));
    }
    if filled && line.len() > 1 {
        let _ = write!(path, "L100 100L{:.1} 100Z", x(0));
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_keeps_newest_on_the_right() {
        let mut line = VecDeque::new();
        for v in [0.0, 0.5, 1.0] {
            push(&mut line, v);
        }
        let path = graph(&line, true);
        assert!(path.contains("L100.0 0.0L100 100"), "{path}");
        assert!(path.ends_with('Z'));
        for _ in 0..POINTS * 2 {
            push(&mut line, 0.0);
        }
        assert_eq!(line.len(), POINTS);
        assert!(graph(&line, false).starts_with("M0.0 0.0"));
    }

    #[test]
    fn scale_is_clamped() {
        assert_eq!((scale(-100.0), scale(-30.0), scale(6.0)), (0.0, 0.5, 1.0));
    }
}

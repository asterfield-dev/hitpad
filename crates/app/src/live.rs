// SPDX-License-Identifier: Apache-2.0
//! All that moves by itself: levels, progress, the time of messages.
//!
//! There is one timer, and it runs only while the window is seen and has something to update. In the
//! tray the app does not wake at all.

use std::time::{Duration, Instant};

use hitpad_dsp::RATE;
use hitpad_engine::{Link, Playing, Snapshot};
use hitpad_library::model::SoundId;
use hitpad_platform::system;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::app::{App, link_to_ui};
use crate::{ui, with};

/// The place of a sound is known only to a block of the engine, so it may be this much further.
const SLACK: Duration = Duration::from_millis(50);

pub struct Live {
    timer: Timer,
    /// The window is on screen, not minimized and not covered whole.
    pub visible: bool,
    pub focused: bool,
    ticks: u32,
    /// What played at the last look, and when that was.
    seen: Vec<Playing>,
    seen_at: Instant,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            timer: Timer::default(),
            visible: true,
            focused: true,
            ticks: 0,
            seen: Vec::new(),
            seen_at: Instant::now(),
        }
    }
}

impl App {
    /// There is something new to show: the timer may run rarely or stand still.
    pub fn wake_live(&self) {
        self.tell_pressed();
        if self.watched() {
            self.set_interval(Duration::from_millis(33));
        }
    }

    /// There is a window somebody looks at.
    fn watched(&self) -> bool {
        self.mini.is_some() || self.ui.is_some() && self.live.visible
    }

    fn sleep_live(&self) {
        self.live.timer.stop();
    }

    /// A window has closed or is covered: what looked after it stops, unless the other window
    /// is still there.
    pub fn rest(&mut self) {
        if !self.watched() {
            self.sleep_live();
        }
        if self.ui.is_none() && self.mini.is_none() {
            self.look.stop_following();
        }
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
        let mut snapshot = self.engine.snapshot();
        self.show_ends(&mut snapshot.voices, Instant::now());
        self.toasts.expire();
        self.pads.play(&self.lib, &snapshot.voices);
        self.show_mini_playing(&snapshot.voices);
        self.setup_tick(&snapshot);
        self.watch_devices();
        self.show_draft_playing(&snapshot.voices);
        self.show_levels(&snapshot);
        self.show_health(&snapshot);
        self.calibrate_tick(&snapshot);
        self.set_interval(self.next_interval(&snapshot));
    }

    /// The window looks only from time to time, so the last piece of a sound is over before it is seen.
    /// A sound that has come to its end stays for one more look, at the very end. One that a person has
    /// stopped goes at once.
    fn show_ends(&mut self, voices: &mut Vec<Playing>, now: Instant) {
        let since = now - self.live.seen_at;
        self.live.seen_at = now;
        let gone = std::mem::replace(&mut self.live.seen, voices.clone());
        for last in gone {
            if !voices.iter().any(|v| v.id == last.id)
                && let Some(end) = self.end_of(last.id)
                && ran_out(&last, since, end)
            {
                voices.push(Playing { frame: end, ..last });
            }
        }
    }

    /// The frame where the sound ends by itself, if it does.
    fn end_of(&self, id: SoundId) -> Option<u64> {
        let sound = self.draft_played(id).or_else(|| self.lib.get(id))?;
        (!sound.looped).then_some(sound.end)
    }

    /// 30 frames a second, only while something moves on screen.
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

    /// Open settings with meters need the full rate.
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

/// It could have played to its end since the last look.
fn ran_out(last: &Playing, since: Duration, end: u64) -> bool {
    let further = (since + SLACK).as_secs_f64() * RATE as f64;
    !last.paused && last.frame + further as u64 >= end
}

/// −60…0 dB into 0..1: a person in a conversation is never quieter.
fn scale(db: f32) -> f32 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use hitpad_library::model::Sound;

    use super::*;
    use crate::editor::tests::{Home, app, tone};

    #[test]
    fn a_sound_is_seen_at_its_end() {
        let home = Home::new();
        let mut a = app(&home);
        let id = a.lib.add(tone(&home, "horn"), Sound { name: "horn".into(), ..Sound::default() }).unwrap();
        a.refresh_pads();
        let end = a.lib.get(id).unwrap().end;
        let near = end - RATE as u64 / 50;
        let mut now = Instant::now();
        // One look after another: what the engine says, and what the windows are told.
        let mut look = |a: &mut App, voices: &[(u64, bool)]| {
            now += Duration::from_millis(33);
            let voice = |&(frame, paused): &_| Playing { id, frame, paused, only_me: false };
            let mut voices: Vec<Playing> = voices.iter().map(voice).collect();
            a.show_ends(&mut voices, now);
            a.pads.play(&a.lib, &voices);
            voices.iter().map(|v| v.frame).collect::<Vec<_>>()
        };

        assert_eq!(look(&mut a, &[(near, false)]), [near]);
        assert_eq!(look(&mut a, &[]), [end], "it has played to its end");
        assert_eq!(a.pads.shown(id), (true, 1.0), "and the tile is full");
        assert_eq!(look(&mut a, &[]), [0; 0], "once");
        assert!(!a.pads.shown(id).0);

        look(&mut a, &[(0, false)]);
        assert_eq!(look(&mut a, &[]), [0; 0], "stopped by a person");
        look(&mut a, &[(near, true)]);
        assert_eq!(look(&mut a, &[]), [0; 0], "paused, and then stopped");
        look(&mut a, &[(near, false)]);
        assert_eq!(look(&mut a, &[(10, false)]), [10], "begun again");
        look(&mut a, &[(near, false)]);
        a.lib.update(Sound { looped: true, ..a.lib.get(id).unwrap().clone() });
        assert_eq!(look(&mut a, &[]), [0; 0], "a loop has no end");
    }

    #[test]
    fn scale_is_clamped() {
        assert_eq!((scale(-100.0), scale(-30.0), scale(6.0)), (0.0, 0.5, 1.0));
    }
}

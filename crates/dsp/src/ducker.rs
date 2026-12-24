// SPDX-License-Identifier: Apache-2.0
//! Auto ducking: while the person speaks, the sounds are quieter.
//!
//! The threshold adjusts by itself. It stays above the noise of the room and, when the
//! sounds play through speakers, above their echo in the microphone too: otherwise the
//! soundboard would duck itself.

use crate::biquad::{Biquad, Coeffs};
use crate::{FLOOR_DB, RATE, db_to_gain, power_to_db};

/// Whether someone speaks is decided every 5 ms.
const HOP: usize = RATE as usize / 200;
const HOP_SEC: f32 = HOP as f32 / RATE as f32;
/// The volume is recomputed every 16 frames, with a straight line between.
const STEP: usize = 16;
/// The envelope falls over 40 ms: syllables are not torn apart.
const FALL: f32 = 0.12;
/// The echo may lag behind the sound by this many steps: 200 ms.
const ECHO_LAG: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckParams {
    pub enabled: bool,
    /// How much to duck, dB (a positive number).
    pub depth_db: f32,
    /// 0.0 is loud speech only, 1.0 is even a whisper.
    pub sensitivity: f32,
    /// The time it takes to duck the sound.
    pub attack_ms: f32,
    /// How long to wait after the last word.
    pub hold_ms: f32,
    /// The time it takes to bring the sound back.
    pub release_ms: f32,
}

impl Default for DuckParams {
    fn default() -> Self {
        Self {
            enabled: true,
            depth_db: 12.0,
            sensitivity: 0.5,
            attack_ms: 80.0,
            hold_ms: 350.0,
            release_ms: 500.0,
        }
    }
}

/// The band of a voice. The loop works on a copy: its state then lives in registers,
/// which is noticeably faster.
#[derive(Clone, Copy)]
struct Band {
    high_pass: Biquad,
    low_pass: Biquad,
}

impl Band {
    fn new() -> Self {
        let rate = RATE as f64;
        Self {
            high_pass: Biquad::new(Coeffs::high_pass(120.0, 0.707, rate)),
            low_pass: Biquad::new(Coeffs::low_pass(3400.0, 0.707, rate)),
        }
    }

    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        self.low_pass.run(self.high_pass.run(x as f64)) as f32
    }

    fn flush(&mut self) {
        self.high_pass.flush();
        self.low_pass.flush();
    }
}

/// The noise of the room before it is known.
const NOISE: Lowest = Lowest::new(-60.0, 0.2, 400);
/// How much louder the echo is than the sound. It falls slowly: in the dips of single
/// notes the room and the speakers swallow extra decibels.
const COUPLING: Lowest = Lowest::new(-30.0, 0.02, 200);

/// The level the input has not gone below. It goes down at once, and up only to the
/// minimum of one or two stretches of `span`: speech always has pauses within that time,
/// so it does not rise after a voice.
struct Lowest {
    db: f32,
    /// The share of the way down covered per step.
    pace: f32,
    /// A stretch in steps of 5 ms.
    span: u32,
    hops: u32,
    /// The minimums of this stretch and the previous one.
    seen: [f32; 2],
}

impl Lowest {
    const fn new(db: f32, pace: f32, span: u32) -> Self {
        Self { db, pace, span, hops: 0, seen: [f32::INFINITY; 2] }
    }

    fn fall(&mut self, x: f32) {
        if x < self.db {
            self.db += (x - self.db) * self.pace;
        }
    }

    fn follow(&mut self, x: f32) {
        self.fall(x);
        self.seen[0] = self.seen[0].min(x);
        self.hops += 1;
        if self.hops == self.span {
            self.db = self.db.max(self.seen[0].min(self.seen[1]));
            self.seen = [f32::INFINITY, self.seen[0]];
            self.hops = 0;
        }
    }
}

pub struct Ducker {
    p: DuckParams,
    mic_band: Band,
    /// The reference is heard in the same band: the microphone does not hear bass from speakers.
    played_band: Band,
    acc: f32,
    in_hop: usize,
    warmup: u32,
    env: f32,
    level_db: f32,
    noise: Lowest,
    threshold_db: f32,
    /// The envelope of what is playing, and its latest values in dB.
    played: f32,
    played_db: [f32; ECHO_LAG],
    played_at: usize,
    coupling: Lowest,
    /// The last 8 decisions, one bit each.
    recent: u8,
    speaking: bool,
    hold_left: f32,
    gain_db: f32,
    gain: f32,
    gain_step: f32,
    in_step: usize,
}

impl Ducker {
    pub fn new(p: DuckParams) -> Self {
        Self {
            p,
            mic_band: Band::new(),
            played_band: Band::new(),
            acc: 0.0,
            in_hop: 0,
            warmup: 0,
            env: 0.0,
            level_db: FLOOR_DB,
            noise: NOISE,
            threshold_db: -50.0,
            played: 0.0,
            played_db: [FLOOR_DB; ECHO_LAG],
            played_at: 0,
            coupling: COUPLING,
            recent: 0,
            speaking: false,
            hold_left: 0.0,
            gain_db: 0.0,
            gain: 1.0,
            gain_step: 0.0,
            in_step: 0,
        }
    }

    pub fn set_params(&mut self, p: DuckParams) {
        self.p = p;
    }

    /// Another microphone: get to know it anew. The volume of the sounds does not jump.
    pub fn new_mic(&mut self) {
        let Self { p, gain_db, gain, gain_step, in_step, .. } = *self;
        *self = Self { gain_db, gain, gain_step, in_step, ..Self::new(p) };
    }

    /// What is playing now in the headphones or speakers, mono. Needed so that the echo
    /// is not taken for a voice.
    pub fn set_reference(&mut self, sounds: &[f32]) {
        // Nothing is computed in silence: hitpad is almost always in it.
        if sounds.iter().all(|&x| x == 0.0) {
            return;
        }
        let mut band = self.played_band;
        let mut power = 0.0;
        for &x in sounds {
            let y = band.run(x);
            power += y * y;
        }
        band.flush();
        self.played_band = band;
        self.played = self.played.max(power / sounds.len() as f32);
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// The level of the voice, dB.
    pub fn level_db(&self) -> f32 {
        self.level_db
    }

    /// The current threshold, dB.
    pub fn threshold_db(&self) -> f32 {
        self.threshold_db
    }

    /// The current gain of ducking, dB (0 or less).
    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// Listens to the mono signal of the microphone and writes the gain of the sounds per frame.
    pub fn process(&mut self, mic: &[f32], gains: &mut [f32]) {
        debug_assert_eq!(mic.len(), gains.len());
        let mut band = self.mic_band;
        for (&x, g) in mic.iter().zip(gains) {
            let y = band.run(if x.is_finite() { x } else { 0.0 });
            self.acc += y * y;
            self.in_hop += 1;
            if self.in_hop == HOP {
                self.detect(self.acc / HOP as f32);
                self.acc = 0.0;
                self.in_hop = 0;
            }
            *g = self.next_gain();
        }
        band.flush();
        self.mic_band = band;
    }

    /// There is no microphone: the sounds go back to full volume.
    pub fn idle(&mut self, gains: &mut [f32]) {
        self.speaking = false;
        self.recent = 0;
        self.level_db = FLOOR_DB;
        self.coast(gains);
    }

    /// Volume of the sounds without new samples of the voice: its loudness comes to
    /// [`Ducker::hear`].
    pub fn coast(&mut self, gains: &mut [f32]) {
        for g in gains {
            *g = self.next_gain();
        }
    }

    /// The mean square of the voice in the next 5 ms, measured by somebody else in the same
    /// band.
    pub fn hear(&mut self, power: f32) {
        self.detect(power);
    }

    fn detect(&mut self, power: f32) {
        let k = if power > self.env { 0.6 } else { FALL };
        self.env += (power - self.env) * k;
        self.level_db = power_to_db(self.env);
        let now_db = power_to_db(power);
        let muted = now_db <= FLOOR_DB;
        let echo = self.echo_threshold(muted);
        self.learn_noise(muted, echo.is_some());

        let s = self.p.sensitivity.clamp(0.0, 1.0);
        let margin = 18.0 - 12.0 * s;
        let quietest = -40.0 - 20.0 * s;
        let room = (self.noise.db + margin).max(quietest);
        let echo = echo.unwrap_or(FLOOR_DB);
        self.threshold_db = room.max(echo);

        // The start of speech is found by the instant energy: the envelope stretches the
        // click of a key to the length of a syllable. The end is found by the envelope.
        let over = self.warmup >= 60
            && if self.speaking {
                // The echo varies more than noise and would reach a threshold lowered by 4 dB
                // on its own.
                self.level_db > (room - 4.0).max(echo - 2.0)
            } else {
                now_db > self.threshold_db
            };
        self.recent = (self.recent << 1) | over as u8;
        // The click of a key is shorter than 30 ms and does not count as speech.
        if self.recent.count_ones() >= 6 || (self.speaking && over) {
            self.speaking = true;
            self.hold_left = self.p.hold_ms;
        } else if self.speaking {
            self.hold_left -= HOP_SEC * 1000.0;
            self.speaking = self.hold_left > 0.0;
        }
    }

    fn learn_noise(&mut self, muted: bool, sounds: bool) {
        if muted {
            // Exact zeros: the microphone is muted by a button or gated by noise suppression.
            // The noise that comes after is unknown, one stretch will tell.
            self.noise = Lowest { db: -80.0, ..NOISE };
        } else if self.warmup < 60 {
            // The first 300 ms only get to know the room.
            self.warmup += 1;
            let k = if self.warmup == 1 { 1.0 } else { 0.1 };
            self.noise.db += (self.level_db - self.noise.db) * k;
        } else if sounds {
            // It must not go up: the minimum may turn out to be the echo.
            self.noise.fall(self.level_db);
        } else {
            self.noise.follow(self.level_db);
        }
        self.noise.db = self.noise.db.clamp(-80.0, -30.0);
    }

    /// How loud the echo of the sounds in the microphone can be. `None`: no sounds
    /// are heard.
    ///
    /// How far the echo lags is unknown, so all delays up to [`ECHO_LAG`] are looked at
    /// at once: the echo is expected from the loudest place, and the volume of the
    /// microphone is compared with the quietest one, below which the echo could not be.
    fn echo_threshold(&mut self, muted: bool) -> Option<f32> {
        self.played_db[self.played_at] = power_to_db(self.played);
        self.played_at = (self.played_at + 1) % ECHO_LAG;
        self.played *= 1.0 - FALL;
        let (quiet, loud) =
            self.played_db.iter().fold((f32::INFINITY, FLOOR_DB), |(q, l), &x| (q.min(x), l.max(x)));
        if loud < -45.0 {
            return None;
        }
        if !muted {
            self.coupling.follow(self.level_db - quiet);
            self.coupling.db = self.coupling.db.clamp(-60.0, 20.0);
        }
        Some(loud + self.coupling.db + 6.0)
    }

    #[inline]
    fn next_gain(&mut self) -> f32 {
        if self.in_step == 0 {
            let ducked = self.p.enabled && self.speaking;
            let target = if ducked { -self.p.depth_db.max(0.0) } else { 0.0 };
            let ms = if ducked { self.p.attack_ms } else { self.p.release_ms };
            // 95% of the way is covered in the given time.
            let k = 1.0 - (-3.0 * STEP as f32 / (ms.max(1.0) * 0.001 * RATE as f32)).exp();
            self.gain_db += (target - self.gain_db) * k;
            if (self.gain_db - target).abs() < 0.01 {
                self.gain_db = target;
            }
            let to = if self.gain_db == 0.0 { 1.0 } else { db_to_gain(self.gain_db) };
            self.gain_step = (to - self.gain) / STEP as f32;
        }
        self.in_step = (self.in_step + 1) % STEP;
        self.gain += self.gain_step;
        self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SILENT: f32 = -200.0;
    const SPEAKERS: Option<(usize, f32)> = Some((30, -18.0));

    /// A room: a voice, noise, a sound of the soundboard and its echo in the microphone.
    struct Rig {
        d: Ducker,
        seed: u32,
        t: usize,
        last_gain: f32,
        max_step: f32,
        noise_db: f32,
        /// The voice comes in syllables of 250 ms and is not drawn out.
        syllables: bool,
        /// How many ms the sound of the soundboard plays and how many it is silent.
        rhythm: (usize, usize),
        /// How many ms the echo lags and how many dB quieter it is. `None`: headphones.
        echo: Option<(usize, f32)>,
        played: Vec<f32>,
    }

    /// Harmonics of `freq`, as in a voice.
    fn tone(t: usize, freq: f32) -> f32 {
        let ph = (t % RATE as usize) as f32 * freq * std::f32::consts::TAU / RATE as f32;
        ph.sin() + (ph * 3.0).sin() * 0.7 + (ph * 7.0).sin() * 0.4
    }

    impl Rig {
        fn new(p: DuckParams) -> Self {
            Self {
                d: Ducker::new(p),
                seed: 1,
                t: 0,
                last_gain: 1.0,
                max_step: 0.0,
                noise_db: -60.0,
                syllables: false,
                rhythm: (1, 0),
                echo: None,
                played: Vec::new(),
            }
        }

        /// Returns the share of the time the detector heard speech.
        fn run(&mut self, ms: usize, voice_db: f32, sound_db: f32) -> f32 {
            self.run_sound(ms, voice_db, |t| tone(t, 220.0) * db_to_gain(sound_db))
        }

        fn run_sound(&mut self, ms: usize, voice_db: f32, sound: impl Fn(usize) -> f32) -> f32 {
            let (voice, noise) = (db_to_gain(voice_db), db_to_gain(self.noise_db));
            let mut heard = 0;
            for _ in 0..ms {
                let (mut mic, mut sounds) = ([0.0; 48], [0.0; 48]);
                for (m, s) in mic.iter_mut().zip(&mut sounds) {
                    let on = self.t / 48 % (self.rhythm.0 + self.rhythm.1) < self.rhythm.0;
                    *s = if on { sound(self.t) } else { 0.0 };
                    self.played.push(*s);
                    let echo = self.echo.map_or(0.0, |(lag, db)| {
                        let at = self.played.len().checked_sub(lag * 48 + 1);
                        at.map_or(0.0, |at| self.played[at] * db_to_gain(db))
                    });
                    self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let white = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                    let slow = (self.t % 12_000) as f32 * std::f32::consts::TAU / 12_000.0;
                    let shape = if self.syllables { (1.0 - slow.cos()) * 0.816 } else { 1.0 };
                    *m = voice * shape * tone(self.t, 150.0) + noise * white + echo;
                    self.t += 1;
                }
                let mut g = [0.0; 48];
                self.d.process(&mic, &mut g);
                self.d.set_reference(&sounds);
                for x in g {
                    self.max_step = self.max_step.max((x - self.last_gain).abs());
                    self.last_gain = x;
                }
                heard += self.d.speaking() as usize;
            }
            heard as f32 / ms as f32
        }
    }

    #[test]
    fn ducks_on_voice_and_returns() {
        let mut r = Rig::new(DuckParams::default());
        r.noise_db = -55.0;
        r.run(1000, SILENT, SILENT);
        assert_eq!(r.last_gain, 1.0);
        r.run(250, -24.0, SILENT);
        assert!(r.d.speaking());
        assert!((r.d.gain_db() + 12.0).abs() < 0.7, "{}", r.d.gain_db());
        // A pause between words is shorter than the hold: the volume does not jump.
        r.run(200, SILENT, SILENT);
        assert!(r.d.gain_db() < -11.0);
        r.run(1500, SILENT, SILENT);
        assert!(r.d.gain_db() > -0.2, "{}", r.d.gain_db());
        assert!(r.max_step < 0.002, "step {}", r.max_step);
    }

    #[test]
    fn ignores_room_noise_and_clicks() {
        let mut r = Rig::new(DuckParams::default());
        r.noise_db = -42.0;
        r.run(3000, SILENT, SILENT);
        assert_eq!(r.last_gain, 1.0, "the noise of the room was taken for a voice");
        for _ in 0..10 {
            r.run(10, -15.0, SILENT);
            r.run(190, SILENT, SILENT);
        }
        assert!(r.d.gain_db() > -0.01, "clicks were taken for a voice");
    }

    #[test]
    fn does_not_duck_itself_through_speakers() {
        for rhythm in [(1, 0), (200, 100), (300, 200), (500, 500), (150, 60), (60, 240)] {
            for (lag, coupling) in [(0, -18.0), (30, -18.0), (100, -18.0), (100, -12.0)] {
                let mut r = Rig::new(DuckParams::default());
                (r.rhythm, r.echo) = (rhythm, Some((lag, coupling)));
                let what = format!("sound {rhythm:?} ms, echo {lag} ms, {coupling} dB");
                r.run(1000, SILENT, SILENT);
                r.run(7000, SILENT, -20.0);
                assert_eq!(r.run(10_000, SILENT, -20.0), 0.0, "echo was taken for a voice: {what}");
                // The person speaks over the echo, on average this much louder.
                r.syllables = true;
                for over in [20.0, 10.0, 8.0, 6.0] {
                    r.run(300, coupling - 20.0 + over, -20.0);
                    assert!(r.d.gain_db() < -11.0, "a voice {over} dB louder was missed: {what}");
                    r.run(3000, SILENT, -20.0);
                    assert!(r.d.gain_db() > -0.1, "ducking got stuck: {what}");
                }
            }
        }
    }

    /// Steady tones like the ones above are too easy. Here it is speech from small speakers:
    /// syllables of random pitch and volume, a room with reflections. No detector gets this
    /// without any mistake.
    #[test]
    fn speech_through_speakers_in_a_real_room() {
        let (mut lies, mut heard) = (0.0, 0.0);
        for seed in 1..=6u32 {
            let mut noise = seed * 77;
            let mut random = move || {
                noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
                (noise >> 8) as f32 / (1 << 24) as f32
            };
            let room: Vec<(usize, f32)> = (0..30)
                .map(|_| (random(), random() * 1.2 - 0.6))
                .map(|(t, gain)| (1440 + (t * 5760.0) as usize, gain * (-t * 3.0).exp()))
                .collect();
            let mut speaker = Biquad::new(Coeffs::high_pass(300.0, 0.8, RATE as f64));
            let mut d = Ducker::new(DuckParams::default());
            let mut played = vec![0.0; 8192];
            let (mut left, mut loud, mut level, mut freq) = (0, 0.0, 0.0, 0.0);
            let mut power = 0.0;
            for ms in 0..16_000 {
                let (mut mic, mut sounds, mut gains) = ([0.0; 48], [0.0; 48], [0.0; 48]);
                for i in 0..48 {
                    if left == 0 {
                        left = 3000 + (random() * 12_000.0) as usize;
                        loud = if loud > 0.0 && random() < 0.35 {
                            0.0
                        } else {
                            db_to_gain(-16.0 - random() * 10.0)
                        };
                        freq = (120.0 + random() * 480.0).round();
                    }
                    left -= 1;
                    level += (loud - level) * 0.002;
                    let t = ms * 48 + i;
                    sounds[i] = if ms < 1000 { 0.0 } else { tone(t, freq) * level };
                    played[t % 8192] = speaker.run(sounds[i] as f64) as f32;
                    let echo: f32 =
                        room.iter().map(|&(lag, gain)| played[(t + 8192 - lag) % 8192] * gain).sum();
                    // For the last 3 s the person speaks too, 10 dB louder than the echo.
                    let voice = if ms < 13_000 {
                        power += echo * echo / (13_000.0 * 48.0);
                        0.0
                    } else {
                        let slow = (t % 12_000) as f32 * std::f32::consts::TAU / 12_000.0;
                        (1.0 - slow.cos()) * 0.816 * tone(t, 150.0) * 1.1 * power.sqrt() * db_to_gain(10.0)
                    };
                    mic[i] = (echo + voice) * 0.18 + (random() - 0.5) * 0.002;
                }
                d.process(&mic, &mut gains);
                d.set_reference(&sounds);
                if d.speaking() {
                    match ms {
                        ..4000 => {}
                        4000..13_000 => lies += 1.0 / (6.0 * 9000.0),
                        _ => heard += 1.0 / (6.0 * 3000.0),
                    }
                }
            }
        }
        assert!(lies < 0.25 && heard > 0.8, "false speech {lies:.2}, real speech heard {heard:.2}");
    }

    #[test]
    fn bass_does_not_hide_the_echo_that_follows() {
        let mut r = Rig::new(DuckParams::default());
        r.echo = SPEAKERS;
        // Half a second of bass that the microphone does not hear and half a second of mids.
        let song =
            |t: usize| if (t / 24_000).is_multiple_of(2) { tone(t, 5.0) } else { tone(t, 220.0) } * 0.1;
        r.run(1000, SILENT, SILENT);
        r.run_sound(7000, SILENT, song);
        assert_eq!(r.run_sound(10_000, SILENT, song), 0.0);
    }

    #[test]
    fn long_talk_over_sounds_keeps_ducking() {
        for echo in [None, SPEAKERS] {
            for rhythm in [(1, 0), (300, 200)] {
                let mut r = Rig::new(DuckParams::default());
                (r.rhythm, r.echo) = (rhythm, echo);
                r.run(1000, SILENT, SILENT);
                r.run(4000, SILENT, -20.0);
                r.run(200, -28.0, -20.0);
                for second in 0..60 {
                    // Words of 230 ms with 100 between them.
                    let heard = (0..3).map(|_| r.run(230, -28.0, -20.0).min(r.run(100, SILENT, -20.0)));
                    let least = heard.fold(1.0, f32::min);
                    assert_eq!(least, 1.0, "echo {echo:?}, sound {rhythm:?}, second {second}");
                }
            }
        }
    }

    #[test]
    fn headphones_do_not_raise_threshold() {
        let mut r = Rig::new(DuckParams::default());
        r.run(1000, SILENT, SILENT);
        r.run(1000, SILENT, -15.0);
        r.run(300, -30.0, -15.0);
        assert!(r.d.gain_db() < -10.0, "{}", r.d.gain_db());
    }

    #[test]
    fn noise_after_mute_button_is_not_speech_for_long() {
        let mut r = Rig::new(DuckParams::default());
        r.noise_db = -35.0;
        r.run(3000, SILENT, SILENT);
        for sound_db in [SILENT, -20.0] {
            r.noise_db = SILENT;
            // Exact zeros: the detector can no longer hear white noise at −200 dB in f32.
            r.run(10_000, SILENT, sound_db);
            r.noise_db = -35.0;
            r.run(2500, SILENT, sound_db);
            assert_eq!(r.run(20_000, SILENT, sound_db), 0.0, "noise was taken for a voice");
        }
    }

    #[test]
    fn new_noise_is_not_speech_for_long() {
        let mut r = Rig::new(DuckParams::default());
        r.noise_db = -55.0;
        r.run(5000, SILENT, SILENT);
        // The microphone was turned up by 18 dB.
        r.noise_db = -37.0;
        r.run(6500, SILENT, SILENT);
        assert_eq!(r.run(20_000, SILENT, SILENT), 0.0);
        // Long speech does not turn into noise.
        for _ in 0..60 {
            r.run(230, -20.0, SILENT);
            assert_eq!(r.run(100, SILENT, SILENT), 1.0);
        }
    }

    #[test]
    fn hard_noise_gate_does_not_hide_voice() {
        let mut r = Rig::new(DuckParams::default());
        // Exact zeros between phrases, the noise of the room is never seen.
        r.noise_db = SILENT;
        for phrase in 0..10 {
            let mut heard = 0.0;
            for _ in 0..5 {
                heard = r.run(200, -26.0, SILENT);
                r.run(80, -46.0, SILENT);
            }
            assert!(phrase == 0 || heard > 0.9, "phrase {phrase}: {heard}");
            r.run(1000, SILENT, SILENT);
        }
    }

    #[test]
    fn new_mic_forgets_the_old_room_but_not_the_gain() {
        let mut r = Rig::new(DuckParams::default());
        r.noise_db = -70.0;
        r.run(1000, SILENT, SILENT);
        r.run(300, -24.0, SILENT);
        assert!(r.d.gain_db() < -11.0);
        r.d.new_mic();
        r.noise_db = -38.0;
        r.run(3000, SILENT, SILENT);
        assert!(r.d.gain_db() > -0.1, "the noise of the new microphone was taken for a voice");
        assert!(r.max_step < 0.002, "step {}", r.max_step);
    }

    #[test]
    fn disabled_and_idle_stay_at_unity() {
        let mut r = Rig::new(DuckParams { enabled: false, ..Default::default() });
        r.run(1000, -20.0, SILENT);
        assert_eq!(r.last_gain, 1.0);
        let mut g = [0.0; 4800];
        r.d.idle(&mut g);
        assert_eq!(g[4799], 1.0);
    }
}

//! Авто-даккинг: пока человек говорит, звуки тише.
//!
//! Порог подстраивается сам. Он держится над шумом комнаты, а если звуки
//! играют через колонки, то и над их эхом в микрофоне: иначе саундпад
//! приглушал бы сам себя.

use crate::biquad::{Biquad, Coeffs};
use crate::{FLOOR_DB, RATE, db_to_gain, power_to_db};

/// Решение «говорит или нет» принимается раз в 5 мс.
const HOP: usize = RATE as usize / 200;
const HOP_SEC: f32 = HOP as f32 / RATE as f32;
/// Громкость пересчитывается раз в 16 кадров, между ними прямая.
const STEP: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckParams {
    pub enabled: bool,
    /// На сколько приглушать, дБ (положительное число).
    pub depth_db: f32,
    /// 0.0 только громкая речь, 1.0 даже шёпот.
    pub sensitivity: f32,
    /// За сколько звук приглушается.
    pub attack_ms: f32,
    /// Сколько ждать после последнего слова.
    pub hold_ms: f32,
    /// За сколько звук возвращается.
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

pub struct Ducker {
    p: DuckParams,
    high_pass: Biquad,
    low_pass: Biquad,
    acc: f32,
    in_hop: usize,
    warmup: u32,
    env: f32,
    level_db: f32,
    floor_db: f32,
    threshold_db: f32,
    reference_db: f32,
    coupling_db: f32,
    /// Последние 8 решений, по биту на каждое.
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
        let rate = RATE as f64;
        Self {
            p,
            high_pass: Biquad::new(Coeffs::high_pass(120.0, 0.707, rate)),
            low_pass: Biquad::new(Coeffs::low_pass(3400.0, 0.707, rate)),
            acc: 0.0,
            in_hop: 0,
            warmup: 0,
            env: 0.0,
            level_db: FLOOR_DB,
            floor_db: -60.0,
            threshold_db: -50.0,
            reference_db: FLOOR_DB,
            coupling_db: -30.0,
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

    /// Средний квадрат того, что играло в наушниках или колонках в прошлом
    /// блоке. Нужен, чтобы не принять эхо за голос.
    pub fn set_reference(&mut self, power: f32) {
        self.reference_db = power_to_db(power).max(self.reference_db);
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// Уровень голоса, дБ.
    pub fn level_db(&self) -> f32 {
        self.level_db
    }

    /// Текущий порог, дБ.
    pub fn threshold_db(&self) -> f32 {
        self.threshold_db
    }

    /// Текущее приглушение, дБ (0 или меньше).
    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// Слушает моно-сигнал микрофона и пишет громкость звуков по кадрам.
    pub fn process(&mut self, mic: &[f32], gains: &mut [f32]) {
        debug_assert_eq!(mic.len(), gains.len());
        for (&x, g) in mic.iter().zip(gains) {
            let x = if x.is_finite() { x as f64 } else { 0.0 };
            let y = self.low_pass.run(self.high_pass.run(x)) as f32;
            self.acc += y * y;
            self.in_hop += 1;
            if self.in_hop == HOP {
                self.detect(self.acc / HOP as f32);
                self.acc = 0.0;
                self.in_hop = 0;
            }
            *g = self.next_gain();
        }
        self.high_pass.flush();
        self.low_pass.flush();
    }

    /// Микрофона нет: звуки возвращаются к полной громкости.
    pub fn idle(&mut self, gains: &mut [f32]) {
        self.speaking = false;
        self.recent = 0;
        self.level_db = FLOOR_DB;
        for g in gains {
            *g = self.next_gain();
        }
    }

    fn detect(&mut self, power: f32) {
        // Вверх почти сразу, вниз за 40 мс: слоги не рвутся на куски.
        let k = if power > self.env { 0.6 } else { 0.12 };
        self.env += (power - self.env) * k;
        self.level_db = power_to_db(self.env);

        // Первые 300 мс только знакомимся с шумом комнаты.
        if self.warmup < 60 {
            self.warmup += 1;
            self.floor_db = if self.warmup == 1 {
                self.level_db
            } else {
                self.floor_db + (self.level_db - self.floor_db) * 0.1
            };
        } else if self.level_db < self.floor_db {
            self.floor_db += (self.level_db - self.floor_db) * 0.2;
        } else {
            let rise = if self.speaking { 0.5 } else { 3.0 };
            self.floor_db += rise * HOP_SEC;
        }
        self.floor_db = self.floor_db.clamp(-80.0, -30.0);

        let s = self.p.sensitivity.clamp(0.0, 1.0);
        let margin = 18.0 - 12.0 * s;
        let quietest = -40.0 - 20.0 * s;
        self.threshold_db = (self.floor_db + margin).max(quietest).max(self.echo_threshold());

        // Начало речи ищем по мгновенной энергии: огибающая растягивает
        // щелчок клавиши до длины слога. Конец ищем по огибающей.
        let over = self.warmup >= 60
            && if self.speaking {
                self.level_db > self.threshold_db - 4.0
            } else {
                power_to_db(power) > self.threshold_db
            };
        self.recent = (self.recent << 1) | over as u8;
        // Щелчок клавиши короче 30 мс и не считается речью.
        if self.recent.count_ones() >= 6 || (self.speaking && over) {
            self.speaking = true;
            self.hold_left = self.p.hold_ms;
        } else if self.speaking {
            self.hold_left -= HOP_SEC * 1000.0;
            self.speaking = self.hold_left > 0.0;
        }
    }

    /// Насколько громким может быть эхо звуков в микрофоне. Связь берётся по
    /// самым тихим моментам: в паузах речи в микрофоне остаётся только эхо.
    fn echo_threshold(&mut self) -> f32 {
        let reference = self.reference_db;
        self.reference_db = (reference - 60.0 * HOP_SEC).max(FLOOR_DB);
        if reference < -45.0 {
            return FLOOR_DB;
        }
        let ratio = self.level_db - reference;
        if ratio < self.coupling_db {
            self.coupling_db += (ratio - self.coupling_db) * 0.15;
        } else {
            self.coupling_db += 6.0 * HOP_SEC;
        }
        self.coupling_db = self.coupling_db.clamp(-60.0, 0.0);
        reference + self.coupling_db + 6.0
    }

    #[inline]
    fn next_gain(&mut self) -> f32 {
        if self.in_step == 0 {
            let ducked = self.p.enabled && self.speaking;
            let target = if ducked { -self.p.depth_db.max(0.0) } else { 0.0 };
            let ms = if ducked { self.p.attack_ms } else { self.p.release_ms };
            // За заданное время проходится 95% пути.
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

    struct Rig {
        d: Ducker,
        seed: u32,
        t: usize,
        last_gain: f32,
        max_step: f32,
    }

    impl Rig {
        fn new(p: DuckParams) -> Self {
            Self { d: Ducker::new(p), seed: 1, t: 0, last_gain: 1.0, max_step: 0.0 }
        }

        /// `voice_db`: громкость «голоса» (гармоники 150 Гц), `noise_db`: шум.
        fn run(&mut self, ms: usize, voice_db: f32, noise_db: f32, reference: f32) {
            let (v, n) = (db_to_gain(voice_db), db_to_gain(noise_db));
            for _ in 0..ms * RATE as usize / 1000 / 48 {
                let mut mic = [0.0; 48];
                for m in &mut mic {
                    self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let white = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
                    let ph = self.t as f32 * 150.0 * std::f32::consts::TAU / RATE as f32;
                    *m = v * (ph.sin() + (ph * 3.0).sin() * 0.7 + (ph * 7.0).sin() * 0.4) + n * white;
                    self.t += 1;
                }
                let mut g = [0.0; 48];
                self.d.set_reference(reference);
                self.d.process(&mic, &mut g);
                for x in g {
                    self.max_step = self.max_step.max((x - self.last_gain).abs());
                    self.last_gain = x;
                }
            }
        }
    }

    #[test]
    fn ducks_on_voice_and_returns() {
        let mut r = Rig::new(DuckParams::default());
        r.run(1000, -90.0, -55.0, 0.0);
        assert_eq!(r.last_gain, 1.0);
        r.run(250, -24.0, -55.0, 0.0);
        assert!(r.d.speaking());
        assert!((r.d.gain_db() + 12.0).abs() < 0.7, "{}", r.d.gain_db());
        // Пауза между словами короче удержания: громкость не прыгает.
        r.run(200, -90.0, -55.0, 0.0);
        assert!(r.d.gain_db() < -11.0);
        r.run(1500, -90.0, -55.0, 0.0);
        assert!(r.d.gain_db() > -0.2, "{}", r.d.gain_db());
        assert!(r.max_step < 0.002, "ступенька {}", r.max_step);
    }

    #[test]
    fn ignores_room_noise_and_clicks() {
        let mut r = Rig::new(DuckParams::default());
        r.run(3000, -90.0, -42.0, 0.0);
        assert_eq!(r.last_gain, 1.0, "шум комнаты принят за голос");
        for _ in 0..10 {
            r.run(10, -15.0, -42.0, 0.0);
            r.run(190, -90.0, -42.0, 0.0);
        }
        assert!(r.d.gain_db() > -0.01, "щелчки приняты за голос");
    }

    #[test]
    fn does_not_duck_itself_through_speakers() {
        let mut r = Rig::new(DuckParams::default());
        r.run(1000, -90.0, -60.0, 0.0);
        // Звук −20 дБ в колонках, в микрофон попадает −38 дБ.
        let reference = 0.01;
        r.run(4000, -38.0, -60.0, reference);
        r.run(3000, -38.0, -60.0, reference);
        assert!(r.d.gain_db() > -0.5, "эхо принято за голос: {}", r.d.gain_db());
        // Поверх эха заговорил человек.
        r.run(400, -16.0, -60.0, reference);
        assert!(r.d.gain_db() < -10.0, "голос поверх эха не замечен");
    }

    #[test]
    fn headphones_do_not_raise_threshold() {
        let mut r = Rig::new(DuckParams::default());
        r.run(1000, -90.0, -60.0, 0.0);
        r.run(1000, -90.0, -60.0, 0.03);
        r.run(300, -30.0, -60.0, 0.03);
        assert!(r.d.gain_db() < -10.0, "{}", r.d.gain_db());
    }

    #[test]
    fn disabled_and_idle_stay_at_unity() {
        let mut r = Rig::new(DuckParams { enabled: false, ..Default::default() });
        r.run(1000, -20.0, -60.0, 0.0);
        assert_eq!(r.last_gain, 1.0);
        let mut g = [0.0; 4800];
        r.d.idle(&mut g);
        assert_eq!(g[4799], 1.0);
    }
}

//! Один звучащий голос: берёт отсчёты из своей очереди и ведёт громкость.

use std::sync::atomic::{Ordering, fence};

use kvak_dsp::ring::Consumer;
use kvak_dsp::smooth::{Smooth, Tail};

use crate::Route;

/// Самый большой кусок, который микшер считает за раз.
pub const CHUNK: usize = 256;
/// Замена на ходу (перемотка, перезапуск, вытеснение): 5 мс.
pub const CUT: u32 = 240;
/// Пауза и продолжение: 15 мс.
pub const PAUSE: u32 = 720;

/// Очередь отсчётов вместе с правилом, по которому её наполняет читатель.
/// Правило не меняется: новая обрезка или перемотка это новая очередь.
/// Поэтому микшер и читатель считают позицию одинаково и не сверяются.
pub struct Feed {
    pub rx: Consumer<i16>,
    pub channels: usize,
    pub pos: u64,
    pub start: u64,
    pub end: u64,
    pub looped: bool,
    pub first_pass: bool,
}

impl Feed {
    fn advance(&mut self, frames: usize) {
        self.pos += frames as u64;
        if self.pos >= self.end && self.looped {
            self.pos = self.start;
            self.first_pass = false;
        }
    }
}

/// Линейный переход 0..1. Последний шаг попадает точно в цель.
#[derive(Clone, Copy)]
struct Ramp {
    value: f32,
    target: f32,
    step: f32,
    left: u32,
}

impl Ramp {
    fn at(value: f32) -> Self {
        Self { value, target: value, step: 0.0, left: 0 }
    }

    /// `full`: за сколько кадров проходится весь путь от 0 до 1.
    fn go(&mut self, target: f32, full: u32) {
        let left = ((target - self.value).abs() * full as f32).ceil();
        self.target = target;
        self.left = left as u32;
        self.step = if left > 0.0 { (target - self.value) / left } else { 0.0 };
    }

    #[inline]
    fn tick(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.value = if self.left == 0 { self.target } else { self.value + self.step };
        }
        self.value
    }

    fn is_silent(&self) -> bool {
        self.left == 0 && self.target == 0.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Playing,
    Pausing,
    Paused,
    Stopping,
}

#[derive(Clone, Copy)]
pub struct Tune {
    pub gain: f32,
    pub fade_in: u32,
    pub fade_out: u32,
    pub route: Route,
}

pub struct Slot {
    pub key: u32,
    pub id: u32,
    pub feed: Box<Feed>,
    /// Куда перейти, когда текущая очередь затихнет.
    next: Option<Box<Feed>>,
    gain: Smooth,
    tune: Tune,
    ramp: Ramp,
    /// Разница между прежней и новой громкостью по месту в файле. Сходит на
    /// нет: фейды и конец правят, пока звук играет.
    bend: Ramp,
    tail: Tail,
    phase: Phase,
    /// Сколько кадров голос ждёт первого звука. `None`: уже звучал.
    pub waited: Option<u32>,
}

/// Рабочие буферы, общие для всех голосов.
pub struct Scratch {
    pcm: [i16; CHUNK * 2],
    gains: [f32; CHUNK],
}

impl Scratch {
    pub const fn new() -> Self {
        Self { pcm: [0; CHUNK * 2], gains: [0.0; CHUNK] }
    }
}

impl Slot {
    pub fn new(key: u32, id: u32, feed: Box<Feed>, tune: Tune) -> Self {
        Self {
            key,
            id,
            feed,
            next: None,
            gain: Smooth::new(tune.gain, 15.0),
            tune,
            ramp: Ramp::at(1.0),
            bend: Ramp::at(0.0),
            tail: Tail::default(),
            phase: Phase::Playing,
            waited: Some(0),
        }
    }

    pub fn route(&self) -> Route {
        self.tune.route
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.phase, Phase::Paused | Phase::Pausing)
    }

    pub fn is_still(&self) -> bool {
        self.phase == Phase::Paused
    }

    /// Уже затих, осталось это оформить.
    pub fn is_silent(&self) -> bool {
        self.ramp.is_silent()
    }

    pub fn is_stopping(&self) -> bool {
        self.phase == Phase::Stopping
    }

    pub fn tune(&mut self, t: Tune) {
        self.gain.set(t.gain);
        let was = self.level();
        self.tune = t;
        self.bend_from(was);
    }

    fn level(&self) -> f32 {
        self.edge(self.feed.pos) + self.bend.value
    }

    fn bend_from(&mut self, was: f32) {
        if self.waited.is_none() {
            self.bend = Ramp::at(was - self.edge(self.feed.pos));
            self.bend.go(0.0, CUT);
        }
    }

    pub fn pause(&mut self) {
        if self.phase == Phase::Playing {
            self.phase = Phase::Pausing;
            self.ramp.go(0.0, PAUSE);
            self.skip_fade_if_unheard();
        }
    }

    pub fn resume(&mut self) {
        if self.is_paused() {
            self.phase = Phase::Playing;
            // Во время перемотки громкость и так вернётся сама.
            if self.next.is_none() {
                self.ramp.go(1.0, PAUSE);
            }
        }
    }

    pub fn stop(&mut self, fade: u32) {
        self.phase = Phase::Stopping;
        self.ramp.go(0.0, fade.max(1));
        self.skip_fade_if_unheard();
    }

    /// Ещё не начал звучать: затихать нечему.
    fn skip_fade_if_unheard(&mut self) {
        if self.waited.is_some() {
            self.ramp = Ramp::at(0.0);
        }
    }

    /// Переходит на другую очередь. `align`: содержимое то же, изменилось
    /// только правило, поэтому стык делается кадр в кадр и не слышен.
    /// Возвращает то, что больше не нужно.
    pub fn swap(&mut self, mut feed: Box<Feed>, align: bool) -> Option<Box<Feed>> {
        feed.first_pass = self.feed.first_pass;
        if self.waited.is_some() {
            if feed.pos > feed.start && self.phase == Phase::Playing {
                self.ramp = Ramp::at(0.0);
                self.ramp.go(1.0, CUT);
            }
            return Some(std::mem::replace(&mut self.feed, feed));
        }
        if align && self.next.is_none() && self.feed.pos >= feed.pos {
            let skip = (self.feed.pos - feed.pos) as usize;
            // Перед самым концом громкость не успеет сойтись.
            let min_left = if feed.looped { 0 } else { CUT as u64 };
            if self.feed.pos + min_left < feed.end && skip * feed.channels <= feed.rx.len() {
                feed.rx.skip(skip * feed.channels);
                feed.pos = self.feed.pos;
                let was = self.level();
                let old = std::mem::replace(&mut self.feed, feed);
                self.bend_from(was);
                return Some(old);
            }
        }
        if self.phase != Phase::Stopping {
            self.ramp.go(0.0, CUT);
        }
        self.next.replace(feed)
    }

    /// Доводит переходы до конца без звука: устройств нет, затихать некому.
    /// Возвращает false, если голос закончился.
    pub fn settle(&mut self, junk: &mut impl FnMut(Box<Feed>)) -> bool {
        if self.ramp.target == 0.0 {
            self.ramp = Ramp::at(0.0);
            return self.arrive(junk);
        }
        true
    }

    /// Последнее, что голос держит, когда его убирают.
    pub fn into_feeds(self) -> (Box<Feed>, Option<Box<Feed>>) {
        (self.feed, self.next)
    }

    /// Громкость дошла до нуля. Возвращает false, если голос закончился.
    fn arrive(&mut self, junk: &mut impl FnMut(Box<Feed>)) -> bool {
        if self.phase == Phase::Stopping {
            return false;
        }
        if let Some(next) = self.next.take() {
            junk(std::mem::replace(&mut self.feed, next));
        }
        match self.phase {
            Phase::Playing => self.ramp.go(1.0, CUT),
            _ => self.phase = Phase::Paused,
        }
        true
    }

    /// Подмешивает себя в стереошину. Возвращает false, если закончился.
    pub fn render(
        &mut self,
        bus: &mut [f32],
        scratch: &mut Scratch,
        junk: &mut impl FnMut(Box<Feed>),
    ) -> bool {
        self.waited = None;
        self.tail.add(bus, 2);
        let frames = bus.len() / 2;
        let mut at = 0;
        while at < frames {
            if self.ramp.is_silent() {
                if !self.arrive(junk) {
                    return false;
                }
                if self.phase == Phase::Paused {
                    return true;
                }
            }
            let ch = self.feed.channels;
            let left = self.feed.end.saturating_sub(self.feed.pos);
            if left == 0 {
                return false;
            }
            let mut want = (frames - at).min(CHUNK).min(left.min(CHUNK as u64) as usize);
            if self.ramp.target == 0.0 {
                want = want.min(self.ramp.left as usize);
            }
            let got = self.feed.rx.pop_slice(&mut scratch.pcm[..want * ch]) / ch;
            self.mix(&mut bus[at * 2..(at + got) * 2], scratch);
            self.feed.advance(got);
            at += got;
            if got < want {
                self.starved();
                self.tail.add(&mut bus[at * 2..], 2);
                return true;
            }
        }
        true
    }

    fn mix(&mut self, bus: &mut [f32], scratch: &mut Scratch) {
        const TO_F32: f32 = 1.0 / 32768.0;
        let n = bus.len() / 2;
        let gains = &mut scratch.gains[..n];
        for (i, g) in gains.iter_mut().enumerate() {
            *g = self.gain.tick() * self.ramp.tick() * TO_F32;
            *g *= self.edge(self.feed.pos + i as u64) + self.bend.tick();
        }
        if self.feed.channels == 1 {
            for ((out, &x), &g) in bus.chunks_exact_mut(2).zip(&scratch.pcm).zip(&*gains) {
                let v = x as f32 * g;
                out[0] += v;
                out[1] += v;
            }
        } else {
            for ((out, x), &g) in bus.chunks_exact_mut(2).zip(scratch.pcm.chunks_exact(2)).zip(&*gains) {
                out[0] += x[0] as f32 * g;
                out[1] += x[1] as f32 * g;
            }
        }
        if let Some(&g) = gains.last() {
            let ch = self.feed.channels;
            let x = &scratch.pcm[(n - 1) * ch..n * ch];
            self.tail.keep(&[x[0] as f32 * g, x[ch - 1] as f32 * g]);
        }
    }

    /// Нарастание и затухание по месту в файле. У повтора первое бывает один
    /// раз, а второго нет: стык должен быть ровным.
    #[inline]
    fn edge(&self, pos: u64) -> f32 {
        let f = &self.feed;
        let mut g = 1.0;
        let from_start = pos.saturating_sub(f.start);
        if f.first_pass && from_start < self.tune.fade_in as u64 {
            g = from_start as f32 / self.tune.fade_in as f32;
        }
        let to_end = f.end - pos;
        if !f.looped && to_end < self.tune.fade_out as u64 {
            g *= to_end as f32 / self.tune.fade_out as f32;
        }
        g
    }

    /// Очередь опустела раньше времени.
    fn starved(&mut self) {
        self.tail.cut();
        self.ramp.value = 0.0;
        self.ramp.go(self.ramp.target, CUT);
        if !self.feed.rx.is_connected() {
            // Читатель ушёл из-за ошибки диска. Всё, что он успел записать
            // перед уходом, ещё надо доиграть.
            fence(Ordering::Acquire);
            if self.feed.rx.is_empty() {
                self.phase = Phase::Stopping;
                self.ramp = Ramp::at(0.0);
            }
        }
    }
}

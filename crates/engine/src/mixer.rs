//! Микшер: голоса и микрофон на входе, две шины на выходе. Не знает ни об
//! устройствах, ни об ОС, поэтому целиком проверяется тестами.
//!
//! Всё здесь работает в аудиопотоке: ни выделений, ни ожиданий, ни паник.
//! Отработавшее уезжает через [`Trash`] в `kvak-io` и умирает там.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use kvak_dsp::bridge::{BridgeRx, BridgeTx};
use kvak_dsp::ducker::Ducker;
use kvak_dsp::limiter::Limiter;
use kvak_dsp::loudness::Meter;
use kvak_dsp::ring::{Consumer, Producer};
use kvak_dsp::smooth::Smooth;
use kvak_dsp::{FLOOR_DB, RATE, db_to_gain, gain_to_db};

use crate::shared::{MAX_VOICES, SLOTS, Shared};
use crate::voice::{CHUNK, CUT, Feed, Scratch, Slot, Tune};
use crate::{MixParams, Playing, Route};

/// Дольше голос не ждёт, пока откроются наушники: 250 мс.
const MAX_WAIT: u32 = RATE / 4;
/// The effect tells the loudness with every block of the microphone. After 200 ms without it
/// nobody listens to that microphone any more.
const TOLD: u32 = RATE / 5;
/// Сколько секунд голоса измеряет калибровка.
pub const CALIBRATE_SECONDS: usize = 30;

pub enum Cmd {
    Start {
        key: u32,
        id: u32,
        feed: Box<Feed>,
        tune: Tune,
    },
    Swap {
        key: u32,
        feed: Box<Feed>,
        align: bool,
    },
    Tune {
        key: u32,
        tune: Tune,
    },
    Pause(u32),
    Resume(u32),
    /// `None`: затухание из настроек.
    Stop {
        key: u32,
        fade: Option<u32>,
    },
    /// Начать измерение голоса или закончить и вернуть измеритель.
    Meter(Option<Box<Meter>>),
}

/// Что пора уничтожить, но нельзя в аудиопотоке.
pub enum Trash {
    /// Голос закончился.
    Voice {
        key: u32,
        _feeds: (Box<Feed>, Option<Box<Feed>>),
    },
    Feed(#[allow(dead_code)] Box<Feed>),
    Meter(Box<Meter>),
    Mic(#[allow(dead_code)] Box<BridgeRx>),
    Monitor(#[allow(dead_code)] Box<BridgeTx>),
}

/// Кладёт в мусор. Места там больше, чем объектов может быть в обороте, но
/// если расчёт неверен, лучше утечка, чем освобождение в аудиопотоке.
pub fn discard(bin: &mut Producer<Trash>, item: Trash) {
    if let Err(item) = bin.push(item) {
        std::mem::forget(item);
    }
}

pub struct Mixer {
    cmds: Consumer<Cmd>,
    pub trash: Producer<Trash>,
    shared: Arc<Shared>,
    slots: [Option<Slot>; SLOTS],
    mix_seen: u32,
    stop_fade: u32,
    mic_gain: Smooth,
    mic_on: Smooth,
    monitor_volume: Smooth,
    out_volume: Smooth,
    duck_monitor: Smooth,
    hear_mix: Smooth,
    ducker: Ducker,
    /// Был ли в микрофоне хоть один ненулевой отсчёт. До разрешения (и пока
    /// просыпается Bluetooth) система отдаёт ровные нули: детектор принял бы
    /// их за идеально тихую комнату, а потом шум настоящей за речь.
    mic_alive: bool,
    /// Frames for which the last loudness from the effect is still good.
    told: u32,
    /// The voice reaches the others without us: only the sounds go out. Samples of the
    /// microphone, if there are any, already hold our sounds.
    pub apart: bool,
    limit_monitor: Limiter,
    limit_out: Limiter,
    meter: Option<Box<Meter>>,
    peak_monitor: f32,
    peak_out: f32,
    everyone: [f32; CHUNK * 2],
    only_me: [f32; CHUNK * 2],
    mic: [f32; CHUNK],
    duck: [f32; CHUNK],
    scratch: Scratch,
}

impl Mixer {
    pub fn new(shared: Arc<Shared>, cmds: Consumer<Cmd>, trash: Producer<Trash>) -> Self {
        let m = shared.mix.load();
        let knob = |v: f32| Smooth::new(v, 15.0);
        Self {
            cmds,
            trash,
            slots: std::array::from_fn(|_| None),
            mix_seen: 0,
            stop_fade: 0,
            mic_gain: knob(db_to_gain(m.mic_gain_db)),
            mic_on: knob(m.mic_on as u8 as f32),
            monitor_volume: knob(m.monitor_volume.powi(2)),
            out_volume: knob(m.out_volume.powi(2)),
            duck_monitor: knob(m.duck_monitor as u8 as f32),
            hear_mix: knob(m.hear_mix as u8 as f32),
            ducker: Ducker::new(m.duck),
            mic_alive: false,
            told: 0,
            apart: false,
            limit_monitor: Limiter::new(-1.0, 80.0),
            limit_out: Limiter::new(-1.0, 80.0),
            meter: None,
            peak_monitor: 0.0,
            peak_out: 0.0,
            everyone: [0.0; CHUNK * 2],
            only_me: [0.0; CHUNK * 2],
            mic: [0.0; CHUNK],
            duck: [1.0; CHUNK],
            scratch: Scratch::new(),
            shared,
        }
    }

    /// Подключился другой микрофон: у него свой шум, знакомимся заново.
    pub fn new_mic(&mut self) {
        self.mic_alive = false;
        self.ducker.new_mic();
    }

    /// The loudness of the voice in the next 5 ms, measured by the effect in the microphone.
    pub fn hear_level(&mut self, power: f32) {
        let gain = self.mic_gain.target();
        let power = power * gain * gain;
        self.mic_alive |= power > 0.0;
        if self.mic_alive && power.is_finite() {
            self.told = TOLD;
            self.ducker.hear(power);
        }
    }

    /// Считает `frames` кадров. `mic`: моно 48 кГц или `None`, если его нет.
    /// Выходы: стерео. Когда не нужен ни один, голоса стоят на месте.
    pub fn render(
        &mut self,
        frames: usize,
        mic: Option<&[f32]>,
        mut monitor: Option<&mut [f32]>,
        mut out: Option<&mut [f32]>,
    ) {
        if let Some(m) = self.shared.mix.load_if_new(&mut self.mix_seen) {
            self.apply_mix(&m);
        }
        self.take_commands();
        let mut at = 0;
        while at < frames {
            let n = (frames - at).min(CHUNK);
            self.hear(mic.map(|m| &m[at..at + n]), n);
            if monitor.is_some() || out.is_some() {
                self.play_voices(n, out.is_some());
                let range = at * 2..(at + n) * 2;
                self.combine(
                    n,
                    monitor.as_deref_mut().map(|b| &mut b[range.clone()]),
                    out.as_deref_mut().map(|b| &mut b[range.clone()]),
                );
            }
            at += n;
        }
        if monitor.is_none() && out.is_none() {
            self.settle();
        }
        self.publish(frames, monitor.is_some(), out.is_some());
    }

    /// Выполняет команды, когда звука нет: колбэков никто не вызывает.
    pub fn idle(&mut self) {
        self.take_commands();
        self.settle();
        self.publish_voices();
    }

    fn apply_mix(&mut self, m: &MixParams) {
        self.mic_gain.set(db_to_gain(m.mic_gain_db));
        self.mic_on.set(m.mic_on as u8 as f32);
        self.monitor_volume.set(m.monitor_volume.powi(2));
        self.out_volume.set(m.out_volume.powi(2));
        self.duck_monitor.set(m.duck_monitor as u8 as f32);
        self.hear_mix.set(m.hear_mix as u8 as f32);
        self.ducker.set_params(m.duck);
        self.stop_fade = ((m.stop_fade_ms * 0.001 * RATE as f32) as u32).max(CUT);
    }

    // ---- Команды ----

    fn take_commands(&mut self) {
        while let Some(cmd) = self.cmds.pop() {
            match cmd {
                Cmd::Start { key, id, feed, tune } => self.start(Slot::new(key, id, feed, tune)),
                Cmd::Swap { key, feed, align } => {
                    let old = match self.slot(key) {
                        Some(slot) => slot.swap(feed, align),
                        None => Some(feed),
                    };
                    if let Some(old) = old {
                        discard(&mut self.trash, Trash::Feed(old));
                    }
                }
                Cmd::Tune { key, tune } => self.with(key, |s| s.tune(tune)),
                Cmd::Pause(key) => self.with(key, Slot::pause),
                Cmd::Resume(key) => self.with(key, Slot::resume),
                Cmd::Stop { key, fade } => {
                    let fade = fade.unwrap_or(self.stop_fade);
                    self.with(key, |s| s.stop(fade));
                }
                Cmd::Meter(meter) => {
                    if let Some(old) = std::mem::replace(&mut self.meter, meter) {
                        discard(&mut self.trash, Trash::Meter(old));
                    }
                }
            }
        }
    }

    fn slot(&mut self, key: u32) -> Option<&mut Slot> {
        self.slots.iter_mut().flatten().find(|s| s.key == key)
    }

    fn with(&mut self, key: u32, f: impl FnOnce(&mut Slot)) {
        if let Some(slot) = self.slot(key) {
            f(slot);
        }
    }

    fn start(&mut self, new: Slot) {
        let alive = self.slots.iter().flatten().filter(|s| !s.is_stopping()).count();
        if alive >= MAX_VOICES
            && let Some(old) =
                self.slots.iter_mut().flatten().filter(|s| !s.is_stopping()).min_by_key(|s| s.key)
        {
            old.stop(CUT);
        }
        // Свободного места нет, только если за 5 мс запустили десяток звуков:
        // тогда самый старый из затихающих уходит сразу.
        let rank = |s: &Option<Slot>| s.as_ref().map(|s| (!s.is_stopping(), s.key));
        let at = (0..SLOTS).min_by_key(|&i| rank(&self.slots[i])).unwrap_or(0);
        self.remove(at);
        self.slots[at] = Some(new);
    }

    fn remove(&mut self, at: usize) {
        if let Some(slot) = self.slots[at].take() {
            let key = slot.key;
            discard(&mut self.trash, Trash::Voice { key, _feeds: slot.into_feeds() });
        }
    }

    fn settle(&mut self) {
        for at in 0..SLOTS {
            let trash = &mut self.trash;
            if let Some(slot) = &mut self.slots[at]
                && !slot.settle(&mut |f| discard(trash, Trash::Feed(f)))
            {
                self.remove(at);
            }
        }
    }

    // ---- Звук ----

    /// Микрофон: усиление, измерение, решение «говорит или нет».
    fn hear(&mut self, mic: Option<&[f32]>, n: usize) {
        let told = self.told > 0;
        self.told = self.told.saturating_sub(n as u32);
        let Some(mic) = mic else {
            self.mic[..n].fill(0.0);
            if told {
                self.ducker.coast(&mut self.duck[..n]);
            } else {
                self.ducker.idle(&mut self.duck[..n]);
            }
            return;
        };
        for (to, &x) in self.mic[..n].iter_mut().zip(mic) {
            // Заодно отсекаем NaN и денормалы чужого драйвера.
            let x = if x.abs() > 1e-15 && x.is_finite() { x } else { 0.0 };
            self.mic_alive |= x != 0.0;
            *to = x * self.mic_gain.tick();
        }
        if !self.mic_alive {
            self.ducker.idle(&mut self.duck[..n]);
            return;
        }
        if told {
            self.ducker.coast(&mut self.duck[..n]);
        } else {
            self.ducker.process(&self.mic[..n], &mut self.duck[..n]);
        }
        if let Some(meter) = &mut self.meter
            && meter.frames() + n as u64 <= CALIBRATE_SECONDS as u64 * RATE as u64
        {
            meter.push(&self.mic[..n]);
        }
    }

    fn play_voices(&mut self, n: usize, virtual_leads: bool) {
        self.everyone[..n * 2].fill(0.0);
        self.only_me[..n * 2].fill(0.0);
        // Наушники ещё открываются. Без ожидания начало звука услышали бы
        // только собеседники.
        let hold = virtual_leads && !self.shared.monitor_ready.load(Relaxed);
        for at in 0..SLOTS {
            let Some(slot) = &mut self.slots[at] else { continue };
            let trash = &mut self.trash;
            let mut junk = |f| discard(trash, Trash::Feed(f));
            if hold
                && !slot.is_silent()
                && let Some(waited) = &mut slot.waited
                && *waited < MAX_WAIT
            {
                *waited += n as u32;
                continue;
            }
            let alive = if slot.is_still() {
                slot.settle(&mut junk)
            } else {
                let bus = match slot.route() {
                    Route::Everyone => &mut self.everyone,
                    Route::OnlyMe => &mut self.only_me,
                };
                slot.render(&mut bus[..n * 2], &mut self.scratch, &mut junk)
            };
            if !alive {
                self.remove(at);
            }
        }
    }

    /// Сводит шины. Порядок множителей тот же, что на схеме в docs/architecture.md.
    fn combine(&mut self, n: usize, monitor: Option<&mut [f32]>, out: Option<&mut [f32]>) {
        let mut heard = [0.0f32; CHUNK * 2];
        let mut sent = [0.0f32; CHUNK * 2];
        let mut sounds = [0.0f32; CHUNK];
        let voice = if self.apart { 0.0 } else { 1.0 };
        for (i, all) in sounds[..n].iter_mut().enumerate() {
            let duck = self.duck[i];
            let mic = self.mic[i] * self.mic_on.tick() * voice;
            let out_volume = self.out_volume.tick();
            let volume = self.monitor_volume.tick();
            let own_duck = 1.0 + (duck - 1.0) * self.duck_monitor.tick();
            let mix = self.hear_mix.tick();
            for c in i * 2..i * 2 + 2 {
                let peers = self.everyone[c] * duck * out_volume;
                let own = self.everyone[c] * own_duck;
                let sound = (own + (peers - own) * mix + self.only_me[c]) * volume;
                // Свой голос в опору не идёт: детектор принял бы его за эхо
                // и перестал бы слышать речь.
                *all += sound * 0.5;
                heard[c] = sound + mic * mix * volume;
                sent[c] = peers + mic;
            }
        }
        self.ducker.set_reference(&sounds[..n]);
        if let Some(monitor) = monitor {
            self.limit_monitor.process(&mut heard[..n * 2]);
            self.peak_monitor = peak(&heard[..n * 2], self.peak_monitor);
            monitor.copy_from_slice(&heard[..n * 2]);
        }
        if let Some(out) = out {
            self.limit_out.process(&mut sent[..n * 2]);
            self.peak_out = peak(&sent[..n * 2], self.peak_out);
            out.copy_from_slice(&sent[..n * 2]);
        }
    }

    // ---- Индикаторы ----

    fn publish(&mut self, frames: usize, monitor: bool, out: bool) {
        // 20 дБ за 0,3 с: глаз успевает за пиком.
        let fall = (1.0 - frames as f32 * 1.6e-4).max(0.0);
        for (peak, level, on) in [
            (&mut self.peak_monitor, &self.shared.monitor_db, monitor),
            (&mut self.peak_out, &self.shared.out_db, out),
        ] {
            level.set(if on { gain_to_db(*peak) } else { FLOOR_DB });
            *peak = if *peak > 1e-5 { *peak * fall } else { 0.0 };
        }
        self.shared.mic_db.set(self.ducker.level_db());
        self.shared.threshold_db.set(self.ducker.threshold_db());
        self.shared.duck_db.set(self.ducker.gain_db());
        self.shared.speaking.store(self.ducker.speaking(), Relaxed);
        self.publish_voices();
    }

    fn publish_voices(&mut self) {
        let mut sounding = 0;
        for (slot, view) in self.slots.iter().zip(&self.shared.slots) {
            // Затихающий голос для человека уже остановлен.
            let Some(s) = slot.as_ref().filter(|s| !s.is_stopping()) else {
                view.clear();
                sounding += slot.is_some() as u32;
                continue;
            };
            sounding += !s.is_still() as u32;
            let only_me = s.route() == Route::OnlyMe;
            view.show(s.key, Playing { id: s.id, frame: s.feed.pos, paused: s.is_paused(), only_me });
        }
        self.shared.sounding.store(sounding, Relaxed);
    }
}

fn peak(block: &[f32], start: f32) -> f32 {
    block.iter().fold(start, |p, v| p.max(v.abs()))
}

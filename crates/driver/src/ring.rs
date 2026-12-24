//! Кольцо между Feed и Microphone, адресуемое временем устройства.
//!
//! Каждый кадр хранит, какому моменту он принадлежит, поэтому читателю не нужны
//! ни счётчик «докуда записано», ни очистка: пропуск, скачок писателя, закрытое
//! приложение и устаревший круг выглядят одинаково, как чужая метка, и дают тишину.
//! Чтение ничего не меняет, так что читателей может быть сколько угодно.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Наибольший буфер HAL 4096 кадров. Писатель уходит вперёд от «сейчас» максимум
/// на два буфера, читатель отстаёт на столько же: нужно 16384, берём вдвое больше.
pub const FRAMES: usize = 32768;

/// Стереокадр: два f32 подряд, как в буфере HAL.
pub type Frame = u64;

struct Slot {
    frame: AtomicU64,
    /// `время ^ кадр`. Если читатель застал запись посередине, половины не
    /// сойдутся и он увидит чужое время. Так пара слов проверяет сама себя, и
    /// аудиопотоку не нужны ни барьеры, ни повторы.
    key: AtomicU64,
}

pub struct Ring([Slot; FRAMES]);

impl Ring {
    /// Нулевая метка означает тишину в момент 0, то есть пустое кольцо молчит.
    pub const fn new() -> Self {
        Self([const { Slot { frame: AtomicU64::new(0), key: AtomicU64::new(0) } }; FRAMES])
    }

    fn slot(&self, time: i64) -> &Slot {
        // Маска держит индекс в границах, поэтому проверка исчезает при сборке.
        &self.0[time as usize & (FRAMES - 1)]
    }

    pub fn put(&self, time: i64, frame: Frame) {
        let slot = self.slot(time);
        slot.frame.store(frame, Relaxed);
        slot.key.store(frame ^ time as u64, Relaxed);
    }

    pub fn get(&self, time: i64) -> Frame {
        let slot = self.slot(time);
        let frame = slot.frame.load(Relaxed);
        if slot.key.load(Relaxed) ^ frame == time as u64 { frame } else { 0 }
    }

    /// Только при остановленном IO: новая шкала снова начнётся с нуля, и старые
    /// метки совпали бы с новыми.
    pub fn clear(&self) {
        for slot in &self.0 {
            slot.frame.store(0, Relaxed);
            slot.key.store(0, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_only_what_was_written_for_that_time() {
        let ring = Box::new(Ring::new());
        let lap = FRAMES as i64;
        assert_eq!([ring.get(-1), ring.get(0), ring.get(5), ring.get(lap)], [0; 4]);
        for t in lap - 3..lap + 3 {
            ring.put(t, t as u64 + 1000);
        }
        for t in lap - 3..lap + 3 {
            assert_eq!(ring.get(t), t as u64 + 1000);
            assert_eq!(ring.get(t), t as u64 + 1000, "второй читатель");
            assert_eq!([ring.get(t - lap), ring.get(t + lap)], [0; 2], "чужой круг");
        }
        ring.clear();
        assert_eq!(ring.get(lap), 0);
    }

    #[test]
    fn torn_frame_is_silent() {
        let ring = Box::new(Ring::new());
        ring.put(7, 0x1111);
        // Писатель следующего круга успел записать кадр, но не метку.
        ring.slot(7).frame.store(0x2222, Relaxed);
        assert_eq!([ring.get(7), ring.get(7 + FRAMES as i64)], [0; 2]);
    }
}

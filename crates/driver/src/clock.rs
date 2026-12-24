//! Общие часы двух устройств: их задаёт mach_absolute_time, шкала начинается с нуля
//! при первом StartIO любого устройства и живёт до последнего StopIO.

use std::cell::UnsafeCell;
use std::num::NonZero;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::ffi::{
    Timebase, mach_absolute_time, mach_timebase_info, os_unfair_lock_lock, os_unfair_lock_unlock,
};
use crate::model::SAMPLE_RATE;

/// Кадров между нулевыми отметками, 341 мс. Меньше 10923 HAL не разрешает.
pub const PERIOD: u32 = 16384;

pub struct Clock {
    /// Сколько клиентов запустили каждое из устройств.
    running: Lock<[u32; 2]>,
    anchor: AtomicU64,
    seed: AtomicU64,
    period: Period,
}

/// Замок ОС вместо `std::sync::Mutex`: тот умеет паниковать и тянет за собой в
/// плагин 300 КБ разбора стека.
struct Lock<T> {
    raw: UnsafeCell<u32>,
    value: UnsafeCell<T>,
}

// SAFETY: к value ведёт только `with`, а он пускает по одному.
unsafe impl<T: Send> Sync for Lock<T> {}

impl<T> Lock<T> {
    const fn new(value: T) -> Self {
        Self { raw: UnsafeCell::new(0), value: UnsafeCell::new(value) }
    }

    fn with<R>(&self, body: impl FnOnce(&mut T) -> R) -> R {
        // SAFETY: замок и значение живут столько же, сколько self; между захватом и
        // освобождением ссылка на значение одна.
        unsafe {
            os_unfair_lock_lock(self.raw.get());
            let result = body(&mut *self.value.get());
            os_unfair_lock_unlock(self.raw.get());
            result
        }
    }
}

/// Длина периода в тиках дробью `num / den`: на Apple silicon это ровно 8192000, на
/// Intel не целое. Поэтому отметки считаются от якоря, а не прибавлением периода.
struct Period {
    num: AtomicU64,
    den: AtomicU64,
}

impl Clock {
    pub const fn new() -> Self {
        let period = Period { num: AtomicU64::new(1), den: AtomicU64::new(1) };
        Self { running: Lock::new([0; 2]), anchor: AtomicU64::new(0), seed: AtomicU64::new(0), period }
    }

    pub fn calibrate(&self) {
        let mut base = Timebase::default();
        // SAFETY: base живёт весь вызов.
        unsafe { mach_timebase_info(&mut base) };
        self.period.set(&base);
    }

    /// Ложь, если счётчик клиентов переполнен. `on_first` вызывается, пока IO ещё ни у кого нет.
    pub fn start(&self, device: usize, on_first: impl FnOnce()) -> bool {
        self.running.with(|running| {
            let idle = running.iter().all(|&clients| clients == 0);
            let Some(clients) = running.get_mut(device) else { return false };
            let Some(more) = clients.checked_add(1) else { return false };
            if idle {
                on_first();
                // SAFETY: функция без аргументов и побочных эффектов.
                self.anchor.store(unsafe { mach_absolute_time() }, Relaxed);
                self.seed.fetch_add(1, Relaxed);
            }
            *clients = more;
            true
        })
    }

    /// Ложь, если устройство и так стоит.
    pub fn stop(&self, device: usize) -> bool {
        self.running.with(|running| {
            let Some(clients) = running.get_mut(device) else { return false };
            let Some(fewer) = clients.checked_sub(1) else { return false };
            *clients = fewer;
            true
        })
    }

    pub fn is_running(&self, device: usize) -> bool {
        self.running.with(|running| running.get(device).is_some_and(|&clients| clients > 0))
    }

    /// Последняя нулевая отметка: кадр, момент, номер шкалы. Зовётся из аудиопотока;
    /// якорь меняется только при полностью остановленном IO, поэтому блокировка не нужна.
    pub fn zero_stamp(&self) -> (f64, u64, u64) {
        let anchor = self.anchor.load(Relaxed);
        // SAFETY: функция без аргументов и побочных эффектов.
        let elapsed = unsafe { mach_absolute_time() }.saturating_sub(anchor);
        let (periods, ticks) = self.period.last_before(elapsed);
        let frame = periods.wrapping_mul(u64::from(PERIOD));
        (frame as f64, anchor.wrapping_add(ticks), self.seed.load(Relaxed))
    }
}

impl Period {
    fn set(&self, base: &Timebase) {
        // Нули здесь невозможны, но деление на ноль уронило бы звук всей системы.
        let (numer, denom) = (u64::from(base.numer.max(1)), u64::from(base.denom.max(1)));
        let num = (u64::from(PERIOD) * 1_000_000_000).saturating_mul(denom);
        let den = u64::from(SAMPLE_RATE).saturating_mul(numer);
        // Несократимая дробь мала (8192000/1 или 1024000000/3), поэтому ниже хватает
        // u64 на столетия. Деление u128 на arm64 тянет за собой панику из std.
        let common = gcd(num, den);
        self.num.store(num / common, Relaxed);
        self.den.store(den / common, Relaxed);
    }

    /// Сколько целых периодов прошло и в каком тике закончился последний.
    fn last_before(&self, elapsed: u64) -> (u64, u64) {
        let nonzero = |v: &AtomicU64| NonZero::new(v.load(Relaxed)).unwrap_or(NonZero::<u64>::MIN);
        let (num, den) = (nonzero(&self.num), nonzero(&self.den));
        let periods = elapsed.wrapping_mul(den.get()) / num;
        // Округление вниз: отметка не должна оказаться в будущем.
        (periods, periods.wrapping_mul(num.get()) / den)
    }
}

fn gcd(a: u64, b: u64) -> NonZero<u64> {
    let (mut a, mut b) = (a, b);
    while let Some(divisor) = NonZero::new(b) {
        (a, b) = (b, a % divisor);
    }
    NonZero::new(a).unwrap_or(NonZero::<u64>::MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_never_drift() {
        // Apple silicon и Intel; второй период в тиках не целый.
        for (numer, denom) in [(125, 3), (1, 1)] {
            let period = Period { num: AtomicU64::new(1), den: AtomicU64::new(1) };
            period.set(&Timebase { numer, denom });
            let exact = |k: u64| {
                u128::from(k) * u128::from(PERIOD) * 1_000_000_000 * u128::from(denom)
                    / (48_000 * u128::from(numer))
            };
            assert_eq!(period.last_before(0), (0, 0));
            // Год без остановки: 92 миллиона периодов.
            for k in [1, 2, 3, 1000, 1_000_001, 92_000_000] {
                let at = exact(k) as u64;
                assert_eq!(period.last_before(at + 1), (k, at));
                assert_eq!(period.last_before(at - 1).0, k - 1);
            }
        }
    }

    #[test]
    fn timeline_starts_with_first_client_and_survives_until_last() {
        let clock = Clock::new();
        clock.calibrate();
        let seed = |clock: &Clock| clock.zero_stamp().2;
        let mut resets = 0;
        assert!(!clock.stop(0), "нечего останавливать");
        assert!(clock.start(0, || resets += 1) && clock.start(1, || resets += 1));
        assert!(clock.start(1, || resets += 1));
        let first = seed(&clock);
        assert!(clock.stop(0) && !clock.is_running(0) && clock.is_running(1));
        assert!(clock.start(0, || resets += 1));
        assert_eq!((resets, seed(&clock)), (1, first), "шкала та же, пока кто-то работает");
        assert!(clock.stop(0) && clock.stop(1) && clock.stop(1) && !clock.stop(1));
        assert!(clock.start(1, || resets += 1));
        assert_eq!((resets, seed(&clock)), (2, first + 1));
        assert!(!clock.start(2, || ()), "такого устройства нет");
    }
}

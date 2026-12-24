// SPDX-License-Identifier: Apache-2.0
//! The shared clock of the two devices: mach_absolute_time drives it, the timeline starts
//! at zero on the first StartIO of either device and lives until the last StopIO.

use std::cell::UnsafeCell;
use std::num::NonZero;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::ffi::{
    Timebase, mach_absolute_time, mach_timebase_info, os_unfair_lock_lock, os_unfair_lock_unlock,
};
use crate::model::SAMPLE_RATE;

/// Frames between zero stamps, 341 ms. The HAL does not allow less than 10923.
pub const PERIOD: u32 = 16384;

pub struct Clock {
    /// How many clients have started each of the devices.
    running: Lock<[u32; 2]>,
    anchor: AtomicU64,
    seed: AtomicU64,
    period: Period,
}

/// An OS lock instead of `std::sync::Mutex`: that one can panic and drags 300 KB of
/// stack trace parsing into the plug-in.
struct Lock<T> {
    raw: UnsafeCell<u32>,
    value: UnsafeCell<T>,
}

// SAFETY: only `with` leads to value, and it lets one in at a time.
unsafe impl<T: Send> Sync for Lock<T> {}

impl<T> Lock<T> {
    const fn new(value: T) -> Self {
        Self { raw: UnsafeCell::new(0), value: UnsafeCell::new(value) }
    }

    fn with<R>(&self, body: impl FnOnce(&mut T) -> R) -> R {
        // SAFETY: the lock and the value live as long as self. Between locking and
        // unlocking there is one reference to the value.
        unsafe {
            os_unfair_lock_lock(self.raw.get());
            let result = body(&mut *self.value.get());
            os_unfair_lock_unlock(self.raw.get());
            result
        }
    }
}

/// The length of a period in ticks as a fraction `num / den`: on Apple silicon it is exactly
/// 8192000, on Intel not whole. So stamps are counted from the anchor, not by adding periods.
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
        // SAFETY: base lives for the whole call.
        unsafe { mach_timebase_info(&mut base) };
        self.period.set(&base);
    }

    /// False if the client counter overflowed. `on_first` is called while nobody has IO yet.
    pub fn start(&self, device: usize, on_first: impl FnOnce()) -> bool {
        self.running.with(|running| {
            let idle = running.iter().all(|&clients| clients == 0);
            let Some(clients) = running.get_mut(device) else { return false };
            let Some(more) = clients.checked_add(1) else { return false };
            if idle {
                on_first();
                // SAFETY: a function with no arguments and no side effects.
                self.anchor.store(unsafe { mach_absolute_time() }, Relaxed);
                self.seed.fetch_add(1, Relaxed);
            }
            *clients = more;
            true
        })
    }

    /// False if the device is stopped anyway.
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

    /// The last zero stamp: frame, moment, number of the timeline. Called from the audio
    /// thread. The anchor changes only while IO is fully stopped, so no lock is needed.
    pub fn zero_stamp(&self) -> (f64, u64, u64) {
        let anchor = self.anchor.load(Relaxed);
        // SAFETY: a function with no arguments and no side effects.
        let elapsed = unsafe { mach_absolute_time() }.saturating_sub(anchor);
        let (periods, ticks) = self.period.last_before(elapsed);
        let frame = periods.wrapping_mul(u64::from(PERIOD));
        (frame as f64, anchor.wrapping_add(ticks), self.seed.load(Relaxed))
    }
}

impl Period {
    fn set(&self, base: &Timebase) {
        // Zeros are impossible here, but dividing by zero would kill the sound of the system.
        let (numer, denom) = (u64::from(base.numer.max(1)), u64::from(base.denom.max(1)));
        let num = (u64::from(PERIOD) * 1_000_000_000).saturating_mul(denom);
        let den = u64::from(SAMPLE_RATE).saturating_mul(numer);
        // The reduced fraction is small (8192000/1 or 1024000000/3), so u64 below lasts for
        // centuries. A u128 division on arm64 drags in a panic from std.
        let common = gcd(num, den);
        self.num.store(num / common, Relaxed);
        self.den.store(den / common, Relaxed);
    }

    /// How many whole periods have passed and at which tick the last one ended.
    fn last_before(&self, elapsed: u64) -> (u64, u64) {
        let nonzero = |v: &AtomicU64| NonZero::new(v.load(Relaxed)).unwrap_or(NonZero::<u64>::MIN);
        let (num, den) = (nonzero(&self.num), nonzero(&self.den));
        let periods = elapsed.wrapping_mul(den.get()) / num;
        // Round down: a stamp must not be in the future.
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
        // Apple silicon and Intel. The second period is not whole in ticks.
        for (numer, denom) in [(125, 3), (1, 1)] {
            let period = Period { num: AtomicU64::new(1), den: AtomicU64::new(1) };
            period.set(&Timebase { numer, denom });
            let exact = |k: u64| {
                u128::from(k) * u128::from(PERIOD) * 1_000_000_000 * u128::from(denom)
                    / (48_000 * u128::from(numer))
            };
            assert_eq!(period.last_before(0), (0, 0));
            // A year without a stop: 92 million periods.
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
        assert!(!clock.stop(0), "nothing to stop");
        assert!(clock.start(0, || resets += 1) && clock.start(1, || resets += 1));
        assert!(clock.start(1, || resets += 1));
        let first = seed(&clock);
        assert!(clock.stop(0) && !clock.is_running(0) && clock.is_running(1));
        assert!(clock.start(0, || resets += 1));
        assert_eq!((resets, seed(&clock)), (1, first), "the same timeline while somebody runs");
        assert!(clock.stop(0) && clock.stop(1) && clock.stop(1) && !clock.stop(1));
        assert!(clock.start(1, || resets += 1));
        assert_eq!((resets, seed(&clock)), (2, first + 1));
        assert!(!clock.start(2, || ()), "there is no such device");
    }
}

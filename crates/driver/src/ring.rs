// SPDX-License-Identifier: Apache-2.0
//! The ring between Feed and Microphone, addressed by device time.
//!
//! Every frame keeps the moment it belongs to, so the reader needs neither a "written up
//! to" counter nor clearing: a gap, a jump of the writer, a closed app and a stale lap
//! all look the same, like a foreign tag, and give silence. Reading changes nothing, so
//! there can be any number of readers.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The largest HAL buffer is 4096 frames. The writer runs ahead of "now" by at most two
/// buffers and the reader lags by as much: 16384 are needed, we take twice that.
pub const FRAMES: usize = 32768;

/// A stereo frame: two f32 in a row, as in a HAL buffer.
pub type Frame = u64;

struct Slot {
    frame: AtomicU64,
    /// `time ^ frame`. If a reader catches a write in the middle, the halves do not match
    /// and it sees a foreign time. So the pair of words checks itself, and the audio
    /// thread needs neither barriers nor retries.
    key: AtomicU64,
}

pub struct Ring([Slot; FRAMES]);

impl Ring {
    /// A zero tag means silence at moment 0, so an empty ring is silent.
    pub const fn new() -> Self {
        Self([const { Slot { frame: AtomicU64::new(0), key: AtomicU64::new(0) } }; FRAMES])
    }

    fn slot(&self, time: i64) -> &Slot {
        // The mask keeps the index in bounds, so the check disappears in the build.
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

    /// Only while IO is stopped: a new timeline starts from zero again, and old tags
    /// would match new ones.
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
            assert_eq!(ring.get(t), t as u64 + 1000, "second reader");
            assert_eq!([ring.get(t - lap), ring.get(t + lap)], [0; 2], "another lap");
        }
        ring.clear();
        assert_eq!(ring.get(lap), 0);
    }

    #[test]
    fn torn_frame_is_silent() {
        let ring = Box::new(Ring::new());
        ring.put(7, 0x1111);
        // The writer of the next lap managed to write the frame but not the tag.
        ring.slot(7).frame.store(0x2222, Relaxed);
        assert_eq!([ring.get(7), ring.get(7 + FRAMES as i64)], [0; 2]);
    }
}

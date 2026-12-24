// SPDX-License-Identifier: Apache-2.0
//! What the audio thread and the rest see at the same time. Only atomics.

use std::cell::UnsafeCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::*};

use hitpad_dsp::FLOOR_DB;
use hitpad_dsp::ducker::DuckParams;

use crate::{Health, Link, MixParams, Playing, Snapshot};

/// 32 voices sound at once, a few more slots are needed for those fading out.
pub const MAX_VOICES: usize = 32;
pub const SLOTS: usize = MAX_VOICES + 8;

/// Who runs the mixer. The other callbacks do not touch it meanwhile.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    None = 0,
    Virtual = 1,
    Monitor = 2,
    /// Nothing to output to, but the meters in the settings must live.
    Mic = 3,
    /// The microphones that have our effect, see [`crate::effect`].
    Effect = 4,
}

pub struct Level(AtomicU32);

impl Level {
    fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }

    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
}

pub struct Shared {
    pub mix: MixCell,
    pub mic_db: Level,
    pub threshold_db: Level,
    pub duck_db: Level,
    pub monitor_db: Level,
    pub out_db: Level,
    /// NaN: not measured yet.
    pub voice_lufs: Level,
    pub speaking: AtomicBool,
    /// How many voices sound (paused ones do not count).
    pub sounding: AtomicU32,
    pub lead: AtomicU8,
    /// Gaps in the bridges since the last opening: microphone, headphones.
    pub gaps: [AtomicU32; 2],
    /// Whether new voices should wait for the headphones to open.
    pub monitor_ready: AtomicBool,
    pub slots: [SlotView; SLOTS],
    /// The audio thread does not look here.
    pub health: Mutex<Health>,
}

impl Shared {
    pub fn new(mix: &MixParams) -> Self {
        Self {
            mix: MixCell::new(mix),
            mic_db: Level::new(FLOOR_DB),
            threshold_db: Level::new(FLOOR_DB),
            duck_db: Level::new(0.0),
            monitor_db: Level::new(FLOOR_DB),
            out_db: Level::new(FLOOR_DB),
            voice_lufs: Level::new(f32::NAN),
            speaking: AtomicBool::new(false),
            sounding: AtomicU32::new(0),
            lead: AtomicU8::new(Lead::None as u8),
            gaps: Default::default(),
            monitor_ready: AtomicBool::new(false),
            slots: std::array::from_fn(|_| SlotView::default()),
            health: Mutex::new(Health { mic: Link::Off, monitor: Link::Off, virtual_out: Link::Off }),
        }
    }

    pub fn has_lead(&self) -> bool {
        self.lead.load(Acquire) != Lead::None as u8
    }

    /// The mixer stopped: the meters must not freeze at the last value.
    pub fn quiet_levels(&self) {
        for level in [&self.mic_db, &self.monitor_db, &self.out_db] {
            level.set(FLOOR_DB);
        }
        self.duck_db.set(0.0);
        self.speaking.store(false, Relaxed);
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut voices: Vec<(u32, Playing)> = self.slots.iter().filter_map(SlotView::read).collect();
        voices.sort_unstable_by_key(|v| v.0);
        let lufs = self.voice_lufs.get();
        Snapshot {
            mic_db: self.mic_db.get(),
            threshold_db: self.threshold_db.get(),
            speaking: self.speaking.load(Relaxed),
            duck_db: self.duck_db.get(),
            monitor_db: self.monitor_db.get(),
            out_db: self.out_db.get(),
            voices: voices.into_iter().map(|v| v.1).collect(),
            voice_lufs: (!lufs.is_nan()).then_some(lufs),
            health: self.health.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    /// At which frame of the file the voice with this key is.
    pub fn frame_of(&self, key: u32) -> Option<u64> {
        self.slots.iter().filter_map(SlotView::read).find(|v| v.0 == key & KEY_MASK).map(|v| v.1.frame)
    }
}

const KEY_MASK: u32 = (1 << 28) - 1;
const USED: u64 = 1 << 63;
const PAUSED: u64 = 1 << 62;
const ONLY_ME: u64 = 1 << 61;

/// The display of one voice: `id` and flags in one word, the position apart.
#[derive(Default)]
pub struct SlotView {
    meta: AtomicU64,
    frame: AtomicU64,
}

impl SlotView {
    pub fn show(&self, key: u32, v: Playing) {
        let flags = USED | if v.paused { PAUSED } else { 0 } | if v.only_me { ONLY_ME } else { 0 };
        self.frame.store(v.frame, Relaxed);
        self.meta.store(flags | ((key & KEY_MASK) as u64) << 32 | v.id as u64, Release);
    }

    pub fn clear(&self) {
        self.meta.store(0, Release);
    }

    fn read(&self) -> Option<(u32, Playing)> {
        let meta = self.meta.load(Acquire);
        let frame = self.frame.load(Acquire);
        // Another voice may have taken the slot between the reads.
        if meta & USED == 0 || self.meta.load(Relaxed) != meta {
            return None;
        }
        let v = Playing { id: meta as u32, frame, paused: meta & PAUSED != 0, only_me: meta & ONLY_ME != 0 };
        Some(((meta >> 32) as u32 & KEY_MASK, v))
    }
}

/// The mix settings. The window writes on every move of a slider, the mixer picks them up
/// at the start of a block. The fields are independent, so half old and half new for
/// one block does no harm.
pub struct MixCell {
    version: AtomicU32,
    fields: [AtomicU32; 13],
}

impl MixCell {
    pub fn new(m: &MixParams) -> Self {
        let cell = Self { version: AtomicU32::new(0), fields: Default::default() };
        cell.store(m);
        cell
    }

    pub fn store(&self, m: &MixParams) {
        let flag = |b: bool| if b { 1.0 } else { 0.0 };
        // A NaN from somebody's settings would break the smoothing for good.
        let num = |v: f32, lo: f32, hi: f32| if v.is_nan() { lo.max(0.0) } else { v.clamp(lo, hi) };
        let d = &m.duck;
        let values = [
            flag(m.mic_on),
            num(m.mic_gain_db, -60.0, 40.0),
            num(m.monitor_volume, 0.0, 1.0),
            num(m.out_volume, 0.0, 1.0),
            flag(d.enabled),
            num(d.depth_db, 0.0, 60.0),
            num(d.sensitivity, 0.0, 1.0),
            num(d.attack_ms, 1.0, 10_000.0),
            num(d.hold_ms, 0.0, 10_000.0),
            num(d.release_ms, 1.0, 10_000.0),
            flag(m.duck_monitor),
            flag(m.hear_mix),
            num(m.stop_fade_ms, 0.0, 10_000.0),
        ];
        for (cell, v) in self.fields.iter().zip(values) {
            cell.store(v.to_bits(), Relaxed);
        }
        self.version.fetch_add(1, Release);
    }

    pub fn load(&self) -> MixParams {
        let f = |i: usize| f32::from_bits(self.fields[i].load(Relaxed));
        MixParams {
            mic_on: f(0) != 0.0,
            mic_gain_db: f(1),
            monitor_volume: f(2),
            out_volume: f(3),
            duck: DuckParams {
                enabled: f(4) != 0.0,
                depth_db: f(5),
                sensitivity: f(6),
                attack_ms: f(7),
                hold_ms: f(8),
                release_ms: f(9),
            },
            duck_monitor: f(10) != 0.0,
            hear_mix: f(11) != 0.0,
            stop_fade_ms: f(12),
        }
    }

    pub fn load_if_new(&self, seen: &mut u32) -> Option<MixParams> {
        let version = self.version.load(Acquire);
        if version == *seen {
            return None;
        }
        *seen = version;
        Some(self.load())
    }
}

/// A value that passes from callback to callback. It can only be taken on the first
/// try: the audio thread must not wait.
pub struct Handoff<T> {
    busy: AtomicBool,
    cell: UnsafeCell<T>,
}

// SAFETY: only whoever has raised `busy` gets to `cell`, and that is one at a time.
unsafe impl<T: Send> Sync for Handoff<T> {}

impl<T> Handoff<T> {
    pub fn new(value: T) -> Self {
        Self { busy: AtomicBool::new(false), cell: UnsafeCell::new(value) }
    }

    pub fn try_with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        use std::sync::atomic::Ordering;
        if self.busy.swap(true, Acquire) {
            return None;
        }
        let _release = Release(&self.busy);
        // SAFETY: we raised `busy`, there are no other references until the function ends.
        Some(f(unsafe { &mut *self.cell.get() }))
    }
}

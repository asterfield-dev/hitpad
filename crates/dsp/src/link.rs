// SPDX-License-Identifier: Apache-2.0
//! The memory that joins hitpad with its effect on a microphone. Windows only, though nothing
//! here asks the system for anything.
//!
//! `crates/apo` runs inside the audio engine of Windows and adds to a voice what hitpad leaves
//! here. There is one file per microphone and one slot per stream: Windows makes a copy of the
//! effect for every program that listens, and each copy has its own pace. In a slot the sound
//! goes to the effect, and the loudness of the voice comes back. The voice itself does not:
//! any program of the person can open this file, and the switch of Windows that closes the
//! microphone to a program must keep its meaning.
//!
//! The two sides do not trust each other. Whatever stands in the memory, the effect reads only
//! inside its slot, never waits, and at worst plays a wrong sound. What it needs to go on it
//! keeps to itself, and here are only copies for hitpad.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

/// Class IDs of the effect, one for each place where it can stand. Windows finds the DLL by them,
/// hitpad finds its own entry among the effects of a microphone.
pub const STREAM_EFFECT: u128 = 0xe68283d4_eeef_4dd1_9057_f77e4a691814;
pub const RAW_EFFECT: u128 = 0xd74b2f0b_cd90_4c54_83dd_902eaa41110a;
pub const ENDPOINT_EFFECT: u128 = 0xa3d3a8b8_6f31_4441_9e45_89f7082bb6ea;

/// Stands at the start of the file: "kvMi".
const MAGIC: u32 = u32::from_le_bytes(*b"kvMi");
/// Goes up with every change of the layout. Sides of different versions ignore each other.
pub const VERSION: u32 = 1;

/// Programs that can listen to one microphone at once. The ninth hears only the voice until one
/// of them leaves.
pub const SLOTS: usize = 8;
/// Frames in the queue of a slot: 170 ms at 48 kHz, 42 ms at 192 kHz.
pub const FRAMES: usize = 8192;
/// Values of loudness that are kept: 640 ms.
const LEVELS: usize = 128;
/// Loudness is measured this many times a second.
pub const LEVELS_PER_SECOND: u32 = 200;

/// After a cut the last sample fades by this factor per frame: to nothing in about 5 ms.
const TAIL: f32 = 0.97;
/// A sound that comes back after a cut grows over this many frames.
const FADE: f32 = 240.0;

pub const SIZE: usize = size_of::<Memory>();

#[repr(C, align(64))]
pub struct Memory {
    magic: AtomicU32,
    version: AtomicU32,
    size: AtomicU32,
    /// The number the last stream got.
    turns: AtomicU32,
    slots: [Slot; SLOTS],
}

#[repr(C, align(64))]
struct Slot {
    mic: MicSide,
    app: AppSide,
    /// Mean square of the voice as bits of `f32`.
    levels: [AtomicU32; LEVELS],
    /// Left and right as bits of `f32`.
    sound: [AtomicU64; FRAMES],
}

/// Written by the effect.
#[repr(C, align(64))]
struct MicSide {
    /// The stream that took the slot, 0 for nobody.
    owner: AtomicU32,
    /// The same number once the rest is filled in.
    ready: AtomicU32,
    rate: AtomicU32,
    /// The largest block, in frames.
    block: AtomicU32,
    place: AtomicU32,
    /// How many times a sound broke off.
    gaps: AtomicU32,
    /// Frames of the voice that went by, and frames of the sound taken from the queue.
    clock: AtomicU64,
    read: AtomicU64,
    levels: AtomicU64,
}

/// Written by hitpad.
#[repr(C, align(64))]
struct AppSide {
    /// The stream this sound is for.
    turn: AtomicU32,
    /// Frames put into the queue.
    written: AtomicU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Misfit {
    /// Too short, or something else altogether.
    Foreign,
    /// Ours, but of another version.
    Version(u32),
}

/// Where in the way of the voice a copy of the effect stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Place {
    /// Last before one program, after the noise suppression of the vendor.
    Stream = 0,
    /// Before all programs that asked for a microphone without processing.
    Raw = 1,
    /// Before everything, also before the noise suppression, which may take the sounds out.
    Endpoint = 2,
}

/// What the effect says about its stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    pub rate: u32,
    pub block: u32,
    pub place: Place,
}

/// What a new file holds.
pub fn blank() -> Vec<u8> {
    let mut bytes = vec![0; SIZE];
    for (to, value) in bytes.chunks_exact_mut(4).zip([MAGIC, VERSION, SIZE as u32]) {
        to.copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

impl Memory {
    /// # Safety
    /// `start` is null or points at `len` bytes that can be read and written, are not moved or
    /// freed during `'a`, and are only touched through this type.
    pub unsafe fn at<'a>(start: *const u8, len: usize) -> Result<&'a Self, Misfit> {
        if start.is_null() || !start.cast::<Self>().is_aligned() || len < SIZE {
            return Err(Misfit::Foreign);
        }
        // SAFETY: the caller vouches for the bytes, the size and the alignment were checked, and
        // any bits make valid atomics.
        let memory = unsafe { &*start.cast::<Self>() };
        if memory.magic.load(Relaxed) != MAGIC {
            return Err(Misfit::Foreign);
        }
        match memory.version.load(Relaxed) {
            VERSION if memory.size.load(Relaxed) == SIZE as u32 => Ok(memory),
            VERSION => Err(Misfit::Foreign),
            other => Err(Misfit::Version(other)),
        }
    }

    /// Frees all slots. For when there is no audio engine and so no stream.
    pub fn free_slots(&self) {
        self.slots.iter().for_each(|slot| slot.mic.owner.store(0, Release));
    }
}

/// The side of the effect. After [`Mouth::open`] nothing here allocates, waits or panics.
pub struct Mouth<'a> {
    memory: &'a Memory,
    slot: &'a Slot,
    stream: Stream,
    /// 0 while there is no slot for us.
    turn: u32,
    clock: u64,
    read: u64,
    levels: u64,
    last: [f32; 2],
    tail: [f32; 2],
    fade: f32,
    /// Frames since the queue ran out.
    dry: u32,
}

impl<'a> Mouth<'a> {
    /// Without a free slot it waits for one in [`Mouth::pass`].
    pub fn open(memory: &'a Memory, stream: Stream) -> Self {
        let mut mouth = Self {
            memory,
            slot: &memory.slots[0],
            stream,
            turn: 0,
            clock: 0,
            read: 0,
            levels: 0,
            last: [0.0; 2],
            tail: [0.0; 2],
            fade: 1.0,
            dry: 0,
        };
        mouth.settle();
        mouth
    }

    /// Takes a free slot, if there is one. Always with a new number: what hitpad left in the slot
    /// is for the old one.
    fn settle(&mut self) {
        let is_free = |slot: &&Slot| slot.mic.owner.load(Relaxed) == 0;
        let slots = &self.memory.slots;
        if !slots.iter().any(|slot| is_free(&slot)) {
            return;
        }
        let turn = self.memory.turns.fetch_add(1, Relaxed).wrapping_add(1).max(1);
        let take = |slot: &&Slot| slot.mic.owner.compare_exchange(0, turn, AcqRel, Relaxed).is_ok();
        if let Some(slot) = slots.iter().find(take) {
            (self.slot, self.turn, self.read) = (slot, turn, 0);
            self.introduce();
        }
    }

    fn introduce(&self) {
        let mic = &self.slot.mic;
        mic.rate.store(self.stream.rate, Relaxed);
        mic.block.store(self.stream.block, Relaxed);
        mic.place.store(self.stream.place as u32, Relaxed);
        mic.gaps.store(0, Relaxed);
        mic.clock.store(self.clock, Relaxed);
        mic.read.store(self.read, Relaxed);
        mic.levels.store(self.levels, Relaxed);
        mic.ready.store(self.turn, Release);
    }

    fn is_ours(&self) -> bool {
        self.turn != 0 && self.slot.mic.owner.load(Relaxed) == self.turn
    }

    /// Whether hitpad feeds this stream.
    pub fn is_fed(&self) -> bool {
        self.slot.app.turn.load(Acquire) == self.turn && self.is_ours()
    }

    /// Whether anybody reads the loudness. A hitpad that works never lets the queue run dry for a
    /// second, not even in silence; one that crashed does.
    pub fn is_heard(&self) -> bool {
        self.dry < self.stream.rate && self.is_fed()
    }

    /// The memory this stream uses, to keep it from being paged out.
    pub fn place(&self) -> (*const u8, usize) {
        (std::ptr::from_ref(self.slot).cast(), size_of::<Slot>())
    }

    fn waiting(&self) -> usize {
        if !self.is_fed() {
            return 0;
        }
        let ready = self.slot.app.written.load(Acquire).wrapping_sub(self.read);
        // More than fits means that somebody wrote nonsense.
        if ready <= FRAMES as u64 { ready as usize } else { 0 }
    }

    /// Whether [`Mouth::pass`] would add anything.
    pub fn has_sound(&self) -> bool {
        self.tail != [0.0; 2] || self.last != [0.0; 2] || self.waiting() > 0
    }

    /// The next `frames` of the microphone went by. Calls `add` for the frames that sound.
    pub fn pass(&mut self, frames: usize, mut add: impl FnMut(usize, [f32; 2])) {
        if !self.is_ours() {
            // There was none for us, or we stood still and hitpad gave ours away.
            self.settle();
        }
        let ready = self.waiting().min(frames);
        self.dry = if ready > 0 { 0 } else { self.dry.saturating_add(frames as u32) };
        for at in 0..ready {
            // The mask keeps the index inside, so no check is left in the build.
            let bits = self.slot.sound[self.read as usize & (FRAMES - 1)].load(Relaxed);
            self.read = self.read.wrapping_add(1);
            self.last = [bits as u32, (bits >> 32) as u32].map(|bits| tame(f32::from_bits(bits)));
            let mut frame = self.last;
            if self.fade < 1.0 {
                self.fade += 1.0 / FADE;
                frame = frame.map(|x| x * self.fade);
            }
            self.emit(at, frame, &mut add);
        }
        if ready < frames && self.last != [0.0; 2] {
            // The end of a sound is silence. This is a hole in the middle of one.
            self.slot.mic.gaps.fetch_add(1, Relaxed);
            self.tail = [self.tail[0] + self.last[0], self.tail[1] + self.last[1]];
            self.last = [0.0; 2];
            self.fade = 0.0;
        }
        for at in ready..frames {
            if self.tail == [0.0; 2] {
                break;
            }
            self.emit(at, [0.0; 2], &mut add);
        }
        self.clock = self.clock.wrapping_add(frames as u64);
        if self.is_ours() {
            self.slot.mic.read.store(self.read, Release);
            self.slot.mic.clock.store(self.clock, Release);
        }
    }

    fn emit(&mut self, at: usize, mut frame: [f32; 2], add: &mut impl FnMut(usize, [f32; 2])) {
        if self.tail != [0.0; 2] {
            self.tail = self.tail.map(|x| if x.abs() > 1e-4 { x * TAIL } else { 0.0 });
            frame = [frame[0] + self.tail[0], frame[1] + self.tail[1]];
        }
        if frame != [0.0; 2] {
            add(at, frame);
        }
    }

    /// The loudness of the voice in the next 1/[`LEVELS_PER_SECOND`] s.
    pub fn say_level(&mut self, power: f32) {
        if self.is_ours() {
            self.slot.levels[self.levels as usize & (LEVELS - 1)].store(power.to_bits(), Relaxed);
            self.levels = self.levels.wrapping_add(1);
            self.slot.mic.levels.store(self.levels, Release);
        }
    }

    pub fn close(self) {
        // Only if it is still ours: `owner` goes last, then the slot is free.
        if self.is_ours() {
            self.slot.mic.ready.store(0, Relaxed);
            let _ = self.slot.mic.owner.compare_exchange(self.turn, 0, Release, Relaxed);
        }
    }
}

/// Other people can write here, so a sample is anything until it is looked at.
fn tame(x: f32) -> f32 {
    if x.is_finite() { x.clamp(-1.0, 1.0) } else { 0.0 }
}

/// The side of hitpad: one stream that somebody listens to.
pub struct Feed<'a> {
    slot: &'a Slot,
    index: usize,
    turn: u32,
    stream: Stream,
    written: u64,
    levels: u64,
}

impl<'a> Feed<'a> {
    /// Streams that wait for a sound and are not in `known`.
    pub fn find(memory: &'a Memory, known: impl Fn(usize) -> bool) -> impl Iterator<Item = Self> {
        memory.slots.iter().enumerate().filter(move |&(index, _)| !known(index)).filter_map(
            |(index, slot)| {
                let mic = &slot.mic;
                let turn = mic.ready.load(Acquire);
                let stream = Stream {
                    rate: mic.rate.load(Relaxed),
                    block: mic.block.load(Relaxed),
                    place: match mic.place.load(Relaxed) {
                        0 => Place::Stream,
                        1 => Place::Raw,
                        _ => Place::Endpoint,
                    },
                };
                let sane =
                    (8_000..=384_000).contains(&stream.rate) && (1..=FRAMES as u32).contains(&stream.block);
                if turn == 0 || mic.owner.load(Acquire) != turn || !sane {
                    return None;
                }
                // What a hitpad before us left in the queue is played to its end.
                let read = mic.read.load(Acquire);
                let left = slot.app.written.load(Relaxed);
                let ours = slot.app.turn.load(Relaxed) == turn && left.wrapping_sub(read) <= FRAMES as u64;
                let feed = Self {
                    slot,
                    index,
                    turn,
                    stream,
                    written: if ours { left } else { read },
                    levels: mic.levels.load(Acquire),
                };
                slot.app.written.store(feed.written, Release);
                slot.app.turn.store(turn, Release);
                Some(feed)
            },
        )
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn stream(&self) -> Stream {
        self.stream
    }

    /// False when the stream is closed or the slot has gone to another one.
    pub fn is_open(&self) -> bool {
        self.slot.mic.ready.load(Acquire) == self.turn && self.slot.mic.owner.load(Relaxed) == self.turn
    }

    /// Frames of the voice so far. It stands still when nobody listens.
    pub fn clock(&self) -> u64 {
        self.slot.mic.clock.load(Acquire)
    }

    pub fn gaps(&self) -> u32 {
        self.slot.mic.gaps.load(Relaxed)
    }

    /// Frames that still wait in the queue.
    pub fn waiting(&mut self) -> usize {
        let read = self.slot.mic.read.load(Acquire);
        let waiting = self.written.wrapping_sub(read);
        if waiting <= FRAMES as u64 {
            return waiting as usize;
        }
        self.written = read;
        0
    }

    /// Puts whole stereo frames into the queue. What does not fit is dropped.
    pub fn push(&mut self, stereo: &[f32]) {
        let room = FRAMES - self.waiting();
        for frame in stereo.chunks_exact(2).take(room) {
            let bits = frame[0].to_bits() as u64 | (frame[1].to_bits() as u64) << 32;
            self.slot.sound[self.written as usize & (FRAMES - 1)].store(bits, Relaxed);
            self.written = self.written.wrapping_add(1);
        }
        self.slot.app.written.store(self.written, Release);
    }

    /// The loudness of the voice since the last call, mean squares in order.
    pub fn levels(&mut self, mut hear: impl FnMut(f32)) {
        let made = self.slot.mic.levels.load(Acquire);
        let new = made.wrapping_sub(self.levels);
        if new > LEVELS as u64 {
            // Slept too long: the newest half cannot be overwritten while we read it.
            self.levels = made.wrapping_sub(LEVELS as u64 / 2);
        }
        while self.levels != made {
            let bits = self.slot.levels[self.levels as usize & (LEVELS - 1)].load(Relaxed);
            let power = f32::from_bits(bits);
            hear(if power.is_finite() { power.max(0.0) } else { 0.0 });
            self.levels = self.levels.wrapping_add(1);
        }
    }

    /// hitpad has no more to say. What is still in the queue fades out at once, and the effect
    /// goes back to doing nothing. After a crash nobody says this: the queue plays to its end.
    pub fn stop(&self) {
        let _ = self.slot.app.turn.compare_exchange(self.turn, 0, Release, Relaxed);
    }
}

/// Frees the slots of streams that do not move. A crash of the audio engine leaves them, and
/// turning off the computer may. A program that keeps its microphone on pause looks the same: its
/// stream takes another slot when it goes on.
#[derive(Default)]
pub struct Broom {
    /// Who has the slot, where the clock stood, and how many looks ago it moved.
    seen: [(u32, u64, u32); SLOTS],
}

impl Broom {
    /// Call it at an even pace. A slot goes when it looks the same `looks` times.
    pub fn sweep(&mut self, memory: &Memory, looks: u32) {
        for (slot, seen) in memory.slots.iter().zip(&mut self.seen) {
            let (owner, clock) = (slot.mic.owner.load(Acquire), slot.mic.clock.load(Relaxed));
            if owner == 0 || (owner, clock) != (seen.0, seen.1) {
                *seen = (owner, clock, 0);
                continue;
            }
            seen.2 += 1;
            if seen.2 >= looks {
                let _ = slot.mic.owner.compare_exchange(owner, 0, Release, Relaxed);
                *seen = Default::default();
            }
        }
    }
}

/// Where the clock of each slot stands, `None` where no stream was or it has closed. To see from
/// outside whether one moves.
pub fn clocks(memory: &Memory) -> [Option<u64>; SLOTS] {
    std::array::from_fn(|i| {
        let mic = &memory.slots[i].mic;
        (mic.ready.load(Acquire) != 0).then(|| mic.clock.load(Relaxed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file in memory, aligned like a mapped one.
    struct File(Vec<u64>);

    impl File {
        fn new() -> Self {
            let mut file = Self(vec![0; SIZE / 8 + 8]);
            let (to, len) = (file.start(), SIZE);
            // SAFETY: the vector is longer than the image.
            unsafe { std::ptr::copy_nonoverlapping(blank().as_ptr(), to, len) };
            file
        }

        fn start(&mut self) -> *mut u8 {
            let start = self.0.as_mut_ptr().cast::<u8>();
            start.wrapping_add(start.align_offset(64))
        }

        fn memory(&mut self) -> &Memory {
            // SAFETY: the vector lives as long as the borrow.
            unsafe { Memory::at(self.start(), SIZE) }.unwrap()
        }
    }

    const STREAM: Stream = Stream { rate: 48_000, block: 480, place: Place::Stream };

    fn ramp(from: usize, frames: usize) -> Vec<f32> {
        (from..from + frames).flat_map(|i| [i as f32 * 1e-5 + 1e-3, -(i as f32) * 1e-5 - 1e-3]).collect()
    }

    fn pass(mouth: &mut Mouth, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        mouth.pass(frames, |at, frame| out[at * 2..][..2].copy_from_slice(&frame));
        out
    }

    #[test]
    fn refuses_what_is_not_ours() {
        let mut file = File::new();
        let start = file.start();
        // SAFETY: the vector outlives the calls.
        let open = |at: *mut u8, len| unsafe { Memory::at(at, len) }.err();
        assert_eq!(open(start, SIZE), None);
        assert_eq!(open(start, SIZE - 1), Some(Misfit::Foreign));
        assert_eq!(open(std::ptr::null_mut(), SIZE), Some(Misfit::Foreign));
        assert_eq!(open(start.wrapping_add(4), SIZE), Some(Misfit::Foreign));
        file.memory().version.store(VERSION + 1, Relaxed);
        assert_eq!(open(start, SIZE), Some(Misfit::Version(VERSION + 1)));
        file.0.fill(0);
        assert_eq!(open(start, SIZE), Some(Misfit::Foreign));
    }

    #[test]
    fn sound_arrives_in_order_and_whole() {
        let mut file = File::new();
        let memory = file.memory();
        let mut mouth = Mouth::open(memory, STREAM);
        assert!(pass(&mut mouth, 480).iter().all(|&x| x == 0.0));
        let mut feed = Feed::find(memory, |_| false).next().unwrap();
        assert_eq!((feed.stream(), feed.clock(), feed.index()), (STREAM, 480, 0));
        let mut heard = Vec::new();
        for block in 0..100 {
            feed.push(&ramp(block * 480, 480));
            assert_eq!(feed.waiting(), 480);
            heard.extend(pass(&mut mouth, 480));
            assert_eq!(feed.waiting(), 0);
        }
        assert_eq!(heard, ramp(0, 48_000));
        assert_eq!(feed.gaps(), 0);
    }

    #[test]
    fn a_cut_fades_and_is_counted_once() {
        let mut file = File::new();
        let memory = file.memory();
        let mut mouth = Mouth::open(memory, STREAM);
        let mut feed = Feed::find(memory, |_| false).next().unwrap();
        feed.push(&[0.5; 200]);
        let mut heard = pass(&mut mouth, 480);
        heard.extend(pass(&mut mouth, 480));
        assert_eq!(heard[..200], [0.5; 200]);
        assert!(!mouth.has_sound());
        feed.push(&[0.5; 960]);
        heard.extend(pass(&mut mouth, 480));
        let left: Vec<f32> = heard.iter().step_by(2).copied().collect();
        let jump = left.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.02, "{jump}");
        assert_eq!(left.last(), Some(&0.5));
        // The end of the last block is not a cut yet: the next pass will tell.
        assert_eq!(feed.gaps(), 1);
        // Silence at the end of a sound is no cut.
        feed.push(&[0.0; 960]);
        pass(&mut mouth, 480);
        pass(&mut mouth, 480);
        assert_eq!(feed.gaps(), 1);
    }

    #[test]
    fn nonsense_is_never_louder_than_full_scale() {
        let mut file = File::new();
        let memory = file.memory();
        let mut mouth = Mouth::open(memory, STREAM);
        let mut feed = Feed::find(memory, |_| false).next().unwrap();
        feed.push(&[f32::NAN, f32::INFINITY, 7.0, -1e30]);
        assert_eq!(pass(&mut mouth, 2), [0.0, 0.0, 1.0, -1.0]);
        for written in [u64::MAX, 1 << 63, FRAMES as u64 + 100] {
            memory.slots[0].app.written.store(written, Relaxed);
            pass(&mut mouth, 4000);
            assert!(pass(&mut mouth, 480).iter().all(|&x| x == 0.0), "{written}");
        }
        // hitpad finds its place again.
        feed.push(&[0.25; 20]);
        assert_eq!(pass(&mut mouth, 10)[18..], [0.25 * mouth.fade; 2]);
    }

    #[test]
    fn a_new_hitpad_goes_on_where_the_old_one_stopped() {
        let mut file = File::new();
        let memory = file.memory();
        let mut mouth = Mouth::open(memory, STREAM);
        let mut old = Feed::find(memory, |_| false).next().unwrap();
        old.push(&ramp(0, 100));
        let mut new = Feed::find(memory, |_| false).next().unwrap();
        assert_eq!(new.waiting(), 100);
        new.push(&ramp(100, 100));
        assert_eq!(pass(&mut mouth, 200), ramp(0, 200));
        assert!(Feed::find(memory, |index| index == 0).next().is_none());
    }

    #[test]
    fn nothing_is_measured_for_a_hitpad_that_left() {
        let mut file = File::new();
        let memory = file.memory();
        let mut mouth = Mouth::open(memory, STREAM);
        assert!(!mouth.is_heard());
        let mut feed = Feed::find(memory, |_| false).next().unwrap();
        feed.push(&[0.5; 960]);
        pass(&mut mouth, 480);
        assert!(mouth.is_heard());
        // It crashed.
        (0..100).for_each(|_| _ = pass(&mut mouth, 480));
        assert!(!mouth.is_heard());
        // It is back, and then it stops as it should, in the middle of a sound.
        feed.push(&[0.5; 960 * 2]);
        pass(&mut mouth, 480);
        assert!(mouth.is_heard());
        feed.stop();
        let tail = pass(&mut mouth, 480);
        assert!(!mouth.is_heard() && tail[0] > 0.4 && tail[958] == 0.0);
        assert!(!mouth.has_sound());
    }

    #[test]
    fn a_stream_without_a_slot_waits_for_one() {
        let mut file = File::new();
        let memory = file.memory();
        let mut all: Vec<_> = (0..SLOTS).map(|_| Mouth::open(memory, STREAM)).collect();
        assert_eq!(Feed::find(memory, |_| false).count(), SLOTS);
        let mut late = Mouth::open(memory, STREAM);
        assert!(!late.is_ours() && !late.is_fed());
        assert_eq!(pass(&mut late, 480), [0.0; 960]);
        late.say_level(0.5);
        let feed = Feed::find(memory, |_| false).nth(1).unwrap();
        all.remove(1).close();
        assert!(!feed.is_open());
        pass(&mut late, 480);
        let mut feed = Feed::find(memory, |index| index != 1).next().unwrap();
        feed.push(&ramp(0, 480));
        assert_eq!(pass(&mut late, 480), ramp(0, 480));
        // One that never got a slot leaves those of the others alone.
        Mouth::open(memory, STREAM).close();
        assert!(all.iter().all(Mouth::is_ours) && late.is_ours());
    }

    #[test]
    fn streams_that_stand_still_make_room() {
        let mut file = File::new();
        let memory = file.memory();
        let mut all: Vec<_> = (0..SLOTS).map(|_| Mouth::open(memory, STREAM)).collect();
        // This one was cut off before it could say who it is.
        memory.slots[5].mic.ready.store(0, Relaxed);
        let mut paused = Feed::find(memory, |_| false).next().unwrap();
        paused.push(&[0.5; 960]);
        let mut broom = Broom::default();
        for _ in 0..=10 {
            all[1..5].iter_mut().for_each(|mouth| _ = pass(mouth, 480));
            assert!(all.iter().all(Mouth::is_ours));
            broom.sweep(memory, 10);
        }
        let left: Vec<_> = (0..SLOTS).filter(|&i| all[i].is_ours()).collect();
        assert_eq!(left, [1, 2, 3, 4]);
        assert!(!paused.is_open());
        // It goes on in the same slot, without what was meant for it before.
        assert_eq!(pass(&mut all[0], 480), [0.0; 960]);
        assert!(all[0].is_ours() && !all[0].is_fed());
        let mut feed = Feed::find(memory, |index| index != 0).next().unwrap();
        feed.push(&ramp(0, 480));
        assert_eq!(pass(&mut all[0], 480), ramp(0, 480));
        memory.free_slots();
        assert_eq!(Feed::find(memory, |_| false).count(), 0);
    }

    #[test]
    fn levels_come_back() {
        let mut file = File::new();
        let memory = file.memory();
        let mut mouth = Mouth::open(memory, STREAM);
        let mut feed = Feed::find(memory, |_| false).next().unwrap();
        let mut heard = Vec::new();
        for i in 0..100 {
            mouth.say_level(i as f32);
        }
        feed.levels(|x| heard.push(x));
        assert_eq!(heard, (0..100).map(|i| i as f32).collect::<Vec<_>>());
        // After a long sleep only the newest.
        for i in 0..1000 {
            mouth.say_level(if i == 999 { f32::NAN } else { i as f32 });
        }
        heard.clear();
        feed.levels(|x| heard.push(x));
        assert_eq!((heard.len(), heard[0], heard[63]), (64, 936.0, 0.0));
    }

    /// Two threads and a third that writes noise all over the file.
    #[test]
    fn noise_in_the_memory_does_no_harm() {
        let mut file = File::new();
        let memory = file.memory();
        let mouth = Mouth::open(memory, STREAM);
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut seed = 1u32;
                while !stop.load(Relaxed) {
                    let slot = &memory.slots[seed as usize % SLOTS];
                    let mut next = || {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        seed ^ seed >> 13
                    };
                    slot.mic.owner.store(next() % 3, Relaxed);
                    slot.app.turn.store(next() % 3, Relaxed);
                    slot.app.written.store((next() as u64) << (next() % 40), Relaxed);
                    slot.sound[next() as usize % FRAMES]
                        .store((next() as u64) << 32 | next() as u64, Relaxed);
                }
            });
            let mut mouth = mouth;
            for _ in 0..20_000 {
                mouth.pass(480, |at, frame| assert!(at < 480 && frame.iter().all(|x| x.abs() <= 3.0)));
                mouth.say_level(0.5);
                Feed::find(memory, |_| false).for_each(|mut feed| {
                    feed.push(&[0.1; 64]);
                    feed.levels(|x| assert!(x >= 0.0));
                });
            }
            stop.store(true, Relaxed);
        });
    }
}

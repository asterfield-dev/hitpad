// SPDX-License-Identifier: Apache-2.0
//! Plays into the real microphones of the person, through the effect in `crates/apo` (Windows).
//!
//! The effect adds our sounds to a voice that goes its own way, so while hitpad is silent nothing
//! has to run here. While a sound plays, and for half a minute after it, there are two threads:
//!
//! - `hitpad-effect` runs the mixer by the clock of the computer, like the callback of a leading
//!   device, and keeps the queues of all listeners full. The rules of a callback hold for it;
//! - `hitpad-links` finds programs that have begun to listen, allocates what each of them needs
//!   and frees what those that left had.
//!
//! Each listener has the clock of its microphone, so there is a bridge in front of each queue.
//!
//! Where the vendor of a sound card has effects of its own, ours may stand twice in the way to
//! one program: close to it and at the microphone. Then only the closer one gets the sounds.

use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use hitpad_dsp::RATE;
use hitpad_dsp::bridge::{BridgeRx, BridgeTx, bridge};
use hitpad_dsp::link::{Broom, FRAMES, Feed, Memory, Place};
use hitpad_dsp::ring::{Consumer, Producer, ring};

use crate::Loss;
use crate::devices::OutFn;
use crate::shared::Handoff;

/// The mixer is asked for 5 ms at a time.
pub const BLOCK: usize = RATE as usize / 200;
/// How often to look for new listeners. A sound that already plays reaches them this much late.
const LOOK: Duration = Duration::from_millis(50);
/// After this many looks the slot of a stream that stands still is given to others: a second.
const DEAD: u32 = 20;
const LISTENERS: usize = 32;
/// Blocks after which a microphone that does not move is not listened to any more.
const STILL: u32 = 40;
/// Change of the gain per frame when a listener gets the sounds or loses them: 10 ms at 48 kHz.
const FADE: f32 = 1.0 / 480.0;

/// Where the loudness of the voice goes: which microphone, and the mean square of 5 ms.
pub type HearFn = Box<dyn FnMut(u64, f32) + Send>;

pub struct Stream {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

/// `paths`: the files of the effect, one for each microphone that has it.
pub fn open(paths: &[PathBuf], out: OutFn, hear: HearFn) -> Result<Stream, Loss> {
    let mut why = Loss::NotFound;
    let mut files = Vec::new();
    for path in paths {
        match File::open(path) {
            Ok(file) => files.push(Arc::new(file)),
            // One microphone that is broken must not silence the others.
            Err(loss) => why = loss,
        }
    }
    if files.is_empty() {
        return Err(why);
    }
    let (mut scout, mut player) = pair(files, out, hear);
    // Before the first block, so that a program that already listens misses nothing.
    scout.look();
    let stop = Arc::new(AtomicBool::new(false));
    let mut stream = Stream { stop: stop.clone(), threads: Vec::new() };
    let stopped = stop.clone();
    let threads = [
        Builder::new().name("hitpad-effect".into()).spawn(move || {
            let _priority = Priority::raise();
            player.run(&stopped);
        }),
        Builder::new().name("hitpad-links".into()).spawn(move || {
            while !stop.load(Relaxed) {
                std::thread::park_timeout(LOOK);
                scout.look();
            }
        }),
    ];
    for thread in threads {
        // Dropping `stream` stops the one that did start.
        stream.threads.push(thread.map_err(|e| Loss::Other(e.to_string()))?);
    }
    Ok(stream)
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        for thread in self.threads.drain(..) {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn pair(files: Vec<Arc<File>>, out: OutFn, hear: HearFn) -> (Scout, Player) {
    let (new_tx, new_rx) = ring(LISTENERS);
    let (gone_tx, gone_rx) = ring(LISTENERS * 2);
    let player = Player {
        out,
        hear,
        new: new_rx,
        gone: gone_tx,
        listeners: [const { None }; LISTENERS],
        block: [0.0; BLOCK * 2],
        spare: [0.0; BLOCK * 2],
    };
    let files = files.into_iter().map(|file| (file, Broom::default())).collect();
    (Scout { files, known: Vec::new(), new: new_tx, gone: gone_rx }, player)
}

/// One program that listens to one microphone.
struct Listener {
    feed: Feed<'static>,
    /// `feed` looks into it.
    _file: Arc<File>,
    /// Number of the file and of the slot in it.
    slot: (usize, usize),
    mic: u64,
    tx: BridgeTx,
    rx: BridgeRx,
    /// How many frames to keep in the queue.
    reserve: usize,
    gaps: u32,
    clock: u64,
    /// Blocks since the clock moved.
    still: u32,
    /// Another copy of the effect, closer to the program, has the sounds already.
    covered: bool,
    gain: f32,
}

impl Listener {
    fn new(feed: Feed<'static>, file: Arc<File>, at: usize) -> Self {
        let stream = feed.stream();
        // The microphone takes a whole block at once, and we come every 5 ms, give or take.
        let reserve = stream.block as usize + stream.rate as usize / 125;
        let (tx, rx) = bridge(2, RATE, stream.rate, BLOCK as f32 * 1000.0 / RATE as f32 * 1.25 + 2.0);
        Self {
            slot: (at, feed.index()),
            // Noise suppression changes the loudness, so before it and after it are two microphones.
            mic: file.id ^ (stream.place as u64) << 1,
            _file: file,
            tx,
            rx,
            reserve: reserve.min(FRAMES),
            gaps: feed.gaps(),
            clock: feed.clock(),
            still: 0,
            covered: false,
            gain: 1.0,
            feed,
        }
    }

    fn moves(&self) -> bool {
        self.still < STILL
    }

    /// Tops up the queue, with silence for one that is covered.
    fn serve(&mut self, spare: &mut [f32]) {
        let gaps = self.feed.gaps();
        if gaps != self.gaps {
            // We came too late. Better a little later than with a hole.
            self.gaps = gaps;
            self.reserve = (self.reserve + self.reserve / 4).min(FRAMES);
        }
        let mut left = self.reserve.saturating_sub(self.feed.waiting());
        while left > 0 {
            let n = left.min(spare.len() / 2);
            left -= n;
            self.rx.pull(&mut spare[..n * 2], left);
            let goal = if self.covered { 0.0 } else { 1.0 };
            if self.gain != goal || self.covered {
                for frame in spare[..n * 2].chunks_exact_mut(2) {
                    self.gain += (goal - self.gain).clamp(-FADE, FADE);
                    frame.iter_mut().for_each(|x| *x *= self.gain);
                }
            }
            self.feed.push(&spare[..n * 2]);
        }
    }
}

struct Player {
    out: OutFn,
    hear: HearFn,
    new: Consumer<Box<Listener>>,
    gone: Producer<Box<Listener>>,
    listeners: [Option<Box<Listener>>; LISTENERS],
    block: [f32; BLOCK * 2],
    spare: [f32; BLOCK * 2],
}

impl Player {
    fn run(&mut self, stop: &AtomicBool) {
        let start = Instant::now();
        let mut done = 0u64;
        while !stop.load(Relaxed) {
            let due = start.elapsed().as_micros() as u64 / 5000;
            // After a sleep of the computer there is nothing to catch up with.
            if due > done + 40 {
                done = due - 1;
            }
            self.turn((due - done) as usize);
            done = due;
            let next = Duration::from_millis((due + 1) * 5);
            std::thread::sleep(next.saturating_sub(start.elapsed()));
        }
        // The effect has nothing to do until the next sound.
        self.listeners.iter().flatten().for_each(|listener| listener.feed.stop());
    }

    /// The next `blocks` blocks. No allocation, no waiting, no panic.
    fn turn(&mut self, blocks: usize) {
        while let Some(new) = self.new.pop() {
            // The scout gives out no more than there are places.
            match self.listeners.iter_mut().find(|place| place.is_none()) {
                Some(place) => *place = Some(new),
                None => self.throw_out(new),
            }
        }
        for at in 0..LISTENERS {
            if let Some(listener) = self.listeners[at].take_if(|listener| !listener.feed.is_open()) {
                self.throw_out(listener);
            }
        }
        // First the voice, so that the block already gives way to it.
        self.listen(blocks as u32);
        for left in (0..blocks).rev() {
            (self.out)(&mut self.block, left * BLOCK);
            self.listeners.iter_mut().flatten().for_each(|listener| listener.tx.push(&self.block));
        }
        self.listeners.iter_mut().flatten().for_each(|listener| listener.serve(&mut self.spare));
    }

    /// Finds out who listens, and takes the loudness of the voice from the first microphone that
    /// somebody listens to.
    fn listen(&mut self, blocks: u32) {
        // One bit for each file: programs that already get the sounds close to them.
        let mut close = 0u64;
        for listener in self.listeners.iter_mut().flatten() {
            let clock = listener.feed.clock();
            listener.still = if clock == listener.clock { listener.still.saturating_add(blocks) } else { 0 };
            listener.clock = clock;
            if listener.moves() && listener.feed.stream().place != Place::Endpoint {
                close |= 1 << (listener.slot.0 % 64);
            }
        }
        let mut found = false;
        for listener in self.listeners.iter_mut().flatten() {
            let at_mic = listener.feed.stream().place == Place::Endpoint;
            listener.covered = at_mic && close & 1 << (listener.slot.0 % 64) != 0;
            let chosen = !found && listener.moves() && !listener.covered;
            found |= chosen;
            let (hear, mic) = (&mut self.hear, listener.mic);
            listener.feed.levels(|power| {
                if chosen {
                    hear(mic, power);
                }
            });
        }
    }

    fn throw_out(&mut self, listener: Box<Listener>) {
        if let Err(listener) = self.gone.push(listener) {
            // Cannot happen by the sizes of the queues. A leak is better than a free here.
            std::mem::forget(listener);
        }
    }
}

struct Scout {
    files: Vec<(Arc<File>, Broom)>,
    known: Vec<(usize, usize)>,
    new: Producer<Box<Listener>>,
    gone: Consumer<Box<Listener>>,
}

impl Scout {
    fn look(&mut self) {
        while let Some(gone) = self.gone.pop() {
            self.known.retain(|&slot| slot != gone.slot);
        }
        for (at, (file, broom)) in self.files.iter_mut().enumerate() {
            broom.sweep(file.memory(), DEAD);
            let room = LISTENERS.saturating_sub(self.known.len());
            let known = &self.known;
            let found: Vec<_> =
                Feed::find(file.memory(), |slot| known.contains(&(at, slot))).take(room).collect();
            for feed in found {
                let listener = Box::new(Listener::new(feed, file.clone(), at));
                let slot = listener.slot;
                if self.new.push(listener).is_ok() {
                    self.known.push(slot);
                }
            }
        }
    }
}

/// The memory of one microphone.
struct File {
    memory: NonNull<Memory>,
    /// Stays the same for a microphone, so that the speech detector keeps what it has learned.
    id: u64,
    /// Holds the lock that keeps out a hitpad of another person at the same computer.
    #[cfg(windows)]
    _file: std::fs::File,
}

// SAFETY: `Memory` is made of atomics, the address does not change.
unsafe impl Send for File {}
// SAFETY: as above.
unsafe impl Sync for File {}

impl File {
    /// Whoever takes the memory keeps the `Arc` as long.
    fn memory(self: &Arc<Self>) -> &'static Memory {
        // SAFETY: the memory lives as long as `self`, and [`Listener`] holds that next to the
        // only thing that keeps the reference.
        unsafe { &*self.memory.as_ptr() }
    }

    #[cfg(windows)]
    fn id(path: &Path) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        path.hash(&mut hasher);
        // 0 is "none yet" for the mixer.
        hasher.finish() | 1
    }

    #[cfg(not(windows))]
    fn open(_: &Path) -> Result<Self, Loss> {
        Err(Loss::NotFound)
    }

    #[cfg(windows)]
    fn open(path: &Path) -> Result<Self, Loss> {
        use hitpad_dsp::link::{Misfit, SIZE, blank};
        use std::io::{ErrorKind, Seek, SeekFrom, Write};
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE,
        };

        /// Read and write the data, read the attributes and wait: all that the rights of the
        /// file give to a person.
        const ACCESS: u32 = 0x0012_0083;
        let other = |e: &dyn std::fmt::Display| Loss::Other(e.to_string());
        let lost =
            |e: std::io::Error| if e.kind() == ErrorKind::NotFound { Loss::NotFound } else { other(&e) };
        // Shared with everybody (the default), or the effect could not open it.
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .access_mode(ACCESS)
            .open(path)
            .map_err(lost)?;
        file.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => Loss::Busy,
            std::fs::TryLockError::Error(e) => other(&e),
        })?;
        let mut whole = file.metadata().map_err(lost)?.len() == SIZE as u64;
        loop {
            if !whole {
                // Somebody wrote nonsense over it. Everybody may, so it is ours to mend.
                file.set_len(SIZE as u64).map_err(lost)?;
                file.seek(SeekFrom::Start(0)).map_err(lost)?;
                file.write_all(&blank()).map_err(lost)?;
            }
            // SAFETY: the handle is open, and the section keeps the file after it is closed.
            let start = unsafe {
                let handle = HANDLE(file.as_raw_handle());
                let section =
                    CreateFileMappingW(handle, None, PAGE_READWRITE, 0, 0, None).map_err(|e| other(&e))?;
                let view = MapViewOfFile(section, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE);
                let _ = CloseHandle(section);
                view.Value.cast::<u8>()
            };
            if start.is_null() {
                return Err(lost(std::io::Error::last_os_error()));
            }
            // SAFETY: the view is `SIZE` bytes long and stays until `drop`.
            match unsafe { Memory::at(start, SIZE) } {
                Ok(memory) => return Ok(Self { memory: memory.into(), id: Self::id(path), _file: file }),
                Err(misfit) => {
                    unmap(start.cast());
                    if let Misfit::Version(version) = misfit {
                        return Err(Loss::Other(format!("the effect is of another version, {version}")));
                    }
                    if !whole {
                        return Err(Loss::Other("cannot mend the file of the effect".into()));
                    }
                    whole = false;
                }
            }
        }
    }
}

#[cfg(windows)]
impl Drop for File {
    fn drop(&mut self) {
        unmap(self.memory.as_ptr().cast());
    }
}

#[cfg(windows)]
fn unmap(start: *mut std::ffi::c_void) {
    use windows::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
    // SAFETY: `start` came from MapViewOfFile, and nobody looks there any more.
    let _ = unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: start }) };
}

/// The thread comes before ordinary ones, as the threads of the devices do.
struct Priority(#[cfg(windows)] Option<windows::Win32::Foundation::HANDLE>);

impl Priority {
    #[cfg(not(windows))]
    fn raise() -> Self {
        Self()
    }

    #[cfg(windows)]
    fn raise() -> Self {
        use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        // SAFETY: a call without conditions; without the priority we go on as we are.
        Self(unsafe { AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut 0) }.ok())
    }
}

#[cfg(windows)]
impl Drop for Priority {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            // SAFETY: the handle is from the call in `raise`, on the same thread.
            let _ = unsafe { windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

/// Gives the loudness to the mixer. If somebody else holds it, that is skipped.
pub fn hear(core: Arc<Handoff<crate::pump::Core>>) -> HearFn {
    Box::new(move |mic, power| _ = core.try_with(|core| core.hear_level(mic, power)))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use hitpad_dsp::link::{Mouth, SIZE, SLOTS, Stream, blank};

    use super::*;
    use crate::tests::realtime;

    /// Memory without a file, for good.
    fn file(id: u64) -> Arc<File> {
        let words = vec![0u64; SIZE / 8 + 8].leak();
        let start = words.as_mut_ptr().cast::<u8>();
        let start = start.wrapping_add(start.align_offset(64));
        // SAFETY: leaked, and long enough for the image at any alignment.
        let memory = unsafe {
            std::ptr::copy_nonoverlapping(blank().as_ptr(), start, SIZE);
            Memory::at(start, SIZE).unwrap()
        };
        Arc::new(File {
            memory: memory.into(),
            id,
            #[cfg(windows)]
            _file: std::fs::File::open(std::env::current_exe().unwrap()).unwrap(),
        })
    }

    /// Takes blocks as the effect does, by a clock of its own.
    struct Mic {
        mouth: Mouth<'static>,
        rate: f64,
        block: usize,
        clock: f64,
        heard: Vec<f32>,
    }

    impl Mic {
        fn new(file: &Arc<File>, rate: u32, block: usize, drift: f64) -> Self {
            Self::at(file, rate, block, drift, Place::Stream)
        }

        fn at(file: &Arc<File>, rate: u32, block: usize, drift: f64, place: Place) -> Self {
            let stream = Stream { rate, block: block as u32, place };
            let mouth = Mouth::open(file.memory(), stream);
            Self { mouth, rate: rate as f64 * (1.0 + drift), block, clock: 0.0, heard: Vec::new() }
        }

        fn until(&mut self, seconds: f64) {
            while self.clock + self.block as f64 <= seconds * self.rate {
                self.clock += self.block as f64;
                let at = self.heard.len();
                self.heard.resize(at + self.block, 0.0);
                self.mouth.pass(self.block, |i, frame| self.heard[at + i] = frame[0]);
                self.mouth.say_level(0.25);
            }
        }

        fn max_jump(&self) -> f32 {
            self.heard.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
        }
    }

    /// A tone of 440 Hz from the mixer, and where the loudness goes.
    fn tone(files: Vec<Arc<File>>) -> (Scout, Player, Receiver<(u64, f32)>) {
        let mut at = 0usize;
        let out = move |block: &mut [f32], _| {
            for frame in block.chunks_exact_mut(2) {
                frame.fill((at as f32 * 440.0 / RATE as f32 * std::f32::consts::TAU).sin() * 0.5);
                at = (at + 1) % (RATE as usize);
            }
        };
        let (tx, rx) = channel();
        let (scout, player) =
            pair(files, Box::new(out), Box::new(move |mic, power| tx.send((mic, power)).unwrap()));
        (scout, player, rx)
    }

    #[test]
    fn every_listener_hears_a_whole_sound_at_its_own_pace() {
        let files = vec![file(1), file(3)];
        let mut mics = [
            Mic::new(&files[0], 48_000, 480, 2e-4),
            Mic::new(&files[0], 44_100, 441, -2e-4),
            Mic::new(&files[1], 16_000, 160, 0.0),
            Mic::new(&files[1], 192_000, 1920, 1e-4),
        ];
        let (mut scout, mut player, _levels) = tone(files);
        scout.look();
        for block in 1..=4000 {
            player.turn(1);
            mics.iter_mut().for_each(|mic| mic.until(block as f64 * 0.005 + 0.001));
        }
        for mic in &mics {
            // A step of the tone itself, and a little for the end of the first silence.
            let step = 0.5 * 440.0 * std::f32::consts::TAU / mic.rate as f32;
            assert!(mic.max_jump() < step * 1.1, "{} Hz: {}", mic.rate, mic.max_jump());
            let start = mic.heard.iter().position(|x| x.abs() > 0.1).unwrap() as f64 / mic.rate;
            assert!(start < 0.045, "{} Hz: heard after {start} s", mic.rate);
            let tail = &mic.heard[mic.heard.len() / 2..];
            let power = tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32;
            assert!((power - 0.125).abs() < 0.003, "{} Hz: {power}", mic.rate);
        }
        for listener in player.listeners.iter().flatten() {
            assert_eq!(listener.feed.gaps(), 0);
        }
    }

    #[test]
    fn a_thread_that_comes_late_learns_to_keep_more() {
        let files = vec![file(1)];
        let mut mic = Mic::new(&files[0], 48_000, 480, 0.0);
        let (mut scout, mut player, _levels) = tone(files);
        scout.look();
        let mut late = Vec::new();
        for second in 0..20 {
            for block in 1..=200 {
                // Every so often it sleeps 25 ms instead of 5.
                if block % 50 >= 45 {
                    continue;
                }
                player.turn(if block % 50 == 0 { 6 } else { 1 });
                mic.until(second as f64 + block as f64 * 0.005);
            }
            late.push(player.listeners[0].as_ref().unwrap().feed.gaps());
        }
        assert_eq!(late[10], late[19], "{late:?}");
    }

    #[test]
    fn listeners_come_and_go() {
        let files = vec![file(1)];
        let (mut scout, mut player, _levels) = tone(files.clone());
        let mut first = Mic::new(&files[0], 48_000, 480, 0.0);
        scout.look();
        realtime_turn(&mut player);
        assert_eq!(player.listeners.iter().flatten().count(), 1);
        let second = Mic::new(&files[0], 48_000, 480, 0.0);
        scout.look();
        realtime_turn(&mut player);
        assert_eq!(player.listeners.iter().flatten().count(), 2);
        first.mouth.close();
        let raw = Stream { rate: 8000, block: 80, place: Place::Raw };
        first.mouth = Mouth::open(files[0].memory(), raw);
        realtime_turn(&mut player);
        assert_eq!(player.listeners.iter().flatten().count(), 1);
        scout.look();
        realtime_turn(&mut player);
        assert!(player.listeners.iter().flatten().any(|listener| listener.feed.stream() == raw));
        assert_eq!(scout.known.len(), 2);
        drop(second);
    }

    #[test]
    fn what_a_crash_left_makes_room_for_the_living() {
        let files = vec![file(1)];
        let stream = Stream { rate: 48_000, block: 480, place: Place::Stream };
        (0..SLOTS).for_each(|_| _ = Mouth::open(files[0].memory(), stream));
        let mut mic = Mic::new(&files[0], 48_000, 480, 0.0);
        let (mut scout, mut player, levels) = tone(files);
        for block in 0..600 {
            if block % 10 == 0 {
                scout.look();
            }
            player.turn(1);
            mic.until(block as f64 * 0.005);
        }
        let start = mic.heard.iter().position(|x| x.abs() > 0.1).unwrap();
        assert!((45_000..55_000).contains(&start), "{start}");
        assert_eq!(player.listeners.iter().flatten().count(), 1);
        assert_eq!(scout.known.len(), 1);
        assert!(levels.try_iter().count() > 150);
    }

    #[test]
    fn a_program_never_hears_a_sound_twice() {
        let files = vec![file(1), file(3)];
        let mut near = Mic::new(&files[0], 48_000, 480, 0.0);
        let mut far = Mic::at(&files[0], 48_000, 480, 0.0, Place::Endpoint);
        let mut other = Mic::at(&files[1], 48_000, 480, 0.0, Place::Endpoint);
        let (mut scout, mut player, levels) = tone(files);
        scout.look();
        for block in 1..=600 {
            player.turn(1);
            let now = block as f64 * 0.005 + 0.001;
            // For the first second and the last one nobody listens close to the program.
            if (200..400).contains(&block) {
                near.clock = near.clock.max((now - 0.01) * 48_000.0);
                near.until(now);
            }
            far.until(now);
            other.until(now);
        }
        let loud = |heard: &[f32], from: f64, to: f64| {
            let part = &heard[(from * 48_000.0) as usize..(to * 48_000.0) as usize];
            part.iter().map(|x| x * x).sum::<f32>() / part.len() as f32
        };
        assert!((loud(&far.heard, 0.5, 0.95) - 0.125).abs() < 0.002);
        assert_eq!(loud(&far.heard, 1.1, 2.0), 0.0);
        assert!((loud(&far.heard, 2.3, 2.9) - 0.125).abs() < 0.002);
        assert!((loud(&near.heard, 0.1, 0.9) - 0.125).abs() < 0.002);
        assert!((loud(&other.heard, 0.1, 2.9) - 0.125).abs() < 0.002);
        assert!(far.max_jump() < 0.04, "{}", far.max_jump());
        let mut from: Vec<u64> = levels.try_iter().map(|level| level.0).collect();
        from.dedup();
        let far_id = 1 ^ (Place::Endpoint as u64) << 1;
        assert_eq!(from, [far_id, 1, far_id]);
    }

    fn realtime_turn(player: &mut Player) {
        realtime(|| player.turn(1));
    }

    #[test]
    fn loudness_comes_from_one_microphone_that_moves() {
        let files = vec![file(1), file(3)];
        let mut mics = [Mic::new(&files[0], 48_000, 480, 0.0), Mic::new(&files[1], 48_000, 480, 0.0)];
        let (mut scout, mut player, levels) = tone(files);
        scout.look();
        for block in 1..=400 {
            player.turn(1);
            mics[1].until(block as f64 * 0.005);
            // The first one stops in the middle.
            mics[0].until(block.min(200) as f64 * 0.005);
        }
        let from: Vec<u64> = levels.try_iter().map(|level| level.0).collect();
        let change = from.iter().position(|&mic| mic == 3).unwrap();
        assert!(from[..change].iter().all(|&mic| mic == 1) && from[change..].iter().all(|&mic| mic == 3));
        assert!((90..110).contains(&change), "{change}");
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The whole way from a press to the buses without devices: a real [`Deck`] and
//! [`Mixer`], real files, the test moves the time.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use hitpad_dsp::limiter::Limiter;
use hitpad_dsp::ring::ring;
use hitpad_dsp::{db_to_gain, gain_to_db};

use crate::deck::Deck;
use crate::mixer::Mixer;
use crate::pump::{Core, Headphones, Patch, Pump};
use crate::shared::{Handoff, Lead, MAX_VOICES, Shared};
use crate::{DuckParams, MixParams, PlayMode, Playing, Press, Route, Voice};

// ---- Memory guard ----

struct Guard;
thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
    static CAUGHT: Cell<u32> = const { Cell::new(0) };
}

fn note() {
    let _ = FORBIDDEN.try_with(|f| {
        if f.get() {
            CAUGHT.with(|c| c.set(c.get() + 1));
        }
    });
}

// SAFETY: the system allocator does all the work, we only count.
unsafe impl GlobalAlloc for Guard {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note();
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static GUARD: Guard = Guard;

/// Runs `f` as in the audio thread: any use of the heap is a failure.
pub(crate) fn realtime<R>(f: impl FnOnce() -> R) -> R {
    CAUGHT.set(0);
    FORBIDDEN.set(true);
    let r = f();
    FORBIDDEN.set(false);
    assert_eq!(CAUGHT.get(), 0, "heap calls in the audio thread");
    r
}

// ---- Rig ----

const DELAY: usize = Limiter::LATENCY;
const BLOCK: usize = 480;

fn plain() -> MixParams {
    MixParams {
        monitor_volume: 1.0,
        out_volume: 1.0,
        duck: DuckParams { enabled: false, ..DuckParams::default() },
        stop_fade_ms: 10.0,
        ..MixParams::default()
    }
}

struct Rig {
    deck: Deck,
    mixer: Mixer,
    shared: Arc<Shared>,
    /// The microphone by frame number.
    mic: Option<Box<dyn FnMut(usize) -> f32>>,
    now: usize,
}

impl Rig {
    fn new(mix: MixParams) -> Self {
        let shared = Arc::new(Shared::new(&mix));
        shared.monitor_ready.store(true, Relaxed);
        let (cmd_tx, cmd_rx) = ring(128);
        let (trash_tx, trash_rx) = ring(256);
        let deck = Deck::new(shared.clone(), cmd_tx, trash_rx);
        let mixer = Mixer::new(shared.clone(), cmd_rx, trash_tx);
        Self { deck, mixer, shared, mic: None, now: 0 }
    }

    /// Runs `frames` frames, returns the left channels (headphones, output).
    fn run(&mut self, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut heard, mut sent) = (Vec::new(), Vec::new());
        let mut left = frames;
        while left > 0 {
            let n = left.min(BLOCK);
            self.deck.service();
            let mic: Option<Vec<f32>> =
                self.mic.as_mut().map(|m| (self.now..self.now + n).map(&mut *m).collect());
            let (mut a, mut b) = (vec![0.0; n * 2], vec![0.0; n * 2]);
            realtime(|| self.mixer.render(n, mic.as_deref(), Some(&mut a), Some(&mut b)));
            heard.extend(a.iter().step_by(2));
            sent.extend(b.iter().step_by(2));
            self.now += n;
            left -= n;
        }
        (heard, sent)
    }

    fn down(&mut self, v: &Voice) {
        self.deck.press(v.clone(), Press::Down);
    }

    fn voices(&self) -> Vec<Playing> {
        self.shared.snapshot().voices
    }

    fn ids(&self) -> Vec<u32> {
        self.voices().iter().map(|v| v.id).collect()
    }
}

/// Writes a WAV to a temporary folder. `extra`: an extra chunk and an extended header.
fn write_wav(channels: usize, frames: usize, extra: bool, f: impl Fn(usize, usize) -> i16) -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("hitpad-engine-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}.wav", COUNT.fetch_add(1, Relaxed)));
    let mut fmt: Vec<u8> = Vec::new();
    fmt.extend((if extra { 0xFFFEu16 } else { 1 }).to_le_bytes());
    fmt.extend((channels as u16).to_le_bytes());
    fmt.extend(48_000u32.to_le_bytes());
    fmt.extend((96_000 * channels as u32).to_le_bytes());
    fmt.extend((channels as u16 * 2).to_le_bytes());
    fmt.extend(16u16.to_le_bytes());
    if extra {
        fmt.extend([22, 0, 16, 0, 3, 0, 0, 0, 1, 0]);
        fmt.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    }
    let mut body: Vec<u8> = b"WAVEfmt ".to_vec();
    body.extend((fmt.len() as u32).to_le_bytes());
    body.extend(fmt);
    if extra {
        body.extend(b"LIST\x05\0\0\0data!\0"); // odd length and the word data inside
    }
    body.extend(b"data");
    body.extend(((frames * channels * 2) as u32).to_le_bytes());
    body.extend(
        (0..frames).flat_map(|i| (0..channels).flat_map(|c| f(i, c).to_le_bytes()).collect::<Vec<_>>()),
    );
    if extra {
        body.extend(b"junk\x04\0\0\0\x7F\x7F\x7F\x7F");
    }
    let mut file = b"RIFF".to_vec();
    file.extend((body.len() as u32).to_le_bytes());
    file.extend(body);
    std::fs::write(&path, file).unwrap();
    path
}

/// A sample equals the frame number plus one: the output shows what exactly played.
fn counting(frames: usize) -> PathBuf {
    write_wav(1, frames, false, |i, _| (i % 20_000) as i16 + 1)
}

fn sine(freq: f32, frames: usize) -> PathBuf {
    write_wav(2, frames, false, move |i, _| ((i as f32 * freq * TAU / 48_000.0).sin() * 16_384.0) as i16)
}

fn voice(id: u32, path: PathBuf) -> Voice {
    Voice {
        id,
        path,
        start: 0,
        end: u64::MAX,
        fade_in: 0,
        fade_out: 0,
        gain_db: 0.0,
        mode: PlayMode::Restart,
        looped: false,
        solo: false,
        route: Route::Everyone,
    }
}

fn frame_numbers(signal: &[f32]) -> Vec<i32> {
    signal.iter().map(|v| (v * 32_768.0).round() as i32).collect()
}

fn max_jump(signal: &[f32]) -> f32 {
    signal.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

fn rms(signal: &[f32]) -> f32 {
    (signal.iter().map(|v| v * v).sum::<f32>() / signal.len() as f32).sqrt()
}

// ---- File and position ----

#[test]
fn trim_is_exact_to_a_frame() {
    let mut rig = Rig::new(plain());
    rig.down(&Voice { start: 1000, end: 5000, ..voice(1, counting(9000)) });
    let (heard, sent) = rig.run(6000);
    let expect: Vec<i32> = (1001..=5000).collect();
    assert_eq!(frame_numbers(&heard[DELAY..DELAY + 4000]), expect);
    assert!(heard[DELAY + 4000..].iter().all(|&v| v == 0.0), "no silence after the end");
    assert_eq!(heard, sent);
    rig.run(BLOCK);
    assert!(rig.voices().is_empty());
}

#[test]
fn reads_extensible_header_and_skips_foreign_chunks() {
    let path = write_wav(2, 100, true, |i, c| if c == 0 { i as i16 + 1 } else { -7 });
    let mut rig = Rig::new(plain());
    rig.down(&voice(1, path));
    let (heard, _) = rig.run(BLOCK);
    assert_eq!(frame_numbers(&heard[DELAY..DELAY + 100]), (1..=100).collect::<Vec<_>>());
    assert!(heard[DELAY + 100..].iter().all(|&v| v == 0.0));
}

#[test]
fn bad_files_are_ignored() {
    let mut rig = Rig::new(plain());
    rig.down(&voice(1, PathBuf::from("/no/such.wav")));
    let text = counting(10).with_extension("txt");
    std::fs::write(&text, "this is not sound at all, it is text").unwrap();
    rig.down(&voice(2, text));
    rig.down(&Voice { start: 50, ..voice(3, counting(10)) });
    rig.run(BLOCK);
    assert!(rig.voices().is_empty());
}

#[test]
fn loop_has_no_seam() {
    // A short loop checks the joint inside one read, a long one between reads.
    for (start, end) in [(100, 107), (100, 1100), (3, 15_003)] {
        let mut rig = Rig::new(plain());
        let v = Voice { start, end, looped: true, fade_out: 500, ..voice(1, counting(16_000)) };
        rig.down(&v);
        let (heard, _) = rig.run(60_000);
        let expect = (start as i32..end as i32).cycle();
        for (i, (got, want)) in frame_numbers(&heard[DELAY..]).into_iter().zip(expect).enumerate() {
            assert_eq!(got, want + 1, "loop {start}..{end}, frame {i}");
        }
        assert_eq!(rig.voices()[0].frame, start + 60_000 % (end - start));
    }
}

#[test]
fn fades_follow_position() {
    let path = write_wav(1, 20_000, false, |_, _| 16_384);
    let base = Voice { end: 4000, fade_in: 1000, fade_out: 2000, ..voice(1, path) };
    let mut rig = Rig::new(plain());
    rig.down(&base);
    let (h, _) = rig.run(4800);
    let at = |i: usize| h[DELAY + i];
    for (i, want) in [(0, 0.0), (500, 0.25), (1500, 0.5), (3000, 0.25), (3999, 0.00025)] {
        assert!((at(i) - want).abs() < 1e-4, "frame {i}: {} instead of {want}", at(i));
    }
    // A loop fades in only the first time and does not fade out.
    let mut rig = Rig::new(plain());
    rig.down(&Voice { looped: true, ..base.clone() });
    let (h, _) = rig.run(12_000);
    assert!(h[DELAY] == 0.0 && (h[DELAY + 500] - 0.25).abs() < 1e-4);
    assert!(h[DELAY + 1000..].iter().all(|&v| v == 0.5));
    // Looping turned off on the fly: it finishes the pass and fades out.
    rig.deck.update(base);
    let (h, _) = rig.run(6000);
    assert_eq!(*h.last().unwrap(), 0.0);
    assert!(max_jump(&h) < 0.001, "{}", max_jump(&h));
}

#[test]
fn pause_continues_from_the_same_place() {
    let mut rig = Rig::new(plain());
    let v = Voice { mode: PlayMode::Pause, ..voice(1, counting(19_000)) };
    rig.down(&v);
    rig.run(4800);
    rig.down(&v);
    let (tail, _) = rig.run(4800);
    assert!(tail[2400..].iter().all(|&v| v == 0.0));
    let paused = rig.voices()[0];
    assert!(paused.paused && paused.frame == 4800 + 720, "{paused:?}");
    rig.run(48_000);
    assert_eq!(rig.voices()[0], paused);
    rig.down(&v);
    let (h, _) = rig.run(4800);
    assert_eq!(rig.voices()[0].frame, paused.frame + 4800);
    let after_fade = frame_numbers(&h[DELAY + 720..DELAY + 730]);
    assert_eq!(after_fade, (0..10).map(|i| (paused.frame + 720 + i) as i32 + 1).collect::<Vec<_>>());
}

#[test]
fn seek_lands_exactly() {
    let mut rig = Rig::new(plain());
    rig.down(&voice(1, counting(19_000)));
    rig.run(4800);
    rig.deck.seek(1, 12_000);
    let (h, _) = rig.run(2400);
    // 5 ms of the old fading out, 5 ms of the new fading in.
    assert_eq!(frame_numbers(&h[DELAY + 480..DELAY + 482]), [12_241, 12_242]);
    assert_eq!(rig.voices()[0].frame, 12_000 + 2400 - 240);
    rig.deck.seek(1, u64::MAX);
    rig.run(2400);
    assert!(rig.voices().is_empty(), "a seek to the end finishes the sound");
}

#[test]
fn seek_before_the_first_sound_plays_only_the_new_place() {
    let mut rig = Rig::new(plain());
    rig.down(&voice(1, counting(19_000)));
    rig.deck.seek(1, 12_000);
    let (h, _) = rig.run(2400);
    let heard = frame_numbers(&h[DELAY..]);
    // Fades in from silence: the middle of a sound does not start from zero.
    assert!(heard[0] < 100 && heard[..241].is_sorted(), "{:?}", &heard[..8]);
    assert_eq!(heard[240..243], [12_241, 12_242, 12_243]);
    assert_eq!(rig.voices()[0].frame, 12_000 + 2400);
}

#[test]
fn new_trim_does_not_interrupt() {
    let mut rig = Rig::new(plain());
    let v = Voice { looped: true, end: 18_000, ..voice(1, counting(19_000)) };
    rig.down(&v);
    rig.run(4800);
    rig.deck.update(Voice { end: 7000, ..v });
    let (h, _) = rig.run(4800);
    let want: Vec<i32> = (4800..7000).chain(0..2000).map(|i| i + 1).collect();
    assert_eq!(frame_numbers(&h[DELAY..DELAY + 4200]), want);
}

// ---- Presses ----

/// The state after a press: how many layers, is there a pause, from which frame.
fn after(rig: &mut Rig) -> Vec<(bool, u64)> {
    rig.run(960);
    rig.voices().iter().map(|v| (v.paused, v.frame)).collect()
}

/// The voices that must be visible: (paused, frame).
type Voices = &'static [(bool, u64)];

#[test]
fn play_modes() {
    use PlayMode::*;
    // The state after: pressed, released, pressed again, released, pressed a third
    // time. 960 frames per step.
    let table: [(PlayMode, [Voices; 5]); 5] = [
        (Restart, [&[(false, 960)], &[(false, 1920)], &[(false, 960)], &[(false, 1920)], &[(false, 960)]]),
        (
            Overlap,
            [
                &[(false, 960)],
                &[(false, 1920)],
                &[(false, 2880), (false, 960)],
                &[(false, 3840), (false, 1920)],
                &[(false, 4800), (false, 2880), (false, 960)],
            ],
        ),
        (Toggle, [&[(false, 960)], &[(false, 1920)], &[], &[], &[(false, 960)]]),
        (Pause, [&[(false, 960)], &[(false, 1920)], &[(true, 2640)], &[(true, 2640)], &[(false, 3600)]]),
        (Hold, [&[(false, 960)], &[], &[(false, 960)], &[], &[(false, 960)]]),
    ];
    for (mode, steps) in table {
        let mut rig = Rig::new(plain());
        let v = Voice { mode, ..voice(1, counting(19_000)) };
        for (i, want) in steps.into_iter().enumerate() {
            rig.deck.press(v.clone(), if i % 2 == 0 { Press::Down } else { Press::Up });
            assert_eq!(after(&mut rig), want, "{mode:?}, step {i}");
        }
    }
}

#[test]
fn key_repeat_does_not_restart_held_sound() {
    let mut rig = Rig::new(plain());
    let v = Voice { mode: PlayMode::Hold, ..voice(1, counting(19_000)) };
    rig.down(&v);
    rig.run(960);
    rig.down(&v);
    assert_eq!(after(&mut rig), [(false, 1920)]);
}

#[test]
fn finished_sound_starts_again_in_any_mode() {
    use PlayMode::*;
    for mode in [Restart, Overlap, Toggle, Pause, Hold] {
        let mut rig = Rig::new(plain());
        let v = Voice { mode, ..voice(1, counting(1000)) };
        rig.down(&v);
        // Finished inside the last block, and `hitpad-io` does not know yet.
        rig.run(1440);
        rig.down(&v);
        rig.run(480);
        assert_eq!(rig.voices().len(), 1, "{mode:?}");
    }
}

/// Listening in the editor does not stop the others from hearing the same sound, and back.
#[test]
fn preview_and_live_do_not_touch_each_other() {
    use PlayMode::*;
    for mode in [Restart, Overlap, Toggle, Pause, Hold] {
        let mut rig = Rig::new(plain());
        let live = Voice { mode, ..voice(1, counting(19_000)) };
        let preview = Voice { route: Route::OnlyMe, ..live.clone() };
        for (first, second) in [(&preview, &live), (&live, &preview)] {
            rig.down(first);
            rig.run(960);
            rig.down(second);
            rig.run(960);
            let state: Vec<_> = rig.voices().iter().map(|v| (v.only_me, v.paused, v.frame)).collect();
            let only_me = first.route == Route::OnlyMe;
            assert_eq!(state, [(only_me, false, 1920), (!only_me, false, 960)], "{mode:?}");
            // The key was released: only its voice goes silent.
            rig.deck.press(second.clone(), Press::Up);
            rig.run(960);
            assert_eq!(rig.voices().len(), if mode == Hold { 1 } else { 2 }, "{mode:?}");
            // `stop` stops both.
            rig.deck.stop(1);
            rig.run(960);
            assert!(rig.voices().is_empty());
        }
    }
}

#[test]
fn update_keeps_the_route() {
    let mut rig = Rig::new(plain());
    let live = voice(1, sine(440.0, 48_000));
    let preview = Voice { route: Route::OnlyMe, ..live.clone() };
    rig.down(&preview);
    rig.run(960);
    rig.deck.update(Voice { gain_db: -6.0, ..live.clone() });
    let (heard, sent) = rig.run(4800);
    assert!(sent.iter().all(|&v| v == 0.0), "the preview went to the others");
    assert!((rms(&heard[2400..]) - 0.3535).abs() < 0.01, "changed somebody else's voice");
    rig.deck.update(Voice { gain_db: -6.0, ..preview });
    let (heard, _) = rig.run(9600);
    assert!((rms(&heard[4800..]) - 0.177).abs() < 0.01);
}

#[test]
fn solo_stops_the_rest() {
    let mut rig = Rig::new(plain());
    let long = counting(19_000);
    rig.down(&voice(1, long.clone()));
    rig.down(&Voice { mode: PlayMode::Pause, ..voice(2, long.clone()) });
    rig.down(&Voice { mode: PlayMode::Pause, ..voice(2, long.clone()) });
    rig.run(960);
    rig.down(&Voice { solo: true, ..voice(3, long) });
    rig.run(960);
    assert_eq!(rig.ids(), [3]);
}

#[test]
fn sounds_start_together() {
    let mut rig = Rig::new(plain());
    let long = counting(19_000);
    let v = |id, mode| Voice { mode, ..voice(id, long.clone()) };
    rig.down(&v(1, PlayMode::Restart));
    rig.down(&v(2, PlayMode::Toggle));
    rig.down(&v(9, PlayMode::Restart));
    rig.run(960);
    // A second press would stop the second one. Here all of them start, also those that play.
    let mut all = vec![v(1, PlayMode::Restart), v(2, PlayMode::Toggle), v(3, PlayMode::Hold)];
    all.push(voice(4, PathBuf::from("/nowhere.wav")));
    rig.deck.together(all.clone());
    rig.run(960);
    let state = |rig: &Rig| rig.voices().iter().map(|v| (v.id, v.frame)).collect::<Vec<_>>();
    assert_eq!(state(&rig), [(9, 1920), (1, 960), (2, 960), (3, 960)]);
    // One of them stops the others, but not its company.
    all[1].solo = true;
    rig.deck.together(all);
    rig.run(960);
    assert_eq!(state(&rig), [(1, 960), (2, 960), (3, 960)]);
}

#[test]
fn stop_works_without_devices() {
    let mut rig = Rig::new(plain());
    let v = Voice { mode: PlayMode::Pause, ..voice(1, counting(19_000)) };
    rig.down(&v);
    rig.run(960);
    rig.down(&v);
    rig.mixer.idle();
    assert!(rig.voices()[0].paused);
    assert_eq!(rig.shared.sounding.load(Relaxed), 0);
    rig.deck.stop_all();
    rig.mixer.idle();
    assert!(rig.voices().is_empty());
}

#[test]
fn oldest_voice_gives_way() {
    let mut rig = Rig::new(plain());
    let path = counting(19_000);
    for id in 0..MAX_VOICES as u32 + 3 {
        rig.down(&Voice { gain_db: -40.0, ..voice(id, path.clone()) });
    }
    rig.run(960);
    assert_eq!(rig.ids(), (3..MAX_VOICES as u32 + 3).collect::<Vec<_>>());
    // More than there are slots in one block: nobody is lost or stuck.
    for id in 100..200 {
        rig.down(&Voice { gain_db: -40.0, ..voice(id, path.clone()) });
    }
    rig.run(960);
    assert_eq!(rig.ids(), (168..200).collect::<Vec<_>>());
}

// ---- Buses ----

/// Looks like speech: a few harmonics, 200 ms of talk, 100 ms of silence.
fn speech(i: usize) -> f32 {
    let ph = i as f32 * 150.0 * TAU / 48_000.0;
    let on = if i % 14_400 < 9600 { 0.1 } else { 0.0005 };
    on * (ph.sin() + (ph * 3.0).sin() * 0.7 + (ph * 7.0).sin() * 0.4)
}

fn room(i: usize) -> f32 {
    if (i * 7919) % 13 < 6 { 0.0003 } else { -0.0003 }
}

#[test]
fn only_me_never_reaches_the_others() {
    let mut rig = Rig::new(plain());
    rig.down(&Voice { route: Route::OnlyMe, ..voice(1, sine(440.0, 48_000)) });
    let (heard, sent) = rig.run(9600);
    assert!(rms(&heard) > 0.3);
    assert!(sent.iter().all(|&v| v == 0.0));
    assert!(rig.voices()[0].only_me);
}

#[test]
fn ducking_touches_only_what_it_should() {
    let duck = DuckParams { hold_ms: 400.0, ..DuckParams::default() };
    for (duck_monitor, own) in [(false, 0.0), (true, -12.0)] {
        // The microphone does not go to the others, so that only the sounds are measured.
        let mix = MixParams { duck, duck_monitor, mic_on: false, ..plain() };
        let mut rig = Rig::new(mix);
        rig.mic = Some(Box::new(|i| if i < 48_000 { room(i) } else { speech(i) }));
        rig.down(&Voice { gain_db: -12.0, looped: true, ..voice(1, sine(480.0, 48_000)) });
        let (h0, s0) = rig.run(47_000);
        rig.run(48_000);
        let (h1, s1) = rig.run(24_000);
        let change = |a: &[f32], b: &[f32]| gain_to_db(rms(b) / rms(a));
        assert!((change(&s0[9600..], &s1) + 12.0).abs() < 0.7, "output: {}", change(&s0[9600..], &s1));
        assert!((change(&h0[9600..], &h1) - own).abs() < 0.7, "headphones: {}", change(&h0[9600..], &h1));
        let snap = rig.shared.snapshot();
        assert!(snap.speaking && snap.mic_db > snap.threshold_db && snap.duck_db < -11.0, "{snap:?}");
    }
}

/// Somebody begins to listen, and the microphone opens in the middle of a sound. The speakers are
/// heard in it.
#[test]
fn ducking_starts_sanely_in_the_middle_of_a_sound() {
    let mut rig = Rig::new(MixParams { duck: DuckParams::default(), ..plain() });
    rig.down(&Voice { gain_db: -12.0, looped: true, ..voice(1, sine(480.0, 48_000)) });
    rig.run(96_000);
    let echo = |i: usize| (i as f32 * 480.0 * TAU / 48_000.0).sin() * 0.004;
    rig.mixer.new_mic();
    rig.mic = Some(Box::new(move |i| room(i) + echo(i)));
    for _ in 0..200 {
        rig.run(BLOCK);
        assert!(!rig.shared.snapshot().speaking, "took the sound for a voice");
    }
    rig.mic = Some(Box::new(move |i| speech(i) + echo(i)));
    let heard = (0..100).position(|_| (rig.run(BLOCK), rig.shared.snapshot().speaking).1);
    assert!(heard.is_some_and(|block| block < 30), "{heard:?}");
}

/// With the effect the voice reaches the others by itself, and only its loudness comes to us.
#[test]
fn effect_gets_the_sounds_alone_and_still_ducks() {
    let mix = MixParams { duck_monitor: true, hear_mix: true, duck: DuckParams::default(), ..plain() };
    let mut rig = Rig::new(mix);
    rig.mixer.apart = true;
    // Our own stream in the settings: the sounds are already in it, so the samples are no use.
    rig.mic = Some(Box::new(|_| 0.5));
    rig.down(&Voice { gain_db: -12.0, looped: true, ..voice(1, sine(480.0, 48_000)) });
    let run = |rig: &mut Rig, seconds: usize, power: Option<f32>| {
        let mut out = (Vec::new(), Vec::new());
        for _ in 0..seconds * 100 {
            if let Some(power) = power {
                realtime(|| (0..2).for_each(|_| rig.mixer.hear_level(power)));
            }
            let (heard, sent) = rig.run(BLOCK);
            out.0.extend(heard);
            out.1.extend(sent);
        }
        out
    };
    run(&mut rig, 2, Some(1e-7));
    let (_, quiet) = run(&mut rig, 1, Some(1e-7));
    assert!((rms(&quiet) - 0.5 * db_to_gain(-12.0) * 0.707).abs() < 0.02, "{}", rms(&quiet));
    run(&mut rig, 1, Some(1e-2));
    let (heard, sent) = run(&mut rig, 1, Some(1e-2));
    let change = gain_to_db(rms(&sent) / rms(&quiet));
    assert!((change + 12.0).abs() < 0.7, "{change}");
    assert!(heard.iter().zip(&sent).all(|(a, b)| (a - b).abs() < 1e-6));
    assert!(rig.shared.snapshot().speaking);
    // Nobody listens any more, and we have no microphone of our own: the sounds are back.
    rig.mic = None;
    run(&mut rig, 3, None);
    let (_, sent) = run(&mut rig, 1, None);
    assert!(!rig.shared.snapshot().speaking && (rms(&sent) / rms(&quiet) - 1.0).abs() < 0.02);
}

#[test]
fn hear_mix_is_what_others_hear() {
    let duck = DuckParams { hold_ms: 400.0, ..DuckParams::default() };
    let mut rig = Rig::new(MixParams { duck, hear_mix: true, out_volume: 0.5, ..plain() });
    rig.mic = Some(Box::new(|i| if i < 24_000 { room(i) } else { speech(i) }));
    rig.down(&Voice { gain_db: -12.0, looped: true, ..voice(1, sine(480.0, 48_000)) });
    let (heard, sent) = rig.run(480_000);
    assert!(rms(&sent) > 0.05);
    assert!(heard.iter().zip(&sent).all(|(a, b)| (a - b).abs() < 1e-6));
    // Your own voice in the headphones must not teach the detector to miss speech.
    assert!(rig.shared.snapshot().speaking);
}

#[test]
fn mic_mute_and_gain() {
    let mut rig = Rig::new(MixParams { mic_gain_db: 6.0, ..plain() });
    rig.mic = Some(Box::new(|i| (i as f32 * 0.05).sin() * 0.1));
    let (heard, sent) = rig.run(9600);
    assert!((rms(&sent[4800..]) - 0.0707 * db_to_gain(6.0)).abs() < 0.002);
    assert!(heard.iter().all(|&v| v == 0.0), "own voice in the headphones unasked");
    rig.shared.mix.store(&MixParams { mic_on: false, ..plain() });
    let (_, sent) = rig.run(9600);
    assert!(rms(&sent[4800..]) < 1e-5);
}

#[test]
fn loud_mix_is_limited() {
    let mut rig = Rig::new(plain());
    let path = sine(300.0, 48_000);
    (0..8).for_each(|id| rig.down(&voice(id, path.clone())));
    let (heard, sent) = rig.run(24_000);
    let top = db_to_gain(-1.0) + 1e-6;
    assert!(heard.iter().chain(&sent).all(|v| v.abs() <= top));
}

#[test]
fn start_waits_for_headphones_but_not_forever() {
    let mut rig = Rig::new(plain());
    rig.shared.monitor_ready.store(false, Relaxed);
    rig.down(&voice(1, counting(19_000)));
    let (_, sent) = rig.run(4800);
    assert!(sent.iter().all(|&v| v == 0.0));
    rig.shared.monitor_ready.store(true, Relaxed);
    let (_, sent) = rig.run(480);
    assert_eq!(frame_numbers(&sent[DELAY..DELAY + 3]), [1, 2, 3]);

    let mut rig = Rig::new(plain());
    rig.shared.monitor_ready.store(false, Relaxed);
    rig.down(&voice(1, counting(19_000)));
    let (_, sent) = rig.run(14_400);
    let first = sent.iter().position(|&v| v != 0.0).unwrap();
    assert!((12_000..12_400).contains(&first), "{first}");
}

#[test]
fn calibration_measures_voice() {
    let mut rig = Rig::new(plain());
    rig.mic = Some(Box::new(|i| (i as f32 * 1000.0 * TAU / 48_000.0).sin() * db_to_gain(-20.0)));
    rig.deck.calibrate(true);
    // Longer than 30 s: the excess is not written, memory does not grow.
    rig.run(35 * 48_000);
    assert_eq!(rig.shared.snapshot().voice_lufs, None);
    rig.deck.calibrate(false);
    rig.run(BLOCK);
    rig.deck.service();
    // Mono in both ears: a peak of −20 dB is −20 LUFS.
    let lufs = rig.shared.snapshot().voice_lufs.unwrap();
    assert!((lufs + 20.0).abs() < 0.2, "{lufs}");
}

// ---- Quality ----

#[test]
fn nothing_clicks() {
    // The 200 Hz sine itself changes by no more than 0.013 per sample.
    let path = sine(200.0, 480_000);
    let v = Voice { mode: PlayMode::Pause, ..voice(1, path) };
    let again = Voice { mode: PlayMode::Restart, ..v.clone() };
    type Step = Box<dyn Fn(&mut Rig)>;
    let steps: [(&str, Step); 9] = [
        (
            "start",
            Box::new({
                let v = v.clone();
                move |r| r.down(&v)
            }),
        ),
        (
            "pause",
            Box::new({
                let v = v.clone();
                move |r| r.down(&v)
            }),
        ),
        (
            "resume",
            Box::new({
                let v = v.clone();
                move |r| r.down(&v)
            }),
        ),
        ("seek", Box::new(|r| r.deck.seek(1, 123_456))),
        (
            "seek twice",
            Box::new(|r| {
                r.deck.seek(1, 60);
                r.deck.seek(1, 77_777)
            }),
        ),
        (
            "volume",
            Box::new({
                let v = v.clone();
                move |r| r.deck.update(Voice { gain_db: -9.0, ..v.clone() })
            }),
        ),
        (
            "slider",
            Box::new(|r| r.shared.mix.store(&MixParams { monitor_volume: 0.2, out_volume: 0.3, ..plain() })),
        ),
        ("again", Box::new(move |r| r.down(&again))),
        ("stop", Box::new(|r| r.deck.stop(1))),
    ];
    // The second time the commands come close together, in the middle of other ramps.
    for gap in [5000, 100] {
        let mut rig = Rig::new(plain());
        let (mut heard, mut sent) = rig.run(480);
        for (name, step) in &steps {
            step(&mut rig);
            let (h, s) = rig.run(gap);
            heard.extend(h);
            sent.extend(s);
            assert!(max_jump(&heard) < 0.03, "{name}: headphones {}", max_jump(&heard));
            assert!(max_jump(&sent) < 0.03, "{name}: output {}", max_jump(&sent));
        }
        let (h, _) = rig.run(5000);
        assert_eq!(h.last(), Some(&0.0));
    }
}

#[test]
fn slow_disk_fades_instead_of_clicking() {
    // At 256 and 512 the queue ends exactly on a block boundary.
    for block in [480, 512, 256] {
        let mut rig = Rig::new(plain());
        rig.down(&voice(1, sine(200.0, 96_000)));
        let mut heard = Vec::new();
        // `hitpad-io` cannot keep up: the queue runs out, then gets refilled.
        for _ in 0..3 {
            rig.deck.service();
            for _ in 0..28_800 / block {
                let (mut a, mut b) = (vec![0.0; block * 2], vec![0.0; block * 2]);
                realtime(|| rig.mixer.render(block, None, Some(&mut a), Some(&mut b)));
                heard.extend(a.iter().step_by(2));
            }
        }
        assert!(heard.windows(4800).any(|w| w.iter().all(|&v| v == 0.0)), "no starvation happened");
        assert!(max_jump(&heard) < 0.03, "block {block}: {}", max_jump(&heard));
        // Nothing is skipped: the position equals what has really been played.
        assert_eq!(rig.voices()[0].frame, 3 * 16_384);
    }
}

#[test]
fn broken_file_ends_softly() {
    let mut rig = Rig::new(plain());
    let v = voice(1, sine(200.0, 96_000));
    rig.down(&v);
    rig.deck.service();
    std::fs::File::options().write(true).open(&v.path).unwrap().set_len(44).unwrap();
    let mut heard = Vec::new();
    for _ in 0..40 {
        let (mut a, mut b) = ([0.0; 1024], [0.0; 1024]);
        realtime(|| rig.mixer.render(512, None, Some(&mut a), Some(&mut b)));
        heard.extend(a.iter().step_by(2));
        rig.deck.service();
    }
    assert!(rig.voices().is_empty() && heard[16_000..16_384].iter().any(|&v| v != 0.0));
    assert!(max_jump(&heard) < 0.03, "{}", max_jump(&heard));
}

#[test]
fn new_fades_and_end_do_not_jump() {
    let base = Voice { fade_in: 4800, ..voice(1, sine(200.0, 48_000)) };
    // The edit arrives on the crest of a wave, once in the middle of the fade in.
    for (before, change) in [
        (24_060, Voice { fade_out: 40_000, ..base.clone() }),
        (24_060, Voice { fade_out: 9600, end: 30_000, ..base.clone() }),
        (24_060, Voice { fade_in: 40_000, ..base.clone() }),
        (2460, Voice { fade_in: 0, ..base.clone() }),
        // Less is left to the new end than the transition takes.
        (24_060, Voice { fade_out: 9600, end: 24_160, ..base.clone() }),
    ] {
        let mut rig = Rig::new(plain());
        rig.down(&base);
        let (mut heard, _) = rig.run(before);
        rig.deck.update(change.clone());
        heard.extend(rig.run(48_000).0);
        assert!(max_jump(&heard) < 0.03, "{change:?}: {}", max_jump(&heard));
        assert_eq!(heard.last(), Some(&0.0));
    }
}

#[test]
fn any_block_size_gives_the_same_sound() {
    let render = |size: usize| {
        let mut rig = Rig::new(plain());
        rig.down(&Voice { fade_in: 333, looped: true, end: 7777, ..voice(1, counting(9000)) });
        let mut heard = Vec::new();
        while heard.len() < 20_000 {
            rig.deck.service();
            let (mut a, mut b) = (vec![0.0; size * 2], vec![0.0; size * 2]);
            realtime(|| rig.mixer.render(size, None, Some(&mut a), Some(&mut b)));
            heard.extend(a);
        }
        heard.truncate(20_000);
        heard
    };
    let whole = render(4096);
    for size in [1, 37, 256, 441] {
        assert_eq!(render(size), whole, "block {size}");
    }
}

#[test]
fn quiet_room_leaves_no_denormals() {
    let mut rig = Rig::new(plain());
    rig.mic = Some(Box::new(|i| match i % 3 {
        _ if i < 24_000 => speech(i),
        0 => 1e-40,
        1 => f32::NAN,
        _ => 0.0,
    }));
    rig.down(&voice(1, sine(200.0, 4800)));
    let (heard, sent) = rig.run(240_000);
    assert!(heard.iter().chain(&sent).all(|v| *v == 0.0 || v.is_normal()));
}

// ---- Connections ----

#[test]
fn pump_resamples_and_keeps_silent_out_of_turn() {
    for rate in [44_100, 48_000, 96_000] {
        let shared = Arc::new(Shared::new(&plain()));
        let (cmd_tx, cmd_rx) = ring(128);
        let (trash_tx, trash_rx) = ring(256);
        let (mut patch_tx, patch_rx) = ring(8);
        let mut deck = Deck::new(shared.clone(), cmd_tx, trash_rx);
        let mixer = Mixer::new(shared.clone(), cmd_rx, trash_tx);
        let core = Arc::new(Handoff::new(Core::new(shared.clone(), mixer, patch_rx)));
        let mut pump = Pump::new(core, shared.clone(), Lead::Monitor, rate);
        let (mut mic, rx) = hitpad_dsp::bridge::bridge(1, 44_100, 48_000, 10.0);
        assert!(patch_tx.push(Patch::Mic(Some(Box::new(rx)))).is_ok());

        deck.press(voice(1, sine(200.0, 96_000)), Press::Down);
        let mut out = vec![1.0; 700];
        realtime(|| pump.fill(&mut out, 0));
        assert!(out.iter().all(|&v| v == 0.0), "it is not the leader");

        shared.lead.store(Lead::Monitor as u8, Relaxed);
        let hum: Vec<f32> = (0..350).map(|i| (i as f32 * TAU / 70.0).sin() * 0.1).collect();
        let mut heard = Vec::new();
        while heard.len() < rate as usize {
            deck.service();
            mic.push(&hum);
            realtime(|| pump.fill(&mut out, 0));
            heard.extend(out.iter().step_by(2));
        }
        let peak = heard.iter().fold(0.0f32, |p: f32, v: &f32| p.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.01, "{rate}: {peak}");
        assert!(max_jump(&heard) < 0.016, "{rate}: {}", max_jump(&heard));
        // The frequency is right: 200 periods a second. The filter ripples at the very start.
        let ups = heard[200..].windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((198..=201).contains(&ups), "{rate}: {ups}");
        assert!(shared.snapshot().mic_db > -30.0, "the microphone did not arrive");

        // Bridges also die outside the audio thread.
        assert!(patch_tx.push(Patch::Mic(None)).is_ok());
        realtime(|| pump.fill(&mut out, 0));
    }
}

/// A call begins while a sound plays, and ends. The headphones stay open, first they run the
/// mixer, then the virtual output does.
#[test]
fn lead_passes_without_a_click() {
    for rate in [44_100, 48_000] {
        let shared = Arc::new(Shared::new(&plain()));
        let (cmd_tx, cmd_rx) = ring(128);
        let (trash_tx, trash_rx) = ring(256);
        let (mut patch_tx, patch_rx) = ring(8);
        let mut deck = Deck::new(shared.clone(), cmd_tx, trash_rx);
        let mixer = Mixer::new(shared.clone(), cmd_rx, trash_tx);
        let core = Arc::new(Handoff::new(Core::new(shared.clone(), mixer, patch_rx)));
        shared.lead.store(Lead::Monitor as u8, Relaxed);
        let (tx, rx) = hitpad_dsp::bridge::bridge(2, 48_000, rate, 8.7);
        let mut phones = Headphones::new(core.clone(), shared.clone(), rx, rate);
        assert!(patch_tx.push(Patch::Monitor(Some(Box::new(tx)))).is_ok());
        let mut feed = Pump::new(core, shared.clone(), Lead::Virtual, 48_000);

        deck.press(voice(1, sine(200.0, 480_000)), Press::Down);
        let (mut heard, mut sent) = (Vec::new(), Vec::new());
        // Ten blocks of 5 ms with each leader. The second round finds what the first has left.
        for block in 0..60 {
            let lead = if block / 10 % 2 == 0 { Lead::Monitor } else { Lead::Virtual };
            shared.lead.store(lead as u8, Relaxed);
            deck.service();
            let (mut a, mut b) = (vec![0.0; rate as usize / 200 * 2], vec![0.0; 240 * 2]);
            realtime(|| feed.fill(&mut b, 0));
            realtime(|| phones.fill(&mut a, 0));
            heard.extend(a.iter().step_by(2).copied());
            sent.extend(b.iter().step_by(2).copied());
        }
        assert!(max_jump(&heard) < 0.03, "{rate}: {}", max_jump(&heard));
        // From the start of the sound the only silence is that of the bridge while it saves up.
        let sounds = |b: &[f32]| rms(b) > 0.05;
        let start = heard.chunks(rate as usize / 200).position(sounds).unwrap();
        let silent = heard.chunks(rate as usize / 200).skip(start).filter(|b| !sounds(b)).count();
        assert!(silent <= 3 * 2, "{rate}: {silent} blocks of 5 ms");
        assert!(rms(&sent[10 * 240..20 * 240]) > 0.3 && sent[..2400].iter().all(|&v| v == 0.0));
    }
}

/// The microphone is taken from the bridge in parts, and no new data comes until the
/// callback ends.
#[test]
fn long_callback_does_not_starve_the_mic() {
    for (rate, part) in [(48_000, 8192), (48_000, 512), (96_000, 512), (44_100, 8192)] {
        let shared = Arc::new(Shared::new(&plain()));
        let (_, cmd_rx) = ring(8);
        let (trash_tx, _trash) = ring(8);
        let (mut patch_tx, patch_rx) = ring(8);
        let mixer = Mixer::new(shared.clone(), cmd_rx, trash_tx);
        let core = Arc::new(Handoff::new(Core::new(shared.clone(), mixer, patch_rx)));
        let mut pump = Pump::new(core, shared.clone(), Lead::Virtual, rate);
        shared.lead.store(Lead::Virtual as u8, Relaxed);
        let (mut mic, rx) = hitpad_dsp::bridge::bridge(1, rate, 48_000, 8.7);
        assert!(patch_tx.push(Patch::Mic(Some(Box::new(rx)))).is_ok());
        let mut out = vec![0.0; 8192 * 2];
        for _ in 0..60 {
            mic.push(&[0.1; 8192]);
            let mut left = 8192;
            for part in out.chunks_mut(part * 2) {
                left -= part.len() / 2;
                realtime(|| pump.fill(part, left));
            }
        }
        assert_eq!(shared.gaps[0].load(Relaxed), 0, "{rate} Hz by {part}");
        assert!(out.iter().all(|&v| v != 0.0));
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What the mixer costs: the share of one core in real time.
//!
//! The median over blocks is taken, so other processes do not spoil the picture.
//!
//!     cargo run --release -p hitpad-engine --example render_cost -- file.wav

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use hitpad_dsp::ring::ring;
use hitpad_engine::bench::{Deck, Mixer, Shared};
use hitpad_engine::{MixParams, PlayMode, Press, Route, Voice};

const BLOCK: usize = 256;
const SECONDS: usize = 60;

fn main() {
    let path = std::env::args().nth(1).expect("give a WAV: 48 kHz, 16 bit");
    println!("voices | mixer, % of a core | 99% of blocks faster than, µs | reading, % of a core");
    for voices in [0, 1, 16, 32] {
        let shared = Arc::new(Shared::new(&MixParams::default()));
        shared.monitor_ready.store(true, Relaxed);
        let (cmd_tx, cmd_rx) = ring(128);
        let (trash_tx, trash_rx) = ring(256);
        let mut deck = Deck::new(shared.clone(), cmd_tx, trash_rx);
        let mut mixer = Mixer::new(shared, cmd_rx, trash_tx);
        for id in 0..voices {
            let voice = Voice {
                id,
                path: path.clone().into(),
                start: 0,
                end: u64::MAX,
                fade_in: 240,
                fade_out: 1440,
                gain_db: -12.0,
                mode: PlayMode::Restart,
                looped: true,
                solo: false,
                route: Route::Everyone,
            };
            deck.press(voice, Press::Down);
        }
        let mic: Vec<f32> = (0..BLOCK).map(|i| (i as f32 * 0.05).sin() * 0.05).collect();
        let (mut a, mut b) = ([0.0; BLOCK * 2], [0.0; BLOCK * 2]);
        let (mut mix, mut read) = (Vec::new(), Vec::new());
        for block in 0..SECONDS * 48_000 / BLOCK {
            // As in life: read more every 75 ms.
            if block % 14 == 0 {
                let t = Instant::now();
                deck.service();
                read.push(t.elapsed());
            }
            let t = Instant::now();
            mixer.render(BLOCK, Some(&mic), Some(&mut a), Some(&mut b));
            mix.push(t.elapsed());
        }
        mix.sort_unstable();
        read.sort_unstable();
        let share = |sorted: &[Duration], blocks: usize| {
            sorted[sorted.len() / 2].as_secs_f64() / (blocks * BLOCK) as f64 * 48_000.0 * 100.0
        };
        let p99 = mix[mix.len() * 99 / 100].as_secs_f64() * 1e6;
        println!("{voices:7} | {:14.3} | {p99:23.1} | {:14.3}", share(&mix, 1), share(&read, 14));
    }
}

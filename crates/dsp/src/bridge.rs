// SPDX-License-Identifier: Apache-2.0
//! A bridge between two devices with different clocks.
//!
//! The microphone, the headphones and the virtual cable each have their own crystal: in an
//! hour they drift apart by seconds. The bridge keeps a steady reserve in a queue and reads
//! a little faster or slower. The correction (up to 0.5%) is not heard.

use crate::resample::{Quality, Resampler};
use crate::ring::{Consumer, Producer, ring};
use crate::smooth::Tail;

const CHUNK: usize = 256;
/// After this many seconds without a gap the reserve starts to shrink, by this share per
/// second. Slower than the speed correction, or the queue cannot follow.
const CALM: f64 = 20.0;
const CALM_MAX: f64 = 3600.0;
const SHRINK: f64 = 0.005;

pub struct BridgeTx {
    tx: Producer<f32>,
    channels: usize,
}

pub struct BridgeRx {
    rx: Consumer<f32>,
    channels: usize,
    res: Resampler,
    /// Read from the queue but not yet eaten by the resampler.
    buf: [f32; CHUNK * 2],
    buf_at: usize,
    buf_len: usize,
    /// Seconds per frame of output, and frames of input per frame of output.
    period: f64,
    ratio: f64,
    /// The reserve to aim for, in frames of input: the current, the smallest and the
    /// largest.
    target: f64,
    min_target: f64,
    max_target: f64,
    /// Seconds without a gap, and how many to wait before shrinking the reserve.
    calm: f64,
    patience: f64,
    fill_avg: f64,
    integral: f64,
    primed: bool,
    fade: f32,
    tail: Tail,
    underruns: u32,
}

/// `target_ms`: the reserve to start with. It grows by itself when data runs short, and
/// slowly comes back once the gaps stop.
pub fn bridge(channels: usize, in_rate: u32, out_rate: u32, target_ms: f32) -> (BridgeTx, BridgeRx) {
    assert!((1..=2).contains(&channels));
    let target = (target_ms as f64 * 0.001 * in_rate as f64).max(32.0);
    let cap = in_rate as usize / 2; // half a second
    let (tx, rx) = ring(cap * channels);
    (
        BridgeTx { tx, channels },
        BridgeRx {
            rx,
            channels,
            res: Resampler::new(channels, in_rate, out_rate, Quality::Live),
            buf: [0.0; CHUNK * 2],
            buf_at: 0,
            buf_len: 0,
            period: 1.0 / out_rate as f64,
            ratio: in_rate as f64 / out_rate as f64,
            target,
            min_target: target,
            max_target: in_rate as f64 / 5.0,
            calm: 0.0,
            patience: CALM,
            fill_avg: 0.0,
            integral: 0.0,
            primed: false,
            fade: 0.0,
            tail: Tail::default(),
            underruns: 0,
        },
    )
}

impl BridgeTx {
    /// Writes whole frames. What does not fit is dropped: the reader has fallen behind for good.
    pub fn push(&mut self, frames: &[f32]) {
        let room = self.tx.free() / self.channels * self.channels;
        self.tx.push_slice(&frames[..frames.len().min(room)]);
    }
}

impl BridgeRx {
    /// Fills all of `out`. Returns false if there was not enough data and the rest is
    /// filled with silence.
    ///
    /// `later`: how many frames the same callback asks for next. No new data arrives while
    /// it takes them.
    pub fn pull(&mut self, out: &mut [f32], later: usize) -> bool {
        let ch = self.channels;
        let want = out.len() / ch;
        let need = (want + later) as f64 * self.ratio;
        let fill = (self.rx.len() / ch + (self.buf_len - self.buf_at) / ch) as f64;

        if !self.primed {
            // Wait for the reserve and for what is about to be taken right now.
            if fill < self.target + need {
                out.fill(0.0);
                self.tail.add(out, ch);
                return false;
            }
            self.primed = true;
            self.integral = 0.0;
            self.jump(fill, need);
        } else {
            self.relax(want);
            self.steer(fill, need);
        }

        let mut made = 0;
        while made < want {
            if self.buf_at == self.buf_len {
                self.buf_at = 0;
                self.buf_len = self.rx.pop_slice(&mut self.buf[..CHUNK * ch]);
                if self.buf_len == 0 {
                    break;
                }
            }
            let (used, n) = self.res.process(&self.buf[self.buf_at..self.buf_len], &mut out[made * ch..]);
            self.buf_at += used * ch;
            made += n;
        }
        self.fade_in(&mut out[..made * ch]);
        if made > 0 {
            self.tail.keep(&out[(made - 1) * ch..made * ch]);
        }
        self.tail.add(&mut out[..made * ch], ch);
        if made == want {
            return true;
        }

        // The data ran out: save up a larger reserve.
        self.tail.cut();
        out[made * ch..].fill(0.0);
        self.tail.add(&mut out[made * ch..], ch);
        self.primed = false;
        self.underruns += 1;
        self.target = (self.target * 1.5).min(self.max_target);
        // The reserve was shrunk too early: wait longer next time.
        if self.calm > self.patience {
            self.patience = (self.patience * 2.0).min(CALM_MAX);
        }
        self.calm = 0.0;
        false
    }

    /// Throws away what has piled up and starts as at first: with the reserve and a soft start.
    pub fn clear(&mut self) {
        self.rx.skip(usize::MAX);
        (self.buf_at, self.buf_len) = (0, 0);
        self.primed = false;
        self.tail = Tail::default();
    }

    pub fn underruns(&self) -> u32 {
        self.underruns
    }

    pub fn target_frames(&self) -> usize {
        self.target as usize
    }

    /// One hiccup must not stay as a delay until the end of the call.
    fn relax(&mut self, want: usize) {
        let dt = want as f64 * self.period;
        self.calm += dt;
        if self.calm > self.patience {
            self.target = (self.target * (1.0 - SHRINK * dt)).max(self.min_target);
        }
    }

    /// The reserve is measured after the whole callback has read, hence minus `need`.
    fn steer(&mut self, fill: f64, need: f64) {
        let left = fill - need;
        // Too much has piled up after a hang: jump over it.
        if left > self.target * 4.0 + need * 2.0 {
            self.tail.cut();
            self.jump(fill, need);
        }
        self.fill_avg += (left - self.fill_avg) * 0.02;
        let err = (self.fill_avg - self.target) / self.target;
        self.integral = (self.integral + err * 2e-6).clamp(-0.003, 0.003);
        self.res.set_speed(1.0 + (err * 0.002 + self.integral).clamp(-0.005, 0.005));
    }

    /// Keeps exactly the reserve and throws the rest away, the oldest first. Old samples in
    /// the queue and in the memory of the filter would leave a seam where the sound has
    /// already faded back in.
    fn jump(&mut self, fill: f64, need: f64) {
        let extra = (fill - need - self.target).max(0.0) as usize * self.channels;
        let old = extra.min(self.buf_len - self.buf_at);
        self.buf_at += old;
        self.rx.skip(extra - old);
        self.res.reset();
        self.fill_avg = self.target;
        self.fade = 0.0;
    }

    /// A soft start over 5 ms after a pause.
    fn fade_in(&mut self, out: &mut [f32]) {
        if self.fade >= 1.0 {
            return;
        }
        for frame in out.chunks_exact_mut(self.channels) {
            self.fade = (self.fade + 1.0 / 240.0).min(1.0);
            frame.iter_mut().for_each(|v| *v *= self.fade);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two devices with their own clocks. Volume 0.5, period of 109 frames.
    struct Rig {
        tx: BridgeTx,
        rx: BridgeRx,
        /// The real rate and the block of the writer and of the reader.
        input: (f64, usize),
        output: (f64, usize),
        /// The reader takes a block in parts no larger than this.
        part: usize,
        t_in: f64,
        t_out: f64,
        n: u64,
        /// The writer is silent until this time, then hands over all that piled up at once.
        stall: f64,
        late: Vec<f32>,
        last: f32,
        jump: f32,
    }

    impl Rig {
        fn new(input: (u32, f64, usize), output: (u32, usize), ms: f32) -> Self {
            let (tx, rx) = bridge(1, input.0, output.0, ms);
            Self {
                tx,
                rx,
                input: (input.0 as f64 * (1.0 + input.1 * 1e-6), input.2),
                output: (output.0 as f64, output.1),
                part: output.1,
                t_in: 0.0,
                t_out: 0.0,
                n: 0,
                stall: 0.0,
                late: Vec::new(),
                last: 0.0,
                jump: 0.0,
            }
        }

        fn run(&mut self, secs: f64) {
            let until = self.t_out + secs;
            while self.t_out < until {
                if self.t_in <= self.t_out {
                    self.late.extend((0..self.input.1).map(|i| wave(self.n + i as u64)));
                    self.n += self.input.1 as u64;
                    self.t_in += self.input.1 as f64 / self.input.0;
                    if self.t_in > self.stall {
                        self.tx.push(&self.late);
                        self.late.clear();
                    }
                    continue;
                }
                let mut out = vec![0.0; self.output.1];
                let mut left = out.len();
                for part in out.chunks_mut(self.part) {
                    left -= part.len();
                    self.rx.pull(part, left);
                }
                for v in out {
                    self.jump = self.jump.max((v - self.last).abs());
                    self.last = v;
                }
                self.t_out += self.output.1 as f64 / self.output.0;
            }
        }

        fn hiccup(&mut self, secs: f64) {
            self.stall = self.t_out + secs;
        }
    }

    fn wave(n: u64) -> f32 {
        (n as f64 * 0.0576).sin() as f32 * 0.5
    }

    #[test]
    fn survives_clock_drift() {
        for (ppm, i, o) in [(300.0, 512, 480), (-300.0, 480, 512), (0.0, 128, 1024), (100.0, 1024, 128)] {
            let mut rig = Rig::new((48_000, ppm, i), (48_000, o), 20.0);
            rig.run(240.0);
            let rx = &rig.rx;
            assert!(rx.underruns() <= 4, "ppm {ppm}, blocks {i}/{o}: {} gaps", rx.underruns());
            // A clean sine even across gaps: neighbouring samples do not jump.
            assert!(rig.jump < 0.035, "ppm {ppm}, blocks {i}/{o}: jump {}", rig.jump);
        }
    }

    /// The reserve is measured in frames of input, but frames of output are asked for.
    #[test]
    fn first_blocks_fit_any_rate_and_any_callback() {
        for (out_rate, block, part) in [
            (16_000, 512, 512),
            (8000, 1024, 1024),
            (96_000, 512, 512),
            (48_000, 8192, 1024),
            (96_000, 960, 512),
            (16_000, 2048, 1024),
        ] {
            let mut rig = Rig::new((48_000, 100.0, 256), (out_rate, block), 8.7);
            rig.part = part;
            rig.run(60.0);
            assert_eq!(rig.rx.underruns(), 0, "{out_rate} Hz, {block} by {part}");
        }
    }

    #[test]
    fn restart_after_a_gap_does_not_click() {
        for block in [128, 512] {
            let mut rig = Rig::new((48_000, 0.0, 256), (48_000, block), 10.0);
            for _ in 0..40 {
                // A different place of the wave each time.
                rig.run(0.37);
                rig.hiccup(0.1);
            }
            assert!(rig.rx.underruns() > 3, "there were no gaps");
            assert!(rig.jump < 0.035, "block {block}: jump {}", rig.jump);
        }
    }

    /// The queue can run dry on any frame of a block, the first one too.
    #[test]
    fn end_of_data_never_clicks() {
        for extra in 0..256 {
            let (mut tx, mut rx) = bridge(1, 48_000, 48_000, 5.0);
            let input: Vec<f32> = (0..1000 + extra).map(wave).collect();
            tx.push(&input[..400]);
            let mut heard = vec![0.0; 1536];
            rx.pull(&mut heard[..128], 0);
            tx.push(&input[400..]);
            heard[128..].chunks_mut(128).for_each(|block| _ = rx.pull(block, 0));
            assert_eq!((rx.underruns(), heard.last()), (1, Some(&0.0)));
            let jump = heard.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(jump < 0.035, "{extra}: jump {jump}");
        }
    }

    #[test]
    fn one_hiccup_is_not_a_delay_forever() {
        let mut rig = Rig::new((48_000, 200.0, 256), (48_000, 256), 10.0);
        rig.run(5.0);
        let start = rig.rx.target_frames();
        for secs in [0.05, 0.1, 0.2] {
            rig.hiccup(secs);
            rig.run(3.0);
        }
        let grown = rig.rx.target_frames();
        let gaps = rig.rx.underruns();
        assert!(gaps > 0 && grown > start * 3 / 2, "reserve {start}, became {grown}");
        rig.run(600.0);
        assert_eq!((rig.rx.target_frames(), rig.rx.underruns()), (start, gaps));
        // The queue itself got shorter too, not only the target.
        assert!(rig.rx.fill_avg < start as f64 + 256.0, "{}", rig.rx.fill_avg);
    }

    #[test]
    fn regular_hiccups_do_not_bring_a_gap_each_time() {
        let mut rig = Rig::new((48_000, 0.0, 256), (48_000, 256), 10.0);
        for _ in 0..60 {
            rig.run(60.0);
            rig.hiccup(0.03);
        }
        assert!(rig.rx.underruns() <= 10, "{}", rig.rx.underruns());
    }

    #[test]
    fn empty_bridge_gives_silence() {
        let (_tx, mut rx) = bridge(2, 44_100, 48_000, 10.0);
        let mut out = [1.0; 512];
        assert!(!rx.pull(&mut out, 0));
        assert!(out.iter().all(|&v| v == 0.0));
    }
}

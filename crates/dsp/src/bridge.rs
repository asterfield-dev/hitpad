//! Мост между двумя устройствами с разными часами.
//!
//! У микрофона, наушников и виртуального кабеля свои кварцы: за час набегают
//! секунды расхождения. Мост держит в очереди постоянный запас и чуть
//! ускоряет или замедляет чтение. На слух поправка незаметна (до 0,5%).

use crate::resample::{Quality, Resampler};
use crate::ring::{Consumer, Producer, ring};

const CHUNK: usize = 256;

pub struct BridgeTx {
    tx: Producer<f32>,
    channels: usize,
}

pub struct BridgeRx {
    rx: Consumer<f32>,
    channels: usize,
    res: Resampler,
    /// Прочитано из очереди, но ещё не съедено ресемплером.
    buf: [f32; CHUNK * 2],
    buf_at: usize,
    buf_len: usize,
    /// Запас, к которому стремимся, в кадрах входа.
    target: usize,
    max_target: usize,
    fill_avg: f64,
    integral: f64,
    primed: bool,
    fade: f32,
    underruns: u32,
}

/// `target_ms`: начальный запас. При нехватке данных он вырастет сам.
pub fn bridge(channels: usize, in_rate: u32, out_rate: u32, target_ms: f32) -> (BridgeTx, BridgeRx) {
    assert!((1..=2).contains(&channels));
    let target = (target_ms * 0.001 * in_rate as f32) as usize;
    let cap = in_rate as usize / 2; // полсекунды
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
            target: target.max(32),
            max_target: in_rate as usize / 5,
            fill_avg: 0.0,
            integral: 0.0,
            primed: false,
            fade: 0.0,
            underruns: 0,
        },
    )
}

impl BridgeTx {
    /// Пишет целые кадры. Лишнее отбрасывается: читатель отстал навсегда.
    pub fn push(&mut self, frames: &[f32]) {
        let room = self.tx.free() / self.channels * self.channels;
        self.tx.push_slice(&frames[..frames.len().min(room)]);
    }
}

impl BridgeRx {
    /// Заполняет `out` целиком. Возвращает false, если данных не хватило и
    /// остаток заполнен тишиной.
    pub fn pull(&mut self, out: &mut [f32]) -> bool {
        let ch = self.channels;
        let want = out.len() / ch;
        let fill = self.rx.len() / ch + (self.buf_len - self.buf_at) / ch;

        if !self.primed {
            // Ждём запас и ещё столько, сколько заберём прямо сейчас.
            if fill < self.target + want {
                out.fill(0.0);
                return false;
            }
            self.primed = true;
            self.fade = 0.0;
            self.integral = 0.0;
            self.drop_excess(fill, self.target + want);
            self.fill_avg = self.target as f64;
        } else {
            self.steer(fill, want);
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
        if made == want {
            return true;
        }

        // Данные кончились: гасим хвост и копим запас побольше.
        out[made * ch..].fill(0.0);
        fade_out_tail(&mut out[..made * ch], ch);
        self.primed = false;
        self.underruns += 1;
        self.target = (self.target * 3 / 2).min(self.max_target);
        false
    }

    pub fn underruns(&self) -> u32 {
        self.underruns
    }

    pub fn target_frames(&self) -> usize {
        self.target
    }

    /// Запас меряем после чтения блока, поэтому вычитаем `want`.
    fn steer(&mut self, fill: usize, want: usize) {
        let left = fill as f64 - want as f64;
        // После зависания накопилось слишком много: перепрыгиваем.
        if left > (self.target * 4 + want * 2) as f64 {
            self.drop_excess(fill, self.target + want);
            self.fill_avg = self.target as f64;
            self.fade = 0.0;
        }
        self.fill_avg += (left - self.fill_avg) * 0.02;
        let err = (self.fill_avg - self.target as f64) / self.target as f64;
        self.integral = (self.integral + err * 2e-6).clamp(-0.003, 0.003);
        self.res.set_speed(1.0 + (err * 0.002 + self.integral).clamp(-0.005, 0.005));
    }

    fn drop_excess(&mut self, fill: usize, keep: usize) {
        self.rx.skip(fill.saturating_sub(keep) * self.channels);
    }

    /// Плавное начало за 5 мс после паузы.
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

fn fade_out_tail(out: &mut [f32], ch: usize) {
    let n = (out.len() / ch).min(64);
    let start = out.len() / ch - n;
    for (i, frame) in out[start * ch..].chunks_exact_mut(ch).enumerate() {
        let g = 1.0 - (i + 1) as f32 / n as f32;
        frame.iter_mut().for_each(|v| *v *= g);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Час работы двух устройств: `ppm` расхождение часов, блоки разного размера.
    fn run(ppm: f64, in_block: usize, out_block: usize, secs: f64) -> (BridgeRx, Vec<f32>) {
        let (mut tx, mut rx) = bridge(1, 48_000, 48_000, 20.0);
        let in_rate = 48_000.0 * (1.0 + ppm * 1e-6);
        let (mut t_in, mut t_out, mut n) = (0.0f64, 0.0f64, 0u64);
        let mut tail = Vec::new();
        while t_out < secs {
            if t_in <= t_out {
                let b: Vec<f32> =
                    (0..in_block).map(|i| ((n + i as u64) as f64 * 0.0576).sin() as f32 * 0.5).collect();
                n += in_block as u64;
                tx.push(&b);
                t_in += in_block as f64 / in_rate;
            } else {
                let mut o = vec![0.0; out_block];
                rx.pull(&mut o);
                t_out += out_block as f64 / 48_000.0;
                if t_out > secs - 1.0 {
                    tail.extend_from_slice(&o);
                }
            }
        }
        (rx, tail)
    }

    #[test]
    fn survives_clock_drift() {
        for (ppm, i, o) in [(300.0, 512, 480), (-300.0, 480, 512), (0.0, 128, 1024), (100.0, 1024, 128)] {
            let (rx, tail) = run(ppm, i, o, 240.0);
            assert!(rx.underruns() <= 4, "ppm {ppm}, блоки {i}/{o}: обрывов {}", rx.underruns());
            // В конце чистый синус: соседние отсчёты не прыгают.
            let jump = tail.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(jump < 0.035, "ppm {ppm}, блоки {i}/{o}: скачок {jump}");
        }
    }

    #[test]
    fn empty_bridge_gives_silence() {
        let (_tx, mut rx) = bridge(2, 44_100, 48_000, 10.0);
        let mut out = [1.0; 512];
        assert!(!rx.pull(&mut out));
        assert!(out.iter().all(|&v| v == 0.0));
    }
}

//! Огибающая звука для рисования волны.

use std::ops::Range;

const MAX_COLUMNS: usize = 1024;
/// Кадров в столбике у самых коротких звуков: подробнее на экране не увидеть.
const MIN_BUCKET: u64 = 64;

/// Минимум и максимум на столбик, до 1024 столбиков.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Peaks(pub(crate) Vec<[i8; 2]>);

impl Peaks {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Столбики как есть: (минимум, максимум) в долях от 127.
    pub fn as_slice(&self) -> &[[i8; 2]] {
        &self.0
    }

    /// `n` столбиков (минимум, максимум) в -1..=1 для куска `range` из звука
    /// длиной `total_frames`.
    pub fn columns(&self, range: Range<u64>, total_frames: u64, n: usize) -> Vec<(f32, f32)> {
        let end = range.end.min(total_frames);
        let start = range.start.min(end);
        if self.0.is_empty() || n == 0 || start == end {
            return vec![(0.0, 0.0); n];
        }
        // Ширина столбика восстанавливается из длины: она не хранится, чтобы
        // файл пиков оставался голым массивом.
        let bucket = bucket_for(total_frames) as f64;
        let bucket = if total_frames.div_ceil(bucket as u64) == self.0.len() as u64 {
            bucket
        } else {
            total_frames as f64 / self.0.len() as f64
        };
        let len = (end - start) as f64;
        (0..n)
            .map(|i| {
                let a = start as f64 + len * i as f64 / n as f64;
                let b = start as f64 + len * (i + 1) as f64 / n as f64;
                let first = ((a / bucket) as usize).min(self.0.len() - 1);
                let last = ((b / bucket).ceil() as usize).clamp(first + 1, self.0.len());
                let [lo, hi] = self.0[first..last]
                    .iter()
                    .fold([i8::MAX, i8::MIN], |acc, p| [acc[0].min(p[0]), acc[1].max(p[1])]);
                (unit(lo), unit(hi))
            })
            .collect()
    }

    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|p| [p[0] as u8, p[1] as u8]).collect()
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let ok = bytes.len().is_multiple_of(2) && bytes.len() <= MAX_COLUMNS * 2;
        ok.then(|| Self(bytes.chunks_exact(2).map(|b| [b[0] as i8, b[1] as i8]).collect()))
    }
}

fn unit(v: i8) -> f32 {
    (f32::from(v) / 127.0).max(-1.0)
}

fn bucket_for(total_frames: u64) -> u64 {
    let mut bucket = MIN_BUCKET;
    while total_frames.div_ceil(bucket) > MAX_COLUMNS as u64 {
        bucket *= 2;
    }
    bucket
}

/// Копит пики, не зная длины заранее: при переполнении столбики сливаются
/// попарно и дальше набираются вдвое более широкими.
pub(crate) struct PeaksBuilder {
    done: Vec<[i8; 2]>,
    bucket: u64,
    filled: u64,
    lo: i16,
    hi: i16,
}

impl PeaksBuilder {
    pub fn new() -> Self {
        Self { done: Vec::with_capacity(MAX_COLUMNS + 1), bucket: MIN_BUCKET, filled: 0, lo: 0, hi: 0 }
    }

    pub fn push(&mut self, frame: &[i16]) {
        if self.filled == 0 {
            (self.lo, self.hi) = (frame[0], frame[0]);
        }
        for &v in frame {
            self.lo = self.lo.min(v);
            self.hi = self.hi.max(v);
        }
        self.filled += 1;
        if self.filled < self.bucket {
            return;
        }
        if self.done.len() == MAX_COLUMNS {
            // Набранный столбик становится половиной широкого и копится дальше.
            self.halve();
        } else {
            self.done.push(pack(self.lo, self.hi));
            self.filled = 0;
        }
    }

    fn halve(&mut self) {
        for i in 0..MAX_COLUMNS / 2 {
            let (a, b) = (self.done[i * 2], self.done[i * 2 + 1]);
            self.done[i] = [a[0].min(b[0]), a[1].max(b[1])];
        }
        self.done.truncate(MAX_COLUMNS / 2);
        self.bucket *= 2;
    }

    pub fn finish(mut self) -> Peaks {
        if self.filled > 0 {
            if self.done.len() == MAX_COLUMNS {
                self.halve();
            }
            self.done.push(pack(self.lo, self.hi));
        }
        Peaks(self.done)
    }
}

/// Округление наружу: тихий, но не пустой звук не должен рисоваться нулём.
fn pack(lo: i16, hi: i16) -> [i8; 2] {
    [(lo >> 8) as i8, ((i32::from(hi) + 255) >> 8).min(127) as i8]
}

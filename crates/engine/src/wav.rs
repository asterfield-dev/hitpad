// SPDX-License-Identifier: Apache-2.0
//! Reading WAV: 16-bit PCM, 48 kHz, 1 or 2 channels. `hitpad-library` writes nothing else.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use hitpad_dsp::RATE;

pub struct Wav {
    file: File,
    /// Where the samples start in the file.
    data_at: u64,
    pub channels: usize,
    pub frames: u64,
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

impl Wav {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut head = [0u8; 12];
        file.read_exact(&mut head)?;
        if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
            return Err(bad("not a WAV file"));
        }
        let mut channels = 0;
        let mut at = 12;
        loop {
            let mut chunk = [0u8; 8];
            file.read_exact(&mut chunk)?;
            at += 8;
            let len = u32::from_le_bytes(chunk[4..].try_into().unwrap()) as u64;
            match &chunk[..4] {
                b"fmt " => channels = read_format(&mut file, len)?,
                b"data" if channels == 0 => return Err(bad("no format chunk before the data")),
                b"data" => {
                    // An unfinished file promises more than it holds, and a streaming writer puts
                    // 0 or 0xFFFFFFFF in the length.
                    let real = size.saturating_sub(at);
                    let len = if len == 0 { real } else { len.min(real) };
                    return Ok(Self { file, data_at: at, channels, frames: len / (channels as u64 * 2) });
                }
                _ => {}
            }
            // Chunks are aligned to an even boundary.
            at += len + (len & 1);
            file.seek(SeekFrom::Start(at))?;
        }
    }

    /// Reads frames from `from` as raw bytes of the file.
    pub fn read(&mut self, from: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(self.data_at + from * self.channels as u64 * 2))?;
        self.file.read_exact(bytes)
    }
}

/// Returns the number of channels, or an error if the format is not ours.
fn read_format(file: &mut File, len: u64) -> io::Result<usize> {
    let mut f = [0u8; 40];
    let n = (len as usize).min(f.len());
    if n < 16 {
        return Err(bad("format chunk is truncated"));
    }
    file.read_exact(&mut f[..n])?;
    let u16_at = |i: usize| u16::from_le_bytes([f[i], f[i + 1]]);
    // In WAVE_FORMAT_EXTENSIBLE the real code is at the start of the GUID.
    let code = if u16_at(0) == 0xFFFE && n >= 26 { u16_at(24) } else { u16_at(0) };
    let rate = u32::from_le_bytes(f[4..8].try_into().unwrap());
    let channels = u16_at(2) as usize;
    if code != 1 || u16_at(14) != 16 || rate != RATE || !(1..=2).contains(&channels) {
        return Err(bad("expected 16-bit PCM, 48 kHz, 1 or 2 channels"));
    }
    Ok(channels)
}

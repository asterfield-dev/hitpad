// SPDX-License-Identifier: Apache-2.0
//! WAV i16 48 kHz: the only format the library stores sounds in.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

use hitpad_dsp::loudness::{Loudness, Meter};

pub(crate) const HEADER_LEN: u64 = 44;
const BLOCK_FRAMES: usize = 4096;

pub(crate) fn header(channels: u16, data_len: u32) -> [u8; HEADER_LEN as usize] {
    let rate = hitpad_dsp::RATE;
    let align = channels * 2;
    let mut h = [0u8; HEADER_LEN as usize];
    h[0..4].copy_from_slice(b"RIFF");
    // Wrapping: the length also comes from damaged files of others.
    h[4..8].copy_from_slice(&data_len.wrapping_add(HEADER_LEN as u32 - 8).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * u32::from(align)).to_le_bytes());
    h[32..34].copy_from_slice(&align.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

/// Reads only what the library writes itself (a header of 44 bytes).
pub(crate) struct WavReader {
    file: File,
    pub channels: u8,
    pub frames: u64,
    bytes: Vec<u8>,
}

impl WavReader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut h = [0u8; HEADER_LEN as usize];
        file.read_exact(&mut h)?;
        let channels = u16::from_le_bytes([h[22], h[23]]);
        let data_len = u32::from_le_bytes([h[40], h[41], h[42], h[43]]);
        if !(1..=2).contains(&channels) || h != header(channels, data_len) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a sound from the library"));
        }
        // A truncated file is read up to where it ends.
        let available = file.metadata()?.len().saturating_sub(HEADER_LEN);
        let frames = u64::from(data_len).min(available) / (u64::from(channels) * 2);
        Ok(Self { file, channels: channels as u8, frames, bytes: Vec::new() })
    }

    /// Samples of the frames `range`, channels interleaved.
    pub fn read(&mut self, range: Range<u64>, out: &mut Vec<i16>) -> io::Result<()> {
        let end = range.end.min(self.frames);
        let start = range.start.min(end);
        let frame = u64::from(self.channels) * 2;
        self.bytes.resize(((end - start) * frame) as usize, 0);
        self.file.seek(SeekFrom::Start(HEADER_LEN + start * frame))?;
        self.file.read_exact(&mut self.bytes)?;
        out.clear();
        out.extend(self.bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        Ok(())
    }
}

/// Rewrites stereo with identical channels as mono in place: writing always lags
/// behind reading, so no second file is needed.
pub(crate) fn collapse_to_mono(file: &mut File, frames: u64) -> io::Result<()> {
    let mut stereo = vec![0u8; BLOCK_FRAMES * 4];
    let mut mono = Vec::with_capacity(BLOCK_FRAMES * 2);
    let mut done = 0u64;
    while done < frames {
        let n = (frames - done).min(BLOCK_FRAMES as u64) as usize;
        file.seek(SeekFrom::Start(HEADER_LEN + done * 4))?;
        file.read_exact(&mut stereo[..n * 4])?;
        mono.clear();
        for f in stereo[..n * 4].chunks_exact(4) {
            mono.extend_from_slice(&f[..2]);
        }
        file.seek(SeekFrom::Start(HEADER_LEN + done * 2))?;
        file.write_all(&mono)?;
        done += n as u64;
    }
    file.set_len(HEADER_LEN + frames * 2)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header(1, (frames * 2) as u32))
}

/// The loudness of the piece `range` (in frames) of a finished sound.
pub fn measure(wav: &Path, range: Range<u64>) -> io::Result<Loudness> {
    let mut reader = WavReader::open(wav)?;
    let end = range.end.min(reader.frames);
    let mut at = range.start.min(end);
    let seconds = ((end - at) / u64::from(hitpad_dsp::RATE)) as usize + 1;
    let mut meter = Meter::new(usize::from(reader.channels), seconds);
    let mut ints = Vec::new();
    let mut floats = Vec::new();
    while at < end {
        let next = (at + BLOCK_FRAMES as u64).min(end);
        reader.read(at..next, &mut ints)?;
        floats.clear();
        floats.extend(ints.iter().map(|&v| f32::from(v) / 32768.0));
        meter.push(&floats);
        at = next;
    }
    Ok(meter.finish())
}

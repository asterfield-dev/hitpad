// SPDX-License-Identifier: Apache-2.0
//! The encoder delay in mp4: symphonia does not read the edit list (`elst`), and without
//! it a couple of dozen milliseconds of silence stay at the start of every m4a.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// We read no more: the `moov` of a three-hour file takes a few megabytes.
const MAX_MOOV: u64 = 64 << 20;

/// Which piece of the decoded sound to show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edit {
    pub skip_seconds: f64,
    pub seconds: Option<f64>,
}

/// The edit of the first audio track, if there is one.
pub(crate) fn audio_edit(path: &Path) -> Option<Edit> {
    let moov = read_moov(&mut File::open(path).ok()?).ok()??;
    let movie_scale = timescale(child(&moov, b"mvhd")?)?;
    let trak = children(&moov).filter(|(name, _)| name == b"trak").map(|(_, body)| body).find(|trak| {
        let handler = child(trak, b"mdia").and_then(|m| child(m, b"hdlr"));
        handler.and_then(|h| h.get(8..12)) == Some(b"soun")
    })?;
    let media_scale = timescale(child(child(trak, b"mdia")?, b"mdhd")?)?;
    let elst = child(child(trak, b"edts")?, b"elst")?;
    let version = *elst.first()?;
    let count = be(elst.get(4..8)?);
    let (size, half) = if version == 1 { (20, 8) } else { (12, 4) };
    let pieces: Vec<(u64, u64)> = elst
        .get(8..)?
        .chunks_exact(size)
        .take(count as usize)
        // A negative time (all ones) means a pause before the sound.
        .filter(|entry| entry[half] & 0x80 == 0)
        .map(|entry| (be(&entry[half..half * 2]), be(&entry[..half])))
        .collect();
    let skip = pieces.iter().map(|&(time, _)| time).min()?;
    // An edit of several pieces is not reproduced: better to give the whole sound than to
    // silently lose all that comes after the first.
    let length = if let [(_, length)] = pieces[..] { length } else { 0 };
    Some(Edit {
        skip_seconds: skip as f64 / media_scale as f64,
        seconds: (length > 0).then(|| length as f64 / movie_scale as f64),
    })
}

fn read_moov(file: &mut File) -> io::Result<Option<Vec<u8>>> {
    let len = file.metadata()?.len();
    let mut at = 0u64;
    while at + 8 <= len {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head[..8])?;
        let (mut size, mut body) = (be(&head[..4]), 8);
        if size == 1 {
            file.read_exact(&mut head[8..])?;
            (size, body) = (be(&head[8..]), 16);
        } else if size == 0 {
            size = len - at;
        }
        if size < body || size > len - at {
            break;
        }
        if &head[4..8] == b"moov" && size - body <= MAX_MOOV {
            let mut moov = vec![0; (size - body) as usize];
            file.seek(SeekFrom::Start(at + body))?;
            file.read_exact(&mut moov)?;
            return Ok(Some(moov));
        }
        at += size;
    }
    Ok(None)
}

fn children(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = be(data.get(..4)?) as usize;
        let name = data.get(4..8)?;
        let body = data.get(8..size)?;
        data = &data[size..];
        Some((name, body))
    })
}

fn child<'a>(data: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    children(data).find(|(n, _)| *n == name).map(|(_, body)| body)
}

/// `mvhd` and `mdhd` are built the same way: a version, two dates, then the timescale.
fn timescale(body: &[u8]) -> Option<u32> {
    let at = if *body.first()? == 1 { 20 } else { 12 };
    let scale = be(body.get(at..at + 4)?) as u32;
    (scale > 0).then_some(scale)
}

fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |v, &b| (v << 8) | u64::from(b))
}

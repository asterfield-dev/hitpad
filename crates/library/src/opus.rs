// SPDX-License-Identifier: Apache-2.0
//! Opus on top of `opus-decoder`. We parse a multichannel stream ourselves: the packet
//! splitter of the crate takes the first byte (TOC) for a length and does not read what
//! libopus writes.

use hitpad_dsp::RATE;
use opus_decoder::OpusDecoder;
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::audio::AudioCodecParameters;

use crate::guard::guarded;

struct Elementary {
    decoder: OpusDecoder,
    channels: usize,
    pcm: Vec<f32>,
}

pub(crate) struct Opus {
    streams: Vec<Elementary>,
    /// For each output channel: (stream, channel in it). `None`: silence.
    mapping: Vec<Option<(usize, usize)>>,
    pub layout: Vec<Position>,
    pub pre_skip: u64,
    gain: f32,
}

impl Opus {
    /// `None`: there is nothing to decode such a layout with.
    pub fn new(params: &AudioCodecParameters, big_endian: bool) -> Option<Self> {
        let head = params.extra_data.as_deref().filter(|h| h.len() >= 19 && h.starts_with(b"OpusHead"));
        let channels = match head {
            Some(h) => usize::from(h[9]),
            None => params.channels.as_ref().map_or(2, Channels::count),
        };
        // In mp4 the same header is in `dOps`, but the numbers there are big-endian.
        let word = |h: &[u8], at: usize| {
            let b = [h[at], h[at + 1]];
            if big_endian { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
        };
        let pre_skip = head.map_or(0, |h| u64::from(word(h, 10)));
        let gain_q8 = head.map_or(0, |h| word(h, 16) as i16);
        let layout = vorbis_layout(channels)?;
        let (count, coupled, table) = match head {
            Some(h) if h[18] != 0 => {
                let (&count, &coupled) = (h.get(19)?, h.get(20)?);
                (usize::from(count), usize::from(coupled), h.get(21..21 + channels)?.to_vec())
            }
            _ if channels <= 2 => (1, channels - 1, (0..channels as u8).collect()),
            _ => return None,
        };
        if count == 0 || coupled > count {
            return None;
        }
        let mapping = table
            .iter()
            .map(|&slot| {
                let slot = usize::from(slot);
                match slot {
                    255 => Some(None),
                    s if s < coupled * 2 => Some(Some((s / 2, s % 2))),
                    s if s < count + coupled => Some(Some((s - coupled, 0))),
                    _ => None,
                }
            })
            .collect::<Option<Vec<_>>>()?;
        let streams = (0..count)
            .map(|i| {
                let channels = if i < coupled { 2 } else { 1 };
                let decoder = OpusDecoder::new(RATE, channels).ok()?;
                // The limit of a packet by the standard: 120 ms.
                let pcm = vec![0.0; OpusDecoder::MAX_FRAME_SIZE_48K * channels];
                Some(Elementary { decoder, channels, pcm })
            })
            .collect::<Option<Vec<_>>>()?;
        let gain = hitpad_dsp::db_to_gain(f32::from(gain_q8) / 256.0);
        Some(Self { streams, mapping, layout, pre_skip, gain })
    }

    /// Writes interleaved frames to `out`. `false`: the packet is damaged.
    pub fn decode(&mut self, mut data: &[u8], out: &mut Vec<f32>) -> bool {
        let count = self.streams.len();
        let mut frames = 0;
        for (i, stream) in self.streams.iter_mut().enumerate() {
            let own;
            let packet = if i + 1 == count {
                data
            } else {
                let Some((packet, rest)) = split_self_delimited(data) else { return false };
                (own, data) = (packet, rest);
                &own
            };
            // The decoder would take an empty packet for a loss and start making sound up.
            if packet.is_empty() {
                return false;
            }
            let Some(n) = decode_guarded(&mut stream.decoder, packet, &mut stream.pcm) else {
                return false;
            };
            if i > 0 && n != frames {
                return false;
            }
            frames = n;
        }
        out.clear();
        for frame in 0..frames {
            out.extend(self.mapping.iter().map(|slot| {
                slot.map_or(0.0, |(s, c)| {
                    let stream = &self.streams[s];
                    stream.pcm[frame * stream.channels + c] * self.gain
                })
            }));
        }
        true
    }
}

/// The decoder crate panicked on some damaged packets. Our copy no longer does on those we
/// know of, but one packet must not bring down the import.
fn decode_guarded(decoder: &mut OpusDecoder, packet: &[u8], pcm: &mut [f32]) -> Option<usize> {
    guarded(|| decoder.decode_float(packet, pcm, false).ok()).flatten()
}

/// Splits off a packet with its own length (RFC 6716, appendix B) and turns it into a
/// normal one by dropping the extra length field.
fn split_self_delimited(data: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let code = data.first()? & 3;
    let mut at = 1;
    let (mut count, mut vbr, mut padding) = (1, false, 0);
    match code {
        1 => count = 2,
        3 => {
            let byte = *data.get(at)?;
            at += 1;
            (count, vbr) = (usize::from(byte & 0x3f), byte & 0x80 != 0);
            if byte & 0x40 != 0 {
                loop {
                    let p = *data.get(at)?;
                    at += 1;
                    padding += usize::from(p.min(254));
                    if p != 255 {
                        break;
                    }
                }
            }
        }
        _ => {}
    }
    let length = |at: &mut usize| {
        let first = usize::from(*data.get(*at)?);
        *at += 1;
        if first < 252 {
            return Some(first);
        }
        let second = usize::from(*data.get(*at)?);
        *at += 1;
        Some(first + 4 * second)
    };
    let listed = match code {
        2 => 1,
        3 if vbr => count.checked_sub(1)?,
        _ => 0,
    };
    let mut body = 0;
    for _ in 0..listed {
        body += length(&mut at)?;
    }
    let extra_from = at;
    let last = length(&mut at)?;
    body += if code == 1 || (code == 3 && !vbr) { last * count } else { last };
    let end = at.checked_add(body + padding)?;
    let mut packet = data.get(..extra_from)?.to_vec();
    packet.extend_from_slice(data.get(at..end)?);
    Some((packet, &data[end..]))
}

/// The channel order of Vorbis, Opus uses it too.
fn vorbis_layout(channels: usize) -> Option<Vec<Position>> {
    use Position as P;
    let (l, c, r) = (P::FRONT_LEFT, P::FRONT_CENTER, P::FRONT_RIGHT);
    let (rl, rr, sl, sr) = (P::REAR_LEFT, P::REAR_RIGHT, P::SIDE_LEFT, P::SIDE_RIGHT);
    let (lfe, rc) = (P::LFE1, P::REAR_CENTER);
    Some(match channels {
        1 => vec![c],
        2 => vec![l, r],
        3 => vec![l, c, r],
        4 => vec![l, r, rl, rr],
        5 => vec![l, c, r, rl, rr],
        6 => vec![l, c, r, rl, rr, lfe],
        7 => vec![l, c, r, sl, sr, rc, lfe],
        8 => vec![l, c, r, sl, sr, rl, rr, lfe],
        _ => return None,
    })
}

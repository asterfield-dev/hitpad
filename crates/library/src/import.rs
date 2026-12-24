// SPDX-License-Identifier: Apache-2.0
//! Importing a file: decoding, downmix, 48 kHz, WAV i16. All streamed: memory does not
//! depend on the length of the file.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use hitpad_dsp::RATE;
use hitpad_dsp::resample::{Quality, Resampler};
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::well_known::{CODEC_ID_AAC, CODEC_ID_OPUS};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::{MetadataOptions, RawValue, StandardTag};
use symphonia::core::packet::Packet;

use crate::guard::guarded;
use crate::mp4::{self, Edit};
use crate::opus::Opus;
use crate::peaks::{Peaks, PeaksBuilder};
use crate::wav::{self, WavReader};

const MAX_FRAMES: u64 = 3 * 3600 * RATE as u64;
const PROGRESS_EVERY: Duration = Duration::from_millis(33);
const CHUNK: usize = 4096;

/// Why a file could not be added.
#[derive(Debug)]
pub enum ImportError {
    Unsupported,
    NoAudio,
    Damaged,
    Cancelled,
    TooLong,
    Io(io::Error),
}

impl ImportError {
    /// A stable code for translation in the window.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::NoAudio => "no_audio",
            Self::Damaged => "damaged",
            Self::Cancelled => "cancelled",
            Self::TooLong => "too_long",
            Self::Io(_) => "io",
        }
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("unsupported file format"),
            Self::NoAudio => f.write_str("no audio in the file"),
            Self::Damaged => f.write_str("the file is damaged"),
            Self::Cancelled => f.write_str("import cancelled"),
            Self::TooLong => f.write_str("the file is longer than 3 hours"),
            Self::Io(e) => write!(f, "read or write error: {e}"),
        }
    }
}

impl std::error::Error for ImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ImportError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A sound that is ready but not yet added to the library.
#[derive(Debug)]
pub struct Prepared {
    pub wav: PathBuf,
    pub name: String,
    pub frames: u64,
    pub channels: u8,
    pub peaks: Peaks,
    /// Without the silence at the edges.
    pub sound: Range<u64>,
}

impl Prepared {
    /// Give up adding: removes the temporary file.
    pub fn discard(self) {
        let _ = fs::remove_file(self.wav);
    }
}

/// Decodes `src` into a temporary WAV in `tmp_dir`. `on_progress` gets a share 0..=1.
/// `false` from it cancels the import.
pub fn prepare(
    src: &Path,
    tmp_dir: &Path,
    on_progress: &mut dyn FnMut(f32) -> bool,
) -> Result<Prepared, ImportError> {
    // symphonia has `assert!`s that a single damaged byte can reach.
    guarded(|| convert(src, tmp_dir, on_progress)).unwrap_or(Err(ImportError::Damaged))
}

fn convert(
    src: &Path,
    tmp_dir: &Path,
    on_progress: &mut dyn FnMut(f32) -> bool,
) -> Result<Prepared, ImportError> {
    let file = File::open(src)?;
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(ImportError::Unsupported);
    }
    if meta.len() == 0 {
        return Err(ImportError::NoAudio);
    }
    let mut progress = Progress { callback: on_progress, last: None, shown: 0.0 };
    progress.report(0.0)?;

    let container = Container::sniff(src)?;
    let position = Arc::new(AtomicU64::new(0));
    let open = |seekable: bool| {
        let file = File::open(src)?;
        let source = Counting { file, len: meta.len(), position: position.clone(), seekable };
        probe(src, source)
    };
    let mut format = open(true)?;
    let title = title_tag(format.as_mut());
    let name = display_name(src, title.as_deref());
    let edit = match container {
        Container::Mp4 => mp4::audio_edit(src).or_else(|| itunes_gapless(format.as_mut())),
        _ => None,
    };

    fs::create_dir_all(tmp_dir)?;
    let mut temp = TempWav::create(tmp_dir)?;
    let mut tick = |fraction: Option<f32>| {
        let bytes = position.load(Ordering::Relaxed) as f32 / meta.len() as f32;
        progress.report(fraction.unwrap_or(bytes))
    };
    let mut sink = Sink::new(&temp.file)?;
    let mut decoded = decode(format.as_mut(), container, edit, &mut sink, &mut tick);
    // The demuxer does not read a truncated mp4 at all with seeking, but in sequence it
    // gives out all that survived.
    if container == Container::Mp4 && matches!(decoded, Err(ImportError::Damaged)) {
        // The old sink writes out its buffer when dropped: it goes first.
        drop(sink);
        temp.file.set_len(0)?;
        temp.file.seek(SeekFrom::Start(0))?;
        sink = Sink::new(&temp.file)?;
        decoded = decode(open(false)?.as_mut(), container, edit, &mut sink, &mut tick);
    }
    decoded?;
    let done = sink.finish()?;

    let mut channels = done.channels;
    if channels == 2 && done.same_channels {
        wav::collapse_to_mono(&mut temp.file, done.frames)?;
        channels = 1;
    }
    let sound = sound_range(&temp.path, done.frames, done.peak)?;
    progress.shown = 1.0;
    if !(progress.callback)(1.0) {
        return Err(ImportError::Cancelled);
    }
    Ok(Prepared { wav: temp.keep(), name, frames: done.frames, channels, peaks: done.peaks, sound })
}

struct Progress<'a> {
    callback: &'a mut dyn FnMut(f32) -> bool,
    last: Option<Instant>,
    shown: f32,
}

impl Progress<'_> {
    fn report(&mut self, fraction: f32) -> Result<(), ImportError> {
        if self.last.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
            return Ok(());
        }
        self.last = Some(Instant::now());
        // The demuxer jumps around the file, and the progress bar must not go back.
        self.shown = self.shown.max(fraction.clamp(0.0, 0.99));
        if (self.callback)(self.shown) { Ok(()) } else { Err(ImportError::Cancelled) }
    }
}

fn probe(src: &Path, source: Counting) -> Result<Box<dyn FormatReader>, ImportError> {
    let mss = MediaSourceStream::new(Box::new(source), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = src.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| match e {
            Error::IoError(e) if e.kind() != io::ErrorKind::UnexpectedEof => ImportError::Io(e),
            Error::DecodeError(_) => ImportError::Damaged,
            _ => ImportError::Unsupported,
        })
}

struct Counting {
    file: File,
    len: u64,
    position: Arc<AtomicU64>,
    seekable: bool,
}

impl Read for Counting {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.position.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl Seek for Counting {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = self.file.seek(to)?;
        self.position.store(at, Ordering::Relaxed);
        Ok(at)
    }
}

impl MediaSource for Counting {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// A temporary file that disappears on any error.
struct TempWav {
    path: PathBuf,
    file: File,
    keep: bool,
}

impl TempWav {
    fn create(dir: &Path) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("import-{}-{n}.wav", std::process::id()));
            match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { path, file, keep: false }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn keep(mut self) -> PathBuf {
        self.keep = true;
        std::mem::take(&mut self.path)
    }
}

impl Drop for TempWav {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Containers where the encoder delay has to be handled in their own way.
#[derive(Clone, Copy, PartialEq)]
enum Container {
    Mp4,
    Matroska,
    Other,
}

impl Container {
    fn sniff(path: &Path) -> io::Result<Self> {
        let mut head = Vec::new();
        File::open(path)?.take(8).read_to_end(&mut head)?;
        Ok(if head.get(4..8) == Some(b"ftyp") {
            Self::Mp4
        } else if head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
            Self::Matroska
        } else {
            Self::Other
        })
    }
}

/// Delay and tail from the Apple tag: iTunes and `afconvert` write it instead of `elst`.
fn itunes_gapless(format: &mut dyn FormatReader) -> Option<Edit> {
    let rate = match &format.first_track_known_codec(TrackType::Audio)?.codec_params {
        Some(CodecParameters::Audio(params)) => f64::from(params.sample_rate?),
        _ => return None,
    };
    let metadata = format.metadata();
    let value = metadata.current()?.media.tags.iter().find_map(|tag| match &tag.raw.value {
        RawValue::String(value) if tag.raw.key.ends_with("iTunSMPB") => Some(value.clone()),
        _ => None,
    })?;
    // Fields in hex: empty, delay, tail, number of frames.
    let mut fields = value.split_whitespace().map(|f| u64::from_str_radix(f, 16).ok());
    let (skip, frames) = (fields.nth(1)??, fields.nth(1)??);
    Some(Edit { skip_seconds: skip as f64 / rate, seconds: (frames > 0).then(|| frames as f64 / rate) })
}

fn title_tag(format: &mut dyn FormatReader) -> Option<String> {
    let metadata = format.metadata();
    let tags = &metadata.current()?.media.tags;
    tags.iter().find_map(|tag| match &tag.std {
        Some(StandardTag::TrackTitle(title)) => Some(title.to_string()),
        _ => None,
    })
}

fn display_name(src: &Path, title: Option<&str>) -> String {
    let tidy = |s: &str| s.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let stem = tidy(&src.file_stem().unwrap_or_default().to_string_lossy());
    // A name without a single letter (numbers, dates) loses to the tag.
    if !stem.chars().any(char::is_alphabetic)
        && let Some(title) = title.map(tidy).filter(|t| !t.is_empty())
    {
        return title;
    }
    if stem.is_empty() { "Untitled".into() } else { stem }
}

/// Reads the packets of the first audio track and puts the frames into `sink`.
fn decode(
    format: &mut dyn FormatReader,
    container: Container,
    edit: Option<Edit>,
    sink: &mut Sink,
    tick: &mut dyn FnMut(Option<f32>) -> Result<(), ImportError>,
) -> Result<(), ImportError> {
    let mut stream = Stream::open(format, container, edit)?;
    let mut damaged = false;
    let mut unsupported = false;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // Chained ogg: a new stream with its own headers comes next.
            Err(Error::ResetRequired) => {
                stream = Stream::open(format, container, None)?;
                continue;
            }
            // Nothing more to read: keep what we have got.
            Err(Error::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(Error::IoError(e)) => return Err(e.into()),
            Err(_) => {
                damaged = true;
                break;
            }
        };
        if packet.track_id != stream.track_id {
            continue;
        }
        let fraction = stream.total.map(|total| packet.pts.get().max(0) as f32 / total as f32);
        tick(fraction)?;
        match stream.packet(&packet, sink)? {
            Outcome::Decoded => {}
            Outcome::Damaged => damaged = true,
            Outcome::Unsupported => unsupported = true,
        }
    }
    if sink.is_empty() {
        return Err(match (unsupported, damaged) {
            (true, _) => ImportError::Unsupported,
            (false, true) => ImportError::Damaged,
            (false, false) => ImportError::NoAudio,
        });
    }
    Ok(())
}

enum Codec {
    Symphonia {
        decoder: Box<dyn AudioDecoder>,
        /// AAC does not cut its delay itself, the other decoders do.
        trim: bool,
    },
    Opus(Box<Opus>),
}

enum Outcome {
    Decoded,
    Damaged,
    Unsupported,
}

struct Stream {
    track_id: u32,
    container: Container,
    /// The length of one unit of `pts` in seconds.
    tick: f64,
    /// The length of the track in units of `pts`, if known.
    total: Option<u64>,
    codec: Codec,
    edit: Option<Edit>,
    /// How many frames are still to be thrown away at the start and how many to take in all.
    window: Option<(u64, u64)>,
    scratch: Vec<f32>,
    mixed: Vec<f32>,
}

impl Stream {
    fn open(
        format: &mut dyn FormatReader,
        container: Container,
        edit: Option<Edit>,
    ) -> Result<Self, ImportError> {
        let track = format.first_track_known_codec(TrackType::Audio).ok_or(ImportError::NoAudio)?;
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err(ImportError::NoAudio);
        };
        let codec = if params.codec == CODEC_ID_OPUS {
            let opus = Opus::new(params, container == Container::Mp4).ok_or(ImportError::Unsupported)?;
            Codec::Opus(Box::new(opus))
        } else {
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &AudioDecoderOptions::default())
                .map_err(|_| ImportError::Unsupported)?;
            Codec::Symphonia { decoder, trim: params.codec == CODEC_ID_AAC }
        };
        Ok(Self {
            track_id: track.id,
            container,
            tick: track.time_base.map_or(0.0, |t| f64::from(t.numer.get()) / f64::from(t.denom.get())),
            total: track.duration.map(|d| d.get()).filter(|&d| d > 0),
            codec,
            edit,
            window: None,
            scratch: Vec::new(),
            mixed: Vec::new(),
        })
    }

    /// A bad packet is skipped and does not stop the import.
    fn packet(&mut self, packet: &Packet, sink: &mut Sink) -> Result<Outcome, ImportError> {
        let (rate, layout, skip_default, cut_start, mut cut_end) = match &mut self.codec {
            Codec::Symphonia { decoder, trim } => {
                let audio = match decoder.decode(packet) {
                    Ok(audio) => audio,
                    Err(Error::DecodeError(_) | Error::IoError(_)) => return Ok(Outcome::Damaged),
                    Err(Error::ResetRequired) => {
                        decoder.reset();
                        return Ok(Outcome::Damaged);
                    }
                    Err(_) => return Ok(Outcome::Unsupported),
                };
                let rate = audio.spec().rate();
                let layout = layout_of(audio.spec().channels());
                self.scratch.resize(audio.samples_interleaved(), 0.0);
                audio.copy_to_slice_interleaved(&mut self.scratch);
                let cut = |d: symphonia::core::units::Duration| if *trim { d.get() as usize } else { 0 };
                (rate, layout, 0, cut(packet.trim_start), cut(packet.trim_end))
            }
            Codec::Opus(opus) => {
                if !opus.decode(&packet.data, &mut self.scratch) {
                    return Ok(Outcome::Damaged);
                }
                // We cut the start by pre-skip ourselves, the end is taken from the container.
                (RATE, opus.layout.clone(), opus.pre_skip, 0, packet.trim_end.get() as usize)
            }
        };
        if !(1000..=768_000).contains(&rate) || layout.is_empty() {
            return Ok(Outcome::Unsupported);
        }

        // Matroska does not pass `DiscardPadding`, but the last block is declared shorter
        // than what is encoded in it.
        if self.container == Container::Matroska {
            let decoded = self.scratch.len() / layout.len();
            let valid = (packet.dur.get() as f64 * self.tick * f64::from(rate)).round() as usize;
            // Time in mkv is usually in milliseconds: small differences do not count.
            if valid > 0 && valid + rate as usize / 600 < decoded {
                cut_end = cut_end.max(decoded - valid);
            }
        }

        let (skip, take) = self.window.get_or_insert_with(|| match self.edit {
            Some(edit) => (
                (edit.skip_seconds * f64::from(rate)).round() as u64,
                edit.seconds.map_or(u64::MAX, |s| (s * f64::from(rate)).round() as u64),
            ),
            None => {
                // AAC in mkv: the encoder delay shows up as a negative time.
                let early = matches!(self.codec, Codec::Symphonia { trim: true, .. })
                    && self.container == Container::Matroska;
                let delay = if early {
                    let seconds = (-packet.pts.get()).max(0) as f64 * self.tick;
                    // The time is rounded to a millisecond, and encoder delays are multiples of
                    // 64 samples (1024, 2112).
                    (seconds * f64::from(rate) / 64.0).round() as u64 * 64
                } else {
                    skip_default
                };
                (delay, u64::MAX)
            }
        });

        let channels = layout.len();
        let frames = self.scratch.len() / channels;
        let from = cut_start.min(frames);
        let to = frames - cut_end.min(frames - from);
        let drop = (*skip).min((to - from) as u64) as usize;
        *skip -= drop as u64;
        let from = from + drop;
        let count = (*take).min((to - from) as u64) as usize;
        *take -= count as u64;

        self.mixed.clear();
        let input = &self.scratch[from * channels..(from + count) * channels];
        downmix(input, &layout, sink.channels_for(channels), &mut self.mixed);
        sink.push(&self.mixed, rate)?;
        Ok(Outcome::Decoded)
    }
}

/// The WAVE channel order for files where the layout is not stated.
fn default_layout(channels: usize) -> Vec<Position> {
    u32::try_from(channels)
        .ok()
        .and_then(Position::from_wave_channel_count)
        .map(|mask| mask.iter().collect())
        .unwrap_or_default()
}

fn layout_of(channels: &Channels) -> Vec<Position> {
    match channels {
        Channels::Positioned(mask) => mask.iter().collect(),
        other => default_layout(other.count()),
    }
}

/// The share of a channel in the left and right output by ITU-R BS.775.
fn weights(position: Position) -> (f32, f32) {
    use Position as P;
    const HALF_POWER: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let left = P::FRONT_LEFT | P::FRONT_LEFT_CENTER | P::FRONT_LEFT_WIDE;
    let right = P::FRONT_RIGHT | P::FRONT_RIGHT_CENTER | P::FRONT_RIGHT_WIDE;
    let left_far = P::REAR_LEFT | P::SIDE_LEFT | P::TOP_FRONT_LEFT | P::TOP_REAR_LEFT;
    let right_far = P::REAR_RIGHT | P::SIDE_RIGHT | P::TOP_FRONT_RIGHT | P::TOP_REAR_RIGHT;
    if left.contains(position) {
        (1.0, 0.0)
    } else if right.contains(position) {
        (0.0, 1.0)
    } else if left_far.contains(position) {
        (HALF_POWER, 0.0)
    } else if right_far.contains(position) {
        (0.0, HALF_POWER)
    } else if position == P::FRONT_CENTER {
        (HALF_POWER, HALF_POWER)
    } else if position == P::REAR_CENTER {
        (0.5, 0.5)
    } else {
        (0.0, 0.0)
    }
}

/// Mixes interleaved frames down to `out_channels` channels.
fn downmix(input: &[f32], layout: &[Position], out_channels: usize, out: &mut Vec<f32>) {
    let channels = layout.len();
    if channels == out_channels {
        out.extend_from_slice(input);
        return;
    }
    if channels == 1 {
        out.extend(input.iter().flat_map(|&v| [v, v]));
        return;
    }
    let weights: Vec<(f32, f32)> = if channels == 2 {
        vec![(1.0, 0.0), (0.0, 1.0)]
    } else {
        layout.iter().map(|&p| weights(p)).collect()
    };
    // Divide by the largest sum of weights: a full signal in all channels must not go
    // beyond full scale.
    let sum = weights.iter().fold((0.0, 0.0), |a, w| (a.0 + w.0, a.1 + w.1));
    let norm = sum.0.max(sum.1).max(1.0f32);
    for frame in input.chunks_exact(channels) {
        let (l, r) = frame.iter().zip(&weights).fold((0.0, 0.0), |a, (&v, w)| (a.0 + v * w.0, a.1 + v * w.1));
        if out_channels == 2 {
            out.extend([l / norm, r / norm]);
        } else {
            out.push((l + r) / (2.0 * norm));
        }
    }
}

/// The sink of frames: resampler, quantization, file, peaks.
struct Sink {
    writer: BufWriter<File>,
    /// 0 until the first frame arrives.
    channels: usize,
    rate: u32,
    resampler: Option<Resampler>,
    /// Frames at the input and at the output of the current rate.
    taken: u64,
    given: u64,
    out: Vec<f32>,
    bytes: Vec<u8>,
    frames: u64,
    peak: u16,
    same_channels: bool,
    peaks: PeaksBuilder,
}

struct Written {
    channels: u8,
    frames: u64,
    peak: u16,
    same_channels: bool,
    peaks: Peaks,
}

impl Sink {
    fn new(file: &File) -> io::Result<Self> {
        let mut writer = BufWriter::with_capacity(1 << 16, file.try_clone()?);
        writer.write_all(&wav::header(1, 0))?;
        Ok(Self {
            writer,
            channels: 0,
            rate: RATE,
            resampler: None,
            taken: 0,
            given: 0,
            out: Vec::new(),
            bytes: Vec::new(),
            frames: 0,
            peak: 0,
            same_channels: true,
            peaks: PeaksBuilder::new(),
        })
    }

    fn is_empty(&self) -> bool {
        self.frames == 0 && self.taken == 0
    }

    /// The first piece sets the number of channels of the file.
    fn channels_for(&mut self, source: usize) -> usize {
        if self.channels == 0 {
            self.channels = source.min(2);
        }
        self.channels
    }

    fn push(&mut self, samples: &[f32], rate: u32) -> Result<(), ImportError> {
        if samples.is_empty() {
            return Ok(());
        }
        if rate != self.rate {
            self.flush_tail()?;
            self.rate = rate;
            self.resampler =
                (rate != RATE).then(|| Resampler::new(self.channels, rate, RATE, Quality::Offline));
        }
        self.taken += (samples.len() / self.channels) as u64;
        self.resample(samples, u64::MAX)
    }

    /// `limit`: how many output frames of this rate may be given in all.
    fn resample(&mut self, mut input: &[f32], limit: u64) -> Result<(), ImportError> {
        let Some(mut resampler) = self.resampler.take() else {
            return self.write(input);
        };
        let channels = self.channels;
        let mut out = std::mem::take(&mut self.out);
        out.resize(CHUNK * channels, 0.0);
        loop {
            let room = limit.saturating_sub(self.given).min(CHUNK as u64) as usize;
            let (used, made) = resampler.process(input, &mut out[..room * channels]);
            input = &input[used * channels..];
            self.given += made as u64;
            self.write(&out[..made * channels])?;
            if made < room || room == 0 {
                break;
            }
        }
        self.out = out;
        self.resampler = Some(resampler);
        Ok(())
    }

    fn flush_tail(&mut self) -> Result<(), ImportError> {
        if let Some(resampler) = &self.resampler {
            let silence = vec![0.0; resampler.tail_frames() * self.channels];
            let ideal = (self.taken * u64::from(RATE) + u64::from(self.rate) / 2) / u64::from(self.rate);
            self.resample(&silence, ideal)?;
        }
        (self.taken, self.given) = (0, 0);
        Ok(())
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), ImportError> {
        self.bytes.clear();
        let mut frame = [0i16; 2];
        for input in samples.chunks_exact(self.channels) {
            for (out, &v) in frame.iter_mut().zip(input) {
                *out = (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
                self.peak = self.peak.max(out.unsigned_abs());
                self.bytes.extend_from_slice(&out.to_le_bytes());
            }
            self.same_channels &= self.channels == 1 || frame[0] == frame[1];
            self.peaks.push(&frame[..self.channels]);
            self.frames += 1;
        }
        if self.frames > MAX_FRAMES {
            return Err(ImportError::TooLong);
        }
        self.writer.write_all(&self.bytes)?;
        Ok(())
    }

    fn finish(mut self) -> Result<Written, ImportError> {
        self.flush_tail()?;
        if self.frames == 0 {
            return Err(ImportError::NoAudio);
        }
        self.writer.flush()?;
        let file = self.writer.get_mut();
        file.seek(SeekFrom::Start(0))?;
        let data_len = (self.frames * self.channels as u64 * 2) as u32;
        file.write_all(&wav::header(self.channels as u16, data_len))?;
        Ok(Written {
            channels: self.channels as u8,
            frames: self.frames,
            peak: self.peak,
            same_channels: self.same_channels,
            peaks: self.peaks.finish(),
        })
    }
}

/// The window for finding silence: 5 ms.
const WINDOW: u64 = RATE as u64 / 200;
const LEAD: u64 = RATE as u64 / 100;
const TRAIL: u64 = RATE as u64 * 60 / 1000;
/// How much further one may follow a decaying tail.
const MAX_DECAY: u64 = RATE as u64 / 2;

/// The bounds of the sound without silence at the edges, for a file already in the library.
pub fn find_sound(wav: &Path) -> io::Result<Range<u64>> {
    let mut reader = WavReader::open(wav)?;
    let (mut peak, mut at, mut block) = (0, 0, Vec::new());
    while at < reader.frames {
        let to = (at + u64::from(RATE)).min(reader.frames);
        reader.read(at..to, &mut block)?;
        peak = block.iter().map(|v| v.unsigned_abs()).fold(peak, u16::max);
        at = to;
    }
    sound_range(wav, reader.frames, peak)
}

/// The bounds of the sound without silence at the edges. `peak`: the largest sample of the file.
fn sound_range(path: &Path, frames: u64, peak: u16) -> io::Result<Range<u64>> {
    let floor = 32768.0 * hitpad_dsp::db_to_gain(-60.0);
    let threshold = floor.max(f32::from(peak) * hitpad_dsp::db_to_gain(-45.0));
    let tail_threshold = floor.max(threshold * hitpad_dsp::db_to_gain(-10.0));
    let mut reader = WavReader::open(path)?;
    let mut block = Vec::new();
    let mut level = |reader: &mut WavReader, window: u64| -> io::Result<f32> {
        reader.read(window * WINDOW..(window + 1) * WINDOW, &mut block)?;
        Ok(f32::from(block.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0)))
    };
    let windows = frames.div_ceil(WINDOW);
    let mut first = 0;
    while first < windows && level(&mut reader, first)? <= threshold {
        first += 1;
    }
    if first == windows {
        return Ok(0..frames);
    }
    let mut last = windows - 1;
    while last > first && level(&mut reader, last)? <= threshold {
        last -= 1;
    }
    // The tail of a reverb sinks below the threshold gradually: follow it until it dies
    // down completely, but no further than half a second.
    let limit = (last + MAX_DECAY / WINDOW).min(windows - 1);
    while last < limit && level(&mut reader, last + 1)? > tail_threshold {
        last += 1;
    }
    let start = (first * WINDOW).saturating_sub(LEAD);
    let end = ((last + 1) * WINDOW + TRAIL).min(frames);
    let start = zero_crossing(&mut reader, start, false)?;
    let end = zero_crossing(&mut reader, end, true)?;
    Ok(start..end)
}

/// The nearest zero crossing within 5 ms outward from `at`, so that the trim does not
/// click. Outward, so as not to eat into the start of the sound.
fn zero_crossing(reader: &mut WavReader, at: u64, forward: bool) -> io::Result<u64> {
    if at == 0 || at >= reader.frames {
        return Ok(at);
    }
    let from = if forward { at - 1 } else { at.saturating_sub(WINDOW) };
    let to = if forward { at + WINDOW } else { at + 1 };
    let mut block = Vec::new();
    reader.read(from..to, &mut block)?;
    let mono: Vec<i32> = block
        .chunks_exact(usize::from(reader.channels))
        .map(|f| f.iter().map(|&v| i32::from(v)).sum())
        .collect();
    let crosses = |i: &usize| mono[*i] == 0 || mono[*i].signum() != mono[*i - 1].signum();
    let mut range = 1..mono.len();
    let found = if forward { range.find(crosses) } else { range.rev().find(crosses) };
    Ok(found.map_or(at, |i| from + i as u64))
}

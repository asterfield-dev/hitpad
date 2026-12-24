// SPDX-License-Identifier: Apache-2.0
//! Windows (WASAPI) and Linux (PulseAudio, PipeWire through it, ALSA) through cpal.

use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize,
};

use super::{Dir, Found, InFn, MicAccess, OpenError, OutFn, Trouble};
use crate::{DeviceInfo, Loss};

pub type Device = cpal::Device;

/// We wait no longer: the sound server may have hung.
const PATIENCE: Option<Duration> = Some(Duration::from_secs(5));

/// One connection to the sound server for all: on Linux there is a socket and a service
/// thread behind it.
static HOST: Mutex<Option<cpal::Host>> = Mutex::new(None);

fn with_host<R>(f: impl FnOnce(&cpal::Host) -> R) -> R {
    let mut host = HOST.lock().unwrap_or_else(|e| e.into_inner());
    f(host.get_or_insert_with(cpal::default_host))
}

/// If the connection is lost, we connect anew next time. A live one is not dropped: the
/// service thread of PulseAudio does not notice that no clients are left and would hang
/// around until the end of the program with a socket and a buffer of a megabyte. With a
/// dead connection it has already ended by itself. The fallback ALSA is always forgotten:
/// PulseAudio may be back.
pub fn forget_lost() {
    let mut host = HOST.lock().unwrap_or_else(|e| e.into_inner());
    if host.as_ref().is_some_and(|h| h.id().name() != "PulseAudio" || h.devices().is_err()) {
        *host = None;
    }
}

fn default_device(host: &cpal::Host, dir: Dir) -> Option<Device> {
    match dir {
        Dir::In => host.default_input_device(),
        Dir::Out => host.default_output_device(),
    }
}

pub fn list(dir: Dir) -> Vec<DeviceInfo> {
    let found = with_host(|host| {
        let default = default_device(host, dir).and_then(|d| d.id().ok());
        let devices = host.devices().ok()?;
        let visible = devices
            .filter(|d| if dir == Dir::In { d.supports_input() } else { d.supports_output() })
            .filter_map(|d| {
                let id = d.id().ok()?;
                let name = d.description().map_or_else(|_| id.to_string(), |i| i.name().to_string());
                Some(DeviceInfo { is_default: Some(&id) == default.as_ref(), id: id.to_string(), name })
            })
            // What plays in the speakers is not counted as a microphone.
            .filter(|d| !d.id.ends_with(".monitor"))
            .collect();
        Some(visible)
    });
    found.unwrap_or_else(|| {
        forget_lost();
        Vec::new()
    })
}

/// Ids of all devices, ours and the hidden ones too. Empty: the sound server does not answer.
pub fn all_ids() -> Vec<String> {
    let ids = |all: cpal::Devices| all.filter_map(|d| Some(d.id().ok()?.to_string())).collect();
    with_host(|host| host.devices().map(ids)).unwrap_or_default()
}

pub fn find(dir: Dir, id: &str, block: u32) -> Result<Found, OpenError> {
    let found = with_host(|host| {
        // On Windows never the default device as such. When its stream loses the device, cpal spoils
        // a thread of the system, and from then on the default device often does not open at all,
        // until the program ends: "Cannot change thread mode after it is set".
        if cfg!(not(windows))
            && let Some(d) = default_device(host, dir)
            && d.id().is_ok_and(|i| i.to_string() == id)
        {
            return Some(d);
        }
        host.device_by_id(&cpal::DeviceId::from_str(id).ok()?)
    });
    let Some(device) = found else {
        forget_lost();
        return Err(Loss::NotFound.into());
    };
    let config = default_config(&device, dir)?;
    let rate = config.sample_rate();
    let block = if cfg!(windows) {
        wasapi_period(config.buffer_size(), rate)
    } else {
        (block as u64 * rate as u64 / 48_000) as u32
    };
    // PulseAudio and PipeWire move the stream, and cpal passes over that in silence. WASAPI and
    // ALSA end it. The list of ALSA is not to be asked here: a `default` of the person's own
    // need not be in it.
    let tells_loss = !id.starts_with("pulseaudio:");
    // On Windows `watch_system` hears of another default device, on Linux nobody does.
    let tells_default = cfg!(windows);
    Ok(Found { device, id: id.to_string(), rate, block, tells_default, tells_loss })
}

/// In shared mode the system sets the block, not us. The reserve in the bridges is
/// computed from it: with a smaller one the sound would break up.
fn wasapi_period(size: &SupportedBufferSize, rate: u32) -> u32 {
    match size {
        SupportedBufferSize::Range { min, max } if min == max => *max,
        // Limits of the hardware buffer, they say nothing about the period. It is
        // usually 10 ms.
        _ => rate / 100,
    }
}

fn default_config(device: &Device, dir: Dir) -> Result<cpal::SupportedStreamConfig, OpenError> {
    match dir {
        Dir::In => device.default_input_config(),
        Dir::Out => device.default_output_config(),
    }
    .map_err(open_error)
}

fn open_error(e: cpal::Error) -> OpenError {
    // cpal does not single out the ban in the Windows privacy settings:
    // E_ACCESSDENIED comes as a plain error with the code in the text.
    if e.kind() == ErrorKind::PermissionDenied || e.to_string().contains("-2147024891") {
        return OpenError::Denied;
    }
    OpenError::Lost(loss(e, Loss::NotFound))
}

/// `gone`: what to call the loss of a device, depending on whether it had worked.
fn loss(e: cpal::Error, gone: Loss) -> Loss {
    match e.kind() {
        ErrorKind::DeviceNotAvailable => gone,
        ErrorKind::DeviceBusy => Loss::Busy,
        _ => Loss::Other(e.to_string()),
    }
}

pub struct Stream(#[allow(dead_code)] cpal::Stream);

impl Found {
    pub fn open_out(self, f: OutFn, trouble: impl Fn(Trouble) + Send + 'static) -> Result<Stream, OpenError> {
        self.open(Dir::Out, Callback::Out(f), Box::new(trouble))
    }

    pub fn open_in(self, f: InFn, trouble: impl Fn(Trouble) + Send + 'static) -> Result<Stream, OpenError> {
        self.open(Dir::In, Callback::In(f), Box::new(trouble))
    }

    fn open(self, dir: Dir, callback: Callback, trouble: TroubleFn) -> Result<Stream, OpenError> {
        let config = default_config(&self.device, dir)?;
        // In WASAPI shared mode the system sets the period, and the size only affects
        // extra delay: take the smallest.
        let buffer = if cfg!(windows) { BufferSize::Default } else { BufferSize::Fixed(self.block) };
        let mut job = Job { device: &self.device, config: config.config(), callback, trouble };
        job.config.buffer_size = buffer;
        let format = config.sample_format();
        let stream = match format {
            SampleFormat::F32 => job.build::<f32>(),
            SampleFormat::I16 => job.build::<i16>(),
            SampleFormat::U16 => job.build::<u16>(),
            SampleFormat::I24 => job.build::<cpal::I24>(),
            SampleFormat::I32 => job.build::<i32>(),
            SampleFormat::U8 => job.build::<u8>(),
            other => return Err(Loss::Other(format!("unsupported sample format {other}")).into()),
        }
        .map_err(open_error)?;
        stream.play().map_err(open_error)?;
        Ok(Stream(stream))
    }
}

enum Callback {
    Out(OutFn),
    In(InFn),
}

type TroubleFn = Box<dyn Fn(Trouble) + Send>;

struct Job<'a> {
    device: &'a Device,
    config: StreamConfig,
    callback: Callback,
    trouble: TroubleFn,
}

impl Job<'_> {
    fn build<T>(self) -> Result<cpal::Stream, cpal::Error>
    where
        T: SizedSample + FromSample<f32>,
        f32: FromSample<T>,
    {
        let trouble = self.trouble;
        let on_error = move |e: cpal::Error| match e.kind() {
            // The stream is alive, this is just news. Xrun comes from the audio thread.
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
            ErrorKind::StreamInvalidated => trouble(Trouble::Changed),
            _ => trouble(Trouble::Gone(loss(e, Loss::Unplugged))),
        };
        let ch = self.config.channels as usize;
        let mut scratch = vec![0.0f32; 1024];
        match self.callback {
            Callback::Out(mut f) => self.device.build_output_stream(
                self.config,
                move |data: &mut [T], _: &_| play(data, ch, &mut scratch, &mut f),
                on_error,
                PATIENCE,
            ),
            Callback::In(mut f) => self.device.build_input_stream(
                self.config,
                move |data: &[T], _: &_| record(data, ch, &mut scratch, &mut f),
                on_error,
                PATIENCE,
            ),
        }
    }
}

fn play<T: Sample + FromSample<f32>>(data: &mut [T], ch: usize, scratch: &mut [f32], f: &mut OutFn) {
    let mut left = data.len() / ch;
    for part in data.chunks_mut(scratch.len() / 2 * ch) {
        left -= part.len() / ch;
        let stereo = &mut scratch[..part.len() / ch * 2];
        f(stereo, left);
        for (frame, s) in part.chunks_exact_mut(ch).zip(stereo.chunks_exact(2)) {
            if let [only] = frame {
                *only = T::from_sample((s[0] + s[1]) * 0.5);
                continue;
            }
            for (c, v) in frame.iter_mut().enumerate() {
                *v = s.get(c).map_or(T::EQUILIBRIUM, |&x| T::from_sample(x));
            }
        }
    }
}

fn record<T: Sample>(data: &[T], ch: usize, scratch: &mut [f32], f: &mut InFn)
where
    f32: FromSample<T>,
{
    for part in data.chunks(scratch.len() * ch) {
        for (to, frame) in scratch.iter_mut().zip(part.chunks_exact(ch)) {
            let left: f32 = f32::from_sample(frame[0]);
            *to = frame.get(1).map_or(left, |&r| (left + f32::from_sample(r)) * 0.5);
        }
        f(&scratch[..part.len() / ch]);
    }
}

/// cpal does not report changes of the device list. On Linux retries are enough.
#[cfg(windows)]
pub use super::notify::Watch;
#[cfg(not(windows))]
pub struct Watch;

pub fn watch_system(f: impl Fn() + Send + 'static) -> Watch {
    #[cfg(windows)]
    return Watch::new(f);
    #[cfg(not(windows))]
    {
        drop(f);
        Watch
    }
}

/// A refusal shows up at once on opening, there is nothing to ask separately.
pub fn mic_access() -> MicAccess {
    MicAccess::Granted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_on_windows_is_the_period_of_the_system() {
        let range = |min, max| SupportedBufferSize::Range { min, max };
        assert_eq!(wasapi_period(&range(144, 144), 48_000), 144);
        assert_eq!(wasapi_period(&range(480, 96_000), 48_000), 480);
        assert_eq!(wasapi_period(&SupportedBufferSize::Unknown, 44_100), 441);
    }

    #[test]
    fn long_callback_tells_what_is_left() {
        let mut data = [1.0f32; 1200 * 2];
        let (tx, rx) = std::sync::mpsc::channel();
        let mut f: OutFn = Box::new(move |out, later| tx.send((out.len() / 2, later)).unwrap());
        play(&mut data, 2, &mut [0.0; 1024], &mut f);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [(512, 688), (512, 176), (176, 0)]);
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Tries the effect in a running Windows: records a microphone as another program would, plays
//! a tone, and takes the part of hitpad. scripts/check-apo.ps1 uses it.
//!
//!     live list
//!     live record <name> default|chat|raw <seconds> <out.wav> [rate]
//!     live play <name> <Hz> <seconds>
//!     live feed <file.link> <Hz> <loudness 0..1> <seconds> [slot]
//!     live slots <file.link>
//!     live tone <recording.wav> <Hz>
//!     live same <one.wav> <other.wav>
//!
//! `play` with 0 Hz gives a noise that never repeats. `tone` says how loud a tone is in a
//! recording and what is left beside it. `same` finds the longest part that two recordings have
//! in common, bit for bit.
//!
//! `chat` opens the microphone in the category of communications, `raw` asks for no processing
//! as well, which is what Edge does for a page. Only play and feed make a sound.

#[cfg(not(windows))]
fn main() {
    eprintln!("this tool runs on Windows");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(error) = live::run(&args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod live {
    use std::io::Write;
    use std::os::windows::io::AsRawHandle;
    use std::time::{Duration, Instant};

    use hitpad_dsp::link::{Feed, Memory, Place, SIZE, SLOTS};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Foundation::{HANDLE, PROPERTYKEY};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Memory::*;
    use windows::core::GUID;

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// PKEY_Devices_AudioDevice_RawProcessingSupported.
    const RAW_SUPPORTED: PROPERTYKEY =
        PROPERTYKEY { fmtid: GUID::from_u128(0x8943b373_388c_4395_b557_bc6dbaffafdb), pid: 2 };

    pub fn run(args: &[&str]) -> Result<()> {
        // SAFETY: the first call to COM on this thread, which lives as long as the program.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        match *args {
            ["list"] => list(),
            ["record", name, mode, seconds, out] => record(name, mode, seconds.parse()?, out, None),
            ["record", name, mode, seconds, out, rate] => {
                record(name, mode, seconds.parse()?, out, Some(rate.parse()?))
            }
            ["play", name, hz, seconds] => play(name, hz.parse()?, seconds.parse()?),
            ["feed", link, hz, level, seconds] => {
                feed(link, hz.parse()?, level.parse()?, seconds.parse()?, None)
            }
            ["feed", link, hz, level, seconds, slot] => {
                feed(link, hz.parse()?, level.parse()?, seconds.parse()?, Some(slot.parse()?))
            }
            ["slots", link] => slots(link),
            ["tone", file, hz] => measure(file, hz.parse()?),
            ["same", one, other] => same(one, other),
            _ => Err("live list | record | play | feed | slots | tone | same, see the source".into()),
        }
    }

    fn devices(flow: EDataFlow) -> Result<Vec<(IMMDevice, String, String, String)>> {
        // SAFETY: plain calls of COM.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let all = all.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            (0..all.GetCount()?)
                .map(|index| {
                    let device = all.Item(index)?;
                    let store = device.OpenPropertyStore(STGM_READ)?;
                    let name = store.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                    let raw = store.GetValue(&RAW_SUPPORTED)?.to_string();
                    let id = device.GetId()?;
                    let text = id.to_string()?;
                    CoTaskMemFree(Some(id.0.cast()));
                    Ok((device, name, text, raw))
                })
                .collect()
        }
    }

    fn list() -> Result<()> {
        for (flow, what) in [(eCapture, "in"), (eRender, "out")] {
            for (device, name, id, raw) in devices(flow)? {
                // SAFETY: plain calls of COM.
                let format = unsafe {
                    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                    let format = client.GetMixFormat()?;
                    let (rate, channels, bits) =
                        ((*format).nSamplesPerSec, (*format).nChannels, (*format).wBitsPerSample);
                    CoTaskMemFree(Some(format.cast()));
                    format!("{rate} Hz, {channels} channels, {bits} bits")
                };
                println!("{what}\t{name}\t{id}\t{format}\traw: {raw}");
            }
        }
        Ok(())
    }

    fn open(flow: EDataFlow, name: &str, mode: &str, rate: Option<u32>) -> Result<(IAudioClient2, u32, u16)> {
        let found = devices(flow)?.into_iter().find(|device| device.1.contains(name));
        let (device, ..) = found.ok_or_else(|| format!("no device {name}"))?;
        // SAFETY: plain calls of COM, the format is copied and freed.
        unsafe {
            let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None)?;
            let mut properties = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                eCategory: AudioCategory_Other,
                ..Default::default()
            };
            match mode {
                "default" => {}
                "chat" => properties.eCategory = AudioCategory_Communications,
                "raw" => {
                    properties.eCategory = AudioCategory_Communications;
                    properties.Options = AUDCLNT_STREAMOPTIONS_RAW;
                }
                _ => return Err("default, chat or raw".into()),
            }
            client.SetClientProperties(&properties)?;
            let mix = client.GetMixFormat()?;
            let channels = (*mix).nChannels;
            let rate = rate.unwrap_or((*mix).nSamplesPerSec);
            CoTaskMemFree(Some(mix.cast()));
            let frame = channels * 4;
            let format = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * frame as u32,
                nBlockAlign: frame,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
            Ok((client, rate, channels))
        }
    }

    fn record(name: &str, mode: &str, seconds: f64, out: &str, rate: Option<u32>) -> Result<()> {
        let (client, rate, channels) = open(eCapture, name, mode, rate)?;
        let mut samples: Vec<u8> = Vec::new();
        let frame = channels as usize * 4;
        let want = (seconds * rate as f64) as usize * frame;
        let mut broken = 0;
        // SAFETY: the buffer is read between GetBuffer and ReleaseBuffer, as long as it says.
        unsafe {
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            let give_up = Instant::now() + Duration::from_secs_f64(seconds * 2.0 + 5.0);
            while samples.len() < want {
                if Instant::now() > give_up {
                    return Err(format!("only {} bytes of {want} came", samples.len()).into());
                }
                std::thread::sleep(Duration::from_millis(5));
                while capture.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    broken += (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0) as u32;
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        samples.resize(samples.len() + frames as usize * frame, 0);
                    } else {
                        samples.extend_from_slice(std::slice::from_raw_parts(data, frames as usize * frame));
                    }
                    capture.ReleaseBuffer(frames)?;
                }
            }
            client.Stop()?;
        }
        let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
        let size = samples.len() as u32;
        file.write_all(b"RIFF")?;
        file.write_all(&(size + 36).to_le_bytes())?;
        file.write_all(b"WAVEfmt \x10\0\0\0\x03\0")?;
        file.write_all(&channels.to_le_bytes())?;
        file.write_all(&rate.to_le_bytes())?;
        file.write_all(&(rate * frame as u32).to_le_bytes())?;
        file.write_all(&(frame as u16).to_le_bytes())?;
        file.write_all(b"\x20\0data")?;
        file.write_all(&size.to_le_bytes())?;
        file.write_all(&samples)?;
        file.flush()?;
        println!("{out}: {rate} Hz, {channels} channels, breaks {broken}");
        Ok(())
    }

    fn play(name: &str, hz: f32, seconds: f64) -> Result<()> {
        let (client, rate, channels) = open(eRender, name, "default", None)?;
        // SAFETY: the buffer is written between GetBuffer and ReleaseBuffer, as long as it says.
        unsafe {
            let render: IAudioRenderClient = client.GetService()?;
            let size = client.GetBufferSize()?;
            let (mut done, total) = (0usize, (seconds * rate as f64) as usize);
            let mut started = false;
            while done < total {
                let room = size - client.GetCurrentPadding()?;
                if room > 0 {
                    let data = render.GetBuffer(room)?.cast::<f32>();
                    for i in 0..room as usize {
                        let x = if hz > 0.0 { tone(done + i, hz, rate) } else { noise(done + i) } * 0.25;
                        (0..channels as usize).for_each(|c| data.add(i * channels as usize + c).write(x));
                    }
                    render.ReleaseBuffer(room, 0)?;
                    done += room as usize;
                }
                if !started {
                    client.Start()?;
                    started = true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            client.Stop()?;
        }
        Ok(())
    }

    /// Repeats every second, so that the phase stays exact.
    fn tone(at: usize, hz: f32, rate: u32) -> f32 {
        ((at % rate as usize) as f32 * hz / rate as f32 * std::f32::consts::TAU).sin()
    }

    /// In steps of 16 bits, so that a device with whole numbers gives it back exactly.
    fn noise(at: usize) -> f32 {
        let mut x = (at as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        ((x >> 48) as i16 as i32 & !7) as f32 / 32768.0
    }

    /// What `record` wrote: rate, channels, samples.
    fn read(file: &str) -> Result<(u32, usize, Vec<f32>)> {
        let bytes = std::fs::read(file)?;
        if bytes.len() < 44 || &bytes[..4] != b"RIFF" {
            return Err(format!("{file} is not a recording").into());
        }
        let rate = u32::from_le_bytes(bytes[24..28].try_into()?);
        let samples = bytes[44..].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        Ok((rate, bytes[22] as usize, samples.collect()))
    }

    /// From the last second: the start of a stream may still have silence in it.
    fn measure(file: &str, hz: f32) -> Result<()> {
        let (rate, channels, samples) = read(file)?;
        let left: Vec<f64> = samples.iter().step_by(channels).map(|&x| x as f64).collect();
        let last = left.get(left.len().saturating_sub(rate as usize)..).unwrap_or_default();
        if last.len() < rate as usize {
            return Err("the recording is shorter than a second".into());
        }
        let angle = |i: usize| (i as f64 * hz as f64 / rate as f64 * std::f64::consts::TAU).sin_cos();
        let (mut sin, mut cos) = (0.0, 0.0);
        for (i, x) in last.iter().enumerate() {
            let (s, c) = angle(i);
            (sin, cos) = (sin + x * s, cos + x * c);
        }
        let (sin, cos) = (sin * 2.0 / rate as f64, cos * 2.0 / rate as f64);
        let rest = last.iter().enumerate().map(|(i, x)| (x - sin * angle(i).0 - cos * angle(i).1).powi(2));
        let rest = (rest.sum::<f64>() / rate as f64).sqrt();
        println!("tone {:.4} rest {rest:.6}", sin.hypot(cos));
        Ok(())
    }

    fn same(one: &str, other: &str) -> Result<()> {
        let ((rate, channels, one), (.., other)) = (read(one)?, read(other)?);
        let mut best = 0;
        // Pieces from all over the first recording, each looked for in the second one.
        for start in (0..one.len().saturating_sub(64)).step_by(one.len() / 16 + 1) {
            let key = &one[start..start + 64];
            if key.iter().filter(|x| **x != 0.0).count() < 32 {
                continue;
            }
            for at in other.windows(64).enumerate().filter(|(_, part)| *part == key).map(|(at, _)| at) {
                let ahead = one[start..].iter().zip(&other[at..]).take_while(|(a, b)| a == b).count();
                let behind = one[..start].iter().rev().zip(other[..at].iter().rev());
                best = best.max(ahead + behind.take_while(|(a, b)| a == b).count());
            }
        }
        println!("same for {:.3} s", best as f64 / channels as f64 / rate as f64);
        Ok(())
    }

    fn memory(link: &str) -> Result<&'static Memory> {
        let file = std::fs::File::options().read(true).write(true).open(link)?;
        // SAFETY: the view stays until the program ends.
        unsafe {
            let section = CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READWRITE, 0, 0, None)?;
            let view = MapViewOfFile(section, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE);
            Memory::at(view.Value.cast(), SIZE).map_err(|misfit| format!("{misfit:?}").into())
        }
    }

    /// Keeps 50 ms of a tone in the queue of every stream, or of one and silence in the others.
    fn feed(link: &str, hz: f32, level: f32, seconds: f64, only: Option<usize>) -> Result<()> {
        let memory = memory(link)?;
        let mut feeds: Vec<(Feed, usize)> = Vec::new();
        // The loudest voice in each slot, before our sound was added there.
        let mut loudest = [0.0f32; SLOTS];
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        while Instant::now() < end {
            feeds.retain(|(feed, _)| {
                if !feed.is_open() {
                    println!("closed: slot {}, clock {}, gaps {}", feed.index(), feed.clock(), feed.gaps());
                }
                feed.is_open()
            });
            let new: Vec<Feed> =
                Feed::find(memory, |index| feeds.iter().any(|(feed, _)| feed.index() == index)).collect();
            for feed in new {
                println!("opened: slot {}, {:?}", feed.index(), feed.stream());
                feeds.push((feed, 0));
            }
            // Like the engine: whoever has the effect close to it does not need the far one.
            let near = feeds.iter().any(|(feed, _)| feed.stream().place != Place::Endpoint);
            for (feed, at) in &mut feeds {
                let rate = feed.stream().rate;
                let heard = match only {
                    Some(slot) => slot == feed.index(),
                    None => !near || feed.stream().place != Place::Endpoint,
                };
                let level = if heard { level } else { 0.0 };
                for _ in feed.waiting()..rate as usize / 20 {
                    feed.push(&[tone(*at, hz, rate) * level; 2]);
                    *at += 1;
                }
                let loudest = &mut loudest[feed.index()];
                feed.levels(|power| *loudest = loudest.max(power));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        for (feed, _) in &feeds {
            println!("open: slot {}, clock {}, gaps {}", feed.index(), feed.clock(), feed.gaps());
            feed.stop();
        }
        for (index, power) in loudest.iter().enumerate().filter(|(_, power)| **power > 0.0) {
            println!("slot {index}: the loudest voice {:.1} dB", 10.0 * power.log10());
        }
        Ok(())
    }

    fn slots(link: &str) -> Result<()> {
        let memory = memory(link)?;
        let before = hitpad_dsp::link::clocks(memory);
        std::thread::sleep(Duration::from_millis(300));
        for (index, (was, is)) in before.iter().zip(hitpad_dsp::link::clocks(memory)).enumerate() {
            if let Some(is) = is {
                println!("slot {index}: clock {is}, {}", if Some(is) == *was { "stands" } else { "moves" });
            }
        }
        Ok(())
    }
}

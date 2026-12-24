// SPDX-License-Identifier: Apache-2.0
//! Listens to a microphone for a moment, as another program would, and looks whether our effect
//! was there.

use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};

use hitpad_dsp::link::{Memory, SIZE, clocks};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, ERROR_NOT_FOUND, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READONLY, PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::{GUID, HRESULT, HSTRING, Result};

/// After a restart the devices need a moment.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// A program that asks for nothing special.
    Plain,
    /// The category of calls, as in Teams and in the examples of Microsoft.
    Call,
    /// Calls without any processing, as in Chrome.
    Raw,
}

#[derive(Clone, Debug, Default)]
pub struct Heard {
    /// The microphone gave sound, be it silence.
    pub alive: bool,
    /// Our effect worked meanwhile.
    pub reached: bool,
    /// What the other effects say they do: noise suppression, echo cancellation and so on.
    /// `None`: Windows cannot tell, for there is an effect among them from before Windows 8.1.
    pub effects: Option<Vec<GUID>>,
    /// The rate and the channels of the stream. The noise suppression of Windows has its own.
    format: (u32, u16),
}

impl Heard {
    pub fn keeps(&self, before: &Self) -> bool {
        match (&before.effects, &self.effects) {
            (Some(before), Some(now)) => before.iter().all(|effect| now.contains(effect)),
            _ => self.format == before.format,
        }
    }
}

/// `None`: the person closed the microphone to programs, or somebody holds it alone. Then there
/// is no way to know.
pub fn listen(device: &str, link: &Path, way: Way) -> Result<Option<Heard>> {
    let end = Instant::now() + PATIENCE;
    loop {
        match try_listen(device, link, way) {
            Err(error) if [E_ACCESSDENIED, AUDCLNT_E_DEVICE_IN_USE].contains(&error.code()) => {
                return Ok(None);
            }
            Err(error) if is_passing(error.code()) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(250));
            }
            result => return result.map(Some),
        }
    }
}

/// What a device says while the service comes back. A crash of the audio engine looks the same.
fn is_passing(code: HRESULT) -> bool {
    [
        AUDCLNT_E_DEVICE_INVALIDATED,
        AUDCLNT_E_RESOURCES_INVALIDATED,
        AUDCLNT_E_SERVICE_NOT_RUNNING,
        AUDCLNT_E_ENDPOINT_CREATE_FAILED,
        ERROR_NOT_FOUND.to_hresult(),
        // RPC_S_SERVER_UNAVAILABLE and RPC_S_CALL_FAILED.
        HRESULT::from_win32(1722),
        HRESULT::from_win32(1726),
    ]
    .contains(&code)
}

fn try_listen(device: &str, link: &Path, way: Way) -> Result<Heard> {
    let memory = View::open(link, false);
    let clocks = || memory.as_ref().map(|view| clocks(view.memory()));
    let mut heard = Heard::default();
    // SAFETY: plain calls of COM; what Windows allocates is freed after it is copied.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient2 = all.GetDevice(&HSTRING::from(device))?.Activate(CLSCTX_ALL, None)?;
        client.SetClientProperties(&AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            bIsOffload: false.into(),
            eCategory: if way == Way::Plain { AudioCategory_Other } else { AudioCategory_Communications },
            Options: if way == Way::Raw { AUDCLNT_STREAMOPTIONS_RAW } else { AUDCLNT_STREAMOPTIONS_NONE },
        })?;
        let format = client.GetMixFormat()?;
        heard.format = ((*format).nSamplesPerSec, (*format).nChannels);
        let ready = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, format, None);
        CoTaskMemFree(Some(format.cast()));
        ready?;
        let capture: IAudioCaptureClient = client.GetService()?;
        if let Ok(manager) = client.GetService::<IAudioEffectsManager>() {
            let (mut list, mut count) = (std::ptr::null_mut(), 0);
            if manager.GetAudioEffects(&mut list, &mut count).is_ok() {
                let list =
                    if list.is_null() { &[] } else { std::slice::from_raw_parts(list, count as usize) };
                let on = list.iter().filter(|effect| effect.state == AUDIO_EFFECT_STATE_ON);
                heard.effects = Some(on.map(|effect| effect.id).collect());
            }
            CoTaskMemFree(Some(list.cast()));
        }
        client.Start()?;
        let before = clocks();
        // An empty room of a virtual cable may give nothing at all for a while.
        let end = Instant::now() + Duration::from_secs(3);
        let mut blocks = 0;
        while blocks < 30 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                capture.ReleaseBuffer(frames)?;
                blocks += 1;
            }
        }
        heard.alive = blocks > 0;
        heard.reached = before
            .zip(clocks())
            .is_some_and(|(was, is)| was.iter().zip(is).any(|(was, is)| is.is_some() && *was != is));
        let _ = client.Stop();
    }
    Ok(heard)
}

/// Whether this is a file of the effect, in the layout we know.
pub fn is_link(path: &Path) -> bool {
    View::open(path, false).is_some()
}

/// Forgets the streams of an audio engine that is gone. A running hitpad has the file locked, and
/// that does not keep us from the memory.
pub fn free_slots(path: &Path) {
    if let Some(view) = View::open(path, true) {
        view.memory().free_slots();
    }
}

/// The memory of a microphone.
struct View(*const u8);

impl View {
    /// Without `change` it is only to look at.
    fn open(link: &Path, change: bool) -> Option<Self> {
        let file = std::fs::File::options()
            .read(true)
            .write(change)
            .open(link)
            .ok()
            .filter(|file| file.metadata().is_ok_and(|m| m.len() >= SIZE as u64))?;
        let (pages, access) = if change {
            (PAGE_READWRITE, FILE_MAP_READ | FILE_MAP_WRITE)
        } else {
            (PAGE_READONLY, FILE_MAP_READ)
        };
        // SAFETY: the handle is open, and the view keeps the file after it is closed.
        let view = unsafe {
            let section = CreateFileMappingW(HANDLE(file.as_raw_handle()), None, pages, 0, 0, None).ok()?;
            let view = MapViewOfFile(section, access, 0, 0, SIZE);
            let _ = CloseHandle(section);
            Self(view.Value.cast())
        };
        // SAFETY: the view is `SIZE` bytes long. Without `change` only `clocks` looks, which reads.
        (!view.0.is_null() && unsafe { Memory::at(view.0, SIZE) }.is_ok()).then_some(view)
    }

    fn memory(&self) -> &Memory {
        // SAFETY: checked in `open`, and the view lives as long as `self`.
        unsafe { &*self.0.cast::<Memory>() }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the address is from MapViewOfFile, or null, which is only an error.
        let _ = unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.0.cast_mut().cast() }) };
    }
}

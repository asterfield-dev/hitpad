//! Listens to a microphone for a moment, as another program would, and looks whether our effect
//! was there.

use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};

use kvak_dsp::link::{Memory, SIZE, clocks};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY,
    UnmapViewOfFile,
};
use windows::core::{GUID, HSTRING, Result};

/// After a restart the devices need a moment.
const PATIENCE: Duration = Duration::from_secs(10);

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
    pub effects: Vec<GUID>,
}

impl Heard {
    pub fn keeps(&self, before: &Self) -> bool {
        before.effects.iter().all(|effect| self.effects.contains(effect))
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
            Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(250)),
            result => return result.map(Some),
        }
    }
}

fn try_listen(device: &str, link: &Path, way: Way) -> Result<Heard> {
    let memory = View::open(link);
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
        let ready = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, format, None);
        CoTaskMemFree(Some(format.cast()));
        ready?;
        let capture: IAudioCaptureClient = client.GetService()?;
        if let Ok(manager) = client.GetService::<IAudioEffectsManager>() {
            let (mut list, mut count) = (std::ptr::null_mut(), 0);
            manager.GetAudioEffects(&mut list, &mut count)?;
            if !list.is_null() {
                let list = std::slice::from_raw_parts(list, count as usize);
                let on = list.iter().filter(|effect| effect.state == AUDIO_EFFECT_STATE_ON);
                heard.effects = on.map(|effect| effect.id).collect();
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
    View::open(path).is_some()
}

/// The memory of a microphone, only to look at.
struct View(*const u8);

impl View {
    fn open(link: &Path) -> Option<Self> {
        let file = std::fs::File::open(link)
            .ok()
            .filter(|file| file.metadata().is_ok_and(|m| m.len() >= SIZE as u64))?;
        // SAFETY: the handle is open, and the view keeps the file after it is closed.
        let view = unsafe {
            let section =
                CreateFileMappingW(HANDLE(file.as_raw_handle()), None, PAGE_READONLY, 0, 0, None).ok()?;
            let view = MapViewOfFile(section, FILE_MAP_READ, 0, 0, SIZE);
            let _ = CloseHandle(section);
            Self(view.Value.cast())
        };
        // SAFETY: the view is `SIZE` bytes long. `clocks` only reads.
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

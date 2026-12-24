// SPDX-License-Identifier: Apache-2.0
//! Windows: our effect on the real microphone, see [`effect`]. Where it does not work, VB-CABLE
//! of VB-Audio. That one is not ours and not in our packages: a button opens its page.

use super::effect::{self, Failure, Standing};
use super::{Error, Listeners, Note, Reason, State, Target};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, Interface, PWSTR};

pub fn detect(mic: Option<&str>) -> State {
    let links = effect::links();
    if !links.is_empty() {
        let target = Target::Microphones(links);
        let ready = microphones(mic).unwrap_or_default().into_iter().find(is_used_and_ready);
        return match ready {
            Some(mic) => State::Ready { target, name: mic.name },
            None => State::Elsewhere { target },
        };
    }
    // "CABLE Input (VB-Audio Virtual Cable)". The paid A and B have other names.
    match with_com(|| find(eRender, "CABLE Input")?.map(|device| device_id(&device)).transpose()) {
        // The same that cpal gives in `DeviceId::id()`: the engine finds the device by this tail.
        Ok(Some(id)) => State::Ready { target: Target::DeviceNamed(id), name: "CABLE Output".into() },
        Ok(None) => State::Missing,
        Err(error) => State::Unsupported(Reason::NoDeviceList(error.to_string())),
    }
}

/// The microphones, where the default is the one chosen in hitpad, if it is connected.
fn microphones(chosen: Option<&str>) -> windows::core::Result<Vec<effect::Microphone>> {
    let mut mics = effect::microphones()?;
    choose(&mut mics, chosen);
    Ok(mics)
}

/// `chosen`: `wasapi:{0.0.1.00000000}.{number}`.
fn choose(mics: &mut [effect::Microphone], chosen: Option<&str>) {
    let number = chosen.and_then(|id| id.rsplit('.').next()).unwrap_or_default();
    let is_it = |mic: &effect::Microphone| mic.id.eq_ignore_ascii_case(number);
    if mics.iter().any(is_it) {
        mics.iter_mut().for_each(|mic| mic.is_default = is_it(mic));
    }
}

fn is_used_and_ready(mic: &effect::Microphone) -> bool {
    mic.is_default && mic.standing == Standing::Ready
}

pub fn note(mic: Option<&str>) -> Option<Note> {
    most_important(&microphones(mic).unwrap_or_default(), effect::is_possible())
}

fn most_important(mics: &[effect::Microphone], is_possible: bool) -> Option<Note> {
    let trouble = |mic: &effect::Microphone| match mic.standing {
        Standing::Off => Some(Note::Off),
        Standing::Outdated => Some(Note::Outdated),
        Standing::Lost => Some(Note::Lost),
        Standing::Ready | Standing::Absent => None,
    };
    // Programs take the default microphone, so it goes before the others.
    let first = |found: &dyn Fn(&effect::Microphone) -> Option<Note>| {
        mics.iter().filter(|mic| mic.is_default).chain(mics).find_map(found)
    };
    let is_ready = |mic: &&effect::Microphone| mic.standing == Standing::Ready;
    let ready = mics.iter().filter(is_ready).find(|mic| mic.is_default).or(mics.iter().find(is_ready));
    let Some(ready) = ready else {
        // Putting it back is no use where it cannot work.
        return if is_possible { first(&trouble) } else { Some(Note::OnlyCable) };
    };
    // The microphone that programs take is silent, though another one works.
    let silent = mics.iter().filter(|mic| mic.is_default).find_map(trouble);
    silent
        .or(ready.partly.then_some(Note::Partly))
        .or(ready.cleaner_lost.then_some(Note::CleanerLost))
        .or(first(&trouble))
}

/// Microphones that have our effect.
fn with_effect() -> Vec<effect::Microphone> {
    let mut mics = effect::microphones().unwrap_or_default();
    mics.retain(|mic| mic.standing == Standing::Ready);
    mics
}

pub fn listeners() -> Listeners {
    let ready = with_effect();
    with_com(|| {
        let mut devices = Vec::new();
        for mic in &ready {
            devices.extend(by_number(&mic.id)?);
        }
        if ready.is_empty() {
            devices.extend(find(eCapture, "CABLE Output")?);
        }
        let mut pids = Vec::new();
        for device in &devices {
            pids.extend(readers(device)?);
        }
        pids.sort_unstable();
        pids.dedup();
        pids.retain(|&pid| pid != std::process::id());
        Ok(Listeners::collect(pids.into_iter().map(program)))
    })
    .unwrap_or_default()
}

pub(super) fn with_com<T>(work: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    // SAFETY: CoUninitialize only pairs with a successful start. A failure usually means that
    // COM is already up in another mode, and it can be used.
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let result = work();
    if initialized {
        // SAFETY: see above; all that `work` has made is freed by now.
        unsafe { CoUninitialize() };
    }
    result
}

fn by_number(number: &str) -> windows::core::Result<Option<IMMDevice>> {
    // SAFETY: plain calls of COM.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        // It may have been unplugged since.
        Ok(enumerator.GetDevice(&HSTRING::from(format!("{{0.0.1.00000000}}.{number}"))).ok())
    }
}

fn find(flow: EDataFlow, prefix: &str) -> windows::core::Result<Option<IMMDevice>> {
    // SAFETY: plain calls of COM.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            let properties = device.OpenPropertyStore(STGM_READ)?;
            if properties.GetValue(&PKEY_Device_FriendlyName)?.to_string().starts_with(prefix) {
                return Ok(Some(device));
            }
        }
        Ok(None)
    }
}

pub(super) fn device_id(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: we free the text of GetId ourselves, after copying it.
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(id?)
    }
}

/// Processes with a running capture stream on this device.
fn readers(device: &IMMDevice) -> windows::core::Result<Vec<u32>> {
    let mut pids = Vec::new();
    // SAFETY: plain calls of COM.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            // The session may have ended while we went through the list: the others are still needed.
            let Ok(session) = sessions.GetSession(index) else { continue };
            if session.GetState() != Ok(AudioSessionStateActive) {
                continue;
            }
            // For a session of several processes this is a success with a code of its own, the number is good.
            if let Ok(pid) =
                session.cast::<IAudioSessionControl2>().and_then(|session| session.GetProcessId())
            {
                pids.push(pid);
            }
        }
    }
    // A program can have several sessions.
    pids.sort_unstable();
    pids.dedup();
    Ok(pids)
}

/// `C:\...\Discord.exe` -> `Discord`.
fn program(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the size of the buffer is passed, the process is closed in any case.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let named =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        named.ok()?;
    }
    let path = String::from_utf16_lossy(path.get(..length as usize)?);
    let file = path.rsplit('\\').next()?;
    Some(file.strip_suffix(".exe").unwrap_or(file).to_owned())
}

/// The effect goes into the microphone chosen in hitpad or the one that programs take by
/// themselves, and again into those that have it.
pub fn install(mic: Option<&str>) -> Result<(), Error> {
    let mut mics = microphones(mic).map_err(|error| Reason::NoDeviceList(error.to_string()))?;
    mics.retain(|mic| mic.is_default || mic.standing != Standing::Absent);
    let ids: Vec<String> = mics.into_iter().map(|mic| mic.id).collect();
    Ok(effect::install(&ids)?)
}

pub fn uninstall(_prompt: &str) -> Result<(), Error> {
    if !effect::is_installed() {
        return Err(Reason::OwnUninstaller.into());
    }
    Ok(effect::remove(&[])?)
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Cancelled => Self::Cancelled,
            Failure::NoPayload => Self::PayloadMissing("hitpad_apo.dll".into()),
            Failure::NotLoaded => Self::DeviceNotAppeared,
            Failure::NoMicrophone => Self::NoMicrophone,
            other => Self::Failed(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mic(is_default: bool, standing: Standing) -> effect::Microphone {
        effect::Microphone {
            id: String::new(),
            name: String::new(),
            is_default,
            standing,
            cleaner_lost: false,
            partly: false,
        }
    }

    #[test]
    fn the_chosen_microphone_stands_for_the_default() {
        let named =
            |id: &str, is_default| effect::Microphone { id: id.into(), ..mic(is_default, Standing::Ready) };
        let used = |chosen| {
            let mut mics = [named("{aa}", true), named("{bb}", false)];
            choose(&mut mics, chosen);
            mics.map(|mic| mic.is_default)
        };
        assert_eq!(used(None), [true, false]);
        assert_eq!(used(Some("wasapi:{0.0.1.00000000}.{BB}")), [false, true]);
        // It is unplugged, and programs went over to the default one.
        assert_eq!(used(Some("wasapi:{0.0.1.00000000}.{cc}")), [true, false]);
    }

    #[test]
    fn the_most_important_note_wins() {
        use Standing::*;
        let note = |mics: &[effect::Microphone]| most_important(mics, true);
        let loses_the_cleaner = || effect::Microphone { cleaner_lost: true, ..mic(true, Ready) };
        assert_eq!(note(&[]), None);
        assert_eq!(note(&[mic(true, Absent)]), None);
        assert_eq!(note(&[mic(true, Ready), mic(false, Absent)]), None);
        assert_eq!(note(&[loses_the_cleaner()]), Some(Note::CleanerLost));

        // Nothing works: the default microphone speaks first.
        assert_eq!(note(&[mic(false, Lost), mic(true, Off)]), Some(Note::Off));
        assert_eq!(note(&[mic(false, Lost), mic(true, Absent)]), Some(Note::Lost));
        // Another one works, but programs take the silent one.
        assert_eq!(note(&[mic(false, Ready), mic(true, Outdated)]), Some(Note::Outdated));
        // The one in use has something to say, then come those nobody uses.
        assert_eq!(note(&[mic(false, Lost), loses_the_cleaner()]), Some(Note::CleanerLost));
        assert_eq!(note(&[mic(false, Lost), mic(true, Ready)]), Some(Note::Lost));

        // Where our effect cannot work there is one answer.
        assert_eq!(most_important(&[mic(true, Lost)], false), Some(Note::OnlyCable));
        assert_eq!(most_important(&[], false), Some(Note::OnlyCable));
    }
}

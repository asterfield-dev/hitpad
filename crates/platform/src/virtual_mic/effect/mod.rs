// SPDX-License-Identifier: Apache-2.0
//! Windows: our own effect on the real microphone of the person, `crates/apo`. Nothing has to be
//! chosen in Discord, and no driver of somebody else is needed.
//!
//! Installing takes an administrator, so hitpad starts itself once more with those rights, see
//! [`run_elevated`], and that copy does the work in [`setup`]. Everything else is only reading.

mod probe;
mod registry;
mod service;
mod setup;

use std::ffi::OsString;
use std::path::PathBuf;

use hitpad_dsp::link::VERSION;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eCommunications, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_UNKNOWN,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, IsWow64Process2, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{Error, HSTRING, Result, w};

use super::windows::{device_id, with_com};
use crate::virtual_mic::chain::Place;

/// The first argument of the copy with the rights of an administrator.
const COMMAND: &str = "--microphone-effect";
/// Lists of effects came with Windows 10 1803.
const OLDEST_BUILD: u32 = 17134;
/// The copy listens to every microphone a few times, and Windows Audio may stop slowly.
const PATIENCE: u32 = 180_000;

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// The person said no to the question of Windows.
    #[error("cancelled")]
    Cancelled,
    /// A build for development, or for a processor the effect was not built for.
    #[error("this build of hitpad has no effect for the microphone inside")]
    NoPayload,
    #[error("this Windows does not take the effect")]
    Unsupported,
    #[error("there is no such microphone")]
    NoMicrophone,
    /// Everything was put back as it was.
    #[error("Windows did not load the effect, or the microphone stopped working with it")]
    NotLoaded,
    #[error(transparent)]
    System(Error),
}

/// How the effect stands on a microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Absent,
    Ready,
    /// It was here, and somebody took it away: an update of Windows or of the sound driver.
    /// [`install`] brings it back.
    Lost,
    /// All effects of this microphone are off: the person did it in the settings of Windows, or
    /// Windows itself after a failure of one of them. [`install`] switches ours on again, and
    /// only ours if they were off before it.
    Off,
    /// The effect is of another hitpad, and they do not understand each other. [`install`] helps.
    Outdated,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Microphone {
    /// The end of the identifier of Windows, `{...}`.
    pub id: String,
    pub name: String,
    /// Programs that did not choose a microphone take this one.
    pub is_default: bool,
    pub standing: Standing,
    /// Windows no longer cleans the voice of this microphone in calls, because of us.
    pub cleaner_lost: bool,
    /// Some programs do not get our sounds: those that ask for a voice cleaned for calls, or for
    /// one without any processing.
    pub partly: bool,
}

/// The microphones that are connected now.
pub fn microphones() -> Result<Vec<Microphone>> {
    let folder = setup::folder()?;
    let records: Vec<(String, setup::Record)> = setup::recorded()?
        .into_iter()
        .filter_map(|mic| Some((mic.clone(), setup::Record::read(&mic).ok()??)))
        .collect();
    let active = with_com(active)?;
    let standing = |id: &str, name: &str| -> Result<(Standing, [bool; 2])> {
        let Some((_, record)) = records.iter().find(|(mic, _)| mic.eq_ignore_ascii_case(id)) else {
            // A new driver gives the same microphone another number.
            let moved = records.iter().any(|(mic, record)| {
                record.name == name && !active.iter().any(|(id, ..)| id.eq_ignore_ascii_case(mic))
            });
            return Ok((if moved { Standing::Lost } else { Standing::Absent }, [false; 2]));
        };
        let standing = match setup::place(id, record)? {
            Place::Whole if !setup::has_files(&folder, id) => Standing::Lost,
            Place::Whole if record.layout != VERSION => Standing::Outdated,
            Place::Whole => Standing::Ready,
            Place::Off => Standing::Off,
            Place::Broken | Place::Absent => Standing::Lost,
        };
        Ok((standing, [record.cleaner_lost, record.partly]))
    };
    active
        .iter()
        .map(|(id, name, is_default)| {
            let (standing, [cleaner_lost, partly]) = standing(id, name)?;
            Ok(Microphone {
                id: id.clone(),
                name: name.clone(),
                is_default: *is_default,
                standing,
                cleaner_lost,
                partly,
            })
        })
        .collect()
}

/// The files for [`super::Target::Microphones`]: of every microphone that has the effect. One that
/// is unplugged is here too, so when it comes back the sounds are in it at once.
pub fn links() -> Vec<PathBuf> {
    let (Ok(folder), Ok(mics)) = (setup::folder(), setup::recorded()) else { return Vec::new() };
    let is_ours = |mic: &String| {
        setup::has_files(&folder, mic)
            && setup::Record::read(mic).is_ok_and(|record| record.is_some_and(|it| it.layout == VERSION))
    };
    mics.iter().filter(|mic| is_ours(mic)).map(|mic| setup::link(&folder, mic)).collect()
}

/// Number, name, and whether it is the default for something.
fn active() -> Result<Vec<(String, String, bool)>> {
    let short = |id: String| id.rsplit('.').next().unwrap_or_default().to_owned();
    // SAFETY: plain calls of COM.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let defaults: Vec<String> = [eConsole, eCommunications]
            .into_iter()
            .filter_map(|role| device_id(&all.GetDefaultAudioEndpoint(eCapture, role).ok()?).ok())
            .map(short)
            .collect();
        let devices = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        (0..devices.GetCount()?)
            .map(|index| {
                let device = devices.Item(index)?;
                let id = short(device_id(&device)?);
                let name =
                    device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                let is_default = defaults.contains(&id);
                Ok((id, name, is_default))
            })
            .collect()
    }
}

/// Whether [`install`] makes sense here.
pub fn is_possible() -> bool {
    payload().is_some() && runs_here()
}

fn runs_here() -> bool {
    let mut machine = [IMAGE_FILE_MACHINE_UNKNOWN; 2];
    let [process, native] = &mut machine;
    // SAFETY: both places are ours.
    let known = unsafe { IsWow64Process2(GetCurrentProcess(), process, Some(native)) }.is_ok();
    // The audio engine is always made for the processor itself, also where hitpad is translated.
    let ours: IMAGE_FILE_MACHINE =
        if cfg!(target_arch = "aarch64") { IMAGE_FILE_MACHINE_ARM64 } else { IMAGE_FILE_MACHINE_AMD64 };
    known && machine[1] == ours && build() >= OLDEST_BUILD
}

fn build() -> u32 {
    let key = registry::Key::read(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok().flatten();
    key.and_then(|key| key.text("CurrentBuildNumber")).and_then(|build| build.parse().ok()).unwrap_or(0)
}

/// Asks for the rights of an administrator once, puts the effect into these microphones and
/// listens whether it works. If it does not, everything is as before. The sound of all programs
/// breaks off for a second or two. Not for the thread of the window.
pub fn install(ids: &[String]) -> std::result::Result<(), Failure> {
    if !runs_here() {
        return Err(Failure::Unsupported);
    }
    if payload().is_none() {
        return Err(Failure::NoPayload);
    }
    if ids.is_empty() {
        return Err(Failure::NoMicrophone);
    }
    ask("install", ids)
}

/// Whether there is anything to remove, also from a microphone that is not connected now.
pub fn is_installed() -> bool {
    setup::recorded().is_ok_and(|mics| !mics.is_empty()) || setup::folder().is_ok_and(|path| path.exists())
}

/// Takes the effect out of these microphones, or without a list out of all of them.
pub fn remove(ids: &[String]) -> std::result::Result<(), Failure> {
    if !is_installed() {
        return Ok(());
    }
    ask("remove", ids)
}

/// Starts this program again as administrator and waits for it.
fn ask(what: &str, ids: &[String]) -> std::result::Result<(), Failure> {
    if !ids.iter().all(|id| setup::is_guid(id)) {
        return Err(Failure::NoMicrophone);
    }
    let program = HSTRING::from(std::env::current_exe()?.as_os_str());
    // Letters, digits and braces: nothing to quote.
    let arguments = HSTRING::from(
        [&[COMMAND, what], &ids.iter().map(String::as_str).collect::<Vec<_>>()[..]].concat().join(" "),
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: HWND::default(),
        lpVerb: w!("runas"),
        lpFile: windows::core::PCWSTR(program.as_ptr()),
        lpParameters: windows::core::PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the texts live through the calls, the process is closed once.
    unsafe {
        ShellExecuteExW(&mut info).map_err(|error| {
            if error == Error::from(ERROR_CANCELLED) { Failure::Cancelled } else { error.into() }
        })?;
        let mut code = 0;
        let waited = WaitForSingleObject(info.hProcess, PATIENCE);
        let result = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err(Failure::System(windows::Win32::Foundation::WIN32_ERROR(WAIT_TIMEOUT.0).into()));
        }
        result?;
        Failure::from_code(code as i32)
    }
}

/// Call this first in `main`, with the arguments of the program. The copy with the rights of an
/// administrator does its work here and ends. The uninstaller calls
/// `hitpad.exe --microphone-effect remove` too, without those rights: then it asks for them.
pub fn run_elevated(args: &[OsString]) {
    let [command, what, ids @ ..] = args else { return };
    if command != COMMAND {
        return;
    }
    let ids: Vec<String> = ids.iter().map(|id| id.to_string_lossy().into_owned()).collect();
    let result = match what.to_str() {
        _ if !ids.iter().all(|id| setup::is_guid(id)) => Err(Failure::NoMicrophone),
        // SAFETY: a plain question.
        Some("remove") if !unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool() => remove(&ids),
        Some("remove") => with_com(|| Ok(setup::remove(&ids))).unwrap_or_else(|error| Err(error.into())),
        Some("install") => {
            let work = || with_com(|| Ok(install_here(&ids))).unwrap_or_else(|error| Err(error.into()));
            // A mistake of ours must not leave the microphones halfway.
            std::panic::catch_unwind(work)
                .unwrap_or_else(|_| setup::remove(&ids).and(Err(Failure::NotLoaded)))
        }
        _ => return,
    };
    std::process::exit(result.map_or_else(|failure| failure.code(), |()| 0))
}

fn install_here(ids: &[String]) -> std::result::Result<(), Failure> {
    let dll = payload().ok_or(Failure::NoPayload)?;
    let active = active()?;
    let names = ids
        .iter()
        .map(|id| active.iter().find(|mic| mic.0.eq_ignore_ascii_case(id)))
        .map(|mic| mic.map(|(id, name, _)| (id.clone(), name.clone())).ok_or(Failure::NoMicrophone))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    setup::install(&names, &dll)
}

/// The DLL that belongs to this hitpad. It is inside the program, so nobody can put another one in
/// its place between the question of Windows and the copying.
#[cfg(has_effect)]
fn payload() -> Option<std::borrow::Cow<'static, [u8]>> {
    Some(include_bytes!(env!("HITPAD_APO_DLL")).into())
}

/// In development `scripts/build-apo.sh` leaves it in `dist`.
#[cfg(not(has_effect))]
fn payload() -> Option<std::borrow::Cow<'static, [u8]>> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let repo = exe.ancestors().find(|dir| dir.join("Cargo.toml").is_file())?;
    std::fs::read(repo.join("dist/hitpad_apo.dll")).ok().map(Into::into)
}

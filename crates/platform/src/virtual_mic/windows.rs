//! Windows: our effect on the real microphone, see [`effect`]. Where it does not work, VB-CABLE
//! of VB-Audio. That one is not ours and not in our packages: we open its page.

use super::effect::{self, Failure, Standing};
use super::{Error, Listeners, Reason, State, Target};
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

const URL: &str = "https://vb-audio.com/Cable/";

pub fn detect() -> State {
    let ready = with_effect();
    if let Some(mic) = ready.iter().find(|mic| mic.is_default).or(ready.first()) {
        let name = mic.name.clone();
        return State::Ready {
            target: Target::Microphones(ready.into_iter().map(|mic| mic.link).collect()),
            name,
        };
    }
    // "CABLE Input (VB-Audio Virtual Cable)". У платных A и B имена другие.
    match with_com(|| find(eRender, "CABLE Input")?.map(|device| device_id(&device)).transpose()) {
        // То же, что cpal отдаёт в `DeviceId::id()`: по этому хвосту движок находит устройство.
        Ok(Some(id)) => State::Ready { target: Target::DeviceNamed(id), name: "CABLE Output".into() },
        Ok(None) => State::Missing,
        Err(error) => State::Unsupported(Reason::NoDeviceList(error.to_string())),
    }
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
    // SAFETY: CoUninitialize только в пару к удачной инициализации. Неудача обычно
    // значит, что COM уже поднят в другом режиме, и им можно пользоваться.
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let result = work();
    if initialized {
        // SAFETY: см. выше; всё, что создал `work`, уже освобождено.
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
    // SAFETY: обычные вызовы COM.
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
    // SAFETY: строку GetId освобождаем сами, после копирования.
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(id?)
    }
}

/// Процессы с работающим потоком записи на этом устройстве.
fn readers(device: &IMMDevice) -> windows::core::Result<Vec<u32>> {
    let mut pids = Vec::new();
    // SAFETY: обычные вызовы COM.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            // Сеанс мог закончиться, пока мы шли по списку: остальные всё равно нужны.
            let Ok(session) = sessions.GetSession(index) else { continue };
            if session.GetState() != Ok(AudioSessionStateActive) {
                continue;
            }
            // У сеанса на несколько процессов это удача с особым кодом, номер всё равно годный.
            if let Ok(pid) =
                session.cast::<IAudioSessionControl2>().and_then(|session| session.GetProcessId())
            {
                pids.push(pid);
            }
        }
    }
    // У программы бывает несколько сеансов.
    pids.sort_unstable();
    pids.dedup();
    Ok(pids)
}

/// `C:\...\Discord.exe` -> `Discord`.
fn program(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: размер буфера передан, процесс закрываем в любом случае.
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

/// The effect goes where it was, or else into the microphone that programs take by themselves.
pub fn install(_prompt: &str) -> Result<(), Error> {
    let cable = || crate::system::open_url(URL).map_err(|error| Error::Failed(error.to_string()));
    if !effect::is_possible() {
        return cable();
    }
    let mics = effect::microphones().map_err(|error| Reason::NoDeviceList(error.to_string()))?;
    let had = |mic: &&effect::Microphone| mic.standing != Standing::Absent;
    let mut chosen: Vec<&effect::Microphone> = mics.iter().filter(had).collect();
    if chosen.is_empty() {
        chosen = mics.iter().filter(|mic| mic.is_default).collect();
    }
    let ids: Vec<String> = chosen.into_iter().map(|mic| mic.id.clone()).collect();
    match effect::install(&ids) {
        Err(Failure::NotLoaded) => {
            cable()?;
            Err(Error::DeviceNotAppeared)
        }
        result => Ok(result?),
    }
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
            Failure::NoPayload => Self::PayloadMissing("kvak_apo.dll".into()),
            Failure::NotLoaded => Self::DeviceNotAppeared,
            other => Self::Failed(other.to_string()),
        }
    }
}

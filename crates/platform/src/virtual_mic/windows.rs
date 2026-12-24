//! Windows: чужой VB-CABLE. Вкладывать его установщик автор без согласия не разрешает.

use super::{Error, State, Target};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eRender};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    STGM_READ,
};

const URL: &str = "https://vb-audio.com/Cable/";

pub fn detect() -> State {
    // SAFETY: CoUninitialize только в пару к удачной инициализации. Неудача обычно
    // значит, что COM уже поднят в другом режиме, и им можно пользоваться.
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let found = find_cable();
    if initialized {
        unsafe { CoUninitialize() };
    }
    match found {
        // То же, что cpal отдаёт в `DeviceId::id()`: по этому хвосту движок находит устройство.
        Ok(Some(id)) => State::Ready { target: Target::DeviceNamed(id), name: "CABLE Output".into() },
        Ok(None) => State::Missing,
        Err(error) => State::Unsupported(format!("Не удалось получить список устройств: {error}")),
    }
}

fn find_cable() -> windows::core::Result<Option<String>> {
    // SAFETY: обычные вызовы COM; строку GetId освобождаем сами.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            let properties = device.OpenPropertyStore(STGM_READ)?;
            let name = properties.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            // "CABLE Input (VB-Audio Virtual Cable)". У платных A и B имена другие.
            if name.starts_with("CABLE Input") {
                let raw = device.GetId()?;
                let id = raw.to_string();
                CoTaskMemFree(Some(raw.0 as *const _));
                return Ok(id.ok());
            }
        }
        Ok(None)
    }
}

pub fn install() -> Result<(), Error> {
    crate::system::open_url(URL).map_err(|error| Error::Failed(error.to_string()))
}

pub fn uninstall() -> Result<(), Error> {
    Err(Error::Unsupported("VB-CABLE удаляется его же установщиком (VBCABLE_Setup, Remove Driver).".into()))
}

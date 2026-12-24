// SPDX-License-Identifier: Apache-2.0
//! Windows tells when a device comes, goes or becomes the default one.

use std::sync::Mutex;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::{PCWSTR, Result, implement};

/// Call it on a thread that lives as long as devices are used, and drop it there: COM works while
/// one such thread is alive, and those that open devices are short-lived.
pub struct Watch(Option<(IMMDeviceEnumerator, IMMNotificationClient)>);

impl Watch {
    pub fn new(f: impl Fn() + Send + 'static) -> Self {
        // SAFETY: nothing is passed. The answer does not matter: a refusal means that this thread
        // uses COM already.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let listener: IMMNotificationClient = Listener(Mutex::new(Box::new(f))).into();
        // SAFETY: the listener is taken away in `drop`, before it goes.
        let registered = unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(|system: IMMDeviceEnumerator| {
                system.RegisterEndpointNotificationCallback(&listener)?;
                Ok(system)
            })
        };
        Self(registered.ok().map(|system| (system, listener)))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some((system, listener)) = &self.0 {
            // SAFETY: the same listener that was registered.
            let _ = unsafe { system.UnregisterEndpointNotificationCallback(listener) };
        }
    }
}

/// It is called on threads that belong to the system. They must be left as they were, so no COM
/// here: cpal sets one up as an apartment of its own, and then Windows can open no default device
/// on that thread any more.
#[implement(IMMNotificationClient)]
struct Listener(Mutex<Box<dyn Fn() + Send>>);

impl Listener {
    fn tell(&self) -> Result<()> {
        if let Ok(f) = self.0.lock() {
            f();
        }
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        // It comes for each role, and we take the device of this one.
        if role == eConsole { self.tell() } else { Ok(()) }
    }

    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.tell()
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.tell()
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.tell()
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

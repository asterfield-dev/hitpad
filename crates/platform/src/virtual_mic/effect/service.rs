// SPDX-License-Identifier: Apache-2.0
//! Stops Windows Audio for a moment, which is what it takes for new effects to be loaded.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE, ERROR_TIMEOUT};
use windows::Win32::System::Services::*;
use windows::core::{Error, HSTRING, Owned, Result};

const PATIENCE: Duration = Duration::from_secs(20);

struct Service(Owned<SC_HANDLE>);

impl Service {
    fn open(manager: SC_HANDLE, name: &HSTRING) -> Result<Self> {
        let access = SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS | SERVICE_ENUMERATE_DEPENDENTS;
        // SAFETY: the name lives through the call, the handle goes to an owner.
        unsafe { Ok(Self(Owned::new(OpenServiceW(manager, name, access)?))) }
    }

    fn state(&self) -> Result<SERVICE_STATUS_CURRENT_STATE> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: the handle is open.
        unsafe { QueryServiceStatus(*self.0, &mut status)? };
        Ok(status.dwCurrentState)
    }

    fn wait(&self, state: SERVICE_STATUS_CURRENT_STATE) -> Result<()> {
        let end = Instant::now() + PATIENCE;
        while self.state()? != state {
            if Instant::now() > end {
                return Err(ERROR_TIMEOUT.into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        // SAFETY: the handle is open.
        match unsafe { ControlService(*self.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) } {
            Err(error) if error != Error::from(ERROR_SERVICE_NOT_ACTIVE) => Err(error),
            _ => self.wait(SERVICE_STOPPED),
        }
    }

    /// Tries for a while: a service that is still stopping refuses to start.
    fn start(&self) -> Result<()> {
        let end = Instant::now() + PATIENCE;
        loop {
            // SAFETY: the handle is open.
            match unsafe { StartServiceW(*self.0, None) } {
                Err(error) if error != Error::from(ERROR_SERVICE_ALREADY_RUNNING) => {
                    if Instant::now() > end {
                        return Err(error);
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                _ => return self.wait(SERVICE_RUNNING),
            }
        }
    }

    /// Names of the running services that cannot do without this one.
    fn dependents(&self) -> Vec<HSTRING> {
        let (mut size, mut count) = (0, 0);
        // SAFETY: first Windows says how much it needs, then it gets an aligned buffer of that
        // size. The names lie in the same buffer and are copied out.
        unsafe {
            let _ = EnumDependentServicesW(*self.0, SERVICE_ACTIVE, None, 0, &mut size, &mut count);
            let mut buffer = vec![0u64; (size as usize).div_ceil(8) + 1];
            let list = buffer.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>();
            let given = size_of_val(&buffer[..]) as u32;
            if EnumDependentServicesW(*self.0, SERVICE_ACTIVE, Some(list), given, &mut size, &mut count)
                .is_err()
            {
                return Vec::new();
            }
            let list = std::slice::from_raw_parts(list, count as usize);
            list.iter().filter_map(|service| service.lpServiceName.to_hstring().into()).collect()
        }
    }
}

/// Does the work while the service is not there to write into the same values, and tells it whether
/// the service did stop. All programs lose their sound for a second or two. Whatever goes wrong,
/// the services that ran before are started again.
pub fn pause<T>(work: impl FnOnce(Result<()>) -> Result<T>) -> Result<T> {
    // SAFETY: a plain call, the handle goes to an owner.
    let manager = unsafe { Owned::new(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?) };
    let audio = Service::open(*manager, &HSTRING::from("Audiosrv"))?;
    // Windows gives them in the order in which they have to stop.
    let others: Vec<Service> =
        audio.dependents().iter().filter_map(|name| Service::open(*manager, name).ok()).collect();
    let stopped = others.iter().try_for_each(Service::stop).and_then(|()| audio.stop());
    let result = catch_unwind(AssertUnwindSafe(|| work(stopped)));
    let started = audio.start();
    for other in others.iter().rev() {
        // One of them may be broken on its own. The sound is back without it.
        let _ = other.start();
    }
    let result = result.unwrap_or_else(|panic| resume_unwind(panic))?;
    started.map(|()| result)
}

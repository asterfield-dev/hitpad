// SPDX-License-Identifier: Apache-2.0
//! Linux: a null-sink and a remap-source through `pactl`. Works on PulseAudio and pipewire-pulse.

use super::pactl::{self, SINK};
use super::pulse::Server;
use super::{Error, Listeners, Reason, State, Target};
use crate::instance::shared_dir;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const NAME: &str = "Hitpad Microphone";
/// How soon to look for the sound server after it was lost. The pause doubles.
const RECONNECT: Duration = Duration::from_millis(500);
const RECONNECT_MAX: Duration = Duration::from_secs(60);

fn run<S: AsRef<str>>(args: &[S]) -> Result<String, Error> {
    let output = Command::new("pactl")
        .args(args.iter().map(AsRef::as_ref))
        // The labels in `pactl info` get translated.
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Reason::NoPactl.into()
            } else {
                Error::Failed(error.to_string())
            }
        })?;
    if !output.status.success() {
        return Err(Error::Failed(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn modules() -> Result<Vec<pactl::Module>, Error> {
    run(&["list", "short", "modules"]).map(|text| pactl::parse_modules(&text))
}

pub fn detect() -> State {
    match modules() {
        Ok(modules) => {
            let plan = pactl::plan(&modules);
            if plan.load_sink || plan.load_source {
                State::Missing
            } else {
                State::Ready { target: Target::DeviceNamed(SINK.into()), name: NAME.into() }
            }
        }
        Err(Error::Unsupported(reason)) => State::Unsupported(reason),
        Err(Error::Failed(detail)) => State::Unsupported(Reason::NoSoundServer(detail)),
        Err(error) => State::Unsupported(Reason::NoSoundServer(error.to_string())),
    }
}

fn defaults() -> (Option<String>, Option<String>) {
    let info = run(&["info"]).unwrap_or_default();
    let field = |key| pactl::info_field(&info, key).map(str::to_owned);
    (field("Default Sink"), field("Default Source"))
}

fn restore_defaults(previous: &(Option<String>, Option<String>)) {
    let (sink, source) = defaults();
    let kinds = [
        ("sinks", "set-default-sink", sink, &previous.0),
        ("sources", "set-default-source", source, &previous.1),
    ];
    for (list, command, current, previous) in kinds {
        let list = run(&["list", "short", list]).unwrap_or_default();
        if let Some(name) = pactl::restore_default(current.as_deref(), previous.as_deref(), &list) {
            let _ = run(&[command, &name]);
        }
    }
}

pub fn install(_prompt: &str) -> Result<(), Error> {
    let previous = defaults();
    let plan = pactl::plan(&modules()?);
    for id in &plan.unload {
        run(&["unload-module", &id.to_string()])?;
    }
    if plan.load_sink {
        let mut args = vec!["load-module".to_owned()];
        args.extend(pactl::sink_args());
        let plain = args.clone();
        args.push(pactl::SHORT_BLOCKS.into());
        // An old server refuses a module with an argument that it does not know.
        run(&args).or_else(|_| run(&plain))?;
    }
    if plan.load_source {
        let mut args = vec!["load-module".to_owned()];
        args.extend(pactl::source_args());
        run(&args)?;
    }
    restore_defaults(&previous);
    // WirePlumber and module-switch-on-connect switch devices a little after loading.
    std::thread::sleep(Duration::from_millis(300));
    restore_defaults(&previous);
    Ok(())
}

pub fn uninstall(_prompt: &str) -> Result<(), Error> {
    for id in pactl::ours(&modules()?) {
        run(&["unload-module", &id.to_string()])?;
    }
    Ok(())
}

/// The modules are one for the whole session, and there can be several copies of the program: a
/// usual and a portable one do not know of each other. Each holds a shared lock on one file,
/// and the last one left unloads the modules. The kernel releases a crashed one.
pub struct Share(Option<File>);

impl Share {
    pub fn new() -> Share {
        Share(session_dir().and_then(|dir| join(&dir.join("devices.lock"))).ok())
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if self.0.as_ref().is_none_or(is_last) {
            let _ = uninstall("");
        }
    }
}

/// The folder of the session, not of the data: copies of the program have different data.
fn session_dir() -> io::Result<PathBuf> {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        Some(dir) => {
            let dir = dir.join("hitpad");
            crate::instance::create_private_dir(&dir)?;
            Ok(dir)
        }
        None => shared_dir(),
    }
}

/// Waits if the last copy is just unloading the modules.
fn join(path: &Path) -> io::Result<File> {
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    lock.lock_shared()?;
    Ok(lock)
}

fn is_last(lock: &File) -> bool {
    lock.unlock().is_ok() && lock.try_lock().is_ok()
}

pub fn listeners() -> Option<Listeners> {
    let readers = Server::connect().and_then(|mut server| server.readers()).ok()?;
    Some(Listeners::collect(readers.unwrap_or_default().into_iter()))
}

/// The sound server reports everybody who comes and leaves. While it is restarted, and until our
/// devices are there again, nobody can tell who listens. The engine then opens the devices and
/// notices the loss, and that brings them back.
pub fn watch(mut tell: impl FnMut(Option<bool>)) {
    let mut pause = RECONNECT;
    loop {
        let mut until_lost = || -> io::Result<()> {
            let mut server = Server::connect()?;
            server.subscribe()?;
            loop {
                tell(server.readers()?.map(|all| !all.is_empty()));
                pause = RECONNECT;
                server.wait()?;
            }
        };
        let _ = until_lost();
        tell(None);
        std::thread::sleep(pause);
        pause = (pause * 2).min(RECONNECT_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_copy_removes_the_devices() {
        let path = std::env::temp_dir().join(format!("hitpad-devices-{}.lock", std::process::id()));
        let (first, second) = (join(&path).unwrap(), join(&path).unwrap());
        assert!(!is_last(&first));
        drop(first);
        assert!(is_last(&second));
        std::fs::remove_file(path).unwrap();
    }

    /// Live: needs PulseAudio or pipewire-pulse, better a separate one.
    #[test]
    #[ignore = "changes the devices of the sound server"]
    fn two_copies_share_the_devices() {
        let ready = || matches!(detect(), State::Ready { .. });
        let first = Share::new();
        install("").unwrap();
        let second = Share::new();
        install("").unwrap();
        drop(first);
        assert!(ready());
        drop(second);
        assert_eq!(detect(), State::Missing);
    }
}

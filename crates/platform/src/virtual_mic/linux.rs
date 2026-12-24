//! Linux: null-sink и remap-source через `pactl`. Работает на PulseAudio и pipewire-pulse.

use super::pactl::{self, SINK};
use super::{Error, State, Target};
use std::io;
use std::process::Command;
use std::time::Duration;

const NAME: &str = "Kvak Microphone";

fn run<S: AsRef<str>>(args: &[S]) -> Result<String, Error> {
    let output = Command::new("pactl")
        .args(args.iter().map(AsRef::as_ref))
        // Подписи в `pactl info` переводятся.
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::Unsupported("Не найден pactl. Установите пакет pulseaudio-utils.".into())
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
        Err(Error::Unsupported(advice)) => State::Unsupported(advice),
        Err(error) => State::Unsupported(format!("Звуковой сервер PulseAudio не отвечает: {error}")),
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

pub fn install() -> Result<(), Error> {
    let previous = defaults();
    let plan = pactl::plan(&modules()?);
    for id in &plan.unload {
        run(&["unload-module", &id.to_string()])?;
    }
    if plan.load_sink {
        let mut args = vec!["load-module".to_owned()];
        args.extend(pactl::sink_args());
        run(&args)?;
    }
    if plan.load_source {
        let mut args = vec!["load-module".to_owned()];
        args.extend(pactl::source_args());
        run(&args)?;
    }
    restore_defaults(&previous);
    // WirePlumber и module-switch-on-connect переключают устройства чуть позже загрузки.
    std::thread::sleep(Duration::from_millis(300));
    restore_defaults(&previous);
    Ok(())
}

pub fn uninstall() -> Result<(), Error> {
    for id in pactl::ours(&modules()?) {
        run(&["unload-module", &id.to_string()])?;
    }
    Ok(())
}

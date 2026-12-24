// SPDX-License-Identifier: Apache-2.0
//! The effect in the microphone of Windows, without the window of hitpad.
//!
//!     microphone list
//!     microphone install <part of a name>...   changes the system, asks for an administrator
//!     microphone remove                        takes everything back
//!
//! Without a name `install` takes the default microphone. scripts/check-apo.ps1 uses this.

#[cfg(not(windows))]
fn main() {
    eprintln!("this tool runs on Windows");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    use hitpad_platform::virtual_mic::{self, effect};

    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    effect::run_elevated(&args);
    let args: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => effect::microphones().map_err(effect::Failure::System).map(|mics| {
            for mic in mics {
                let default = if mic.is_default { ", default" } else { "" };
                let lost = if mic.cleaner_lost { ", no noise suppression of Windows in calls" } else { "" };
                let partly = if mic.partly { ", not for every program" } else { "" };
                println!("{} {}: {:?}{default}{lost}{partly}", mic.id, mic.name, mic.standing);
            }
            println!("{:?}, {:?}", virtual_mic::detect(None), virtual_mic::note(None));
            println!("{:?}", virtual_mic::listeners());
        }),
        ["install", ref names @ ..] => {
            effect::microphones().map_err(effect::Failure::System).and_then(|mics| {
                let chosen = mics.into_iter().filter(|mic| match names {
                    [] => mic.is_default,
                    names => names.iter().any(|name| mic.name.contains(name)),
                });
                effect::install(&chosen.map(|mic| mic.id).collect::<Vec<_>>())
            })
        }
        ["remove"] => effect::remove(&[]),
        _ => {
            eprintln!("microphone list | install <name>... | remove");
            std::process::exit(2);
        }
    };
    if let Err(failure) = result {
        eprintln!("{failure}");
        std::process::exit(1);
    }
}

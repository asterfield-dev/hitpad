// SPDX-License-Identifier: Apache-2.0
//! hitpad: a soundboard. Only the start is here; all the rest is in the modules.
//!
//! The whole interface and state live on the main thread. Other threads (import,
//! keys, commands from the terminal) send jobs through [`post`].
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod dots;
mod editor;
mod import;
#[cfg(any(target_os = "macos", windows))]
mod install;
mod keys;
mod lang;
mod live;
mod look;
#[cfg(target_os = "macos")]
mod mac;
mod mic;
mod mini;
mod news;
mod pads;
mod prefs;
mod rings;
mod search;
mod setup;
mod shell;
mod toasts;
mod update;
mod wave;
mod window;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use hitpad_platform::instance::{self, Acquired, Cli, Command};
use hitpad_platform::system;
use hitpad_platform::update::{Ready, Start};

use app::App;
use cli::client;

mod ui {
    slint::include_modules!();
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs a job on the app. If it is busy (Slint called us from
/// inside a call of our own), puts it off until the next turn of the loop.
pub fn with(f: impl FnOnce(&mut App) + 'static) {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut app) => {
            if let Some(app) = app.as_mut() {
                f(app);
            }
        }
        Err(_) => slint::Timer::single_shot(Duration::ZERO, move || with(f)),
    });
}

/// At once and with no putting off: for events that must be answered on the spot.
pub fn with_now(f: impl FnOnce(&mut App)) {
    APP.with(|cell| {
        if let Ok(mut app) = cell.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            f(app);
        }
    });
}

/// The same from any thread.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

fn main() -> ExitCode {
    system::attach_console();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    {
        hitpad_platform::virtual_mic::effect::run_elevated(&args);
        if let Some(source) = hitpad_platform::install::Source::find(&args) {
            // The installer has pages of its own for when the window does not open.
            return install::run(source).map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS);
        }
    }
    let bare_paths = args.first().is_some_and(|first| first != "open");
    let line = match instance::parse_args(args) {
        Ok(line) => line,
        Err(error) => return client::complain(error),
    };
    // A command asks the hitpad that runs. This process becomes that hitpad when it was started by
    // the system, an icon or a double click on a file.
    let (hidden, files) = match &line.cli {
        Cli::Run { hidden: true } => (true, Vec::new()),
        Cli::Run { hidden: false } if !client::typed() => (false, Vec::new()),
        Cli::Send(Command::Open(files)) if bare_paths && !client::typed() => (false, files.clone()),
        _ => return client::run(line),
    };
    // From the disk image hitpad offers to install itself, with whatever it was started for.
    #[cfg(target_os = "macos")]
    if !hidden && let Some(source) = hitpad_platform::install::Source::find() {
        return match install::run(source) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => cannot_start(&e.to_string(), hidden),
        };
    }
    let primary = match instance::acquire() {
        Ok(Acquired::Primary(primary)) => primary,
        Ok(Acquired::Running) if hidden => return ExitCode::SUCCESS,
        Ok(Acquired::Running) => return client::run(line),
        Err(e) => return cannot_start(&e.to_string(), hidden),
    };
    let files = files.into_iter().map(|path| std::path::absolute(&path).unwrap_or(path)).collect();
    match run(primary, hidden, files) {
        Ok(update) => {
            if let Some((ready, start)) = update {
                ready.install(start);
            }
            ExitCode::SUCCESS
        }
        Err(e) => cannot_start(&e.to_string(), hidden),
    }
}

/// Who clicked an icon sees no terminal, and there is no window of ours to say it in, nor the
/// translations that live in it.
fn cannot_start(why: &str, hidden: bool) -> ExitCode {
    eprintln!("hitpad: {why}");
    if !hidden && !client::typed() {
        system::alert("hitpad did not start", why);
    }
    ExitCode::FAILURE
}

/// Until hitpad closes. What it returns is left to do after that.
fn run(
    primary: instance::Primary,
    hidden: bool,
    files: Vec<PathBuf>,
) -> Result<Option<(Ready, Start)>, Box<dyn std::error::Error>> {
    shell::select_backend()?;
    let app = App::new()?;
    // After App::new: a copy that the library turned away does not remove the devices of another.
    let _devices = hitpad_platform::virtual_mic::guard();
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    #[cfg(target_os = "macos")]
    mac::listen(mac::Requests {
        reopen: || with(|a| a.show_window()),
        open: |files| {
            with(|a| {
                a.show_window();
                a.import(files);
            });
        },
        quit: || with(|a| a.leave()),
    });
    let server = Rc::new(RefCell::new(None));
    let slot = server.clone();
    // Keys and the window are created inside the event loop: on macOS and Windows
    // no earlier. Commands are heard after that: they need a hitpad that is ready.
    slint::Timer::single_shot(Duration::ZERO, move || {
        #[cfg(target_os = "macos")]
        let files = [files, mac::early_files()].concat();
        #[cfg(target_os = "macos")]
        mac::take_over_quit();
        with(move |a| {
            a.launched(hidden);
            a.import(files);
        });
        let served = primary.serve(cli::serve::answer);
        if served.is_err() {
            let _ = slint::quit_event_loop();
        }
        *slot.borrow_mut() = Some(served);
    });
    let result = slint::run_event_loop_until_quit();
    // The engine goes first: voices fade out and devices close in order.
    let update = APP.with(|cell| cell.borrow_mut().take()).and_then(|mut app| app.update.then.take());
    // Who waits for the end of `hitpad quit` sees the connection close.
    let _server = server.take().transpose()?;
    result?;
    Ok(update)
}

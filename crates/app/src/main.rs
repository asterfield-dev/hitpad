//! kvak: саундпад. Здесь только запуск; всё остальное разложено по модулям.
//!
//! Весь интерфейс и состояние живут в главном потоке. Другие потоки (импорт,
//! клавиши, команды из консоли) присылают поручения через [`post`].
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod dots;
mod editor;
mod import;
mod keys;
mod lang;
mod live;
mod look;
#[cfg(target_os = "macos")]
mod mac;
mod mic;
mod mini;
mod pads;
mod prefs;
mod search;
mod setup;
mod shell;
mod toasts;
mod wave;
mod window;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use kvak_platform::instance::{self, Acquired, Cli, Command};
use kvak_platform::system;

use app::App;
use cli::client;

mod ui {
    slint::include_modules!();
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Выполняет поручение над приложением. Если оно занято (Slint позвал нас
/// изнутри нашего же вызова), откладывает до следующего оборота цикла.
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

/// Сразу и без откладывания: для событий, на которые надо ответить на месте.
pub fn with_now(f: impl FnOnce(&mut App)) {
    APP.with(|cell| {
        if let Ok(mut app) = cell.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            f(app);
        }
    });
}

/// То же из любого потока.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

fn main() -> ExitCode {
    system::attach_console();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    kvak_platform::virtual_mic::effect::run_elevated(&args);
    let bare_paths = args.first().is_some_and(|first| first != "open");
    let line = match instance::parse_args(args) {
        Ok(line) => line,
        Err(error) => return client::complain(error),
    };
    // A command asks the kvak that runs. This process becomes that kvak when it was started by
    // the system, an icon or a double click on a file.
    let (hidden, files) = match &line.cli {
        Cli::Run { hidden: true } => (true, Vec::new()),
        Cli::Run { hidden: false } if !client::typed() => (false, Vec::new()),
        Cli::Send(Command::Open(files)) if bare_paths && !client::typed() => (false, files.clone()),
        _ => return client::run(line),
    };
    let primary = match instance::acquire() {
        Ok(Acquired::Primary(primary)) => primary,
        Ok(Acquired::Running) if hidden => return ExitCode::SUCCESS,
        Ok(Acquired::Running) => return client::run(line),
        Err(e) => {
            eprintln!("kvak: {e}");
            return ExitCode::FAILURE;
        }
    };
    let files = files.into_iter().map(|path| std::path::absolute(&path).unwrap_or(path)).collect();
    match run(primary, hidden, files) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kvak: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    primary: instance::Primary,
    hidden: bool,
    files: Vec<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(shell::attributes)
        .select()?;
    let app = App::new()?;
    // После App::new: копия, которой отказала библиотека, чужих устройств не снимет.
    let _devices = kvak_platform::virtual_mic::guard();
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
    });
    let server = Rc::new(RefCell::new(None));
    let slot = server.clone();
    // Клавиши и окно создаются уже внутри цикла событий: на macOS и Windows
    // раньше нельзя. Commands are heard after that: they need a kvak that is ready.
    slint::Timer::single_shot(Duration::ZERO, move || {
        #[cfg(target_os = "macos")]
        let files = [files, mac::early_files()].concat();
        with(move |a| {
            a.launched(hidden, !files.is_empty());
            a.import(files);
        });
        let served = primary.serve(cli::serve::answer);
        if served.is_err() {
            let _ = slint::quit_event_loop();
        }
        *slot.borrow_mut() = Some(served);
    });
    let result = slint::run_event_loop_until_quit();
    // Сначала движок: голоса затихают и устройства закрываются по порядку.
    APP.with(|cell| cell.borrow_mut().take());
    // Who waits for the end of `kvak quit` sees the connection close.
    let _server = server.take().transpose()?;
    Ok(result?)
}

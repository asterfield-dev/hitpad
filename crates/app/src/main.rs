//! kvak: саундпад. Здесь только запуск; всё остальное разложено по модулям.
//!
//! Весь интерфейс и состояние живут в главном потоке. Другие потоки (импорт,
//! клавиши, команды из консоли) присылают поручения через [`post`].
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod editor;
mod import;
mod keys;
mod live;
#[cfg(target_os = "macos")]
mod mac;
mod mic;
mod pads;
mod prefs;
mod search;
mod toasts;
mod wave;
mod window;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use kvak_platform::instance::{self, Acquired, Cli, Command};
use kvak_platform::system;

use app::App;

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
    let mut files = Vec::new();
    let hidden = match instance::parse_args(std::env::args().skip(1)) {
        Ok(Cli::Run { hidden }) => hidden,
        Ok(Cli::Send(Command::Add(paths))) => {
            files = paths.iter().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.into())).collect();
            false
        }
        Ok(Cli::Send(command)) => return cli::send(&command),
        Ok(Cli::Help) => {
            println!("{}", instance::help(system::language()));
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Version) => {
            println!("kvak {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let primary = match instance::acquire() {
        Ok(Acquired::Primary(primary)) => primary,
        Ok(Acquired::Running) => {
            let paths =
                |files: Vec<PathBuf>| files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
            return match (hidden, files.is_empty()) {
                (true, _) => ExitCode::SUCCESS,
                (false, true) => cli::send(&Command::Show),
                (false, false) => cli::send(&Command::Add(paths(files))),
            };
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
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
    slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select()?;
    let _devices = kvak_platform::virtual_mic::guard();
    let app = App::new()?;
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    let _server = primary.serve(cli::answer)?;
    // Клавиши и окно создаются уже внутри цикла событий: на macOS и Windows
    // раньше нельзя.
    slint::Timer::single_shot(Duration::ZERO, move || {
        with(move |a| {
            a.launched(hidden);
            a.import(files);
        });
    });
    let result = slint::run_event_loop_until_quit();
    // Сначала движок: голоса затихают и устройства закрываются по порядку.
    APP.with(|cell| cell.borrow_mut().take());
    Ok(result?)
}

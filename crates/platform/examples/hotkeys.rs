//! Живая проверка клавиш: регистрация и снятие на настоящей системе.
//!
//! `cargo run -p kvak-platform --example hotkeys -- [сочетание] [секунды]`
//! С секундами держит регистрацию и печатает нажатия.

use kvak_platform::hotkeys::{Action, Manager};

#[cfg(target_os = "macos")]
mod run_loop {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn RunApplicationEventLoop();
    }

    /// Крутит цикл приложения в главном потоке, потом завершает процесс.
    pub fn hold(seconds: u64) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            println!("время вышло");
            std::process::exit(0);
        });
        // SAFETY: вызывается из главного потока.
        unsafe { RunApplicationEventLoop() }
    }
}

#[cfg(not(target_os = "macos"))]
mod run_loop {
    /// На Windows без цикла сообщений нажатия не придут: проверяется только регистрация.
    pub fn hold(seconds: u64) {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let text = args.next().unwrap_or_else(|| "Ctrl+Alt+Shift+F18".into());
    let seconds: Option<u64> = args.next().and_then(|s| s.parse().ok());
    let combo = match text.parse() {
        Ok(combo) => combo,
        Err(error) => return println!("{text}: {error}"),
    };

    let mut manager = match Manager::new(|action, down| println!("{action:?} down={down}")) {
        Ok(manager) => manager,
        Err(error) => return println!("менеджер: {error}"),
    };
    let errors = manager.set(vec![(Action::StopAll, combo)]);
    println!("{} зарегистрировано: {} {errors:?}", combo.display(), errors.is_empty());
    if let Some(seconds) = seconds {
        run_loop::hold(seconds);
    } else {
        manager.suspend();
        println!("снято");
        let errors = manager.resume();
        println!("снова зарегистрировано: {} {errors:?}", errors.is_empty());
    }
}

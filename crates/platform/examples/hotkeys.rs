// SPDX-License-Identifier: Apache-2.0
//! A live check of keys: registering and removing on a real system.
//!
//! `cargo run -p hitpad-platform --example hotkeys -- [combo] [seconds]`
//! With seconds it keeps the registration and prints the presses.

use hitpad_platform::hotkeys::{Action, Manager};

#[cfg(target_os = "macos")]
mod run_loop {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn RunApplicationEventLoop();
    }

    /// Runs the application loop on the main thread, then ends the process.
    pub fn hold(seconds: u64) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            println!("time is up");
            std::process::exit(0);
        });
        // SAFETY: called from the main thread.
        unsafe { RunApplicationEventLoop() }
    }
}

#[cfg(not(target_os = "macos"))]
mod run_loop {
    /// Without a message loop presses do not arrive on Windows: only registration is checked.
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
        Err(error) => return println!("manager: {error}"),
    };
    let errors = manager.set(vec![(Action::StopAll, combo)]);
    println!("{} registered: {} {errors:?}", combo.display(), errors.is_empty());
    if let Some(seconds) = seconds {
        run_loop::hold(seconds);
    } else {
        manager.suspend();
        println!("removed");
        let errors = manager.resume();
        println!("registered again: {} {errors:?}", errors.is_empty());
    }
}

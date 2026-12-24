//! `kvak.com`: kvak for the console of Windows.
//!
//! `kvak.exe` has windows and therefore no console: a terminal does not wait for it and gets
//! neither its exit code nor its output. This one only asks the kvak that runs, or starts
//! `kvak.exe` in the tray. A terminal takes a `.com` before an `.exe`, so `kvak` finds it. On
//! macOS and Linux kvak needs no such help.

// Both programs are made of the same files, and this one uses less of them.
#![allow(dead_code)]

#[path = "cli/client.rs"]
mod client;
#[path = "cli/fields.rs"]
mod fields;
#[path = "cli/skill.rs"]
mod skill;
#[path = "cli/text.rs"]
mod text;

use std::process::{Command, ExitCode};

use kvak_platform::instance::{self, Cli};

fn main() -> ExitCode {
    let line = match instance::parse_args(std::env::args_os().skip(1)) {
        Ok(line) => line,
        Err(error) => return client::complain(error),
    };
    if line.cli != (Cli::Run { hidden: true }) {
        return client::run(line);
    }
    // The program itself, which this one is not.
    let started = std::env::current_exe()
        .and_then(|console| Command::new(console.with_file_name("kvak.exe")).arg("--hidden").spawn());
    match started {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kvak: cannot start kvak.exe: {error}");
            ExitCode::FAILURE
        }
    }
}

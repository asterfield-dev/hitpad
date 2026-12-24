// SPDX-License-Identifier: Apache-2.0
//! `hitpad.com`: hitpad for the console of Windows.
//!
//! `hitpad.exe` has windows and therefore no console: a terminal does not wait for it and gets
//! neither its exit code nor its output. This one only asks the hitpad that runs, or starts
//! `hitpad.exe` in the tray. A terminal takes a `.com` before an `.exe`, so `hitpad` finds it. On
//! macOS and Linux hitpad needs no such help.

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

use hitpad_platform::instance::{self, Cli};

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
        .and_then(|console| Command::new(console.with_file_name("hitpad.exe")).arg("--hidden").spawn());
    match started {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hitpad: cannot start hitpad.exe: {error}");
            ExitCode::FAILURE
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! The side that asks: finds the running hitpad or starts it, and prints what it says. Nothing
//! here needs a window, so `hitpad.com`, the program for the console of Windows, is made of it.

use std::io::{IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use hitpad_platform::instance::{
    self, ArgsError, COMMON, Cli, Command, Failure, Line, Output, Spec, call_in, exit_code, start_in,
};
use hitpad_platform::paths;
use serde_json::{Map, Value, json};

use super::{fields, skill, text};

/// How long a hitpad that was started may take to answer.
const START: Duration = Duration::from_secs(5);

/// What agents put into the environment of the programs they run.
const AGENTS: &[(&str, Option<&str>)] = &[
    ("CLAUDECODE", None),
    ("CODEX_THREAD_ID", None),
    ("CODEX_SANDBOX", None),
    ("GEMINI_CLI", None),
    ("CURSOR_AGENT", None),
    ("CURSOR_EXTENSION_HOST_ROLE", Some("agent-exec")),
    ("AI_AGENT", None),
];

fn agent() -> bool {
    let set = |(name, value): &(&str, Option<&str>)| {
        std::env::var(name).is_ok_and(|given| value.map_or(!given.is_empty(), |value| given == value))
    };
    AGENTS.iter().any(set)
}

/// Whether somebody at a terminal or an agent typed the command. Otherwise it came from an icon.
pub fn typed() -> bool {
    agent()
        || std::io::stdin().is_terminal()
        || std::io::stdout().is_terminal()
        || std::io::stderr().is_terminal()
}

/// `--json` and `--text`, then `HITPAD_OUTPUT`.
fn asked(flag: Option<Output>) -> Option<Output> {
    flag.or_else(|| match std::env::var("HITPAD_OUTPUT").ok()?.trim() {
        "json" => Some(Output::Json),
        "text" => Some(Output::Text),
        _ => None,
    })
}

fn output(flag: Option<Output>) -> Output {
    let person = std::io::stdout().is_terminal() && !agent();
    asked(flag).unwrap_or(if person { Output::Text } else { Output::Json })
}

/// Does what was typed and says how it went.
pub fn run(line: Line) -> ExitCode {
    // Help is read as it is, by agents too. JSON only for who asks for it.
    let plain = |text: String, data: Value| match asked(line.output) {
        Some(Output::Json) => finish("", Output::Json, &instance::line(&Ok(data)), false),
        _ => {
            say(&text);
            ExitCode::SUCCESS
        }
    };
    match &line.cli {
        Cli::Version => {
            let version = env!("CARGO_PKG_VERSION");
            plain(format!("hitpad {version}"), json!({ "version": version }))
        }
        Cli::Help(None) => plain(text::help(), help_data(instance::COMMANDS)),
        Cli::Help(Some(spec)) => plain(text::help_of(spec), help_data(std::slice::from_ref(*spec))),
        Cli::Skill(instance::Skill::Show) => {
            let text = skill::text();
            plain(text.trim_end().to_owned(), json!({ "skill": text }))
        }
        Cli::Skill(what) => finish("skill", output(line.output), &instance::line(&skill::run(what)), false),
        Cli::Run { .. } => show(),
        Cli::Send(command) => {
            let out = output(line.output);
            let person = out == Output::Text;
            send(command, &line.args, out, person)
        }
    }
}

/// `hitpad` alone.
pub fn show() -> ExitCode {
    let args = ["show".into()];
    let out = output(None);
    send(&Command::Show, &args, out, out == Output::Text)
}

/// The command line makes no sense.
pub fn complain(error: ArgsError) -> ExitCode {
    let failure = Failure::usage(error.message).hint(error.hint);
    finish("", output(error.output), &instance::line(&Err(failure)), false)
}

/// `person`: they get the best fit of a name.
fn send(command: &Command, args: &[std::ffi::OsString], out: Output, person: bool) -> ExitCode {
    let dir = paths::runtime_dir();
    let mut started = false;
    let answer = talk(&dir, command, args, person, &mut started, &mut |event| match (command, out) {
        (Command::Watch { .. }, _) | (Command::Play { .. }, Output::Json) => say(event),
        (Command::Add { .. }, Output::Text) => text::progress(event),
        _ => true,
    });
    if let (Command::Add { .. }, Output::Text) = (command, out) {
        text::progress_ends();
    }
    match answer {
        Ok(line) => finish(args[0].to_str().unwrap_or_default(), out, &line, started),
        Err(failure) => finish("", out, &instance::line(&Err(failure)), started),
    }
}

/// Sends the command and returns the last line. The lines before go to `event`, `false` from it
/// ends all: nobody reads them any more.
fn talk(
    dir: &Path,
    command: &Command,
    args: &[std::ffi::OsString],
    person: bool,
    started: &mut bool,
    event: &mut dyn FnMut(&str) -> bool,
) -> Result<String, Failure> {
    let starts = !matches!(command, Command::Status | Command::Stop(_) | Command::Quit);
    let patience = patience(command);
    let mut heard = false;
    loop {
        let result = call_in(dir, args, person).and_then(|mut call| Ok((call.next(patience)?, call)));
        let (mut line, mut call) = match result {
            Ok(call) => call,
            // The one that closed without a word was on its way out.
            Err(instance::Error::NotRunning | instance::Error::Closed) if starts && !*started => {
                start_in(dir, START).map_err(|why| Failure::new("not_running", why))?;
                *started = true;
                continue;
            }
            Err(error) => return Err(explain(error, command)),
        };
        while line.starts_with("{\"event\":") {
            // The first line tells about the start: there may be no last one.
            let first = if *started && !heard { mark_started(&line) } else { None };
            heard = true;
            if !event(first.as_deref().unwrap_or(&line)) {
                return Ok(instance::line(&Ok(Value::Null)));
            }
            line = call.next(patience).map_err(|error| match error {
                instance::Error::Closed => Failure::new("not_running", "hitpad has closed"),
                error => explain(error, command),
            })?;
        }
        // Whoever closed hitpad may want to replace its files right away.
        if *command == Command::Quit && line.starts_with("{\"ok\":true") && !call.until_closed(START) {
            return Err(Failure::new("busy", "hitpad is closing, but takes long").hint("hitpad status"));
        }
        return Ok(line);
    }
}

/// How long to wait for a line.
fn patience(command: &Command) -> Option<Duration> {
    let seconds = match command {
        Command::Watch { .. } | Command::Play { wait: true, .. } => return None,
        // The whole program on a slow line.
        Command::Update { .. } => 30 * 60,
        Command::Add { .. } | Command::Set { .. } | Command::Shot(_) => 60,
        Command::Play { .. } | Command::Settings(_) | Command::Devices | Command::Doctor => 15,
        _ => 5,
    };
    Some(Duration::from_secs(seconds))
}

fn explain(error: instance::Error, command: &Command) -> Failure {
    let message = error.to_string();
    match error {
        instance::Error::NotRunning if *command == Command::Status => {
            Failure::new("not_running", message).hint("hitpad doctor")
        }
        instance::Error::NotRunning => Failure::new("not_running", message),
        instance::Error::Timeout | instance::Error::Closed => {
            Failure::new("busy", message).hint("hitpad status")
        }
        instance::Error::TooLong => Failure::usage(message),
        instance::Error::BadReply | instance::Error::Io(_) => Failure::new("failed", message),
    }
}

fn mark_started(line: &str) -> Option<String> {
    let end = line.rfind('}')?;
    Some(format!("{},\"started\":true}}", &line[..end]))
}

/// Prints the last line. `name`: the command, its answer has its own form in text.
fn finish(name: &str, out: Output, line: &str, started: bool) -> ExitCode {
    let Ok(answer) = serde_json::from_str::<Value>(line) else {
        eprintln!("hitpad: unexpected answer: {line}");
        return ExitCode::FAILURE;
    };
    let error = answer.get("error");
    let code = error.and_then(|e| e["code"].as_str()).map_or(0, exit_code);
    match out {
        Output::Json => {
            let marked = started.then(|| line.replacen(',', ",\"started\":true,", 1));
            say(marked.as_deref().unwrap_or(line));
        }
        Output::Text => {
            if started {
                eprintln!("Started hitpad in the tray.");
            }
            match error {
                Some(error) => eprintln!("{}", text::clean(&text::failure(error))),
                None => {
                    let (text, warnings) = text::answer(name, &answer["data"]);
                    if !text.is_empty() {
                        say(&text::clean(&text));
                    }
                    for warning in warnings {
                        eprintln!("{}", text::clean(&format!("Note: {warning}")));
                    }
                }
            }
        }
    }
    ExitCode::from(code)
}

/// `false`: nobody reads any more, as after `hitpad watch | head -1`.
fn say(line: &str) -> bool {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{line}").and_then(|()| stdout.flush()).is_ok()
}

fn help_data(specs: &[Spec]) -> Value {
    let flags = |flags: &[instance::Flag]| -> Value {
        flags.iter().map(|f| json!({ "name": f.name, "value": f.value, "about": f.about })).collect()
    };
    let command = |spec: &Spec| {
        let mut data = json!({
            "name": spec.name, "args": spec.args, "about": spec.about,
            "flags": flags(spec.flags), "example": spec.example,
        });
        if let Some(table) = text::table_of(spec) {
            data["fields"] = table.iter().map(field).collect();
        }
        data
    };
    let commands: Value = specs.iter().map(command).collect();
    json!({ "commands": commands, "flags": flags(COMMON) })
}

fn field(field: &fields::Field) -> Value {
    let mut data = Map::new();
    data.insert("name".into(), field.name.into());
    data.insert("values".into(), field.values(&fields::Around::default()).into());
    data.insert("about".into(), field.about.into());
    data.into()
}

/// For the modules around: a file or a folder that could not be written.
pub fn not_saved(path: &Path, error: &std::io::Error) -> Failure {
    Failure::new("not_saved", format!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_is_told_once() {
        let line = instance::line(&Ok(json!({ "id": 1 })));
        let marked = line.replacen(',', ",\"started\":true,", 1);
        let value: Value = serde_json::from_str(&marked).unwrap();
        assert_eq!(value, json!({ "ok": true, "started": true, "data": { "id": 1 } }));
        let event = mark_started(r#"{"event":"stopped","id":7}"#).unwrap();
        assert_eq!(event, r#"{"event":"stopped","id":7,"started":true}"#);
    }

    #[test]
    fn commands_that_do_not_wait_for_ever() {
        assert_eq!(patience(&Command::Watch { levels: false }), None);
        assert_eq!(patience(&Command::Status), Some(Duration::from_secs(5)));
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Starting hitpad in the tray from a command, as a process of its own: it outlives the
//! terminal or the agent that asked, and holds nothing of theirs open.

use super::{call_in, create_private_dir, is_running_in};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// What the starting program complains about before it has a window.
const LOG: &str = "start.log";

/// The program with the window. `hitpad.com`, the one for the console of Windows, lies next to it.
fn program() -> io::Result<PathBuf> {
    let exe = crate::autostart::executable()?;
    let console = exe.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("com"))
        || exe.file_stem().is_some_and(|stem| stem == "hitpad-console");
    Ok(if console { exe.with_file_name(format!("hitpad{}", std::env::consts::EXE_SUFFIX)) } else { exe })
}

/// Starts hitpad hidden and waits until it takes commands. `Err` says in words why it does not.
pub fn start_in(dir: &Path, patience: Duration) -> Result<(), String> {
    let deadline = Instant::now() + patience;
    let log = dir.join(LOG);
    let started = program().and_then(|program| {
        create_private_dir(dir)?;
        spawn(command(&program, true, false), &program, File::create(&log)?)
    });
    let mut child = started.map_err(|error| format!("hitpad did not start: {error}"))?;
    let mut exit = None;
    while Instant::now() < deadline {
        // Any answer will do, a refusal too.
        let left = deadline.saturating_duration_since(Instant::now());
        if call_in(dir, &["version".into()], false).and_then(|mut call| call.next(Some(left))).is_ok() {
            let _ = std::fs::remove_file(&log);
            return Ok(());
        }
        exit = exit.or_else(|| child.try_wait().ok().flatten());
        // `open` ends at once with success, and so does hitpad when another one has just started.
        if exit.is_some_and(|status| !status.success()) && !is_running_in(dir) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let words = std::fs::read(&log).unwrap_or_default();
    Err(match (last_line(&String::from_utf8_lossy(&words)), exit) {
        (Some(line), _) => format!("hitpad did not start: {line}"),
        (None, Some(status)) if !status.success() => format!("hitpad did not start: {status}"),
        _ => format!("hitpad does not answer {} s after its start", patience.as_secs()),
    })
}

fn last_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty() && !line.starts_with("note: "))?;
    Some(line.chars().filter(|c| !c.is_control()).take(300).collect())
}

/// Starts the program and does not wait for it. `hidden`: in the tray, else with its window.
pub(crate) fn launch(program: &Path, hidden: bool) -> io::Result<()> {
    spawn(command(program, hidden, true), program, Stdio::null()).map(drop)
}

fn spawn(mut command: Command, program: &Path, errors: impl Into<Stdio>) -> io::Result<Child> {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(errors);
    // A folder that somebody may want to delete or unmount is not ours to hold.
    command.current_dir(program.parent().unwrap_or(Path::new("/")));
    detach(&mut command)
}

/// `anew`: also while macOS takes the process that asks for hitpad itself.
fn command(program: &Path, hidden: bool, anew: bool) -> Command {
    // Through `open` macOS takes it for the app and not for a part of the terminal: the
    // permission for the microphone is then its own. But `open` does not hand over HITPAD_HOME.
    if cfg!(target_os = "macos")
        && let Some((app, _)) = program.to_string_lossy().rsplit_once(".app/Contents/MacOS/")
        && std::env::var_os("HITPAD_HOME").is_none()
    {
        let mut command = Command::new("/usr/bin/open");
        command.args(anew.then_some("-n"));
        command.args(hidden.then_some("-g"));
        command.args(["-a", &format!("{app}.app")]);
        if hidden {
            command.args(["--args", crate::autostart::HIDDEN]);
        }
        return command;
    }
    let mut command = Command::new(program);
    command.args(hidden.then_some(crate::autostart::HIDDEN));
    command
}

#[cfg(unix)]
fn detach(command: &mut Command) -> io::Result<Child> {
    use std::os::unix::process::CommandExt;

    const F_SETFD: i32 = 2;
    const FD_CLOEXEC: i32 = 1;
    unsafe extern "C" {
        safe fn setsid() -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let leave = || {
        // Closing the terminal must not take hitpad with it.
        setsid();
        // Whoever called us may wait for the end of a pipe that we would hold for days.
        for fd in 3..1024 {
            // SAFETY: only sets a flag, and on a number that is not open does nothing.
            unsafe { fcntl(fd, F_SETFD, FD_CLOEXEC) };
        }
        Ok(())
    };
    // SAFETY: between fork and exec only these two calls, both safe there.
    unsafe { command.pre_exec(leave) }.spawn()
}

#[cfg(windows)]
fn detach(command: &mut Command) -> io::Result<Child> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
    use windows::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    };

    // Whoever called us may wait for the end of a pipe that the child would hold for days.
    for handle in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: our own handles; a missing one gives an error and nothing else.
        unsafe {
            if let Ok(handle) = GetStdHandle(handle)
                && !handle.is_invalid()
            {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // An agent likes to kill the job of a command with all that is in it. Not every job
    // lets go.
    match command.creation_flags((flags | CREATE_BREAKAWAY_FROM_JOB).0).spawn() {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            command.creation_flags(flags.0).spawn()
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_the_last_line() {
        assert_eq!(last_line("one\n two\x1b[0m \n\nnote: run with\n").as_deref(), Some("two[0m"));
        assert_eq!(last_line("\n \n"), None);
    }
}

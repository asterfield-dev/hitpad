// SPDX-License-Identifier: Apache-2.0
//! The installer brings hitpad along, starts it with [`SWITCH`] and waits. hitpad shows the window and
//! calls the same installer again, this time without its pages: the files, the shortcuts and the
//! registry are its work.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::w;

use super::Error;

/// Stands in assets/windows/setup.nsi too, and after it the path of the installer.
const SWITCH: &str = "--setup";
/// What the installer ends with when hitpad runs and does not quit.
const RUNNING: i32 = 1;
/// In this time the installer is two thirds done, more or less.
const USUAL: Duration = Duration::from_millis(1500);

/// The installer that has started this program.
pub struct Source {
    setup: PathBuf,
}

impl Source {
    /// `None`: hitpad was started for something else.
    pub fn find(args: &[OsString]) -> Option<Self> {
        match args {
            [switch, setup] if switch == OsStr::new(SWITCH) => Some(Self { setup: setup.into() }),
            _ => None,
        }
    }

    /// Whether there is a hitpad to replace.
    pub fn is_update(&self) -> bool {
        installed().is_ok()
    }

    /// Runs the installer, `step` hears how much is done, 0..=1. A hitpad that runs is asked to
    /// quit first. Returns where the program is now.
    pub fn install(&self, step: &mut dyn FnMut(f32)) -> Result<PathBuf, Error> {
        let begun = Instant::now();
        let mut setup = Command::new(&self.setup).arg("/S").stdin(Stdio::null()).spawn()?;
        let status = loop {
            if let Some(status) = setup.try_wait()? {
                break status;
            }
            // It does not say how far it is, so the end comes closer and is never reached.
            step(1.0 - (-begun.elapsed().as_secs_f32() / USUAL.as_secs_f32()).exp());
            std::thread::sleep(Duration::from_millis(30));
        };
        step(1.0);
        match status.code() {
            Some(0) => Ok(installed()?),
            Some(RUNNING) => Err(Error::Running),
            _ => Err(io::Error::other(format!("setup: {status}")).into()),
        }
    }

    /// Starts the installed program.
    pub fn hand_over(&self, installed: &Path) -> io::Result<()> {
        Command::new(installed).stdin(Stdio::null()).spawn().map(drop)
    }
}

/// The installer writes there where it has put the program.
pub(crate) fn installed() -> io::Result<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: the size of the buffer in bytes is the true one.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\hitpad"),
            w!("InstallLocation"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()?;
    let folder = OsString::from_wide(&buffer[..(size as usize / 2).saturating_sub(1)]);
    let program = PathBuf::from(folder).join("hitpad.exe");
    if program.is_file() { Ok(program) } else { Err(io::ErrorKind::NotFound.into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_switch_with_an_installer() {
        let find = |args: &[&str]| Source::find(&Vec::from_iter(args.iter().map(OsString::from)));
        assert_eq!(find(&["--setup", r"C:\a b\setup.exe"]).unwrap().setup, Path::new(r"C:\a b\setup.exe"));
        for args in [&[][..], &["--setup"], &["--hidden"], &["open", "--setup", "x"], &["--setup", "x", "y"]]
        {
            assert!(find(args).is_none(), "{args:?}");
        }
    }

    #[test]
    fn an_installer_that_is_gone_is_an_error() {
        let source = Source { setup: r"C:\no\such\setup.exe".into() };
        assert!(matches!(source.install(&mut |_| {}), Err(Error::Io(_))));
    }
}

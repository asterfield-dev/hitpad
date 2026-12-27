// SPDX-License-Identifier: Apache-2.0
//! A newer hitpad: whether there is one, bringing it here and putting it in the place of this one.
//!
//! What was downloaded is believed only with the signature of hitpad on it. When to ask and when to
//! install is decided in the app: this waits for the network and must not run on the thread of the
//! window.

mod memory;
mod net;
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(all(unix, not(target_os = "macos")), path = "linux.rs")]
mod os;
mod signature;
mod version;

use std::io;
use std::path::{Path, PathBuf};

use crate::instance::{create_private_dir, launch};
use crate::{autostart, paths};

pub use memory::Memory;
pub use net::page;
pub use version::Version;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// In the words of curl.
    #[error("{0}")]
    Unreachable(String),
    #[error("curl is missing")]
    NoCurl,
    /// A portable copy, a package of the distribution, a build of one's own.
    #[error("this copy of hitpad cannot replace itself")]
    ByHand,
    #[error("the file is not signed by hitpad")]
    Unsigned,
    /// In the words of the system.
    #[error("the file does not open: {0}")]
    Damaged(String),
    #[error("cannot be installed: {0}")]
    Refused(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What of hitpad is there when the update is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The person has closed it.
    Nothing,
    Tray,
    Window,
}

/// The new program, downloaded, checked and unpacked. What is left to do takes a moment.
pub struct Ready {
    pub version: Version,
    /// The system will take it for the same program. If not, a person has to be there: macOS asks
    /// for the microphone again when somebody else has signed the new one.
    pub same_author: bool,
    prepared: os::Prepared,
}

/// Where the files of an update lie and what is remembered about them.
pub fn dir() -> PathBuf {
    paths::data_dir().join("update")
}

/// Whether this copy is one that the installer has put in its place.
pub fn can_replace_itself() -> bool {
    os::place().is_some()
}

/// Asks GitHub for the newest version. `None`: this one is. `betas`: a beta counts too. Without
/// them a beta waits for a stable version newer than itself and never goes back to an older one.
pub fn newer(betas: bool) -> Result<Option<Version>, Error> {
    let current = Version::current();
    Ok(net::newest(betas)?.filter(|newest| *newest > current))
}

/// Brings `version` here, unless it is here already. `gentle`: nobody waits for it, and somebody may
/// be in a call.
pub fn fetch(version: Version, gentle: bool) -> Result<Ready, Error> {
    let place = os::place().ok_or(Error::ByHand)?;
    let name = os::file_name(version);
    let home = dir().join(version.to_string());
    clean(&dir(), Some(version));
    create_private_dir(&home)?;
    let signature = signature::find(&net::signatures(version)?, &name).ok_or(Error::Unsigned)?;
    let file = home.join(&name);
    if !file.is_file() || !signature::is_ours(&file, &name, &signature)? {
        let part = home.join(format!("{name}.part"));
        let _ = std::fs::remove_file(&part);
        net::download(version, &name, &part, gentle)?;
        if !signature::is_ours(&part, &name, &signature)? {
            let _ = std::fs::remove_file(&part);
            return Err(Error::Unsigned);
        }
        std::fs::rename(&part, &file)?;
    }
    let (prepared, same_author) = os::prepare(place, &file, &home, version)?;
    Ok(Ready { version, same_author, prepared })
}

/// Removes what earlier updates have left.
pub fn clean(dir: &Path, except: Option<Version>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let version = entry.file_name().to_str().and_then(Version::parse);
        if version.is_some() && version != except {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Ready {
    /// Replaces this program and starts the new one, or the old one if that went wrong. The last
    /// thing a process does: the lock of the first instance has to be free by now. What
    /// happened the next hitpad finds in [`Memory`].
    pub fn install(self, start: Start) {
        let mut memory = Memory::load(&dir());
        memory.tried = Some(self.version);
        memory.why = None;
        memory.save();
        let old = autostart::executable();
        let result = self.prepared.install(start);
        if let Err(error) = &result {
            eprintln!("hitpad: no update to {}: {error}", self.version);
            memory.why = Some(error.to_string());
            memory.save();
        }
        let next = match result {
            // The installer of Windows starts it when it is done.
            Ok(None) => return,
            Ok(Some(new)) => Ok(new),
            Err(_) => old,
        };
        if start != Start::Nothing
            && let Err(error) = next.and_then(|program| launch(&program, start == Start::Tray))
        {
            eprintln!("hitpad: cannot start again: {error}");
        }
    }
}

/// Runs a tool of the system. `Err` has its last words.
#[cfg(unix)]
fn run(tool: &mut std::process::Command) -> Result<(), String> {
    use std::process::Stdio;
    let output =
        tool.stdin(Stdio::null()).stdout(Stdio::null()).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let words = String::from_utf8_lossy(&output.stderr);
    let last = words.lines().map(str::trim).rfind(|line| !line.is_empty());
    Err(last.map_or_else(|| output.status.to_string(), str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_of_versions_are_cleaned() {
        let dir = std::env::temp_dir().join(format!("hitpad-update-clean-{}", std::process::id()));
        for name in ["0.1.0", "0.2.0-rc.1", "0.3.0", "notes"] {
            std::fs::create_dir_all(dir.join(name).join("inside")).unwrap();
        }
        std::fs::write(dir.join("state.json"), "{}").unwrap();
        clean(&dir, Version::parse("0.3.0"));
        let mut left: Vec<_> =
            std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["0.3.0", "notes", "state.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_test_is_not_an_installed_program() {
        assert!(!can_replace_itself());
        let version = Version::parse("99.0.0").unwrap();
        assert!(matches!(fetch(version, false), Err(Error::ByHand)));
    }
}

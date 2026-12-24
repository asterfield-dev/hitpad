// SPDX-License-Identifier: Apache-2.0
//! The installer does it, the same one a person downloads: without its window, and it starts hitpad
//! again.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Error, Start, Version};
use crate::{autostart, install};

pub struct Prepared {
    setup: PathBuf,
}

pub fn file_name(version: Version) -> String {
    format!("hitpad-{version}-windows-x64-setup.exe")
}

/// The program, if this is the one that the installer knows of.
pub fn place() -> Option<PathBuf> {
    let (exe, installed) = (autostart::executable().ok()?, install::installed().ok()?);
    // Letter case and short names give one file different paths.
    (exe.canonicalize().ok()? == installed.canonicalize().ok()?).then_some(installed)
}

pub fn prepare(_: PathBuf, file: &Path, _: &Path, _: Version) -> Result<(Prepared, bool), Error> {
    Ok((Prepared { setup: file.to_owned() }, true))
}

impl Prepared {
    pub fn install(self, start: Start) -> Result<Option<PathBuf>, Error> {
        // The words stand in assets/windows/setup.nsi too.
        let start = match start {
            Start::Nothing => "/START=nothing",
            Start::Tray => "/START=tray",
            Start::Window => "/START=window",
        };
        let mut setup = Command::new(&self.setup);
        setup.args(["/S", start]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        setup.spawn().map_err(|error| Error::Refused(error.to_string()))?;
        Ok(None)
    }
}

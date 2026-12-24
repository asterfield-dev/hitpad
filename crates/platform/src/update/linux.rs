// SPDX-License-Identifier: Apache-2.0
//! The archive with its own install.sh, for a hitpad that this script has put into ~/.local/bin.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Error, Start, Version, run};
use crate::autostart;

pub struct Prepared {
    script: PathBuf,
    program: PathBuf,
    home: PathBuf,
}

fn name(version: Version) -> String {
    format!("hitpad-{version}-linux-{}", std::env::consts::ARCH)
}

pub fn file_name(version: Version) -> String {
    format!("{}.tar.gz", name(version))
}

/// The program, if it is the one of install.sh. A package belongs to its manager.
pub fn place() -> Option<PathBuf> {
    let program = std::env::home_dir()?.join(".local/bin/hitpad");
    (autostart::executable().ok()?.canonicalize().ok()? == program.canonicalize().ok()?).then_some(program)
}

pub fn prepare(
    program: PathBuf,
    file: &Path,
    home: &Path,
    version: Version,
) -> Result<(Prepared, bool), Error> {
    run(Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(home)).map_err(Error::Damaged)?;
    let script = home.join(name(version)).join("install.sh");
    if !script.is_file() {
        return Err(Error::Damaged("there is no install.sh in it".into()));
    }
    Ok((Prepared { script, program, home: home.to_owned() }, true))
}

impl Prepared {
    pub fn install(self, _: Start) -> Result<Option<PathBuf>, Error> {
        run(&mut Command::new(&self.script)).map_err(Error::Refused)?;
        let _ = std::fs::remove_dir_all(&self.home);
        Ok(Some(self.program))
    }
}

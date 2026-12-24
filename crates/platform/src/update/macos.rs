// SPDX-License-Identifier: Apache-2.0
//! The program from the disk image takes the place of the one that runs. The virtual microphone is not
//! touched: a new one needs a password, so the window asks for it when the versions do not fit.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Error, Start, Version, run};
use crate::{autostart, install};

/// The new program, unpacked, and the folder it goes to.
pub struct Prepared {
    bundle: PathBuf,
    folder: PathBuf,
}

pub fn file_name(version: Version) -> String {
    format!("hitpad-{version}.dmg")
}

/// The program, if it lies where a program lives and can be replaced there without a password.
pub fn place() -> Option<PathBuf> {
    if install::Source::find().is_some() {
        return None;
    }
    let exe = autostart::executable().ok()?;
    let bundle = exe.ancestors().find(|dir| install::is_ours(dir))?;
    let probe = bundle.parent()?.join(format!(".hitpad-{}", std::process::id()));
    std::fs::create_dir(&probe).ok()?;
    let _ = std::fs::remove_dir(&probe);
    Some(bundle.to_owned())
}

pub fn prepare(place: PathBuf, file: &Path, home: &Path, _: Version) -> Result<(Prepared, bool), Error> {
    let (volume, bundle) = (home.join("volume"), home.join(install::APP));
    let detach = || run(Command::new("/usr/bin/hdiutil").args(["detach", "-quiet", "-force"]).arg(&volume));
    // One that was killed in the middle has left it there.
    let _ = detach();
    let _ = std::fs::remove_dir_all(&bundle);
    let mut attach = Command::new("/usr/bin/hdiutil");
    attach.args(["attach", "-quiet", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]);
    run(attach.arg(&volume).arg(file)).map_err(Error::Damaged)?;
    let copied = run(Command::new("/usr/bin/ditto").arg(volume.join(install::APP)).arg(&bundle));
    let _ = detach();
    copied.map_err(Error::Damaged)?;
    run(Command::new("/usr/bin/codesign").args(["--verify", "--strict"]).arg(&bundle))
        .map_err(Error::Damaged)?;
    let team = team(&bundle);
    let same_author = team.is_some() && team == self::team(&place);
    let folder = place.parent().unwrap_or(&place).to_owned();
    Ok((Prepared { bundle, folder }, same_author))
}

/// Who signed a program. `None`: nobody in particular.
fn team(bundle: &Path) -> Option<String> {
    let told = Command::new("/usr/bin/codesign")
        .args(["--display", "--verbose=2"])
        .arg(bundle)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let told = String::from_utf8_lossy(&told.stderr);
    let team = told.lines().find_map(|line| line.strip_prefix("TeamIdentifier="))?;
    (team != "not set").then(|| team.to_owned())
}

impl Prepared {
    pub fn install(self, _: Start) -> Result<Option<PathBuf>, Error> {
        let app = install::replace(&self.bundle, &self.folder)
            .map_err(|error| Error::Refused(error.to_string()))?;
        if let Some(home) = self.bundle.parent() {
            let _ = std::fs::remove_dir_all(home);
        }
        Ok(Some(app.join("Contents/MacOS/hitpad")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_of_the_system_have_no_team() {
        assert_eq!(team(Path::new("/System/Applications/Calculator.app")), None);
        assert_eq!(team(Path::new("/no/such.app")), None);
    }

    #[test]
    fn a_file_that_is_no_image() {
        let home = std::env::temp_dir().join(format!("hitpad-update-image-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("hitpad-9.0.0.dmg");
        std::fs::write(&file, "not an image").unwrap();
        let result = prepare(home.join("Applications/hitpad.app"), &file, &home, Version::current());
        assert!(matches!(result, Err(Error::Damaged(_))));
        std::fs::remove_dir_all(&home).unwrap();
    }
}

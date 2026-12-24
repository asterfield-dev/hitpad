// SPDX-License-Identifier: Apache-2.0
//! From the disk image or the downloads into the Applications folder.

use std::ffi::{CStr, OsStr, c_char, c_void};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::Error;
use crate::virtual_mic::cf;
use crate::{instance, paths};

pub(crate) const APP: &str = "hitpad.app";
/// Stands in every Info.plist of ours.
const IDENTIFIER: &str = "<string>dev.asterfield.hitpad</string>";
/// How long a running hitpad may take to leave.
const PATIENCE: Duration = Duration::from_secs(10);

/// The program as it lies on the image or in the downloads.
pub struct Source {
    bundle: PathBuf,
    /// The image itself, to eject it at the end.
    volume: Option<PathBuf>,
}

impl Source {
    /// `None`: hitpad is not in a temporary place and has nowhere to go.
    pub fn find() -> Option<Self> {
        Self::of(&std::env::current_exe().ok()?, original)
    }

    fn of(exe: &Path, original: impl Fn(&Path) -> Option<PathBuf>) -> Option<Self> {
        let bundle = exe.ancestors().find(|dir| dir.extension() == Some(OsStr::new("app")))?;
        // A program that was downloaded and never moved runs from a copy that macOS makes of it
        // (App Translocation). The copy has all of the program, only the place is not real.
        let translocated = exe.iter().any(|part| part == "AppTranslocation");
        let real = if translocated { original(bundle) } else { Some(bundle.to_owned()) };
        let volume = real.as_deref().and_then(Path::parent).filter(|dir| is_image(dir)).map(Path::to_owned);
        (translocated || volume.is_some()).then(|| Self { bundle: bundle.to_owned(), volume })
    }

    /// Whether there is a hitpad to replace.
    pub fn is_update(&self) -> bool {
        places().iter().any(|dir| is_ours(&dir.join(APP)))
    }

    /// Copies the program, `step` hears how much is done, 0..=1. A hitpad that runs is asked to
    /// quit first. Returns where the program is now.
    pub fn install(&self, step: &mut dyn FnMut(f32)) -> Result<PathBuf, Error> {
        quit_running()?;
        self.install_in(&places(), step)
    }

    fn install_in(&self, places: &[PathBuf], step: &mut dyn FnMut(f32)) -> Result<PathBuf, Error> {
        let mut refused = None;
        for place in places {
            // Next to the place and not in the folder for temporary files: a rename is done at
            // once or not at all, and only within one disk.
            let stage = place.join(format!(".hitpad-{}", std::process::id()));
            let made = fs::create_dir_all(place).and_then(|()| fs::create_dir(&stage));
            if let Err(error) = made {
                // Not an administrator: there is a folder of their own.
                refused = Some(error);
                continue;
            }
            let result = self.install_through(&stage, &place.join(APP), step);
            let _ = fs::remove_dir_all(&stage);
            return result;
        }
        Err(refused.unwrap_or_else(|| io::ErrorKind::NotFound.into()).into())
    }

    fn install_through(&self, stage: &Path, to: &Path, step: &mut dyn FnMut(f32)) -> Result<PathBuf, Error> {
        if to.symlink_metadata().is_ok() && !is_ours(to) {
            return Err(Error::Taken(to.to_owned()));
        }
        let new = stage.join("new.app");
        let whole = size(&self.bundle)?.max(1);
        let mut done = 0;
        copy(&self.bundle, &new, &mut |bytes| {
            done += bytes;
            step(done as f32 / whole as f32);
        })?;
        // The person has let this very program run a moment ago. With the mark of a download on
        // the copy macOS would ask again, and would run it from a temporary place again.
        let _ = Command::new("/usr/bin/xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(&new)
            .stderr(Stdio::null())
            .status();
        let old = stage.join("old.app");
        let had = match fs::rename(to, &old) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = fs::rename(&new, to) {
            if had {
                let _ = fs::rename(&old, to);
            }
            return Err(error.into());
        }
        Ok(to.to_owned())
    }

    /// Starts the installed program and ejects the image. This process has to end right after:
    /// while it runs, the image is busy.
    pub fn hand_over(&self, installed: &Path) -> io::Result<()> {
        // -n: this process is hitpad too, and without it `open` may only bring that to the front.
        Command::new("/usr/bin/open").arg("-n").arg(installed).spawn()?;
        if let Some(volume) = &self.volume {
            Command::new("/bin/sh")
                .args(["-c", "for i in 1 2 3 4 5; do sleep 1; /usr/bin/hdiutil detach \"$0\" && exit; done"])
                .arg(volume)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
        }
        Ok(())
    }
}

/// Puts `bundle` into `folder`, in the place of the hitpad there. Nothing of it may run.
pub(crate) fn replace(bundle: &Path, folder: &Path) -> Result<PathBuf, Error> {
    let source = Source { bundle: bundle.to_owned(), volume: None };
    source.install_in(&[folder.to_owned()], &mut |_| {})
}

/// Where programs live: the folder of all, then the one of this person.
fn places() -> Vec<PathBuf> {
    let own = std::env::home_dir().map(|home| home.join("Applications"));
    [Some("/Applications".into()), own].into_iter().flatten().collect()
}

/// scripts/bundle-macos.sh puts the picture of the window there.
fn is_image(dir: &Path) -> bool {
    dir.starts_with("/Volumes") && dir.join(".background").is_dir()
}

pub(crate) fn is_ours(app: &Path) -> bool {
    fs::read_to_string(app.join("Contents/Info.plist")).is_ok_and(|plist| plist.contains(IDENTIFIER))
}

fn quit_running() -> Result<(), Error> {
    let dir = paths::runtime_dir();
    let call = match instance::call_in(&dir, &["quit".into()], false) {
        Ok(call) => call,
        Err(instance::Error::NotRunning) => return Ok(()),
        Err(_) => return Err(Error::Running),
    };
    if call.until_closed(PATIENCE) && !instance::is_running_in(&dir) { Ok(()) } else { Err(Error::Running) }
}

fn size(from: &Path) -> io::Result<u64> {
    let about = from.symlink_metadata()?;
    if !about.is_dir() {
        return Ok(about.len());
    }
    fs::read_dir(from)?.try_fold(0, |sum, entry| Ok(sum + size(&entry?.path())?))
}

fn copy(from: &Path, to: &Path, done: &mut dyn FnMut(u64)) -> io::Result<()> {
    let about = from.symlink_metadata()?;
    if about.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
    } else if about.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()), done)?;
        }
        return Ok(());
    } else {
        fs::copy(from, to)?;
    }
    done(about.len());
    Ok(())
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void,
        path: *const u8,
        length: isize,
        is_directory: u8,
    ) -> *const c_void;
    fn CFURLGetFileSystemRepresentation(
        url: *const c_void,
        absolute: u8,
        path: *mut c_char,
        size: isize,
    ) -> u8;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    /// Not in the headers of the SDK, but in the system since 10.12.
    fn SecTranslocateCreateOriginalPathForURL(url: *const c_void, error: *mut *const c_void)
    -> *const c_void;
}

/// Where the program is that macOS runs from a temporary copy.
fn original(bundle: &Path) -> Option<PathBuf> {
    let path = bundle.as_os_str().as_bytes();
    // SAFETY: the length is that of the path.
    let url = unsafe {
        CFURLCreateFromFileSystemRepresentation(std::ptr::null(), path.as_ptr(), path.len() as isize, 1)
    };
    if url.is_null() {
        return None;
    }
    // SAFETY: the address is alive, and the call allows no place for the error.
    let real = unsafe { SecTranslocateCreateOriginalPathForURL(url, std::ptr::null_mut()) };
    let mut buffer = [0 as c_char; 1024];
    let found = !real.is_null()
        // SAFETY: the size of the buffer is passed, on success the path ends with a zero.
        && unsafe { CFURLGetFileSystemRepresentation(real, 1, buffer.as_mut_ptr(), buffer.len() as isize) } != 0;
    // SAFETY: both came from functions that create, and nobody else has them.
    unsafe {
        cf::CFRelease(url);
        if !real.is_null() {
            cf::CFRelease(real);
        }
    }
    // SAFETY: see above.
    found.then(|| PathBuf::from(OsStr::from_bytes(unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hitpad-install-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn bundle(&self, at: &str, what: &str, identifier: &str) -> PathBuf {
            let app = self.0.join(at);
            fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            fs::write(app.join("Contents/Info.plist"), format!("<string>{identifier}</string>")).unwrap();
            fs::write(app.join("Contents/MacOS/hitpad"), what).unwrap();
            std::os::unix::fs::symlink("MacOS/hitpad", app.join("Contents/link")).unwrap();
            app
        }

        fn source(&self) -> Source {
            Source { bundle: self.bundle("image/hitpad.app", "new", "dev.asterfield.hitpad"), volume: None }
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn binary(app: &Path) -> String {
        fs::read_to_string(app.join("Contents/MacOS/hitpad")).unwrap()
    }

    #[test]
    fn only_a_temporary_place_is_left() {
        let nowhere = |_: &Path| None;
        let find = |exe: &str| Source::of(Path::new(exe), nowhere).is_some();
        assert!(!find("/Applications/hitpad.app/Contents/MacOS/hitpad"));
        assert!(!find("/Volumes/Disk/Applications/hitpad.app/Contents/MacOS/hitpad"));
        assert!(!find("/home/u/target/debug/hitpad"));
        let translocated =
            "/private/var/folders/x/T/AppTranslocation/0A1B/d/hitpad.app/Contents/MacOS/hitpad";
        assert!(find(translocated));
        let source =
            Source::of(Path::new(translocated), |_| Some("/Users/u/Downloads/hitpad.app".into())).unwrap();
        assert_eq!(source.volume, None);
        assert!(source.bundle.ends_with("d/hitpad.app"));
    }

    #[test]
    fn a_place_that_is_real_stays_itself() {
        assert_eq!(original(Path::new("/Applications")).as_deref(), Some(Path::new("/Applications")));
    }

    #[test]
    fn copies_all_and_tells_how_far() {
        let temp = Temp::new("copy");
        let place = temp.0.join("Applications");
        let mut steps = Vec::new();
        let app =
            temp.source().install_in(std::slice::from_ref(&place), &mut |part| steps.push(part)).unwrap();
        assert_eq!(app, place.join("hitpad.app"));
        assert_eq!(binary(&app), "new");
        assert_eq!(fs::read_link(app.join("Contents/link")).unwrap(), Path::new("MacOS/hitpad"));
        assert!(steps.is_sorted() && steps.last() == Some(&1.0), "{steps:?}");
        assert_eq!(fs::read_dir(&place).unwrap().count(), 1, "nothing is left behind");
    }

    #[test]
    fn replaces_an_old_one() {
        let temp = Temp::new("update");
        let place = temp.0.join("Applications");
        let old = temp.bundle("Applications/hitpad.app", "old", "dev.asterfield.hitpad");
        fs::write(old.join("Contents/gone"), "").unwrap();
        let app = temp.source().install_in(std::slice::from_ref(&place), &mut |_| {}).unwrap();
        assert_eq!(binary(&app), "new");
        assert!(!app.join("Contents/gone").exists());
        assert_eq!(fs::read_dir(&place).unwrap().count(), 1, "nothing is left behind");
    }

    #[test]
    fn does_not_touch_another_program() {
        let temp = Temp::new("taken");
        let place = temp.0.join("Applications");
        let other = temp.bundle("Applications/hitpad.app", "other", "com.example.hitpad");
        let error = temp.source().install_in(std::slice::from_ref(&place), &mut |_| {}).unwrap_err();
        assert!(matches!(error, Error::Taken(_)), "{error}");
        assert_eq!(binary(&other), "other");
        assert_eq!(fs::read_dir(&place).unwrap().count(), 1, "nothing is left behind");
    }

    #[test]
    fn takes_the_next_place_when_the_first_is_closed() {
        use std::os::unix::fs::PermissionsExt;
        let temp = Temp::new("closed");
        let (closed, own) = (temp.0.join("closed"), temp.0.join("own"));
        fs::create_dir(&closed).unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
        let app = temp.source().install_in(&[closed.clone(), own.clone()], &mut |_| {});
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(app.unwrap(), own.join("hitpad.app"));
    }
}

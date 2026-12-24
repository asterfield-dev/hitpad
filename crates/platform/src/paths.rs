// SPDX-License-Identifier: Apache-2.0
//! Where hitpad keeps its data and socket.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A folder next to the program that makes it portable.
const PORTABLE: &str = "hitpad-data";

/// The library, the settings and all that must survive a restart.
/// Does not create the folder.
pub fn data_dir() -> PathBuf {
    data_dir_from(&env_os, portable())
}

/// Where the socket and the lock file of the first instance lie.
pub fn runtime_dir() -> PathBuf {
    runtime_dir_from(&env_os, portable())
}

fn env_os(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

/// Decided once per run: the data and the socket must not drift apart if
/// the flash drive turns read only in the middle of the work.
fn portable() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let find = || {
        // Only the contents of the .app lie next to it, and writing there breaks the signature.
        if cfg!(target_os = "macos") {
            return None;
        }
        portable_next_to(&crate::autostart::executable().ok()?)
    };
    DIR.get_or_init(find).as_deref()
}

fn portable_next_to(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?.join(PORTABLE);
    // Writing itself is the surest check of rights, quotas and write protection.
    let probe = dir.join(format!("write-test-{}", std::process::id()));
    std::fs::write(&probe, b"").ok()?;
    let _ = std::fs::remove_file(probe);
    Some(dir)
}

fn override_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(env("HITPAD_HOME")?);
    // The second instance is started from another folder: a relative path would take it past the first.
    Some(std::path::absolute(&path).unwrap_or(path))
}

fn data_dir_from(env: &dyn Fn(&str) -> Option<OsString>, portable: Option<&Path>) -> PathBuf {
    if let Some(dir) = override_from(env).or_else(|| portable.map(Path::to_owned)) {
        return dir;
    }
    let home = || PathBuf::from(env("HOME").unwrap_or_else(|| ".".into()));
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/hitpad")
    } else if cfg!(windows) {
        let roaming = env("APPDATA").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(env("USERPROFILE").unwrap_or_else(|| ".".into())).join("AppData/Roaming")
        });
        roaming.join("hitpad")
    } else {
        // The XDG specification says to ignore relative paths.
        env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home().join(".local/share"))
            .join("hitpad")
    }
}

fn runtime_dir_from(env: &dyn Fn(&str) -> Option<OsString>, portable: Option<&Path>) -> PathBuf {
    if let Some(dir) = override_from(env).or_else(|| portable.map(Path::to_owned)) {
        return dir;
    }
    if cfg!(all(unix, not(target_os = "macos")))
        && let Some(dir) = env("XDG_RUNTIME_DIR")
        && Path::new(&dir).is_absolute()
    {
        return PathBuf::from(dir).join("hitpad");
    }
    // TMPDIR on macOS differs between a terminal, launchd and ssh, so we take a fixed folder.
    data_dir_from(env, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.into())
    }

    #[test]
    fn hitpad_home_overrides_both() {
        let dir = if cfg!(windows) { r"C:\hitpad test" } else { "/tmp/hitpad test" };
        let pairs = [("HITPAD_HOME", dir), ("HOME", "/home/u"), ("XDG_RUNTIME_DIR", "/run/user/1")];
        for portable in [None, Some(Path::new("/stick/hitpad-data"))] {
            assert_eq!(data_dir_from(&env(&pairs), portable), PathBuf::from(dir));
            assert_eq!(runtime_dir_from(&env(&pairs), portable), PathBuf::from(dir));
        }
    }

    #[test]
    fn portable_beats_usual_places() {
        let pairs = [("HOME", "/home/u"), ("APPDATA", r"C:\u"), ("XDG_RUNTIME_DIR", "/run/user/1")];
        let dir = Path::new("/stick/hitpad-data");
        assert_eq!(data_dir_from(&env(&pairs), Some(dir)), dir);
        assert_eq!(runtime_dir_from(&env(&pairs), Some(dir)), dir);
    }

    #[test]
    fn portable_needs_a_writable_folder() {
        let root = std::env::temp_dir().join(format!("hitpad-portable-{}", std::process::id()));
        let (exe, data) = (root.join("hitpad"), root.join(PORTABLE));
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(portable_next_to(&exe), None);
        // A file of the same name in place of the folder.
        std::fs::write(&data, b"").unwrap();
        assert_eq!(portable_next_to(&exe), None);
        std::fs::remove_file(&data).unwrap();
        std::fs::create_dir(&data).unwrap();
        assert_eq!(portable_next_to(&exe).as_deref(), Some(&*data));
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0, "the check leaves no traces");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap();
            // Rights do not stop root: in a container this check means nothing.
            if std::fs::write(data.join("x"), b"").is_err() {
                assert_eq!(portable_next_to(&exe), None);
            }
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relative_hitpad_home_becomes_absolute() {
        assert!(data_dir_from(&env(&[("HITPAD_HOME", "rel")]), None).is_absolute());
    }

    #[cfg(windows)]
    #[test]
    fn windows_defaults() {
        let expected = PathBuf::from(r"C:\Users\u\AppData\Roaming\hitpad");
        let pairs = [("APPDATA", r"C:\Users\u\AppData\Roaming")];
        assert_eq!(data_dir_from(&env(&pairs), None), expected);
        assert_eq!(runtime_dir_from(&env(&pairs), None), expected);
        assert_eq!(data_dir_from(&env(&[("USERPROFILE", r"C:\Users\u")]), None), expected);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default() {
        let pairs = [("HOME", "/Users/u")];
        let expected = PathBuf::from("/Users/u/Library/Application Support/hitpad");
        assert_eq!(data_dir_from(&env(&pairs), None), expected);
        assert_eq!(runtime_dir_from(&env(&pairs), None), expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_defaults() {
        let pairs = [("HOME", "/home/u"), ("XDG_DATA_HOME", "relative")];
        assert_eq!(data_dir_from(&env(&pairs), None), PathBuf::from("/home/u/.local/share/hitpad"));
        let pairs = [("HOME", "/home/u"), ("XDG_RUNTIME_DIR", "/run/user/1000")];
        assert_eq!(runtime_dir_from(&env(&pairs), None), PathBuf::from("/run/user/1000/hitpad"));
    }
}

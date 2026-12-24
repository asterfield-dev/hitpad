//! Где kvak хранит данные и сокет.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Библиотека, настройки и всё, что должно пережить перезагрузку.
/// Папку не создаёт.
pub fn data_dir() -> PathBuf {
    data_dir_from(&env_os)
}

/// Где лежат сокет и файл-блокировка первого экземпляра.
pub fn runtime_dir() -> PathBuf {
    runtime_dir_from(&env_os)
}

fn env_os(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

fn override_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(env("KVAK_HOME")?);
    // Второй экземпляр запускают из другой папки: относительный путь увёл бы его мимо первого.
    Some(std::path::absolute(&path).unwrap_or(path))
}

fn data_dir_from(env: &dyn Fn(&str) -> Option<OsString>) -> PathBuf {
    if let Some(home) = override_from(env) {
        return home;
    }
    let home = || PathBuf::from(env("HOME").unwrap_or_else(|| ".".into()));
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/kvak")
    } else if cfg!(windows) {
        let roaming = env("APPDATA").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(env("USERPROFILE").unwrap_or_else(|| ".".into())).join("AppData/Roaming")
        });
        roaming.join("kvak")
    } else {
        // Спецификация XDG велит игнорировать относительные пути.
        env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home().join(".local/share"))
            .join("kvak")
    }
}

fn runtime_dir_from(env: &dyn Fn(&str) -> Option<OsString>) -> PathBuf {
    if let Some(home) = override_from(env) {
        return home;
    }
    if cfg!(all(unix, not(target_os = "macos")))
        && let Some(dir) = env("XDG_RUNTIME_DIR")
        && Path::new(&dir).is_absolute()
    {
        return PathBuf::from(dir).join("kvak");
    }
    // TMPDIR на macOS у терминала, launchd и ssh разный, поэтому берём постоянную папку.
    data_dir_from(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.into())
    }

    #[test]
    fn kvak_home_overrides_both() {
        let dir = if cfg!(windows) { r"C:\kvak test" } else { "/tmp/kvak test" };
        let pairs = [("KVAK_HOME", dir), ("HOME", "/home/u"), ("XDG_RUNTIME_DIR", "/run/user/1")];
        assert_eq!(data_dir_from(&env(&pairs)), PathBuf::from(dir));
        assert_eq!(runtime_dir_from(&env(&pairs)), PathBuf::from(dir));
    }

    #[test]
    fn relative_kvak_home_becomes_absolute() {
        assert!(data_dir_from(&env(&[("KVAK_HOME", "rel")])).is_absolute());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default() {
        let pairs = [("HOME", "/Users/u")];
        let expected = PathBuf::from("/Users/u/Library/Application Support/kvak");
        assert_eq!(data_dir_from(&env(&pairs)), expected);
        assert_eq!(runtime_dir_from(&env(&pairs)), expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_defaults() {
        let pairs = [("HOME", "/home/u"), ("XDG_DATA_HOME", "relative")];
        assert_eq!(data_dir_from(&env(&pairs)), PathBuf::from("/home/u/.local/share/kvak"));
        let pairs = [("HOME", "/home/u"), ("XDG_RUNTIME_DIR", "/run/user/1000")];
        assert_eq!(runtime_dir_from(&env(&pairs)), PathBuf::from("/run/user/1000/kvak"));
    }
}

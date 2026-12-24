//! Запуск вместе с системой: LaunchAgent, XDG autostart или ключ Run.

use std::io;
use std::path::{Path, PathBuf};

/// Аргумент, с которым приложение стартует при входе в систему.
const HIDDEN: &str = "--hidden";

/// Где лежит запись и что она запускает. `system()` для приложения, `at()` для тестов.
pub struct Autostart {
    /// macOS и Linux: папка. Windows: подраздел HKCU.
    location: PathBuf,
    exe: PathBuf,
}

pub fn is_enabled() -> bool {
    Autostart::system().is_ok_and(|autostart| autostart.is_enabled())
}

pub fn set(enabled: bool) -> io::Result<()> {
    Autostart::system()?.set(enabled)
}

impl Autostart {
    pub fn system() -> io::Result<Autostart> {
        Ok(Autostart { location: os::location()?, exe: os::executable()? })
    }

    pub fn at(location: impl Into<PathBuf>, exe: impl Into<PathBuf>) -> Autostart {
        Autostart { location: location.into(), exe: exe.into() }
    }

    pub fn is_enabled(&self) -> bool {
        os::is_enabled(&self.location)
    }

    pub fn set(&self, enabled: bool) -> io::Result<()> {
        if enabled { os::enable(&self.location, &self.exe) } else { os::disable(&self.location) }
    }
}

#[cfg(unix)]
fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "путь к программе не в UTF-8"))
}

#[cfg(unix)]
fn remove_if_exists(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(unix)]
fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "не задана HOME"))
}

#[cfg(any(target_os = "macos", test))]
fn launch_agent(exe: &str) -> String {
    let xml = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    // Из бандла запускаем через `open`: так macOS считает это приложением kvak,
    // а не безымянным процессом, и разрешение на микрофон остаётся тем же.
    let arguments = match exe.rsplit_once(".app/Contents/MacOS/") {
        Some((app, _)) => vec!["/usr/bin/open".into(), "-a".into(), format!("{app}.app"), "--args".into()],
        None => vec![exe.to_owned()],
    };
    let strings: String = arguments
        .iter()
        .map(String::as_str)
        .chain([HIDDEN])
        .map(|argument| format!("        <string>{}</string>\n", xml(argument)))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \x20   <key>Label</key>\n    <string>dev.kvak.app</string>\n\
         \x20   <key>ProgramArguments</key>\n    <array>\n{strings}    </array>\n\
         \x20   <key>RunAtLoad</key>\n    <true/>\n\
         \x20   <key>LimitLoadToSessionType</key>\n    <string>Aqua</string>\n\
         </dict>\n</plist>\n"
    )
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;

    const FILE: &str = "dev.kvak.app.plist";

    pub fn location() -> io::Result<PathBuf> {
        Ok(home()?.join("Library/LaunchAgents"))
    }

    pub fn executable() -> io::Result<PathBuf> {
        std::env::current_exe()
    }

    pub fn is_enabled(dir: &Path) -> bool {
        dir.join(FILE).is_file()
    }

    /// Без `launchctl load`: агент подхватится при следующем входе, а сейчас
    /// приложение и так запущено.
    pub fn enable(dir: &Path, exe: &Path) -> io::Result<()> {
        let plist = launch_agent(utf8(exe)?);
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(FILE), plist)
    }

    pub fn disable(dir: &Path) -> io::Result<()> {
        remove_if_exists(&dir.join(FILE))
    }
}

/// Ключ Exec по Desktop Entry Specification: слово в кавычках, внутри
/// экранируются `" ` $ \`, поверх этого обратные косые удваиваются ещё раз
/// (правило строковых значений), а `%` пишется как `%%`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_entry(exe: &str) -> String {
    let mut quoted = String::new();
    for c in exe.chars() {
        match c {
            '\\' => quoted.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                quoted.push_str(r"\\");
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            '\n' => quoted.push_str(r"\n"),
            '\t' => quoted.push_str(r"\t"),
            '\r' => quoted.push_str(r"\r"),
            _ => quoted.push(c),
        }
    }
    format!(
        "[Desktop Entry]\nType=Application\nName=kvak\nExec=\"{quoted}\" {HIDDEN}\n\
         Terminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os {
    use super::*;

    const FILE: &str = "kvak.desktop";

    pub fn location() -> io::Result<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        Ok(match config {
            Some(config) => config,
            None => home()?.join(".config"),
        }
        .join("autostart"))
    }

    /// Внутри AppImage current_exe указывает во временное монтирование.
    pub fn executable() -> io::Result<PathBuf> {
        match std::env::var_os("APPIMAGE") {
            Some(path) => Ok(path.into()),
            None => std::env::current_exe(),
        }
    }

    pub fn is_enabled(dir: &Path) -> bool {
        // Настройки рабочего стола выключают запись, не удаляя файл.
        std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| {
            !text.lines().any(|line| matches!(line.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false"))
        })
    }

    pub fn enable(dir: &Path, exe: &Path) -> io::Result<()> {
        let entry = desktop_entry(utf8(exe)?);
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(FILE), entry)
    }

    pub fn disable(dir: &Path) -> io::Result<()> {
        remove_if_exists(&dir.join(FILE))
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::{HSTRING, w};

    pub fn location() -> io::Result<PathBuf> {
        Ok(r"Software\Microsoft\Windows\CurrentVersion\Run".into())
    }

    pub fn executable() -> io::Result<PathBuf> {
        std::env::current_exe()
    }

    fn key(location: &Path) -> HSTRING {
        HSTRING::from(location.as_os_str())
    }

    pub fn is_enabled(location: &Path) -> bool {
        // SAFETY: буфер не передаём, спрашиваем только, есть ли значение.
        unsafe {
            RegGetValueW(HKEY_CURRENT_USER, &key(location), w!("kvak"), RRF_RT_REG_SZ, None, None, None)
        }
        .is_ok()
    }

    pub fn enable(location: &Path, exe: &Path) -> io::Result<()> {
        // Кавычка в имени файла Windows невозможна, экранировать нечего.
        let command: Vec<u16> = std::iter::once(u16::from(b'"'))
            .chain(exe.as_os_str().encode_wide())
            .chain(format!("\" {HIDDEN}\0").encode_utf16())
            .collect();
        // SAFETY: размер в байтах вместе с завершающим нулём.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key(location),
                w!("kvak"),
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                (command.len() * 2) as u32,
            )
        }
        .ok()
        .map_err(io::Error::other)
    }

    pub fn disable(location: &Path) -> io::Result<()> {
        // SAFETY: только строки.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key(location), w!("kvak")) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        status.ok().map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_for_bundle_and_binary() {
        let bundle = launch_agent("/Applications/A & B/kvak.app/Contents/MacOS/kvak");
        assert!(bundle.contains("<string>/usr/bin/open</string>"));
        assert!(bundle.contains("<string>/Applications/A &amp; B/kvak.app</string>"));
        assert!(bundle.contains("<string>--args</string>\n        <string>--hidden</string>"));
        let binary = launch_agent("/opt/<x>/kvak");
        assert!(binary.contains("<string>/opt/&lt;x&gt;/kvak</string>"));
        assert!(!binary.contains("/usr/bin/open"));
    }

    #[test]
    fn desktop_exec_escaping() {
        let entry = desktop_entry(r#"/opt/my "apps"/50%/$x\kvak"#);
        assert!(entry.contains(r#"Exec="/opt/my \\"apps\\"/50%%/\\$x\\\\kvak" --hidden"#), "{entry}");
    }

    /// Настоящие файлы в подменённой папке: настоящий автозапуск не трогаем.
    #[cfg(unix)]
    #[test]
    fn enable_and_disable_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!("kvak-autostart-{}", std::process::id()));
        let autostart = Autostart::at(&dir, "/Мои программы/it's kvak.app/Contents/MacOS/kvak");
        assert!(!autostart.is_enabled());
        autostart.set(false).unwrap();
        autostart.set(true).unwrap();
        assert!(autostart.is_enabled());
        #[cfg(target_os = "macos")]
        {
            let lint = std::process::Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(dir.join("dev.kvak.app.plist"))
                .output()
                .unwrap();
            assert!(lint.status.success(), "{}", String::from_utf8_lossy(&lint.stdout));
        }
        autostart.set(false).unwrap();
        assert!(!autostart.is_enabled());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

//! Запуск вместе с системой: LaunchAgent, XDG autostart или ключ Run.

use std::io;
use std::path::{Path, PathBuf};

/// Аргумент, с которым приложение стартует при входе в систему.
pub(crate) const HIDDEN: &str = "--hidden";

/// Где лежит запись и что она запускает. `system()` для приложения, `at()` для тестов.
pub struct Autostart {
    /// macOS и Linux: папка. Windows: подраздел HKCU.
    location: PathBuf,
    exe: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// macOS запустила скачанную программу из временной копии (AppTranslocation):
    /// завтра этого пути не будет.
    #[error("move kvak to the Applications folder first")]
    Translocated,
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub fn is_enabled() -> bool {
    Autostart::system().is_ok_and(|autostart| autostart.is_enabled())
}

pub fn set(enabled: bool) -> Result<(), Error> {
    Autostart::system()?.set(enabled)
}

/// Файл, который запускает пользователь: внутри AppImage это не `current_exe`.
pub(crate) fn executable() -> io::Result<PathBuf> {
    os::executable()
}

impl Autostart {
    pub fn system() -> io::Result<Autostart> {
        Ok(Autostart { location: os::location()?, exe: os::executable()? })
    }

    pub fn at(location: impl Into<PathBuf>, exe: impl Into<PathBuf>) -> Autostart {
        Autostart { location: location.into(), exe: exe.into() }
    }

    /// Запускается ли при входе именно эта программа. Портативную папку переносят,
    /// и запись на старое место не считается: переключатель покажет «выключено»,
    /// а включение запишет новый путь. Чинить запись самим при запуске нельзя:
    /// портативная копия отобрала бы автозапуск у установленной.
    pub fn is_enabled(&self) -> bool {
        os::is_enabled(&self.location, &self.exe)
    }

    pub fn set(&self, enabled: bool) -> Result<(), Error> {
        if !enabled {
            return Ok(os::disable(&self.location)?);
        }
        if cfg!(target_os = "macos") && self.exe.iter().any(|part| part == "AppTranslocation") {
            return Err(Error::Translocated);
        }
        Ok(os::enable(&self.location, &self.exe)?)
    }
}

#[cfg(unix)]
fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the path to kvak is not UTF-8"))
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
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))
}

/// Что запускать: строки ProgramArguments в plist.
#[cfg(any(target_os = "macos", test))]
fn launch_arguments(exe: &str) -> String {
    let xml = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    // Из бандла запускаем через `open`: так macOS считает это приложением kvak,
    // а не безымянным процессом, и разрешение на микрофон остаётся тем же.
    let arguments = match exe.rsplit_once(".app/Contents/MacOS/") {
        Some((app, _)) => vec!["/usr/bin/open".into(), "-a".into(), format!("{app}.app"), "--args".into()],
        None => vec![exe.to_owned()],
    };
    arguments
        .iter()
        .map(String::as_str)
        .chain([HIDDEN])
        .map(|argument| format!("        <string>{}</string>\n", xml(argument)))
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn launch_agent(exe: &str) -> String {
    let strings = launch_arguments(exe);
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

    /// Сама программа, а не ссылка на неё из /usr/local/bin.
    pub fn executable() -> io::Result<PathBuf> {
        std::env::current_exe()?.canonicalize()
    }

    /// .app тоже переносят, например из «Загрузок» в «Программы».
    pub fn is_enabled(dir: &Path, exe: &Path) -> bool {
        let Ok(arguments) = utf8(exe).map(launch_arguments) else { return false };
        std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| text.contains(&arguments))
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
fn exec(exe: &str) -> String {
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
    format!("Exec=\"{quoted}\" {HIDDEN}")
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=kvak\n{}\n\
         Terminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec(exe)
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

    pub fn is_enabled(dir: &Path, exe: &Path) -> bool {
        let Ok(command) = utf8(exe).map(exec) else { return false };
        std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| {
            // Настройки рабочего стола выключают запись, не удаляя файл.
            let off = |line: &str| matches!(line.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false");
            text.lines().any(|line| line == command) && !text.lines().any(off)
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
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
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

    pub fn is_enabled(location: &Path, exe: &Path) -> bool {
        // Регистр букв, короткие имена и subst дают одному файлу разные пути.
        let real = |path: &Path| std::fs::canonicalize(path).map(|p| p.to_string_lossy().to_lowercase()).ok();
        recorded(location)
            .is_some_and(|path| path == exe || real(&path).is_some_and(|p| Some(p) == real(exe)))
    }

    /// Программа из записи `"C:\...\kvak.exe" --hidden`.
    fn recorded(location: &Path) -> Option<PathBuf> {
        let mut buffer = [0u16; 1024];
        let mut size = size_of_val(&buffer) as u32;
        // SAFETY: размер буфера в байтах передан честный.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key(location),
                w!("kvak"),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        }
        .ok()
        .ok()?;
        let command = &buffer[..(size as usize / 2).saturating_sub(1)];
        let path = command.strip_prefix(&[u16::from(b'"')])?.split(|&c| c == u16::from(b'"')).next()?;
        Some(OsString::from_wide(path).into())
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

    #[cfg(target_os = "macos")]
    #[test]
    fn temporary_copy_is_refused() {
        let dir = std::env::temp_dir().join(format!("kvak-translocated-{}", std::process::id()));
        let exe = "/private/var/folders/73/x/T/AppTranslocation/0A1B/d/kvak.app/Contents/MacOS/kvak";
        assert!(matches!(Autostart::at(&dir, exe).set(true), Err(Error::Translocated)));
        assert!(!dir.exists());
        Autostart::at(&dir, exe).set(false).unwrap();
    }

    /// Программы настоящие (пустые файлы): Windows сверяет их на диске.
    #[test]
    fn moved_program_is_not_enabled() {
        let dir = std::env::temp_dir().join(format!("kvak-автозапуск-{}", std::process::id()));
        let (old, new) = (dir.join("old/kvak.exe"), dir.join("new/kvak.exe"));
        for exe in [&old, &new] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, b"").unwrap();
        }
        let location = if cfg!(windows) {
            PathBuf::from(format!(r"Software\kvak-test-{}", std::process::id()))
        } else {
            dir.join("autostart")
        };
        let at = |exe: &Path| Autostart::at(&location, exe);
        assert!(!at(&old).is_enabled());
        at(&old).set(true).unwrap();
        assert!(at(&old).is_enabled());
        assert!(!at(&new).is_enabled(), "рядом лежит другая копия");
        #[cfg(windows)]
        assert!(at(&dir.join("OLD/KVAK.EXE")).is_enabled(), "регистр букв не важен");
        std::fs::remove_file(&old).unwrap();
        assert!(!at(&new).is_enabled(), "старой копии больше нет");
        at(&new).set(true).unwrap();
        assert!(at(&new).is_enabled());
        at(&new).set(false).unwrap();
        assert!(!at(&new).is_enabled());
        #[cfg(windows)]
        // SAFETY: только строка.
        unsafe {
            use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &windows::core::HSTRING::from(location.as_os_str()));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

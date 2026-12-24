// SPDX-License-Identifier: Apache-2.0
//! Start with the system: a LaunchAgent, XDG autostart or the Run key.

use std::io;
use std::path::{Path, PathBuf};

/// The argument the app starts with at login.
pub(crate) const HIDDEN: &str = "--hidden";

/// Where the entry lies and what it runs. `system()` for the app, `at()` for tests.
pub struct Autostart {
    /// macOS and Linux: a folder. Windows: a subkey of HKCU.
    location: PathBuf,
    exe: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// macOS ran a downloaded program from a temporary copy (AppTranslocation):
    /// tomorrow that path will not exist.
    #[error("move hitpad to the Applications folder first")]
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

/// The file the person runs: inside an AppImage that is not `current_exe`.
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

    /// Is it this program that runs at login. A portable folder gets moved, and an entry
    /// for the old place does not count: the switch shows "off", and turning it on writes the
    /// new path. We must not mend the entry ourselves at start:
    /// a portable copy would take autostart away from the installed one.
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
    path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the path to hitpad is not UTF-8"))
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

/// What to run: the ProgramArguments strings in the plist.
#[cfg(any(target_os = "macos", test))]
fn launch_arguments(exe: &str) -> String {
    let xml = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    // From a bundle we start through `open`: macOS then counts it as the app hitpad and not
    // a nameless process, and the permission for the microphone stays the same.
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
    // Without AssociatedBundleIdentifiers the Login Items name `open` or whoever signed the program.
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \x20   <key>Label</key>\n    <string>dev.asterfield.hitpad</string>\n\
         \x20   <key>ProgramArguments</key>\n    <array>\n{strings}    </array>\n\
         \x20   <key>RunAtLoad</key>\n    <true/>\n\
         \x20   <key>LimitLoadToSessionType</key>\n    <string>Aqua</string>\n\
         \x20   <key>AssociatedBundleIdentifiers</key>\n    <string>dev.asterfield.hitpad</string>\n\
         </dict>\n</plist>\n"
    )
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;

    const FILE: &str = "dev.asterfield.hitpad.plist";

    pub fn location() -> io::Result<PathBuf> {
        Ok(home()?.join("Library/LaunchAgents"))
    }

    /// The program itself, not a link to it from /usr/local/bin.
    pub fn executable() -> io::Result<PathBuf> {
        std::env::current_exe()?.canonicalize()
    }

    /// A .app gets moved too, say from Downloads to Applications.
    pub fn is_enabled(dir: &Path, exe: &Path) -> bool {
        let Ok(arguments) = utf8(exe).map(launch_arguments) else { return false };
        std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| text.contains(&arguments))
    }

    /// No `launchctl load`: the agent is picked up at the next login, and the app
    /// is running right now anyway.
    pub fn enable(dir: &Path, exe: &Path) -> io::Result<()> {
        let plist = launch_agent(utf8(exe)?);
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(FILE), plist)
    }

    pub fn disable(dir: &Path) -> io::Result<()> {
        remove_if_exists(&dir.join(FILE))
    }
}

/// The Exec key by the Desktop Entry Specification: a word in quotes, `" ` $ \` are
/// escaped inside, on top of that backslashes are doubled once more
/// (the rule of string values), and `%` is written as `%%`.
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
        "[Desktop Entry]\nType=Application\nName=hitpad\n{}\n\
         Terminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec(exe)
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os {
    use super::*;

    const FILE: &str = "hitpad.desktop";

    pub fn location() -> io::Result<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        Ok(match config {
            Some(config) => config,
            None => home()?.join(".config"),
        }
        .join("autostart"))
    }

    /// Inside an AppImage current_exe points into a temporary mount.
    pub fn executable() -> io::Result<PathBuf> {
        match std::env::var_os("APPIMAGE") {
            Some(path) => Ok(path.into()),
            None => std::env::current_exe(),
        }
    }

    pub fn is_enabled(dir: &Path, exe: &Path) -> bool {
        let Ok(command) = utf8(exe).map(exec) else { return false };
        std::fs::read_to_string(dir.join(FILE)).is_ok_and(|text| {
            // Desktop settings turn an entry off without deleting the file.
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
        // Letter case, short names and subst give one file different paths.
        let real = |path: &Path| std::fs::canonicalize(path).map(|p| p.to_string_lossy().to_lowercase()).ok();
        recorded(location)
            .is_some_and(|path| path == exe || real(&path).is_some_and(|p| Some(p) == real(exe)))
    }

    /// The program from the entry `"C:\...\hitpad.exe" --hidden`.
    fn recorded(location: &Path) -> Option<PathBuf> {
        let mut buffer = [0u16; 1024];
        let mut size = size_of_val(&buffer) as u32;
        // SAFETY: the buffer size in bytes is passed truthfully.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key(location),
                w!("hitpad"),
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
        // A Windows file name cannot hold a quote, so there is nothing to escape.
        let command: Vec<u16> = std::iter::once(u16::from(b'"'))
            .chain(exe.as_os_str().encode_wide())
            .chain(format!("\" {HIDDEN}\0").encode_utf16())
            .collect();
        // SAFETY: the size in bytes counts the final zero.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key(location),
                w!("hitpad"),
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                (command.len() * 2) as u32,
            )
        }
        .ok()
        .map_err(io::Error::other)
    }

    pub fn disable(location: &Path) -> io::Result<()> {
        // SAFETY: only strings.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key(location), w!("hitpad")) };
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
        let bundle = launch_agent("/Applications/A & B/hitpad.app/Contents/MacOS/hitpad");
        assert!(bundle.contains("<string>/usr/bin/open</string>"));
        assert!(bundle.contains("<string>/Applications/A &amp; B/hitpad.app</string>"));
        assert!(bundle.contains("<string>--args</string>\n        <string>--hidden</string>"));
        let binary = launch_agent("/opt/<x>/hitpad");
        assert!(binary.contains("<string>/opt/&lt;x&gt;/hitpad</string>"));
        assert!(!binary.contains("/usr/bin/open"));
    }

    #[test]
    fn desktop_exec_escaping() {
        let entry = desktop_entry(r#"/opt/my "apps"/50%/$x\hitpad"#);
        assert!(entry.contains(r#"Exec="/opt/my \\"apps\\"/50%%/\\$x\\\\hitpad" --hidden"#), "{entry}");
    }

    /// Real files in a stand-in folder: the real autostart is not touched.
    #[cfg(unix)]
    #[test]
    fn enable_and_disable_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!("hitpad-autostart-{}", std::process::id()));
        let autostart = Autostart::at(&dir, "/Мои программы/it's hitpad.app/Contents/MacOS/hitpad");
        assert!(!autostart.is_enabled());
        autostart.set(false).unwrap();
        autostart.set(true).unwrap();
        assert!(autostart.is_enabled());
        #[cfg(target_os = "macos")]
        {
            let lint = std::process::Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(dir.join("dev.asterfield.hitpad.plist"))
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
        let dir = std::env::temp_dir().join(format!("hitpad-translocated-{}", std::process::id()));
        let exe = "/private/var/folders/73/x/T/AppTranslocation/0A1B/d/hitpad.app/Contents/MacOS/hitpad";
        assert!(matches!(Autostart::at(&dir, exe).set(true), Err(Error::Translocated)));
        assert!(!dir.exists());
        Autostart::at(&dir, exe).set(false).unwrap();
    }

    /// The programs are real (empty files): Windows checks them on disk.
    #[test]
    fn moved_program_is_not_enabled() {
        let dir = std::env::temp_dir().join(format!("hitpad-автозапуск-{}", std::process::id()));
        let (old, new) = (dir.join("old/hitpad.exe"), dir.join("new/hitpad.exe"));
        for exe in [&old, &new] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, b"").unwrap();
        }
        let location = if cfg!(windows) {
            PathBuf::from(format!(r"Software\hitpad-test-{}", std::process::id()))
        } else {
            dir.join("autostart")
        };
        let at = |exe: &Path| Autostart::at(&location, exe);
        assert!(!at(&old).is_enabled());
        at(&old).set(true).unwrap();
        assert!(at(&old).is_enabled());
        assert!(!at(&new).is_enabled(), "another copy lies next to it");
        #[cfg(windows)]
        assert!(at(&dir.join("OLD/HITPAD.EXE")).is_enabled(), "letter case does not matter");
        std::fs::remove_file(&old).unwrap();
        assert!(!at(&new).is_enabled(), "the old copy is gone");
        at(&new).set(true).unwrap();
        assert!(at(&new).is_enabled());
        at(&new).set(false).unwrap();
        assert!(!at(&new).is_enabled());
        #[cfg(windows)]
        // SAFETY: only a string.
        unsafe {
            use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &windows::core::HSTRING::from(location.as_os_str()));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

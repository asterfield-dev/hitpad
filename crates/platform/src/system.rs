//! Мелкие вопросы к системе: язык, файловый менеджер, браузер, память.

use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    /// Из тега вида "ru-RU", "ru_RU.UTF-8", "C".
    fn from_tag(tag: &str) -> Lang {
        let primary = tag.split(['-', '_', '.', '@']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("ru") { Lang::Ru } else { Lang::En }
    }

    /// Выбирает строку под язык.
    pub(crate) fn pick<T>(self, ru: T, en: T) -> T {
        match self {
            Lang::Ru => ru,
            Lang::En => en,
        }
    }
}

/// Язык интерфейса системы.
pub fn language() -> Lang {
    os::language_tag().map_or(Lang::En, |tag| Lang::from_tag(&tag))
}

/// Показывает файл в Finder или Проводнике. На Linux открывает папку:
/// общего способа выделить файл там нет.
pub fn reveal(path: &Path) -> io::Result<()> {
    os::reveal(&std::path::absolute(path)?)
}

/// Открывает ссылку в браузере. Только http, https и mailto: системный
/// обработчик иначе запустил бы и программу по пути.
pub fn open_url(url: &str) -> io::Result<()> {
    if !is_web_url(url) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "это не ссылка на сайт или почту"));
    }
    os::open_url(url)
}

fn is_web_url(url: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme))
        && !url.chars().any(|c| c.is_control() || c == ' ')
}

/// Сколько памяти занимает процесс, в байтах: то же число, что покажет системный монитор.
pub fn memory_bytes() -> Option<u64> {
    os::memory_bytes()
}

#[cfg(unix)]
fn run_opener(program: &str, args: &[&std::ffi::OsStr]) -> io::Result<()> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    // xdg-open может жить, пока открыта программа: ждём в стороне, чтобы не было зомби.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    use crate::virtual_mic::cf;
    use std::ffi::c_void;

    pub fn language_tag() -> Option<String> {
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFLocaleCopyPreferredLanguages() -> *const c_void;
            fn CFArrayGetCount(array: *const c_void) -> isize;
            fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        }
        // SAFETY: массив наш (Copy) и освобождается один раз; элемент живёт не дольше массива.
        unsafe {
            let languages = CFLocaleCopyPreferredLanguages();
            if languages.is_null() {
                return None;
            }
            let tag = (CFArrayGetCount(languages) > 0)
                .then(|| cf::to_string(CFArrayGetValueAtIndex(languages, 0)))
                .flatten();
            cf::CFRelease(languages);
            tag
        }
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        run_opener("/usr/bin/open", &["-R".as_ref(), path.as_os_str()])
    }

    pub fn open_url(url: &str) -> io::Result<()> {
        run_opener("/usr/bin/open", &[url.as_ref()])
    }

    pub fn memory_bytes() -> Option<u64> {
        // rusage_info_v0: phys_footprint тот же, что отдаёт task_info, но без
        // хрупкой раскладки task_vm_info.
        #[repr(C)]
        #[derive(Default)]
        struct RusageInfoV0 {
            uuid: [u8; 16],
            user_time: u64,
            system_time: u64,
            pkg_idle_wkups: u64,
            interrupt_wkups: u64,
            pageins: u64,
            wired_size: u64,
            resident_size: u64,
            phys_footprint: u64,
            proc_start_abstime: u64,
            proc_exit_abstime: u64,
        }
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV0) -> i32;
        }
        let mut info = RusageInfoV0::default();
        // SAFETY: буфер ровно той структуры, что соответствует RUSAGE_INFO_V0 (0).
        let status = unsafe { proc_pid_rusage(std::process::id() as i32, 0, &mut info) };
        (status == 0).then_some(info.phys_footprint)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os {
    use super::*;

    pub fn language_tag() -> Option<String> {
        locale_from(|name| std::env::var(name).ok())
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        run_opener("xdg-open", &[dir.as_os_str()])
    }

    pub fn open_url(url: &str) -> io::Result<()> {
        run_opener("xdg-open", &[url.as_ref()])
    }

    pub fn memory_bytes() -> Option<u64> {
        let read = |file: &str, key: &str| {
            std::fs::read_to_string(file).ok().and_then(|text| super::kib_field(&text, key))
        };
        read("/proc/self/smaps_rollup", "Pss:").or_else(|| read("/proc/self/status", "VmRSS:"))
    }
}

/// Порядок переменных задан POSIX.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn locale_from(env: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| env(name).filter(|v| !v.is_empty()))
}

/// Строка "Pss:   1234 kB" из /proc.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn kib_field(text: &str, key: &str) -> Option<u64> {
    let value = text.lines().find_map(|line| line.strip_prefix(key))?;
    value.split_whitespace().next()?.parse::<u64>().ok().map(|kib| kib * 1024)
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::process::CommandExt;
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    pub fn language_tag() -> Option<String> {
        let mut buffer = [0u16; 85]; // LOCALE_NAME_MAX_LENGTH
        // SAFETY: длину буфера функция получает из среза.
        let length = unsafe { GetUserDefaultLocaleName(&mut buffer) };
        (length > 1).then(|| String::from_utf16_lossy(&buffer[..length as usize - 1]))
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        // Проводник разбирает строку сам: кавычки нужны вокруг пути, а не всего аргумента.
        let mut arg = std::ffi::OsString::from("/select,\"");
        arg.push(path);
        arg.push("\"");
        std::process::Command::new("explorer.exe").raw_arg(arg).spawn().map(drop)
    }

    pub fn open_url(url: &str) -> io::Result<()> {
        let url = HSTRING::from(url);
        // SAFETY: строки живут до конца вызова.
        let result =
            unsafe { ShellExecuteW(None, w!("open"), &url, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        // Значения до 32 у ShellExecuteW означают ошибку.
        if result.0 as usize > 32 {
            Ok(())
        } else {
            Err(io::Error::other("не удалось открыть ссылку"))
        }
    }

    pub fn memory_bytes() -> Option<u64> {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: расширенная структура начинается с базовой, размер передан честный.
        unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                size,
            )
        }
        .ok()?;
        Some(counters.PrivateUsage as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_from_tags() {
        for tag in ["ru", "ru-RU", "ru_RU.UTF-8", "RU"] {
            assert_eq!(Lang::from_tag(tag), Lang::Ru, "{tag}");
        }
        for tag in ["en-US", "C", "POSIX", "", "rue", "uk_UA"] {
            assert_eq!(Lang::from_tag(tag), Lang::En, "{tag}");
        }
    }

    #[test]
    fn locale_precedence() {
        let env = |name: &str| match name {
            "LC_ALL" => Some(String::new()),
            "LC_MESSAGES" => Some("ru_RU".into()),
            "LANG" => Some("en_US".into()),
            _ => None,
        };
        assert_eq!(locale_from(env).as_deref(), Some("ru_RU"));
    }

    #[test]
    fn proc_fields() {
        let text = "Rss:  10 kB\nPss:                 2048 kB\nPss_Dirty: 1 kB\n";
        assert_eq!(kib_field(text, "Pss:"), Some(2048 * 1024));
        assert_eq!(kib_field(text, "VmRSS:"), None);
    }

    #[test]
    fn only_web_urls() {
        assert!(is_web_url("https://vb-audio.com/Cable/"));
        for bad in ["file:///etc/passwd", "/Applications/Calculator.app", "https://a b", "calc.exe"] {
            assert!(!is_web_url(bad), "{bad}");
        }
    }

    #[test]
    fn memory_and_language_on_this_machine() {
        let bytes = memory_bytes().expect("память процесса");
        assert!((100 * 1024..10 << 30).contains(&bytes), "{bytes}");
        println!("память: {bytes}, язык: {}", language().code());
    }
}

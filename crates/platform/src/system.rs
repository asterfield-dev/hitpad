//! Мелкие вопросы к системе: язык, файловый менеджер, браузер, память.

use std::io;
use std::path::Path;

/// Языки, которые человек выбрал в системе, по убыванию: "uk-UA", "pt_BR.UTF-8".
pub fn languages() -> Vec<String> {
    os::language_tags()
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
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a web or mail link"));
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

/// Gives what was freed back to the system. After something large the allocator keeps it for
/// the next time, and a kvak in the tray has no next time soon.
pub fn give_back_memory() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means all of them, a goal of 0 as much as there is.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: only pages that nobody uses are given back, from any thread.
        unsafe { malloc_trim(0) };
    }
}

/// Windows: программа с окном не подключена к консоли, из которой её запустили, и
/// ответ на `kvak list` в ней не виден. Зовётся до первого вывода. Перенаправленный
/// в файл или другую программу вывод не трогает.
pub fn attach_console() {
    #[cfg(windows)]
    os::attach_console();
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

    pub fn language_tags() -> Vec<String> {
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
                return Vec::new();
            }
            let tags = (0..CFArrayGetCount(languages))
                .filter_map(|i| cf::to_string(CFArrayGetValueAtIndex(languages, i)))
                .collect();
            cf::CFRelease(languages);
            tags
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

    pub fn language_tags() -> Vec<String> {
        locales_from(|name| std::env::var(name).ok())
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

/// Порядок переменных задан POSIX, список в `LANGUAGE` придумал gettext: он
/// действует, только если язык вообще выбран.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn locales_from(env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let get = |name: &str| env(name).filter(|v| !v.is_empty());
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(get) else { return Vec::new() };
    if ["C", "POSIX"].contains(&locale.split('.').next().unwrap_or_default()) {
        return Vec::new();
    }
    let list = get("LANGUAGE").unwrap_or_default();
    list.split(':').filter(|tag| !tag.is_empty()).map(str::to_owned).chain([locale]).collect()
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
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, PWSTR, w};

    /// Языки интерфейса, а не формат дат: у русской Windows с английскими датами
    /// `GetUserDefaultLocaleName` ответил бы "en-US".
    pub fn language_tags() -> Vec<String> {
        let (mut count, mut length) = (0, 0);
        // SAFETY: первый вызов узнаёт длину, второй пишет не больше неё.
        let buffer = unsafe {
            if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut length).is_err() {
                return Vec::new();
            }
            let mut buffer = vec![0u16; length as usize];
            let out = Some(PWSTR(buffer.as_mut_ptr()));
            if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, out, &mut length).is_err() {
                return Vec::new();
            }
            buffer
        };
        // Строки разделены нулями, в конце два нуля.
        buffer.split(|&c| c == 0).filter(|tag| !tag.is_empty()).map(String::from_utf16_lossy).collect()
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
        if result.0 as usize > 32 { Ok(()) } else { Err(io::Error::other("cannot open the link")) }
    }

    pub fn attach_console() {
        // SAFETY: вызовы без указателей.
        unsafe {
            if GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|handle| !handle.0.is_null()) {
                return;
            }
            // Ошибка значит, что запустили не из консоли.
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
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
    fn locale_precedence() {
        let env = |name: &str| match name {
            "LC_ALL" => Some(String::new()),
            "LC_MESSAGES" => Some("ru_RU".into()),
            "LANG" => Some("en_US".into()),
            _ => None,
        };
        assert_eq!(locales_from(env), ["ru_RU"]);
        let env = |name: &str| match name {
            "LANGUAGE" => Some("be:uk".into()),
            "LANG" => Some("ru_RU.UTF-8".into()),
            _ => None,
        };
        assert_eq!(locales_from(env), ["be", "uk", "ru_RU.UTF-8"]);
        assert!(locales_from(|name| (name == "LANG").then(|| "C.UTF-8".into())).is_empty());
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
        println!("память: {bytes}, языки: {:?}", languages());
    }
}

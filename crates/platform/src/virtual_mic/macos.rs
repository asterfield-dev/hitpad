//! macOS: свой HAL-драйвер `Kvak.driver`, ставится скриптом с правами администратора.

use super::{Error, State, Target, cf};
use crate::system::language;
use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const FEED_UID: &CStr = c"KvakFeed_UID";
const INSTALLED_DRIVER: &str = "/Library/Audio/Plug-Ins/HAL/Kvak.driver";
const DRIVER: &str = "Kvak.driver";
const NAME: &str = "Kvak Microphone";

/// Устройство по UID. Перечисление не годится: Feed скрытое.
fn device_by_uid(uid: &CStr) -> Option<u32> {
    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }
    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
    }
    const SYSTEM_OBJECT: u32 = 1;
    let address = Address {
        selector: u32::from_be_bytes(*b"uidd"), // kAudioHardwarePropertyTranslateUIDToDevice
        scope: u32::from_be_bytes(*b"glob"),
        element: 0,
    };
    // SAFETY: квалификатор это указатель на CFStringRef, ответ это AudioObjectID;
    // строку освобождаем после вызова.
    unsafe {
        let string = cf::CFStringCreateWithCString(std::ptr::null(), uid.as_ptr(), cf::UTF8);
        if string.is_null() {
            return None;
        }
        let mut device = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &address,
            size_of::<*const c_void>() as u32,
            (&raw const string).cast(),
            &mut size,
            (&raw mut device).cast(),
        );
        cf::CFRelease(string);
        (status == 0 && device != 0).then_some(device)
    }
}

pub fn detect() -> State {
    state_from(device_by_uid(FEED_UID).is_some(), Path::new(INSTALLED_DRIVER).exists())
}

fn state_from(device: bool, file: bool) -> State {
    match (device, file) {
        (true, _) => State::Ready {
            target: Target::CoreAudioUid(FEED_UID.to_string_lossy().into_owned()),
            name: NAME.into(),
        },
        (false, true) => State::NeedsRestart,
        (false, false) => State::Missing,
    }
}

pub fn install() -> Result<(), Error> {
    let dir = payload_dir("install.sh", true)?;
    let prompt = language().pick(
        "kvak устанавливает виртуальный микрофон Kvak Microphone.",
        "kvak is installing the Kvak Microphone virtual device.",
    );
    run_admin(&dir.script, &[&dir.dir.join(DRIVER)], prompt)?;
    wait_for(|| detect() != State::Missing && detect() != State::NeedsRestart);
    // Файл на месте без устройства: это NeedsRestart, его покажет detect().
    if detect() == State::Missing { Err(Error::DeviceNotAppeared) } else { Ok(()) }
}

pub fn uninstall() -> Result<(), Error> {
    let dir = payload_dir("uninstall.sh", false)?;
    let prompt = language().pick(
        "kvak удаляет виртуальный микрофон Kvak Microphone.",
        "kvak is removing the Kvak Microphone virtual device.",
    );
    run_admin(&dir.script, &[], prompt)?;
    wait_for(|| device_by_uid(FEED_UID).is_none());
    Ok(())
}

fn wait_for(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
}

struct Payload {
    dir: PathBuf,
    script: PathBuf,
}

fn payload_dir(script: &str, need_driver: bool) -> Result<Payload, Error> {
    let exe = std::env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .map_err(|error| Error::PayloadMissing(error.to_string()))?;
    let env = std::env::var_os("KVAK_DRIVER_DIR").map(PathBuf::from);
    find_payload(&exe, env.as_deref(), script, need_driver).ok_or_else(|| {
        let what = if need_driver { format!("{DRIVER} и {script}") } else { script.into() };
        Error::PayloadMissing(what)
    })
}

/// Сначала внутри .app, потом папка из переменной, потом репозиторий. Скрипт
/// запускается от root, поэтому по чужим папкам вверх от бинарника не ходим:
/// репозиторий опознаётся по Cargo.toml.
fn find_payload(exe: &Path, env: Option<&Path>, script: &str, need_driver: bool) -> Option<Payload> {
    let bundle = exe
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources"));
    let repo = exe.ancestors().find(|dir| dir.join("Cargo.toml").is_file());

    let mut candidates: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for dir in bundle.into_iter().chain(env.map(Path::to_path_buf)) {
        candidates.push((dir.clone(), vec![dir]));
    }
    if let Some(repo) = repo {
        let dist = repo.join("dist");
        // В репозитории собранный драйвер лежит в dist, а скрипты могут оставаться в исходниках.
        let scripts = vec![dist.clone(), repo.join("scripts"), repo.join("crates/driver")];
        candidates.push((dist, scripts));
    }

    candidates.into_iter().find_map(|(dir, script_dirs)| {
        if need_driver && !dir.join(DRIVER).is_dir() {
            return None;
        }
        let script = script_dirs.iter().map(|d| d.join(script)).find(|path| path.is_file())?;
        Some(Payload { dir, script })
    })
}

fn run_admin(script: &Path, args: &[&Path], prompt: &str) -> Result<(), Error> {
    let command = shell_command(script, args)?;
    let source = apple_script(&command, Some(prompt));
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", &source])
        .output()
        .map_err(|error| Error::Failed(error.to_string()))?;
    check_output(output.status.success(), &String::from_utf8_lossy(&output.stderr))
}

fn check_output(success: bool, stderr: &str) -> Result<(), Error> {
    if success {
        Ok(())
    } else if stderr.contains("(-128)") {
        Err(Error::Cancelled)
    } else {
        Err(Error::Failed(stderr.trim().to_owned()))
    }
}

/// Слово для /bin/sh: внутри одинарных кавычек особых символов нет.
fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

fn shell_command(script: &Path, args: &[&Path]) -> Result<String, Error> {
    let mut command = String::from("/bin/bash");
    for path in std::iter::once(&script).chain(args) {
        let path = path
            .to_str()
            .ok_or_else(|| Error::PayloadMissing(format!("путь не в UTF-8: {}", path.display())))?;
        command.push(' ');
        command.push_str(&shell_quote(path));
    }
    Ok(command)
}

/// Строковый литерал AppleScript.
fn apple_quote(text: &str) -> String {
    let escaped = text.replace('\\', r"\\").replace('"', "\\\"").replace('\n', r"\n").replace('\r', r"\r");
    format!("\"{escaped}\"")
}

/// `prompt` есть только у запуска с правами администратора.
fn apple_script(command: &str, prompt: Option<&str>) -> String {
    let mut source = format!("do shell script {}", apple_quote(command));
    if let Some(prompt) = prompt {
        source.push_str(&format!(" with prompt {} with administrator privileges", apple_quote(prompt)));
    }
    source
}

#[cfg(test)]
mod tests {
    use super::*;

    const NASTY: &str = "/tmp/Мои программы/it's \"kvak\" \\ $HOME `id`; rm -x\n.app/install.sh";

    #[test]
    fn command_is_quoted_for_shell() {
        let command = shell_command(Path::new("/a b/it's.sh"), &[Path::new("/d/Kvak.driver")]).unwrap();
        assert_eq!(command, r"/bin/bash '/a b/it'\''s.sh' '/d/Kvak.driver'");
    }

    #[test]
    fn command_is_quoted_for_applescript() {
        let source = apple_script(r#"echo 'a"b\c'"#, Some("Пароль \"kvak\""));
        assert_eq!(
            source,
            r#"do shell script "echo 'a\"b\\c'" with prompt "Пароль \"kvak\"" with administrator privileges"#
        );
    }

    /// Настоящий osascript и sh, но без прав администратора: путь должен дойти байт в байт.
    #[test]
    fn nasty_path_survives_osascript_and_shell() {
        let command = format!("printf %s {}", shell_quote(NASTY));
        let source = apple_script(&command, None);
        assert!(!source.contains("administrator"));
        // `without altering line endings`, иначе osascript заменит \n на \r в выводе.
        let output = Command::new("/usr/bin/osascript")
            .args(["-e", &format!("{source} without altering line endings")])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{NASTY}\n"));
    }

    /// Только компиляция скрипта: окно пароля не появляется и ничего не запускается.
    #[test]
    fn admin_script_compiles() {
        let out = std::env::temp_dir().join(format!("kvak-osa-{}.scpt", std::process::id()));
        let command = shell_command(Path::new(NASTY), &[]).unwrap();
        let status = Command::new("/usr/bin/osacompile")
            .args(["-e", &apple_script(&command, Some("kvak ставит микрофон"))])
            .arg("-o")
            .arg(&out)
            .status()
            .unwrap();
        let _ = std::fs::remove_file(out);
        assert!(status.success());
    }

    #[test]
    fn cancel_is_not_a_failure() {
        let stderr = "0:120: execution error: User canceled. (-128)\n";
        assert!(matches!(check_output(false, stderr), Err(Error::Cancelled)));
        assert!(matches!(check_output(false, "execution error: x (1)"), Err(Error::Failed(_))));
        assert!(check_output(true, "").is_ok());
    }

    #[test]
    fn states() {
        assert_eq!(state_from(false, false), State::Missing);
        assert_eq!(state_from(false, true), State::NeedsRestart);
        assert!(matches!(state_from(true, false), State::Ready { .. }));
    }

    #[test]
    fn hal_lookup_works() {
        // Встроенные динамики есть на любом ноутбуке; на машине без них проверять нечего.
        println!("BuiltInSpeakerDevice: {:?}", device_by_uid(c"BuiltInSpeakerDevice"));
        println!("KvakFeed_UID: {:?}", device_by_uid(FEED_UID));
        assert_eq!(device_by_uid(c"kvak-no-such-device"), None);
    }

    #[test]
    fn payload_search_order() {
        let root = std::env::temp_dir().join(format!("kvak-payload-{}", std::process::id()));
        let resources = root.join("Kvak.app/Contents/Resources");
        std::fs::create_dir_all(resources.join(DRIVER)).unwrap();
        std::fs::write(resources.join("install.sh"), "").unwrap();
        let exe = root.join("Kvak.app/Contents/MacOS/kvak");

        let found = find_payload(&exe, None, "install.sh", true).unwrap();
        assert_eq!(found.dir, resources);
        assert!(find_payload(&exe, None, "uninstall.sh", false).is_none());

        // Репозиторий: драйвер в dist, скрипт в scripts.
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("dist").join(DRIVER)).unwrap();
        std::fs::create_dir_all(repo.join("scripts")).unwrap();
        std::fs::write(repo.join("Cargo.toml"), "").unwrap();
        std::fs::write(repo.join("scripts/install.sh"), "").unwrap();
        let found = find_payload(&repo.join("target/debug/kvak"), None, "install.sh", true).unwrap();
        assert_eq!(found.dir, repo.join("dist"));
        assert_eq!(found.script, repo.join("scripts/install.sh"));

        std::fs::remove_dir_all(root).unwrap();
    }
}

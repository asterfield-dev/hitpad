// SPDX-License-Identifier: Apache-2.0
//! macOS: our own HAL driver `Hitpad.driver`, installed by a script with administrator rights.

use super::hal::{self, device_by_uid};
use super::{Error, Listeners, State, Target};
use std::ffi::{CStr, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const FEED_UID: &CStr = c"HitpadFeed_UID";
const MICROPHONE_UID: &CStr = c"HitpadMicrophone_UID";
const INSTALLED_DRIVER: &str = "/Library/Audio/Plug-Ins/HAL/Hitpad.driver";
const DRIVER: &str = "Hitpad.driver";
const NAME: &str = "Hitpad Microphone";
/// kAudioDevicePropertyDeviceIsRunningSomewhere
const RUNNING_SOMEWHERE: &[u8; 4] = b"gone";

/// Built in and not lying next to us: root runs exactly what the program was built with.
const INSTALL: &str = include_str!("../../../driver/install.sh");
const UNINSTALL: &str = include_str!("../../../driver/uninstall.sh");

/// The output of `shasum -a 256` over the files of the driver. scripts/bundle-macos.sh sets it;
/// a development build has none, and the authenticity of the driver is not checked.
const MANIFEST: Option<&str> = option_env!("HITPAD_DRIVER_MANIFEST");
const DRIVER_FILES: [&str; 3] =
    ["Contents/Info.plist", "Contents/MacOS/Hitpad", "Contents/_CodeSignature/CodeResources"];

pub fn detect() -> State {
    let installed = std::fs::metadata(INSTALLED_DRIVER).ok().map(|meta| meta.ctime());
    state_from(device_by_uid(FEED_UID).is_some(), installed, boot_time())
}

/// `installed`: when the bundle got into place.
fn state_from(device: bool, installed: Option<i64>, boot: i64) -> State {
    match installed {
        _ if device => State::Ready {
            target: Target::CoreAudioUid(FEED_UID.to_string_lossy().into_owned()),
            name: NAME.into(),
        },
        Some(time) if time >= boot => State::NeedsRestart,
        // The bundle survived a restart and there is no device: it is broken, and one more
        // restart will not help. Installing again will.
        _ => State::Missing,
    }
}

/// When the system booted, in Unix seconds. 0 if it does not say.
fn boot_time() -> i64 {
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            old: *mut c_void,
            old_size: *mut usize,
            new: *const c_void,
            new_size: usize,
        ) -> i32;
    }
    let mut time = [0i64; 2]; // struct timeval: seconds, then microseconds
    let mut size = size_of_val(&time);
    // SAFETY: the buffer is the size of a timeval, and its size is passed.
    let status = unsafe {
        sysctlbyname(c"kern.boottime".as_ptr(), (&raw mut time).cast(), &mut size, std::ptr::null(), 0)
    };
    if status == 0 { time[0] } else { 0 }
}

pub fn install(prompt: &str) -> Result<(), Error> {
    let driver = payload()?;
    let source = driver.to_str().ok_or_else(|| Error::PayloadMissing(driver.display().to_string()))?;
    let manifest = match MANIFEST {
        Some(manifest) => manifest.to_owned(),
        None => {
            eprintln!("hitpad: development build, installing an unverified driver from {source}");
            sums(&driver)?
        }
    };
    let mut args = vec![source];
    args.extend(pairs(&manifest).flat_map(|(sum, file)| [sum, file]));
    match run_admin(INSTALL, &args, prompt)? {
        // 3: the driver is in place, but the audio server did not come back. detect() reports the restart.
        (0 | 3, _) => {}
        (4, _) => return Err(Error::PayloadChanged),
        (_, reason) => return Err(Error::Failed(reason)),
    }
    wait_for(|| device_by_uid(FEED_UID).is_some());
    if detect() == State::Missing { Err(Error::DeviceNotAppeared) } else { Ok(()) }
}

pub fn uninstall(prompt: &str) -> Result<(), Error> {
    match run_admin(UNINSTALL, &[], prompt)? {
        (0, _) => {}
        (_, reason) => return Err(Error::Failed(reason)),
    }
    wait_for(|| device_by_uid(FEED_UID).is_none());
    Ok(())
}

/// Sums of what lies on disk: they do not catch a swap made before this moment, but the
/// script needs the same arguments as in the finished program.
fn sums(driver: &Path) -> Result<String, Error> {
    let output = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .args(DRIVER_FILES)
        .current_dir(driver)
        .output()
        .map_err(|error| Error::Failed(error.to_string()))?;
    if !output.status.success() {
        return Err(Error::PayloadMissing(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Lines of `<sum>  <file>`.
fn pairs(manifest: &str) -> impl Iterator<Item = (&str, &str)> {
    manifest.lines().filter_map(|line| line.split_once("  "))
}

pub fn listeners() -> Option<Listeners> {
    listeners_of(MICROPHONE_UID)
}

/// hitpad itself plays into the other device, Feed, so this one runs only while somebody reads it.
/// Core Audio reports the first who begins and the last who stops, in every version of macOS.
pub fn watch(mut tell: impl FnMut(Option<bool>)) {
    let (wake, woken) = channel();
    let wake: &'static Sender<()> = Box::leak(Box::new(wake));
    // The driver may be installed later, and a new audio server forgets who wanted to know:
    // kAudioHardwarePropertyDevices, kAudioHardwarePropertyServiceRestarted.
    let told_of_devices = [b"dev#", b"srst"].map(|what| hal::on_change(hal::SYSTEM, what, wake));
    loop {
        let device = device_by_uid(MICROPHONE_UID);
        // First ask to be told and then look: nothing falls in between.
        let told = told_of_devices == [true; 2]
            && device.is_none_or(|device| hal::on_change(device, RUNNING_SOMEWHERE, wake));
        tell(match device {
            _ if !told => None,
            // Nobody listens to what is not there.
            None => Some(false),
            Some(device) => hal::number(device, RUNNING_SOMEWHERE).map(|running| running != 0),
        });
        let _ = woken.recv();
        // One change often comes as several notices.
        woken.try_iter().for_each(drop);
    }
}

fn listeners_of(uid: &CStr) -> Option<Listeners> {
    // Usually nobody listens, and these two calls decide it all.
    let Some(device) = device_by_uid(uid) else { return Some(Listeners::default()) };
    if hal::number(device, RUNNING_SOMEWHERE)? == 0 {
        return Some(Listeners::default());
    }
    // kAudioHardwarePropertyProcessObjectList, macOS 14.2 and newer.
    let pids: Vec<i32> = hal::numbers(hal::SYSTEM, b"prs#", hal::GLOBAL)
        .into_iter()
        .filter(|&process| hal::number(process, b"piri") == Some(1)) // kAudioProcessPropertyIsRunningInput
        .filter(|&process| hal::numbers(process, b"pdv#", hal::INPUT).contains(&device)) // kAudioProcessPropertyDevices
        .filter_map(|process| hal::number(process, b"ppid")) // kAudioProcessPropertyPID
        .map(|pid| pid as i32)
        .collect();
    if pids.is_empty() {
        // The device runs, but the system did not say who opened it: an old macOS,
        // or the program took it inside an aggregate device.
        return Some(Listeners { count: 1, names: Vec::new() });
    }
    let me = std::process::id() as i32;
    Some(Listeners::collect(pids.into_iter().filter(|&pid| pid != me).map(|pid| program(&executable(pid)?))))
}

fn executable(pid: i32) -> Option<PathBuf> {
    unsafe extern "C" {
        fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    }
    let mut buffer = [0u8; 4096]; // PROC_PIDPATHINFO_MAXSIZE
    // SAFETY: the buffer size is passed, the answer is the path length without a final zero.
    let length = unsafe { proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let path = buffer.get(..usize::try_from(length).ok()?)?;
    (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path)))
}

/// A helper process deep inside the .app opens the microphone, and the person knows
/// the name of the outermost one. Safari hides it in the system WebKit.
fn program(path: &Path) -> Option<String> {
    if path.components().any(|part| part.as_os_str() == "WebKit.framework") {
        return Some("Safari".into());
    }
    let bundle = path.ancestors().filter(|dir| dir.extension().is_some_and(|ext| ext == "app")).last();
    let name = match bundle {
        Some(bundle) => bundle.file_stem(),
        None => path.file_name(),
    };
    Some(name?.to_string_lossy().into_owned())
}

fn wait_for(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn payload() -> Result<PathBuf, Error> {
    let exe = std::env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .map_err(|error| Error::PayloadMissing(error.to_string()))?;
    // The finished program installs only its own driver, whatever the environment says.
    let env = if cfg!(debug_assertions) { std::env::var_os("HITPAD_DRIVER_DIR") } else { None };
    find_payload(&exe, env.as_deref().map(Path::new)).ok_or_else(|| Error::PayloadMissing(DRIVER.into()))
}

/// First inside the .app, then the folder from the variable, then dist of the repository:
/// it is known by Cargo.toml.
fn find_payload(exe: &Path, env: Option<&Path>) -> Option<PathBuf> {
    let bundle = exe
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources"));
    let repo = exe.ancestors().find(|dir| dir.join("Cargo.toml").is_file()).map(|repo| repo.join("dist"));
    let dirs = [bundle, env.map(Path::to_path_buf), repo];
    dirs.into_iter().flatten().map(|dir| dir.join(DRIVER)).find(|driver| driver.is_dir())
}

/// The exit code of the script and its last words.
fn run_admin(script: &str, args: &[&str], prompt: &str) -> Result<(i32, String), Error> {
    let source = apple_script(&shell_command(script, args), Some(prompt));
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", &source])
        .output()
        .map_err(|error| Error::Failed(error.to_string()))?;
    if output.status.success() {
        return Ok((0, String::new()));
    }
    match script_error(&String::from_utf8_lossy(&output.stderr)) {
        (-128, _) => Err(Error::Cancelled),
        result => Ok(result),
    }
}

/// From `0:120: execution error: words of the script (3)`.
fn script_error(stderr: &str) -> (i32, String) {
    let text = stderr.trim();
    let text = text.split_once("execution error: ").map_or(text, |(_, text)| text);
    let coded = text.strip_suffix(')').and_then(|text| text.rsplit_once(" ("));
    match coded.and_then(|(text, code)| Some((code.parse().ok()?, text.to_owned()))) {
        Some(result) => result,
        None => (1, text.to_owned()),
    }
}

/// A word for /bin/sh: there are no special characters inside single quotes.
fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// The environment is clean: else root would run a foreign file through BASH_ENV. Without
/// `-p` bash would drop the rights if the real user stayed the same.
fn shell_command(script: &str, args: &[&str]) -> String {
    let mut command = format!("/usr/bin/env -i /bin/bash -p -c {} hitpad", shell_quote(script));
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(arg));
    }
    command
}

/// An AppleScript string literal.
fn apple_quote(text: &str) -> String {
    let escaped = text.replace('\\', r"\\").replace('"', "\\\"").replace('\n', r"\n").replace('\r', r"\r");
    format!("\"{escaped}\"")
}

/// Only the run with administrator rights has a `prompt`.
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

    const NASTY: &str = "/tmp/Мои программы/it's \"hitpad\" \\ $HOME `id`; rm -x\n.app/Hitpad.driver";

    #[test]
    fn command_is_quoted_for_shell() {
        let command = shell_command("echo \"$1\"\n", &["/a b/it's"]);
        let expected = "/usr/bin/env -i /bin/bash -p -c 'echo \"$1\"\n' hitpad '/a b/it'\\''s'";
        assert_eq!(command, expected);
    }

    #[test]
    fn command_is_quoted_for_applescript() {
        let source = apple_script(r#"echo 'a"b\c'"#, Some("Пароль \"hitpad\""));
        assert_eq!(
            source,
            r#"do shell script "echo 'a\"b\\c'" with prompt "Пароль \"hitpad\"" with administrator privileges"#
        );
    }

    /// A real osascript and sh, but with no administrator rights: the path must arrive byte for byte.
    #[test]
    fn nasty_path_survives_osascript_and_shell() {
        let command = shell_command("printf %s \"$1\"\n", &[NASTY]);
        let source = apple_script(&command, None);
        assert!(!source.contains("administrator"));
        // `without altering line endings`, else osascript replaces \n with \r in the output.
        let output = Command::new("/usr/bin/osascript")
            .args(["-e", &format!("{source} without altering line endings")])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{NASTY}\n"));
    }

    /// Only compiles the script: no password window appears and nothing runs.
    #[test]
    fn admin_script_compiles() {
        let out = std::env::temp_dir().join(format!("hitpad-osa-{}.scpt", std::process::id()));
        let command = shell_command(INSTALL, &[NASTY]);
        let status = Command::new("/usr/bin/osacompile")
            .args(["-e", &apple_script(&command, Some("hitpad ставит микрофон"))])
            .arg("-o")
            .arg(&out)
            .status()
            .unwrap();
        let _ = std::fs::remove_file(out);
        assert!(status.success());
    }

    #[test]
    fn script_errors() {
        let error = |stderr| script_error(stderr);
        assert_eq!(error("0:120: execution error: User canceled. (-128)\n"), (-128, "User canceled.".into()));
        assert_eq!(error("0:9: execution error: a (b)\nc (4)\n"), (4, "a (b)\nc".into()));
        assert_eq!(error("osascript: no such thing\n"), (1, "osascript: no such thing".into()));
    }

    #[test]
    fn states() {
        assert_eq!(state_from(false, None, 100), State::Missing);
        assert_eq!(state_from(false, Some(150), 100), State::NeedsRestart);
        assert_eq!(state_from(false, Some(50), 100), State::Missing, "a restart did not help already");
        assert!(matches!(state_from(true, Some(50), 100), State::Ready { .. }));
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
        assert!((1_600_000_000..now).contains(&boot_time()), "{}", boot_time());
    }

    #[test]
    fn helpers_are_named_after_their_app() {
        let named = |path: &str| program(Path::new(path)).unwrap();
        let helper =
            "Discord.app/Contents/Frameworks/Discord Helper (Renderer).app/Contents/MacOS/Discord Helper";
        assert_eq!(named(&format!("/Applications/{helper}")), "Discord");
        assert_eq!(named("/opt/homebrew/bin/ffmpeg"), "ffmpeg");
        let webkit =
            "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.GPU.xpc";
        assert_eq!(named(&format!("{webkit}/Contents/MacOS/com.apple.WebKit.GPU")), "Safari");
        assert_eq!(executable(std::process::id() as i32).as_deref(), std::env::current_exe().ok().as_deref());
    }

    /// Live: `cargo test -p hitpad-platform ears -- --ignored --nocapture` while somebody
    /// listens to the built-in microphone.
    #[test]
    #[ignore = "needs a person at the microphone"]
    fn ears() {
        // The first call in a process also connects to the HAL, so look at the time of the second one.
        for uid in [c"BuiltInMicrophoneDevice", c"BuiltInMicrophoneDevice", MICROPHONE_UID] {
            let start = Instant::now();
            println!("{uid:?}: {:?} in {:?}", listeners_of(uid), start.elapsed());
        }
    }

    #[test]
    fn hal_lookup_works() {
        // Every laptop has built-in speakers; on a machine without them there is nothing to check.
        println!("BuiltInSpeakerDevice: {:?}", device_by_uid(c"BuiltInSpeakerDevice"));
        println!("HitpadFeed_UID: {:?}", device_by_uid(FEED_UID));
        assert_eq!(device_by_uid(c"hitpad-no-such-device"), None);
    }

    #[test]
    fn payload_search_order() {
        let root = std::env::temp_dir().join(format!("hitpad-payload-{}", std::process::id()));
        let (app, env, repo) = (root.join("repo/Hitpad.app/Contents"), root.join("env"), root.join("repo"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("Cargo.toml"), "").unwrap();
        let exe = app.join("MacOS/hitpad");
        assert_eq!(find_payload(&exe, Some(&env)), None);
        // From the last place to the first.
        for dir in [repo.join("dist"), env.clone(), app.join("Resources")] {
            std::fs::create_dir_all(dir.join(DRIVER)).unwrap();
            assert_eq!(find_payload(&exe, Some(&env)), Some(dir.join(DRIVER)));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The install script without root: other folders, and `id`, `chown` and all that touches
    /// the audio server are replaced.
    struct Sandbox {
        root: PathBuf,
        driver: PathBuf,
    }

    impl Sandbox {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("hitpad-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for dir in ["bin", "hal", "closet"] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            let pid = root.join("pid").display().to_string();
            for (tool, body) in [
                ("id", "echo 0".into()),
                ("chown", "exit 0".into()),
                ("pgrep", format!("cat '{pid}'")),
                ("killall", format!("echo $$ > '{pid}'")),
            ] {
                let path = root.join("bin").join(tool);
                std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            }
            std::fs::write(&pid, "1").unwrap();
            let driver = root.join("it's $HOME").join(DRIVER);
            let sandbox = Self { root, driver };
            sandbox.build("1");
            sandbox
        }

        /// A real signed bundle, only with /usr/bin/true in place of the driver.
        fn build(&self, version: &str) {
            let contents = self.driver.join("Contents");
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::copy("/usr/bin/true", contents.join("MacOS/Hitpad")).unwrap();
            let plist = format!(
                "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Hitpad</string>\
                 <key>CFBundleIdentifier</key><string>dev.asterfield.hitpad.driver</string>\
                 <key>CFBundleVersion</key><string>{version}</string></dict></plist>"
            );
            std::fs::write(contents.join("Info.plist"), plist).unwrap();
            let mut codesign = Command::new("/usr/bin/codesign");
            assert!(codesign.args(["-f", "-s", "-"]).arg(&self.driver).output().unwrap().status.success());
        }

        fn install(&self, manifest: &str) -> (i32, String) {
            let mut script = INSTALL.to_owned();
            for (line, folder) in [
                ("PATH=/usr/bin:", "bin"),
                ("hal=/Library/Audio/Plug-Ins/HAL", "hal"),
                ("closet=/private/var/root", "closet"),
            ] {
                assert_eq!(script.matches(&format!("\n{line}")).count(), 1, "{line}");
                let (name, rest) = line.split_once('=').unwrap();
                let rest = if name == "PATH" { format!(":{rest}") } else { String::new() };
                let replacement = format!("\n{name}={}{rest}", self.root.join(folder).display());
                script = script.replace(&format!("\n{line}"), &replacement);
            }
            let mut args = vec![self.driver.to_str().unwrap()];
            args.extend(pairs(manifest).flat_map(|(sum, file)| [sum, file]));
            let source = apple_script(&shell_command(&script, &args), None);
            let output = Command::new("/usr/bin/osascript").args(["-e", &source]).output().unwrap();
            assert_eq!(std::fs::read_dir(self.root.join("closet")).unwrap().count(), 0, "rubbish was left");
            match output.status.success() {
                true => (0, String::new()),
                false => script_error(&String::from_utf8_lossy(&output.stderr)),
            }
        }

        fn installed(&self) -> PathBuf {
            self.root.join("hal").join(DRIVER)
        }

        fn version(&self) -> Option<String> {
            let plist = std::fs::read_to_string(self.installed().join("Contents/Info.plist")).ok()?;
            let version = plist.split_once("CFBundleVersion</key><string>")?.1;
            Some(version.split_once('<')?.0.to_owned())
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let hal = self.root.join("hal");
            let _ = std::fs::set_permissions(hal, std::os::unix::fs::PermissionsExt::from_mode(0o755));
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn script_installs_and_updates() {
        let sandbox = Sandbox::new("install");
        // ACLs and rights open to all on the source must not move over.
        let binary = sandbox.driver.join(DRIVER_FILES[1]);
        let chmod =
            |mode| assert!(Command::new("/bin/chmod").args(mode).arg(&binary).status().unwrap().success());
        chmod(&["+a", "everyone allow write"][..]);
        chmod(&["777"]);
        assert_eq!(sandbox.install(&sums(&sandbox.driver).unwrap()), (0, String::new()));
        assert_eq!(sandbox.version().as_deref(), Some("1"));
        let listing =
            Command::new("/bin/ls").args(["-le"]).arg(sandbox.installed().join(DRIVER_FILES[1])).output();
        let listing = String::from_utf8(listing.unwrap().stdout).unwrap();
        assert!(listing.starts_with("-rwxr-xr-x") && listing.lines().count() == 1, "{listing}");

        // An extra file of the source does not get into the new copy, nothing is left of the old one.
        std::fs::write(sandbox.installed().join("old"), "").unwrap();
        sandbox.build("2");
        let manifest = sums(&sandbox.driver).unwrap();
        std::fs::write(sandbox.driver.join("Contents/extra"), "").unwrap();
        assert_eq!(sandbox.install(&manifest), (0, String::new()));
        assert_eq!(sandbox.version().as_deref(), Some("2"));
        assert!(!sandbox.installed().join("old").exists());
        assert!(!sandbox.installed().join("Contents/extra").exists());
    }

    #[test]
    fn script_failures_keep_the_old_driver() {
        let sandbox = Sandbox::new("refuse");
        let old = sums(&sandbox.driver).unwrap();
        assert_eq!(sandbox.install(&old).0, 0);
        sandbox.build("2");
        let new = sums(&sandbox.driver).unwrap();
        // The driver was swapped: the sums in the program are from another build.
        let (code, reason) = sandbox.install(&old);
        assert_eq!((code, reason.contains("does not match")), (4, true), "{reason}");
        assert_eq!(sandbox.version().as_deref(), Some("1"));
        // Unsigned: the file with the sums of resources is not in the list.
        let (code, reason) = sandbox.install(new.rsplit_once('\n').unwrap().0.rsplit_once('\n').unwrap().0);
        assert_eq!((code, reason.contains("signature")), (2, true), "{reason}");
        assert_eq!(sandbox.version().as_deref(), Some("1"));
        // An empty list.
        assert_eq!(sandbox.install("").0, 1);
        // A file is missing.
        std::fs::remove_file(sandbox.driver.join(DRIVER_FILES[1])).unwrap();
        assert_eq!(sandbox.install(&new).0, 2);
        assert_eq!(sandbox.version().as_deref(), Some("1"));
        // The driver folder cannot be written to.
        sandbox.build("2");
        let hal = sandbox.root.join("hal");
        std::fs::set_permissions(hal, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
        assert_eq!(sandbox.install(&new).0, 2);
        assert_eq!(sandbox.version().as_deref(), Some("1"));
    }

    /// The second rename failed: the previous driver comes back.
    #[test]
    fn script_rolls_back() {
        let sandbox = Sandbox::new("rollback");
        assert_eq!(sandbox.install(&sums(&sandbox.driver).unwrap()).0, 0);
        sandbox.build("2");
        let mv = sandbox.root.join("bin/mv");
        std::fs::write(&mv, "#!/bin/sh\ncase $1 in */new/*) exit 1;; esac\nexec /bin/mv \"$@\"\n").unwrap();
        std::fs::set_permissions(&mv, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(sandbox.install(&sums(&sandbox.driver).unwrap()).0, 2);
        assert_eq!(sandbox.version().as_deref(), Some("1"));
    }
}

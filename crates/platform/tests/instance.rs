//! Живые проверки: настоящий сокет и настоящие отдельные процессы.

use kvak_platform::instance::{Acquired, Command, Error, Reply, Server, acquire_in, send_in};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        // /tmp, а не TMPDIR: путь сокета на macOS ограничен сотней байт.
        let base = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let dir = base.join(format!("kvak-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn primary(dir: &Path) -> Server {
    let Acquired::Primary(primary) = acquire_in(dir).unwrap() else { panic!("уже занято") };
    primary
        .serve(|command| match command {
            Command::Play(name) => Reply::ok(format!("играю {name}")),
            Command::List => Reply::ok("1 horn\n2 quack"),
            _ => Reply::ok(""),
        })
        .unwrap()
}

/// Вспомогательный «тест»: тело второго процесса. Без переменной ничего не делает.
#[test]
fn child_process() {
    let Ok(dir) = std::env::var("KVAK_TEST_CHILD") else { return };
    let dir = PathBuf::from(dir);
    // Ждём общего сигнала, чтобы участники гонки стартовали разом.
    while !dir.join("go").exists() {
        std::thread::sleep(Duration::from_millis(1));
    }
    match acquire_in(&dir).unwrap() {
        Acquired::Primary(primary) => {
            let server = primary.serve(|_| Reply::ok("child")).unwrap();
            std::fs::write(dir.join(format!("won-{}", std::process::id())), "").unwrap();
            while !dir.join("quit").exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(server);
        }
        Acquired::Running => {
            let reply = send_in(&dir, &Command::Show).unwrap();
            assert_eq!(reply.text, "child");
            std::fs::write(dir.join(format!("lost-{}", std::process::id())), "").unwrap();
        }
    }
}

fn spawn_child(dir: &Path) -> Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child_process", "--exact", "--nocapture"])
        .env("KVAK_TEST_CHILD", dir)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "не дождались: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn count(dir: &Path, prefix: &str) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .count()
}

#[test]
fn second_instance_sends_commands() {
    let dir = TempDir::new("send");
    assert!(matches!(send_in(&dir.0, &Command::Show), Err(Error::NotRunning)));
    let server = primary(&dir.0);
    assert!(matches!(acquire_in(&dir.0).unwrap(), Acquired::Running));
    let reply = send_in(&dir.0, &Command::Play("два слова".into())).unwrap();
    assert_eq!(reply, Reply::ok("играю два слова"));
    assert_eq!(send_in(&dir.0, &Command::List).unwrap().text, "1 horn\n2 quack");
    drop(server);
    assert!(!dir.0.join("kvak.sock").exists());
    // После выхода первого место свободно.
    assert!(matches!(acquire_in(&dir.0).unwrap(), Acquired::Primary(_)));
}

#[test]
fn race_has_one_winner() {
    for round in 0..5 {
        let dir = TempDir::new(&format!("race{round}"));
        let mut children: Vec<Child> = (0..6).map(|_| spawn_child(&dir.0)).collect();
        std::fs::write(dir.0.join("go"), "").unwrap();
        wait_for("пять проигравших", || count(&dir.0, "lost-") == 5);
        assert_eq!(count(&dir.0, "won-"), 1);
        std::fs::write(dir.0.join("quit"), "").unwrap();
        for child in &mut children {
            assert!(child.wait().unwrap().success());
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use kvak_platform::instance::Switch;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    #[test]
    fn orphan_socket_is_replaced() {
        let dir = TempDir::new("orphan");
        std::fs::write(dir.0.join("go"), "").unwrap();
        let mut child = spawn_child(&dir.0);
        wait_for("первый экземпляр", || count(&dir.0, "won-") == 1);
        // SIGKILL: деструкторы не выполняются, сокет и файл блокировки остаются.
        child.kill().unwrap();
        child.wait().unwrap();
        let socket = dir.0.join("kvak.sock");
        assert!(socket.exists());
        let server = primary(&dir.0);
        assert_eq!(std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(send_in(&dir.0, &Command::Mic(Switch::On)).unwrap().ok);
        drop(server);
    }

    #[test]
    fn garbage_and_silent_clients_do_not_break_the_server() {
        let dir = TempDir::new("garbage");
        let server = primary(&dir.0);
        let socket = dir.0.join("kvak.sock");
        let raw = |bytes: &[u8]| {
            let mut stream = UnixStream::connect(&socket).unwrap();
            // Сервер вправе закрыть соединение, не дочитав.
            let _ = stream.write_all(bytes);
            let mut reply = String::new();
            let _ = stream.read_to_string(&mut reply);
            reply
        };
        assert!(raw(b"format c:\n").contains("\"ok\":false"));
        assert!(raw(b"{\"cmd\":\n").contains("\"ok\":false"));
        assert!(raw(b"play horn\n").contains("horn"));
        raw(&[0xff, 0xfe, b'\n']);
        raw(&vec![b'a'; 100_000]);
        drop(UnixStream::connect(&socket).unwrap());

        // Молчуны занимают все места на секунду, потом сервер снова отвечает.
        let silent: Vec<_> = (0..32).map(|_| UnixStream::connect(&socket).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(1300));
        assert!(send_in(&dir.0, &Command::Status).unwrap().ok);
        drop(silent);
        drop(server);
    }

    #[test]
    fn long_home_path_still_works() {
        let dir = TempDir::new("long");
        let deep = dir.0.join("очень-длинное-имя-папки".repeat(4));
        let server = primary(&deep);
        assert!(send_in(&deep, &Command::Show).unwrap().ok);
        drop(server);
    }
}

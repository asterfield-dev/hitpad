// SPDX-License-Identifier: Apache-2.0
//! Live checks: a real socket and real processes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use hitpad_platform::instance::{
    Acquired, Answer, Command, Error, Failure, Server, acquire_in, call_in, is_running_in,
};
use serde_json::{Value, json};

const PATIENCE: Option<Duration> = Some(Duration::from_secs(5));

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        // /tmp and not TMPDIR: the path of a socket has room for a hundred bytes on macOS.
        let base = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let dir = base.join(format!("hitpad-test-{}-{name}", std::process::id()));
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

fn serve(dir: &Path, answer: impl Fn(Command) -> Answer + Send + Sync + 'static) -> Server {
    let Acquired::Primary(primary) = acquire_in(dir).unwrap() else { panic!("taken already") };
    primary.serve(move |request, peer| peer.answer(&answer(request.command))).unwrap()
}

fn primary(dir: &Path) -> Server {
    serve(dir, |command| match command {
        Command::Play { sound, .. } => Ok(json!({ "played": sound })),
        Command::Quit => Err(Failure::new("failed", "no")),
        _ => Ok(Value::Null),
    })
}

fn ask(dir: &Path, words: &[&str]) -> Result<Value, Error> {
    let args: Vec<OsString> = words.iter().map(Into::into).collect();
    let line = call_in(dir, &args, false)?.next(PATIENCE)?;
    Ok(serde_json::from_str(&line).unwrap())
}

#[cfg(unix)]
fn works(dir: &Path) -> bool {
    ask(dir, &["show"]).unwrap()["ok"] == true
}

/// Not a test but the body of the second process. Without the variable it does nothing.
#[test]
fn child_process() {
    let Ok(dir) = std::env::var("HITPAD_TEST_CHILD") else { return };
    let dir = PathBuf::from(dir);
    // One signal for all, so that they race.
    while !dir.join("go").exists() {
        std::thread::sleep(Duration::from_millis(1));
    }
    match acquire_in(&dir).unwrap() {
        Acquired::Primary(primary) => {
            let server = primary.serve(|_, peer| peer.answer(&Ok("child".into()))).unwrap();
            std::fs::write(dir.join(format!("won-{}", std::process::id())), "").unwrap();
            while !dir.join("quit").exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(server);
        }
        Acquired::Running => {
            assert_eq!(ask(&dir, &["show"]).unwrap()["data"], "child");
            std::fs::write(dir.join(format!("lost-{}", std::process::id())), "").unwrap();
        }
    }
}

fn spawn_child(dir: &Path) -> Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child_process", "--exact", "--nocapture"])
        .env("HITPAD_TEST_CHILD", dir)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain: {what}");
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
    assert!(matches!(ask(&dir.0, &["show"]), Err(Error::NotRunning)));
    let server = primary(&dir.0);
    assert!(is_running_in(&dir.0));
    assert!(matches!(acquire_in(&dir.0).unwrap(), Acquired::Running));
    let answer = ask(&dir.0, &["play", "два слова", "--me"]).unwrap();
    assert_eq!(answer, json!({"ok": true, "data": {"played": "два слова"}}));
    assert_eq!(ask(&dir.0, &["quit"]).unwrap()["error"]["message"], "no");
    let wrong = ask(&dir.0, &["paly", "horn"]).unwrap();
    assert_eq!(
        (&wrong["error"]["code"], &wrong["error"]["hint"]),
        (&json!("usage"), &json!("hitpad help play"))
    );
    drop(server);
    assert!(!dir.0.join("hitpad.sock").exists());
    // A test beside this one starts a process, and until that is up it holds what we had open.
    wait_for("the lock to go", || !is_running_in(&dir.0));
    // The place is free again.
    assert!(matches!(acquire_in(&dir.0).unwrap(), Acquired::Primary(_)));
}

/// Asking whether hitpad runs takes the lock for a moment. The one that starts right then must
/// not give up.
#[test]
fn asking_does_not_stop_a_start() {
    let dir = TempDir::new("asking");
    drop(acquire_in(&dir.0).unwrap());
    let (stop, stopped) = mpsc::channel::<()>();
    let folder = dir.0.clone();
    let asking = std::thread::spawn(move || {
        while stopped.try_recv() == Err(mpsc::TryRecvError::Empty) {
            is_running_in(&folder);
        }
    });
    for round in 0..200 {
        assert!(matches!(acquire_in(&dir.0).unwrap(), Acquired::Primary(_)), "round {round}");
    }
    drop(stop);
    asking.join().unwrap();
}

#[test]
fn many_lines_and_a_client_that_left() {
    let dir = TempDir::new("lines");
    let (left, noticed) = mpsc::channel();
    let Acquired::Primary(primary) = acquire_in(&dir.0).unwrap() else { panic!("taken already") };
    let server = primary
        .serve(move |_, peer| {
            for id in 0..3 {
                peer.send(&json!({"event": "stopped", "id": id}).to_string()).unwrap();
            }
            while !peer.is_gone() {
                std::thread::sleep(Duration::from_millis(5));
            }
            left.send(()).unwrap();
        })
        .unwrap();
    let mut call = call_in(&dir.0, &["watch".into()], false).unwrap();
    for id in 0..3 {
        let line: Value = serde_json::from_str(&call.next(PATIENCE).unwrap()).unwrap();
        assert_eq!(line["id"], id);
    }
    assert!(matches!(call.next(Some(Duration::from_millis(50))), Err(Error::Timeout)));
    assert!(noticed.try_recv().is_err());
    drop(call);
    noticed.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(server);
}

/// Who is turned away is told so. Silence means that hitpad is closing, and then the other side
/// starts a new one.
#[test]
fn too_many_clients_get_a_word() {
    let dir = TempDir::new("crowd");
    let Acquired::Primary(primary) = acquire_in(&dir.0).unwrap() else { panic!("taken already") };
    let server = primary
        .serve(|_, peer| {
            peer.send("{}").unwrap();
            while !peer.is_gone() {
                std::thread::sleep(Duration::from_millis(5));
            }
        })
        .unwrap();
    let watch = || {
        let mut call = call_in(&dir.0, &["watch".into()], false).unwrap();
        let line: Value = serde_json::from_str(&call.next(PATIENCE).unwrap()).unwrap();
        (call, line)
    };
    let crowd: Vec<_> = (0..16).map(|_| watch()).collect();
    assert!(crowd.iter().all(|(_, line)| *line == json!({})));
    let (_, line) = watch();
    assert_eq!(line["error"]["code"], "busy", "{line}");
    drop(crowd);
    wait_for("a free place", || watch().1 == json!({}));
    drop(server);
}

#[test]
fn a_request_has_a_limit() {
    let dir = TempDir::new("limit");
    let server = primary(&dir.0);
    let long = "a".repeat(2 << 20);
    assert!(matches!(ask(&dir.0, &["play", &long]), Err(Error::TooLong)));
    let long = "a".repeat(1 << 19);
    assert_eq!(ask(&dir.0, &["play", &long]).unwrap()["data"]["played"], long);
    drop(server);
}

#[test]
fn race_has_one_winner() {
    for round in 0..5 {
        let dir = TempDir::new(&format!("race{round}"));
        let mut children: Vec<Child> = (0..6).map(|_| spawn_child(&dir.0)).collect();
        std::fs::write(dir.0.join("go"), "").unwrap();
        wait_for("five that lost", || count(&dir.0, "lost-") == 5);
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
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    #[test]
    fn orphan_socket_is_replaced() {
        let dir = TempDir::new("orphan");
        std::fs::write(dir.0.join("go"), "").unwrap();
        let mut child = spawn_child(&dir.0);
        wait_for("the first one", || count(&dir.0, "won-") == 1);
        // SIGKILL: nothing is cleaned up, the socket and the lock file stay.
        child.kill().unwrap();
        child.wait().unwrap();
        let socket = dir.0.join("hitpad.sock");
        assert!(socket.exists());
        assert!(matches!(ask(&dir.0, &["show"]), Err(Error::NotRunning)));
        let server = primary(&dir.0);
        assert_eq!(std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(works(&dir.0));
        drop(server);
    }

    #[test]
    fn garbage_and_silent_clients_do_not_break_the_server() {
        let dir = TempDir::new("garbage");
        let server = primary(&dir.0);
        let socket = dir.0.join("hitpad.sock");
        let raw = |bytes: &[u8]| {
            let mut stream = UnixStream::connect(&socket).unwrap();
            // The server may close before it has read all.
            let _ = stream.write_all(bytes);
            let mut reply = String::new();
            let _ = stream.read_to_string(&mut reply);
            reply
        };
        for refused in ["format c:\n", "{\"args\":\n", "{\"args\":[]}\n", "{\"args\":[[-1]]}\n", "[]\n", "\n"]
        {
            assert!(raw(refused.as_bytes()).starts_with("{\"ok\":false,"), "{refused}");
        }
        assert!(raw(b"play \"big horn\"\n").contains("big horn"));
        assert_eq!(raw(&[0xff, 0xfe, b'\n']), "");
        assert_eq!(raw(&vec![b'a'; 3 << 20]), "");
        drop(UnixStream::connect(&socket).unwrap());

        // The silent ones hold all places for a second, then the server answers again.
        let silent: Vec<_> = (0..32).map(|_| UnixStream::connect(&socket).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(1300));
        assert!(works(&dir.0));
        drop(silent);
        drop(server);
    }

    /// Who sends byte by byte holds a place no longer than who says nothing.
    #[test]
    fn a_slow_client_is_turned_away() {
        let dir = TempDir::new("slow");
        let server = primary(&dir.0);
        let mut stream = UnixStream::connect(dir.0.join("hitpad.sock")).unwrap();
        let start = Instant::now();
        while stream.write_all(b"a").is_ok() {
            assert!(start.elapsed() < Duration::from_secs(4), "still read");
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(server);
    }

    /// `bind` fails on exFAT and FAT. Here a folder with the name of the socket is in its way.
    #[test]
    fn folder_without_sockets_still_works() {
        let dir = TempDir::new("exfat");
        std::fs::create_dir_all(dir.0.join("hitpad.sock/x")).unwrap();
        let server = primary(&dir.0);
        assert!(matches!(acquire_in(&dir.0).unwrap(), Acquired::Running));
        assert!(works(&dir.0));
        drop(server);
        assert!(matches!(ask(&dir.0, &["show"]), Err(Error::NotRunning)));
    }

    #[test]
    fn files_keep_their_names() {
        use std::os::unix::ffi::OsStringExt;
        let dir = TempDir::new("names");
        let names = [b"/a/\xff.mp3".to_vec(), b"/a/two\nlines.mp3".to_vec()].map(OsString::from_vec);
        let expected: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        let server = serve(&dir.0, move |command| match command {
            Command::Open(files) if files == expected => Ok("the same".into()),
            other => Err(Failure::new("failed", format!("{other:?}"))),
        });
        let args: Vec<OsString> = std::iter::once("open".into()).chain(names).collect();
        let line = call_in(&dir.0, &args, false).unwrap().next(PATIENCE).unwrap();
        assert_eq!(line, r#"{"ok":true,"data":"the same"}"#);
        drop(server);
    }

    #[test]
    fn long_home_path_still_works() {
        let dir = TempDir::new("long");
        let deep = dir.0.join("очень-длинное-имя-папки".repeat(4));
        let server = primary(&deep);
        assert!(works(&deep));
        drop(server);
    }
}

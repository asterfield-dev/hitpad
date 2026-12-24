//! Один экземпляр и управление из командной строки.
//!
//! Кто взял файл-блокировку, тот первый: он слушает Unix-сокет (на Windows TCP
//! на 127.0.0.1) до выхода. Остальные передают ему команду.

mod cli;
mod protocol;
#[cfg_attr(windows, path = "tcp.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod transport;

pub use cli::{ArgsError, Cli, help, parse_args};
pub use protocol::{Command, Reply, Switch};

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use transport::{Listener, Stream};

const TIMEOUT: Duration = Duration::from_secs(1);
/// Хватит на сотню путей в `add`.
const MAX_REQUEST: u64 = 64 * 1024;
/// Список большой библиотеки длиннее запроса.
const MAX_REPLY: u64 = 1 << 20;
/// Больше одновременных клиентов взяться неоткуда, а чужие не должны плодить потоки.
const MAX_CLIENTS: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("kvak не запущен")]
    NotRunning,
    #[error("kvak не ответил за секунду")]
    Timeout,
    #[error("kvak ответил непонятно")]
    BadReply,
    #[error("Не удалось связаться с kvak: {0}")]
    Io(#[from] io::Error),
}

pub enum Acquired {
    /// Мы первые.
    Primary(Primary),
    /// Уже есть работающий: ему можно послать команду.
    Running,
}

/// Право быть единственным. Команды, присланные до `serve`, ждут в очереди.
pub struct Primary {
    // Порядок полей: сначала закрывается сокет, блокировка отпускается последней.
    listener: Listener,
    lock: File,
}

pub fn acquire() -> Result<Acquired, Error> {
    acquire_in(&crate::paths::runtime_dir())
}

pub fn acquire_in(dir: &Path) -> Result<Acquired, Error> {
    create_private_dir(dir)?;
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("instance.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Acquired::Running),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    Ok(match Listener::bind(dir)? {
        Some(listener) => Acquired::Primary(Primary { listener, lock }),
        None => Acquired::Running,
    })
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Отправляет команду работающему экземпляру и ждёт ответ.
pub fn send(command: &Command) -> Result<Reply, Error> {
    send_in(&crate::paths::runtime_dir(), command)
}

pub fn send_in(dir: &Path, command: &Command) -> Result<Reply, Error> {
    let deadline = Instant::now() + TIMEOUT;
    // Первый экземпляр мог взять блокировку, но ещё не открыть сокет.
    let (mut stream, token) = loop {
        match transport::connect(dir) {
            Ok(connected) => break connected,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err(Error::NotRunning),
        }
    };
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(command.encode(token.as_deref()).as_bytes())?;
    let line = read_line(&mut stream, deadline, MAX_REPLY)?;
    Reply::decode(&line).ok_or(Error::BadReply)
}

/// Строка не длиннее `limit` и не позже `deadline`: собеседник, цедящий по
/// байту, не должен держать дольше отпущенного.
fn read_line(stream: &mut Stream, deadline: Instant, limit: u64) -> Result<String, Error> {
    struct Deadline<'a>(&'a mut Stream, Instant);
    impl Read for Deadline<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let left = self.1.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // macOS отвечает EINVAL, если собеседник уже закрылся; тогда чтение и так не повиснет.
            let _ = self.0.set_read_timeout(Some(left));
            self.0.read(buffer)
        }
    }
    let mut line = Vec::new();
    BufReader::new(Deadline(stream, deadline).take(limit)).read_until(b'\n', &mut line).map_err(|error| {
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Error::Timeout,
            _ => Error::Io(error),
        }
    })?;
    String::from_utf8(line).map_err(|_| Error::BadReply)
}

impl Primary {
    /// Обрабатывает команды в фоновых потоках, пока жив `Server`.
    pub fn serve(self, handler: impl Fn(Command) -> Reply + Send + Sync + 'static) -> io::Result<Server> {
        let Primary { listener, lock } = self;
        let stop = Arc::new(AtomicBool::new(false));
        let wake = listener.waker()?;
        let thread = std::thread::Builder::new().name("kvak-ipc".into()).spawn({
            let stop = stop.clone();
            move || accept_loop(&listener, &stop, Arc::new(handler))
        })?;
        Ok(Server { stop, thread: Some(thread), wake, _lock: lock })
    }
}

fn accept_loop(listener: &Listener, stop: &AtomicBool, handler: Arc<dyn Fn(Command) -> Reply + Send + Sync>) {
    let clients = Arc::new(AtomicUsize::new(0));
    loop {
        let accepted = listener.accept();
        if stop.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut stream) = accepted else {
            // Например, кончились дескрипторы: не крутимся вхолостую.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if clients.fetch_add(1, Ordering::AcqRel) >= MAX_CLIENTS {
            clients.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let token = listener.token().map(str::to_owned);
        let (handler, counter) = (handler.clone(), clients.clone());
        let spawned = std::thread::Builder::new().name("kvak-ipc-client".into()).spawn(move || {
            answer(&mut stream, token.as_deref(), &*handler);
            counter.fetch_sub(1, Ordering::AcqRel);
        });
        if spawned.is_err() {
            clients.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn answer(stream: &mut Stream, token: Option<&str>, handler: &dyn Fn(Command) -> Reply) {
    // Ошибки клиента нас не касаются: молча закрываем.
    let Ok(line) = read_line(stream, Instant::now() + TIMEOUT, MAX_REQUEST) else { return };
    if line.is_empty() {
        return;
    }
    let reply = match protocol::decode_request(&line, token) {
        Ok(command) => handler(command),
        Err(reason) => Reply::error(reason),
    };
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let _ = stream.write_all(reply.encode().as_bytes());
}

/// Работающий приём команд. При уничтожении убирает сокет и отпускает блокировку.
pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    wake: transport::Address,
    _lock: File,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // accept() прерывается только новым подключением.
        if transport::wake(&self.wake).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

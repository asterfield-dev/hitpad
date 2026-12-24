// SPDX-License-Identifier: Apache-2.0
//! One hitpad at a time, and commands for it.
//!
//! Who takes the lock file is the first. It listens on a Unix socket (on Windows TCP on
//! 127.0.0.1) until it closes. Everybody else sends it commands.

mod cli;
mod closest;
mod failure;
mod protocol;
mod start;
#[cfg_attr(windows, path = "tcp.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod transport;

pub use cli::{
    ArgsError, COMMANDS, COMMON, Cli, Command, Flag, Group, Line, Output, Pair, Settings, Shot, Skill, Spec,
    Switch, Theme, command, parse_args,
};
pub use closest::closest;
pub use failure::{Answer, CODES, Failure, exit_code, line};
pub use protocol::Request;
pub(crate) use start::launch;
pub use start::start_in;
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) use transport::shared_dir;

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use transport::{Listener, Stream};

const TIMEOUT: Duration = Duration::from_secs(1);
/// Enough for thousands of files in one `add`.
const MAX_REQUEST: usize = 1 << 20;
/// Every field of a large library.
const MAX_LINE: usize = 1 << 25;
/// Nobody needs more at once, and a stranger must not breed threads.
const MAX_CLIENTS: usize = 16;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("hitpad is not running")]
    NotRunning,
    #[error("hitpad did not answer in time")]
    Timeout,
    /// Closed without an answer: it has too many clients or is closing.
    #[error("hitpad closed the connection")]
    Closed,
    #[error("hitpad gave an unexpected answer")]
    BadReply,
    #[error("the command is too long, give it in parts")]
    TooLong,
    #[error("cannot reach hitpad: {0}")]
    Io(#[from] io::Error),
}

pub enum Acquired {
    /// We are the first.
    Primary(Primary),
    /// There is one already, and it takes commands.
    Running,
}

/// The right to be the only one. Commands sent before `serve` wait in the queue.
pub struct Primary {
    // The order matters: first the socket goes, the lock last.
    listener: Listener,
    lock: File,
}

pub fn acquire() -> Result<Acquired, Error> {
    acquire_in(&crate::paths::runtime_dir())
}

pub fn acquire_in(dir: &Path) -> Result<Acquired, Error> {
    create_private_dir(dir)?;
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(lock_file(dir))?;
    // `is_running` holds the lock for a moment: it must not look like a running hitpad.
    for _ in 0..10 {
        match lock.try_lock() {
            Ok(()) => {
                return Ok(match Listener::bind(dir)? {
                    Some(listener) => Acquired::Primary(Primary { listener, lock }),
                    None => Acquired::Running,
                });
            }
            Err(TryLockError::WouldBlock) if transport::connect(dir).is_ok() => break,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Ok(Acquired::Running)
}

fn lock_file(dir: &Path) -> PathBuf {
    dir.join("instance.lock")
}

/// Whether somebody holds the lock. A hitpad that is only starting counts.
pub fn is_running_in(dir: &Path) -> bool {
    let Ok(lock) = OpenOptions::new().write(true).open(lock_file(dir)) else { return false };
    matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock))
}

pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Where a program of your own sends the same lines: the socket, on Windows the file with the
/// port and the token.
pub fn address() -> PathBuf {
    transport::address(&crate::paths::runtime_dir())
}

// ---- The side that asks ----

/// A command on its way: lines come back until the last one.
pub struct Call {
    lines: Lines,
}

/// Sends `args` as they were typed. `person`: see [`Request`].
pub fn call_in(dir: &Path, args: &[OsString], person: bool) -> Result<Call, Error> {
    let deadline = Instant::now() + TIMEOUT;
    // The first one may hold the lock and not have the socket yet.
    let (mut stream, token) = loop {
        match transport::connect(dir) {
            Ok(connected) => break connected,
            Err(_) if !is_running_in(dir) => return Err(Error::NotRunning),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err(Error::Timeout),
        }
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let request = protocol::encode(args, &cwd, person, token.as_deref());
    if request.len() > MAX_REQUEST {
        return Err(Error::TooLong);
    }
    stream.set_write_timeout(Some(TIMEOUT))?;
    match stream.write_all(request.as_bytes()) {
        // Turned away, the reason is what comes back.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {}
        result => result?,
    }
    Ok(Call { lines: Lines::new(stream, MAX_LINE) })
}

impl Call {
    /// The next line. `patience`: how long to wait for it, for ever if `None`.
    pub fn next(&mut self, patience: Option<Duration>) -> Result<String, Error> {
        self.lines.next(patience.map(|time| Instant::now() + time))?.ok_or(Error::Closed)
    }

    /// Waits until the other side is gone.
    pub fn until_closed(mut self, patience: Duration) -> bool {
        let deadline = Instant::now() + patience;
        loop {
            match self.lines.next(Some(deadline)) {
                Ok(Some(_)) => {}
                Ok(None) => return true,
                Err(error) => return !matches!(error, Error::Timeout),
            }
        }
    }
}

/// Reads lines not longer than `limit` and not later than a deadline: who sends byte by byte
/// must not hold us longer than that.
struct Lines {
    stream: Stream,
    pending: Vec<u8>,
    limit: usize,
}

impl Lines {
    fn new(stream: Stream, limit: usize) -> Self {
        Self { stream, pending: Vec::new(), limit }
    }

    /// `None`: closed.
    fn next(&mut self, deadline: Option<Instant>) -> Result<Option<String>, Error> {
        let mut seen = 0;
        loop {
            if let Some(at) = self.pending[seen..].iter().position(|byte| *byte == b'\n') {
                let rest = self.pending.split_off(seen + at + 1);
                let line = std::mem::replace(&mut self.pending, rest);
                return text(line).map(Some);
            }
            if self.pending.len() >= self.limit {
                return Err(Error::BadReply);
            }
            seen = self.pending.len();
            let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                return Err(Error::Timeout);
            }
            // macOS answers EINVAL when the other side has closed; then the read does not hang.
            let _ = self.stream.set_read_timeout(left);
            let mut chunk = [0; 8192];
            match self.stream.read(&mut chunk) {
                Ok(0) if self.pending.is_empty() => return Ok(None),
                Ok(0) => return text(std::mem::take(&mut self.pending)).map(Some),
                Ok(count) => self.pending.extend_from_slice(&chunk[..count]),
                Err(error) => match error.kind() {
                    io::ErrorKind::Interrupted => {}
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => return Err(Error::Timeout),
                    io::ErrorKind::ConnectionReset => return Ok(None),
                    _ => return Err(error.into()),
                },
            }
        }
    }
}

fn text(mut line: Vec<u8>) -> Result<String, Error> {
    while line.last().is_some_and(u8::is_ascii_whitespace) {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| Error::BadReply)
}

// ---- The side that answers ----

/// Who sent a command. The handler writes the answer itself: some have a lot to say.
pub struct Peer {
    stream: Stream,
}

impl Peer {
    /// One line that is not the last.
    pub fn send(&mut self, line: &str) -> io::Result<()> {
        // One write: a reader on the other side then wakes once.
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        self.stream.write_all(&bytes)
    }

    /// The last line.
    pub fn answer(&mut self, answer: &Answer) {
        let _ = self.send(&failure::line(answer));
    }

    /// Nobody reads any more. Whatever else was sent is thrown away.
    pub fn is_gone(&mut self) -> bool {
        if self.stream.set_nonblocking(true).is_err() {
            return true;
        }
        let gone = match self.stream.read(&mut [0; 64]) {
            Ok(count) => count == 0,
            Err(error) => !matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
        };
        self.stream.set_nonblocking(false).is_err() || gone
    }

    /// Wait for a slow reader as long as it takes. Only this thread waits.
    pub fn be_patient(&mut self) {
        let _ = self.stream.set_write_timeout(None);
    }
}

type Handler = dyn Fn(Request, &mut Peer) + Send + Sync;

impl Primary {
    /// Handles commands in threads of their own while `Server` lives.
    pub fn serve(self, handler: impl Fn(Request, &mut Peer) + Send + Sync + 'static) -> io::Result<Server> {
        let Primary { listener, lock } = self;
        let stop = Arc::new(AtomicBool::new(false));
        let wake = listener.waker()?;
        let thread = std::thread::Builder::new().name("hitpad-ipc".into()).spawn({
            let stop = stop.clone();
            move || accept_loop(&listener, &stop, Arc::new(handler))
        })?;
        Ok(Server { stop, thread: Some(thread), wake, _lock: lock })
    }
}

fn accept_loop(listener: &Listener, stop: &AtomicBool, handler: Arc<Handler>) {
    let clients = Arc::new(AtomicUsize::new(0));
    loop {
        let accepted = listener.accept();
        if stop.load(Ordering::Acquire) {
            return;
        }
        let Ok(stream) = accepted else {
            // Out of descriptors, for one: do not spin.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let place = Place::take(&clients);
        if place.is_none() {
            turn_away(stream);
            continue;
        }
        let token = listener.token().map(str::to_owned);
        let handler = handler.clone();
        let _ = std::thread::Builder::new().name("hitpad-ipc-client".into()).spawn(move || {
            let _place = place;
            answer(stream, token.as_deref(), &*handler);
        });
    }
}

/// Without a word the other side would take us for a hitpad that is closing and start another.
fn turn_away(stream: Stream) {
    /// Nobody else is let in meanwhile.
    const SHORT: Duration = Duration::from_millis(50);
    let mut lines = Lines::new(stream, MAX_REQUEST);
    // What is closed with a request unread resets the connection, and the answer is lost.
    let _ = lines.next(Some(Instant::now() + SHORT));
    let mut peer = Peer { stream: lines.stream };
    let _ = peer.stream.set_write_timeout(Some(SHORT));
    let why = format!("hitpad answers {MAX_CLIENTS} others already, `hitpad watch` counts too");
    peer.answer(&Err(Failure::new("busy", why)));
}

/// One of `MAX_CLIENTS`, given back also when the handler panics.
struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(clients: &Arc<AtomicUsize>) -> Option<Self> {
        let place = Self(clients.clone());
        (clients.fetch_add(1, Ordering::AcqRel) < MAX_CLIENTS).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn answer(stream: Stream, token: Option<&str>, handler: &Handler) {
    let mut lines = Lines::new(stream, MAX_REQUEST);
    // Mistakes of a client are its own business: close and say nothing.
    let Ok(Some(line)) = lines.next(Some(Instant::now() + TIMEOUT)) else { return };
    let mut peer = Peer { stream: lines.stream };
    let _ = peer.stream.set_write_timeout(Some(TIMEOUT));
    match protocol::decode(&line, token) {
        Ok(request) => handler(request, &mut peer),
        Err(failure) => peer.answer(&Err(failure)),
    }
}

/// Takes commands. When dropped, removes the socket and lets the lock go.
pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    wake: transport::Address,
    _lock: File,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Only a new connection ends accept().
        if transport::wake(&self.wake).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

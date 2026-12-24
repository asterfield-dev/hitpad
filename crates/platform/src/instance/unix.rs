// SPDX-License-Identifier: Apache-2.0
//! A Unix socket in a private folder with mode 0600.

use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

pub type Stream = UnixStream;
pub type Address = PathBuf;

/// `sockaddr_un` holds about a hundred bytes (104 on macOS, 108 on Linux).
const MAX_PATH: usize = 100;

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

/// The usual place. None: the path is too long.
fn socket_path(dir: &Path) -> Option<PathBuf> {
    Some(dir.join("hitpad.sock")).filter(|path| path.as_os_str().len() <= MAX_PATH)
}

/// The place for a long path and for a flash drive with exFAT or FAT, which have no sockets.
/// Named by a hash: each data folder has its own socket.
fn fallback_path(dir: &Path) -> io::Result<PathBuf> {
    Ok(shared_dir()?.join(format!("{:016x}.sock", fnv1a(dir.as_os_str().as_encoded_bytes()))))
}

/// A private folder in /tmp: one for all copies of the program a user has.
pub fn shared_dir() -> io::Result<PathBuf> {
    unsafe extern "C" {
        safe fn getuid() -> u32;
    }
    let uid = getuid();
    let dir = PathBuf::from(format!("/tmp/hitpad-{uid}"));
    super::create_private_dir(&dir)?;
    // /tmp is shared: a folder with our name owned by somebody else means somebody is spying.
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid {
        let message = format!("{} belongs to someone else", dir.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, message));
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// A hash that is the same across builds is needed: std does not promise that.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

impl Listener {
    /// None: the socket is alive although the lock was free (somebody deleted its file by hand).
    pub fn bind(dir: &Path) -> io::Result<Option<Listener>> {
        match socket_path(dir).map(Self::bind_at) {
            Some(Ok(bound)) => Ok(bound),
            _ => Self::bind_at(fallback_path(dir)?),
        }
    }

    fn bind_at(path: PathBuf) -> io::Result<Option<Listener>> {
        if UnixStream::connect(&path).is_ok() {
            return Ok(None);
        }
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let socket = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Some(Listener { socket, path }))
    }

    pub fn accept(&self) -> io::Result<Stream> {
        self.socket.accept().map(|(stream, _)| stream)
    }

    pub fn token(&self) -> Option<&str> {
        None
    }

    pub fn waker(&self) -> io::Result<Address> {
        Ok(self.path.clone())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn connect(dir: &Path) -> io::Result<(Stream, Option<String>)> {
    let stream = match socket_path(dir).map(UnixStream::connect) {
        Some(Ok(stream)) => stream,
        _ => UnixStream::connect(fallback_path(dir)?)?,
    };
    Ok((stream, None))
}

/// Where a client finds us, or would.
pub fn address(dir: &Path) -> PathBuf {
    let usual = socket_path(dir).filter(|path| path.exists());
    usual.or_else(|| fallback_path(dir).ok()).unwrap_or_else(|| dir.join("hitpad.sock"))
}

pub fn wake(address: &Address) -> io::Result<()> {
    UnixStream::connect(address).map(drop)
}

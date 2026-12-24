//! Unix-сокет в личной папке с правами 0600.

use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

pub type Stream = UnixStream;
pub type Address = PathBuf;

/// В `sockaddr_un` помещается около ста байт (104 на macOS, 108 на Linux).
const MAX_PATH: usize = 100;

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

fn socket_path(dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join("kvak.sock");
    if path.as_os_str().len() <= MAX_PATH {
        return Ok(path);
    }
    // Длинный KVAK_HOME или имя пользователя: кладём в /tmp под именем от хэша.
    unsafe extern "C" {
        safe fn getuid() -> u32;
    }
    let uid = getuid();
    let fallback = PathBuf::from(format!("/tmp/kvak-{uid}"));
    super::create_private_dir(&fallback)?;
    // /tmp общий: чужая папка с нашим именем значит, что кто-то подсматривает.
    let meta = std::fs::symlink_metadata(&fallback)?;
    if !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "папка сокета в /tmp занята"));
    }
    std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o700))?;
    Ok(fallback.join(format!("{:016x}.sock", fnv1a(dir.as_os_str().as_encoded_bytes()))))
}

/// Нужен хэш, одинаковый у разных сборок: std этого не обещает.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

impl Listener {
    /// None: сокет живой, хотя блокировка была свободна (её файл удалили руками).
    pub fn bind(dir: &Path) -> io::Result<Option<Listener>> {
        let path = socket_path(dir)?;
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
    Ok((UnixStream::connect(socket_path(dir)?)?, None))
}

pub fn wake(address: &Address) -> io::Result<()> {
    UnixStream::connect(address).map(drop)
}

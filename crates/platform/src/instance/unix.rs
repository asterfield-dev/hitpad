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

/// Обычное место. None: путь слишком длинный.
fn socket_path(dir: &Path) -> Option<PathBuf> {
    Some(dir.join("kvak.sock")).filter(|path| path.as_os_str().len() <= MAX_PATH)
}

/// Место для длинного пути и для флешки с exFAT или FAT, где сокетов не бывает.
/// Имя от хэша: у каждой папки данных свой сокет.
fn fallback_path(dir: &Path) -> io::Result<PathBuf> {
    Ok(shared_dir()?.join(format!("{:016x}.sock", fnv1a(dir.as_os_str().as_encoded_bytes()))))
}

/// Личная папка в /tmp: одна на все копии программы у пользователя.
pub fn shared_dir() -> io::Result<PathBuf> {
    unsafe extern "C" {
        safe fn getuid() -> u32;
    }
    let uid = getuid();
    let dir = PathBuf::from(format!("/tmp/kvak-{uid}"));
    super::create_private_dir(&dir)?;
    // /tmp общий: чужая папка с нашим именем значит, что кто-то подсматривает.
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid {
        let message = format!("{} belongs to someone else", dir.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, message));
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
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
    usual.or_else(|| fallback_path(dir).ok()).unwrap_or_else(|| dir.join("kvak.sock"))
}

pub fn wake(address: &Address) -> io::Result<()> {
    UnixStream::connect(address).map(drop)
}

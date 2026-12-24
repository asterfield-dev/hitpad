// SPDX-License-Identifier: Apache-2.0
//! Windows: TCP on 127.0.0.1. Any program of this machine can connect,
//! so commands are accepted only with the token from a file in the user's folder.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

pub type Stream = TcpStream;
pub type Address = SocketAddr;

const PORT_FILE: &str = "instance.port";

pub struct Listener {
    socket: TcpListener,
    token: String,
    file: PathBuf,
}

fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: the system generator fills the slice it is given.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Listener {
    pub fn bind(dir: &Path) -> io::Result<Option<Listener>> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let token = random_token()?;
        let file = dir.join(PORT_FILE);
        // By renaming: a client must not read half a file.
        let tmp = dir.join("instance.port.tmp");
        std::fs::write(&tmp, format!("{} {token}", socket.local_addr()?.port()))?;
        std::fs::rename(&tmp, &file)?;
        Ok(Some(Listener { socket, token, file }))
    }

    pub fn accept(&self) -> io::Result<Stream> {
        self.socket.accept().map(|(stream, _)| stream)
    }

    pub fn token(&self) -> Option<&str> {
        Some(&self.token)
    }

    pub fn waker(&self) -> io::Result<Address> {
        self.socket.local_addr()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

pub fn connect(dir: &Path) -> io::Result<(Stream, Option<String>)> {
    let text = std::fs::read_to_string(dir.join(PORT_FILE))?;
    let (port, token) = text
        .trim()
        .split_once(' ')
        .and_then(|(port, token)| Some((port.parse::<u16>().ok()?, token.to_owned())))
        .ok_or(io::ErrorKind::InvalidData)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let stream = TcpStream::connect_timeout(&address, Duration::from_millis(300))?;
    // Without this Windows does not let a running hitpad bring its window forward on `show`.
    // SAFETY: a call without pointers.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    Ok((stream, Some(token)))
}

/// Where a client finds us, or would: the port and the token are in this file.
pub fn address(dir: &Path) -> PathBuf {
    dir.join(PORT_FILE)
}

pub fn wake(address: &Address) -> io::Result<()> {
    TcpStream::connect_timeout(address, Duration::from_millis(300)).map(drop)
}

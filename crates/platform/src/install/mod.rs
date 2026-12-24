// SPDX-License-Identifier: Apache-2.0
//! hitpad that puts itself where programs live: from the disk image on macOS, for its installer on
//! Windows. The window for it is in the app.

use std::io;
use std::path::PathBuf;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod os;

pub use os::Source;
#[cfg(windows)]
pub(crate) use os::installed;
#[cfg(target_os = "macos")]
pub(crate) use os::{APP, is_ours, replace};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// In the place there is something with our name that is not hitpad. Only on macOS.
    #[error("{} is another program", .0.display())]
    Taken(PathBuf),
    #[error("the hitpad that runs does not quit")]
    Running,
    #[error(transparent)]
    Io(#[from] io::Error),
}

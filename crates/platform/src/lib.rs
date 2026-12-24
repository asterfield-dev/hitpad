//! What ties kvak to the operating system.

pub mod autostart;
pub mod hotkeys;
#[cfg(target_os = "macos")]
pub mod install;
pub mod instance;
pub mod paths;
pub mod system;
pub mod virtual_mic;

// SPDX-License-Identifier: Apache-2.0
//! What ties hitpad to the operating system.

pub mod autostart;
pub mod hotkeys;
#[cfg(any(target_os = "macos", windows))]
pub mod install;
pub mod instance;
pub mod paths;
pub mod system;
pub mod update;
pub mod virtual_mic;

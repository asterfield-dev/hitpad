// SPDX-License-Identifier: Apache-2.0
//! The virtual microphone of hitpad: a plug-in of the macOS audio server (AudioServerPlugIn).
//!
//! The plug-in shows "Hitpad Microphone" (input only) and hides "Hitpad Feed" (output only,
//! found by UID). All that the app writes to Feed is heard from Microphone. A system
//! process loads it, so the code does not panic and keeps no state that could break the
//! sound of other programs.
#![cfg(target_os = "macos")]

mod clock;
mod ffi;
mod model;
mod plugin;
mod ring;

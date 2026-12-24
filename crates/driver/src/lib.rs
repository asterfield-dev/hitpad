//! The virtual microphone of kvak: a plug-in of the macOS audio server (AudioServerPlugIn).
//!
//! The plug-in shows "Kvak Microphone" (input only) and hides "Kvak Feed" (output only,
//! found by UID). All that the app writes to Feed is heard from Microphone. A system
//! process loads it, so the code does not panic and keeps no state that could break the
//! sound of other programs.
#![cfg(target_os = "macos")]

mod clock;
mod ffi;
mod model;
mod plugin;
mod ring;

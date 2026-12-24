// SPDX-License-Identifier: Apache-2.0
//! The sound of hitpad: devices, mixer, voices, reading from disk.
//!
//! Threads:
//! - `hitpad-io` ([`deck`]) decides what a press does, reads files and frees what has
//!   finished playing;
//! - `hitpad-control` ([`control`]) opens and closes devices;
//! - the callback of the leading device ([`pump`]) runs the [`mixer`].
//!
//! The first two sleep while there is nothing to do. The third must not allocate,
//! wait or panic.

mod control;
mod deck;
mod devices;
mod effect;
mod engine;
mod mixer;
mod pump;
mod shared;
#[cfg(test)]
mod tests;
mod voice;
mod wav;

use std::path::PathBuf;

pub use engine::Engine;
pub use hitpad_dsp::ducker::DuckParams;

/// Internals for the benchmark. Not part of the contract.
#[doc(hidden)]
pub mod bench {
    pub use crate::deck::Deck;
    pub use crate::mixer::Mixer;
    pub use crate::shared::{MixCell, Shared};
}

#[derive(Clone, Debug, PartialEq)]
pub struct EngineConfig {
    pub mic: DeviceChoice,
    pub monitor: DeviceChoice,
    pub virtual_out: VirtualOut,
    pub mix: MixParams,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceChoice {
    /// The system default. Changes of it are followed.
    Default,
    /// A string like `coreaudio:<uid>`, `wasapi:<id>`, `pulseaudio:<name>`.
    Id(String),
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VirtualOut {
    None,
    CoreAudioUid(String),
    /// The name of an output device as the system shows it.
    Device(String),
    /// The files of our effect, one for each microphone of the person that has it (Windows). The
    /// voice goes to the others by itself and only the sounds are added, so the switch and the
    /// gain of the microphone do not touch it, and nothing is open while hitpad is silent.
    Microphones(Vec<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixParams {
    /// Whether the others hear the microphone. Speech for ducking is detected either way.
    pub mic_on: bool,
    pub mic_gain_db: f32,
    /// Positions of the sliders, 0..=1.
    pub monitor_volume: f32,
    pub out_volume: f32,
    pub duck: DuckParams,
    /// Whether to duck in your own headphones too.
    pub duck_monitor: bool,
    /// Hear in the headphones exactly what the others hear.
    pub hear_mix: bool,
    pub stop_fade_ms: f32,
}

impl Default for MixParams {
    fn default() -> Self {
        Self {
            mic_on: true,
            mic_gain_db: 0.0,
            monitor_volume: 0.7,
            out_volume: 1.0,
            duck: DuckParams::default(),
            duck_monitor: false,
            hear_mix: false,
            stop_fade_ms: 80.0,
        }
    }
}

/// What a second press does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMode {
    Restart,
    Overlap,
    Toggle,
    Pause,
    Hold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Everyone,
    /// Listening in the editor: the others do not hear it.
    OnlyMe,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub id: u32,
    pub path: PathBuf,
    /// Frames at 48 kHz, plays [start, end). An `end` past the end of the file means
    /// "to the end".
    pub start: u64,
    pub end: u64,
    pub fade_in: u32,
    pub fade_out: u32,
    pub gain_db: f32,
    pub mode: PlayMode,
    pub looped: bool,
    /// Stop the others.
    pub solo: bool,
    pub route: Route,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// The level of the voice that ducking works on. Compare with `threshold_db`.
    pub mic_db: f32,
    pub threshold_db: f32,
    pub speaking: bool,
    /// The current gain of ducking, 0 or less.
    pub duck_db: f32,
    pub monitor_db: f32,
    pub out_db: f32,
    /// In the order they were started.
    pub voices: Vec<Playing>,
    pub voice_lufs: Option<f32>,
    pub health: Health,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playing {
    pub id: u32,
    /// The frame of the file that is playing now.
    pub frame: u64,
    pub paused: bool,
    pub only_me: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub mic: Link,
    pub monitor: Link,
    pub virtual_out: Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// Turned off in the settings or closed as not needed.
    Off,
    Starting,
    Ok,
    /// Reconnecting by ourselves.
    Lost(Loss),
    /// No permission for the microphone.
    Denied,
}

/// Why there is no device. The window picks the words for people, `Display` is for
/// the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loss {
    /// The chosen device is not in the system, or there is none at all.
    NotFound,
    /// It worked, and it was unplugged.
    Unplugged,
    /// Another program holds it in exclusive mode.
    Busy,
    /// Open, but no sound flows.
    NotResponding,
    /// A device of hitpad itself is chosen: it would make a loop.
    OwnDevice,
    Other(String),
}

impl std::fmt::Display for Loss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotFound => "device not found",
            Self::Unplugged => "device disconnected",
            Self::Busy => "device is in exclusive use by another app",
            Self::NotResponding => "device is not responding",
            Self::OwnDevice => "this is a virtual device of hitpad itself",
            Self::Other(why) => why,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Devices {
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

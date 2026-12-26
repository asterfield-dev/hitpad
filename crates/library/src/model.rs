// SPDX-License-Identifier: Apache-2.0
//! What is stored in `library.json` and `settings.json`.
//!
//! Every field has a default: a newer version always reads an old file, and a damaged
//! field does not take the whole library with it.

use serde::{Deserialize, Serialize};

pub type SoundId = u32;
pub type GroupId = u32;

/// What a second press on a sound that is already playing does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    /// Start over.
    #[default]
    Restart,
    /// Add one more layer.
    Overlap,
    /// Stop.
    Toggle,
    /// Pause, then resume.
    Pause,
    /// Play while held down.
    Hold,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub id: SoundId,
    pub name: String,
    pub group: Option<GroupId>,
    pub favorite: bool,
    /// A combination like "Ctrl+Shift+KeyA".
    pub hotkey: Option<String>,
    /// The length of the whole file in frames at 48 kHz.
    pub frames: u64,
    pub channels: u8,
    /// Trim: plays [start, end).
    pub start: u64,
    pub end: u64,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    pub mode: PlayMode,
    pub looped: bool,
    pub solo: bool,
    /// A manual volume adjustment, dB.
    pub gain_db: f32,
    pub normalize: bool,
    /// The loudness of the trimmed piece: LUFS and true peak.
    pub lufs: f32,
    pub peak_db: f32,
    /// When it was added, Unix seconds.
    pub added: u64,
    /// The file is not on disk. Not saved: computed when the library is opened, so that a
    /// file that came back (a drive was plugged in) plays again.
    #[serde(skip)]
    pub missing: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            group: None,
            favorite: false,
            hotkey: None,
            frames: 0,
            channels: 2,
            start: 0,
            end: 0,
            fade_in_ms: 0,
            fade_out_ms: 0,
            mode: PlayMode::Restart,
            looped: false,
            solo: false,
            gain_db: 0.0,
            normalize: true,
            lufs: hitpad_dsp::FLOOR_DB,
            peak_db: hitpad_dsp::FLOOR_DB,
            added: 0,
            missing: false,
        }
    }
}

impl Sound {
    /// The length of the trimmed piece in seconds.
    pub fn seconds(&self) -> f32 {
        self.end.saturating_sub(self.start) as f32 / hitpad_dsp::RATE as f32
    }

    /// The final volume of a sound, dB. `target`: LUFS from the settings, or None if
    /// normalization is off altogether.
    pub fn playback_gain_db(&self, target: Option<f32>) -> f32 {
        let measured = hitpad_dsp::loudness::Loudness { lufs: self.lufs, peak_db: self.peak_db };
        let auto = match target {
            Some(t) if self.normalize => hitpad_dsp::loudness::normalize_gain_db(measured, t),
            _ => 0.0,
        };
        auto + self.gain_db
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
}

/// A device: the system default, a specific one or none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Device {
    #[default]
    Default,
    /// The name is kept next to the id, to show it when the device is unplugged.
    Id {
        id: String,
        name: String,
    },
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
    /// The field of the mark with white letters.
    Color,
}

/// What to do about a newer hitpad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Updates {
    /// Install it when nobody hears hitpad.
    #[default]
    Auto,
    Tell,
    /// Do not even ask whether there is one.
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Tiles,
    List,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mic: Device,
    pub mic_on: bool,
    pub mic_gain_db: f32,
    pub monitor: Device,
    /// Positions of the sliders, 0..=1.
    pub monitor_volume: f32,
    pub out_volume: f32,

    pub normalize: bool,
    pub target_lufs: f32,

    pub duck: bool,
    pub duck_depth_db: f32,
    pub duck_sensitivity: f32,
    pub duck_attack_ms: f32,
    pub duck_hold_ms: f32,
    pub duck_release_ms: f32,
    pub duck_monitor: bool,

    pub stop_fade_ms: f32,
    pub new_mode: PlayMode,
    pub new_trim_silence: bool,
    pub new_fade_in_ms: u32,
    pub new_fade_out_ms: u32,

    pub hotkeys_on: bool,
    pub hotkey_stop_all: Option<String>,
    pub hotkey_mic: Option<String>,
    pub hotkey_show: Option<String>,
    pub hotkey_duck: Option<String>,
    pub hotkey_mini: Option<String>,

    pub theme: Theme,
    /// A file in the folder `themes` without `.json`. Empty: one of our own.
    pub custom_theme: String,
    /// The name of a folder in `crates/app/lang`, "en", or empty for the language of the system.
    pub language: String,
    pub view: View,
    pub compact: bool,
    pub reduce_motion: bool,

    pub close_to_tray: bool,
    pub updates: Updates,
    /// Betas count as newer versions too. `None`: as the version that runs, so a beta takes betas
    /// and a stable version does not.
    pub betas: Option<bool>,
    /// Banners the person has already closed.
    pub dismissed_mic_banner: bool,
    pub seen_discord_hint: bool,
    pub window: Option<[u32; 2]>,
    /// The mini panel is pinned on top of windows, and where it stands (physical px).
    pub mini_pinned: bool,
    pub mini_at: Option<[i32; 2]>,
    /// The first setup has been seen.
    pub setup_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mic: Device::Default,
            mic_on: true,
            mic_gain_db: 0.0,
            monitor: Device::Default,
            monitor_volume: 0.7,
            out_volume: 1.0,
            normalize: true,
            target_lufs: -18.0,
            duck: true,
            duck_depth_db: 12.0,
            duck_sensitivity: 0.5,
            duck_attack_ms: 80.0,
            duck_hold_ms: 350.0,
            duck_release_ms: 500.0,
            duck_monitor: false,
            stop_fade_ms: 80.0,
            new_mode: PlayMode::Restart,
            new_trim_silence: true,
            new_fade_in_ms: 5,
            new_fade_out_ms: 30,
            hotkeys_on: true,
            hotkey_stop_all: None,
            hotkey_mic: None,
            hotkey_show: None,
            hotkey_duck: None,
            hotkey_mini: None,
            theme: Theme::System,
            custom_theme: String::new(),
            language: String::new(),
            view: View::Tiles,
            compact: false,
            reduce_motion: false,
            close_to_tray: true,
            updates: Updates::Auto,
            betas: None,
            dismissed_mic_banner: false,
            seen_discord_hint: false,
            window: None,
            mini_pinned: false,
            mini_at: None,
            setup_done: false,
        }
    }
}

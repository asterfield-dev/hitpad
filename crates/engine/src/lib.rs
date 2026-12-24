//! Звук kvak: устройства, микшер, голоса, чтение с диска.
//!
//! Потоки:
//! - `kvak-io` ([`deck`]) решает, что делает нажатие, читает файлы и убирает
//!   отработавшее;
//! - `kvak-control` ([`control`]) открывает и закрывает устройства;
//! - колбэк ведущего устройства ([`pump`]) крутит [`mixer`].
//!
//! Первые два спят, пока нечего делать. В третьем нельзя выделять память,
//! ждать и паниковать.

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
pub use kvak_dsp::ducker::DuckParams;

/// Внутренности для бенчмарка. Не часть контракта.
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
    /// Как в системе; за сменой следим.
    Default,
    /// Строка вида `coreaudio:<uid>`, `wasapi:<id>`, `pulseaudio:<имя>`.
    Id(String),
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VirtualOut {
    None,
    CoreAudioUid(String),
    /// Имя устройства вывода, как его показывает система.
    Device(String),
    /// The files of our effect, one for each microphone of the person that has it (Windows). The
    /// voice goes to the others by itself and only the sounds are added, so the switch and the
    /// gain of the microphone do not touch it, and nothing is open while kvak is silent.
    Microphones(Vec<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixParams {
    /// Слышат ли собеседники микрофон. Речь для даккинга ищется и без этого.
    pub mic_on: bool,
    pub mic_gain_db: f32,
    /// Положения ползунков, 0..=1.
    pub monitor_volume: f32,
    pub out_volume: f32,
    pub duck: DuckParams,
    /// Приглушать ли и в своих наушниках.
    pub duck_monitor: bool,
    /// Слышать в наушниках ровно то, что слышат собеседники.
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

/// Что делает повторное нажатие.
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
    /// Прослушивание: собеседники не слышат.
    OnlyMe,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub id: u32,
    pub path: PathBuf,
    /// Кадры 48 кГц, играет [start, end). `end` дальше конца файла означает
    /// «до конца».
    pub start: u64,
    pub end: u64,
    pub fade_in: u32,
    pub fade_out: u32,
    pub gain_db: f32,
    pub mode: PlayMode,
    pub looped: bool,
    /// Прервать остальные.
    pub solo: bool,
    pub route: Route,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Уровень голоса, по которому работает даккинг. Сравним с `threshold_db`.
    pub mic_db: f32,
    pub threshold_db: f32,
    pub speaking: bool,
    /// Текущее приглушение, 0 или меньше.
    pub duck_db: f32,
    pub monitor_db: f32,
    pub out_db: f32,
    /// В порядке запуска.
    pub voices: Vec<Playing>,
    pub voice_lufs: Option<f32>,
    pub health: Health,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playing {
    pub id: u32,
    /// Кадр файла, который играет сейчас.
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
    /// Выключено в настройках или закрыто за ненадобностью.
    Off,
    Starting,
    Ok,
    /// Переподключаемся сами.
    Lost(Loss),
    /// Нет разрешения на микрофон.
    Denied,
}

/// Почему устройства нет. Слова для людей подбирает интерфейс, `Display`
/// нужен журналу.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loss {
    /// Выбранного устройства нет в системе, или нет ни одного.
    NotFound,
    /// Работало, и его отключили.
    Unplugged,
    /// Другая программа держит его в монопольном режиме.
    Busy,
    /// Открыто, но звук не идёт.
    NotResponding,
    /// Выбрано устройство самого kvak: получилась бы петля.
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
            Self::OwnDevice => "this is a virtual device of kvak itself",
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

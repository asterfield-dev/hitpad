//! Устройства. Наружу одинаково для всех ОС: выход просит стерео `f32`,
//! вход отдаёт моно `f32`, частота остаётся родной. Число каналов и формат
//! отсчётов спрятаны внутри.

use crate::{DeviceInfo, Devices};

#[cfg_attr(target_os = "macos", path = "hal.rs")]
#[cfg_attr(not(target_os = "macos"), path = "other.rs")]
mod imp;

/// Приходится ли самим спрашивать, не сменилось ли устройство по умолчанию.
pub use imp::POLL_DEFAULT;
pub use imp::{Stream, mic_access, watch_system};

pub type OutFn = Box<dyn FnMut(&mut [f32]) + Send>;
pub type InFn = Box<dyn FnMut(&[f32]) + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    In,
    Out,
}

/// Какое устройство нужно.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Which {
    Default,
    Id(String),
    Name(String),
}

/// Что случилось с открытым потоком.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Устройство пропало: ждать и пробовать снова.
    Gone(String),
    /// Устройство на месте, но сменило частоту или формат: открыть заново.
    Changed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum MicAccess {
    /// Человек ещё не ответил на запрос.
    Unknown,
    Denied,
    /// Разрешено, или ОС не умеет запрещать.
    Granted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    Denied,
    Failed(String),
}

impl From<String> for OpenError {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// Найденное, но ещё не открытое устройство.
pub struct Found {
    device: imp::Device,
    pub id: String,
    pub rate: u32,
    /// Сколько кадров ждать в одном колбэке.
    pub block: u32,
}

/// Просим у системы блок в 5 мс. Вдвое больший сэкономил бы доли процента
/// процессора, но добавил бы задержку и своему звуку, и голосу.
pub const BLOCK: u32 = 256;

/// Находит микрофон или наушники. `virt`: виртуальный выход, который нельзя
/// брать вместо наушников.
pub fn find(dir: Dir, which: &Which, block: u32, virt: Option<&Which>) -> Result<Found, OpenError> {
    let list = imp::list(dir);
    let picked = match which {
        Which::Default => {
            pick_default(&list, dir, virt).ok_or_else(|| "нет ни одного устройства".to_string())?
        }
        Which::Id(id) if list.iter().any(|d| d.id == *id && !usable(d, dir, virt)) => {
            return Err("это виртуальный микрофон самого kvak".to_string().into());
        }
        _ => resolve(&list, which)?,
    };
    imp::find(dir, &picked, block)
}

/// Находит виртуальный выход. Он может быть скрыт от перечисления.
pub fn find_virtual(which: &Which, block: u32) -> Result<Found, OpenError> {
    imp::find(Dir::Out, &resolve(&imp::list(Dir::Out), which)?, block)
}

/// Устройство, которое сейчас отвечает на «как в системе».
pub fn default_id(dir: Dir, virt: Option<&Which>) -> Option<String> {
    pick_default(&imp::list(dir), dir, virt)
}

fn resolve(list: &[DeviceInfo], which: &Which) -> Result<String, String> {
    match which {
        Which::Id(id) => Ok(id.clone()),
        Which::Name(name) => list
            .iter()
            .find(|d| matches_name(name, d))
            .map(|d| d.id.clone())
            .ok_or_else(|| format!("нет устройства «{name}»")),
        Which::Default => Err("у виртуального выхода нет устройства по умолчанию".into()),
    }
}

/// Свой же виртуальный микрофон по умолчанию дал бы петлю, а VB-Cable при
/// установке любит становиться выходом по умолчанию. Тогда берём первое чужое.
fn pick_default(list: &[DeviceInfo], dir: Dir, virt: Option<&Which>) -> Option<String> {
    let mut free = list.iter().filter(|d| usable(d, dir, virt));
    let first = free.clone().next();
    free.find(|d| d.is_default).or(first).map(|d| d.id.clone())
}

fn usable(d: &DeviceInfo, dir: Dir, virt: Option<&Which>) -> bool {
    !is_own(dir, &d.id, &d.name)
        && match virt {
            Some(Which::Id(id)) => *id != d.id,
            Some(Which::Name(name)) => !matches_name(name, d),
            _ => true,
        }
}

/// Списки для настроек. Своих виртуальных устройств в них нет.
pub fn all() -> Devices {
    let visible = |dir| imp::list(dir).into_iter().filter(|d| !is_own(dir, &d.id, &d.name)).collect();
    Devices { inputs: visible(Dir::In), outputs: visible(Dir::Out) }
}

/// На Windows имя выглядит как «CABLE Input (VB-Audio Virtual Cable)», на
/// Linux `kvak_feed` это часть id, а имя для людей другое.
fn matches_name(wanted: &str, d: &DeviceInfo) -> bool {
    d.name == wanted
        || d.id.split_once(':').is_some_and(|(_, tail)| tail == wanted)
        || d.name.strip_prefix(wanted).is_some_and(|rest| rest.starts_with(" ("))
}

/// Концы виртуального микрофона kvak. Имена описаны в ARCHITECTURE.md.
fn is_own(dir: Dir, id: &str, name: &str) -> bool {
    match dir {
        Dir::In => {
            name.starts_with("Kvak Microphone")
                || name.starts_with("CABLE Output")
                || [
                    "coreaudio:KvakMicrophone_UID",
                    "pulseaudio:kvak_microphone",
                    "pulseaudio:kvak_feed.monitor",
                ]
                .contains(&id)
        }
        Dir::Out => {
            name.starts_with("CABLE Input")
                || ["coreaudio:KvakFeed_UID", "pulseaudio:kvak_feed"].contains(&id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_devices_are_recognised() {
        assert!(is_own(Dir::In, "wasapi:{0.0.1}", "CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_own(Dir::In, "coreaudio:KvakMicrophone_UID", "Kvak Microphone"));
        assert!(is_own(Dir::Out, "pulseaudio:kvak_feed", "Null Output"));
        assert!(!is_own(Dir::In, "coreaudio:BuiltInMicrophoneDevice", "MacBook Pro Microphone"));
    }

    fn device(id: &str, name: &str, is_default: bool) -> DeviceInfo {
        DeviceInfo { id: id.into(), name: name.into(), is_default }
    }

    #[test]
    fn names_match_loosely_but_not_too_loosely() {
        let cable = device("wasapi:x", "CABLE Input (VB-Audio Virtual Cable)", false);
        assert!(matches_name("CABLE Input", &cable));
        assert!(!matches_name("CABLE", &cable));
        assert!(matches_name("kvak_feed", &device("pulseaudio:kvak_feed", "Kvak", false)));
    }

    #[test]
    fn default_never_loops_into_own_microphone() {
        let list = [
            device("coreaudio:KvakMicrophone_UID", "Kvak Microphone", true),
            device("coreaudio:mic", "Микрофон", false),
        ];
        assert_eq!(pick_default(&list, Dir::In, None).as_deref(), Some("coreaudio:mic"));
        assert_eq!(pick_default(&list[..1], Dir::In, None), None);

        let outs = [device("a", "CABLE Input (VB)", true), device("b", "Колонки", false)];
        assert_eq!(pick_default(&outs, Dir::Out, None).as_deref(), Some("b"));
        let same = Which::Id("b".into());
        assert_eq!(pick_default(&outs, Dir::Out, Some(&same)), None);
    }
}

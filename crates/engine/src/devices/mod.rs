// SPDX-License-Identifier: Apache-2.0
//! Devices. Outside they are the same on every OS: an output asks for stereo `f32`, an
//! input gives mono `f32`, the rate stays native. The number of channels and the sample
//! format are hidden inside.

use std::path::PathBuf;

use crate::{DeviceInfo, Devices, Loss};

#[cfg_attr(target_os = "macos", path = "hal.rs")]
#[cfg_attr(not(target_os = "macos"), path = "other.rs")]
mod imp;
#[cfg(windows)]
mod notify;

pub use imp::{Stream, all_ids, mic_access, watch_system};

/// The second number: how many frames of the same callback are still ahead. A long
/// callback comes in parts.
pub type OutFn = Box<dyn FnMut(&mut [f32], usize) + Send>;
pub type InFn = Box<dyn FnMut(&[f32]) + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    In,
    Out,
}

/// Which device is needed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Which {
    Default,
    Id(String),
    Name(String),
    /// Not a device: the files of the effect, see [`crate::effect`].
    Effect(Vec<PathBuf>),
}

/// What happened to an open stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The device is gone: wait and try again.
    Gone(Loss),
    /// The device is there but changed its rate or format: open it anew.
    Changed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum MicAccess {
    /// The person has not answered the prompt yet.
    Unknown,
    Denied,
    /// Allowed, or the OS cannot forbid it.
    Granted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    Denied,
    Lost(Loss),
}

impl From<Loss> for OpenError {
    fn from(why: Loss) -> Self {
        Self::Lost(why)
    }
}

/// A device that is found but not open yet.
pub struct Found {
    device: imp::Device,
    pub id: String,
    pub rate: u32,
    /// How many frames to expect in one callback.
    pub block: u32,
    /// The system reports a change of the default device by itself. Otherwise one has to
    /// ask.
    pub tells_default: bool,
    /// The system ends the stream when its device is gone. Otherwise it may put it onto another
    /// one without a word.
    pub tells_loss: bool,
}

/// We ask the system for a block of 5 ms. Twice as large would save fractions of a percent
/// of CPU but add delay both to the own sound and to the voice.
pub const BLOCK: u32 = 256;

/// Finds a microphone or headphones. `virt`: the virtual output, which must not be
/// taken for headphones.
pub fn find(dir: Dir, which: &Which, block: u32, virt: Option<&Which>) -> Result<Found, OpenError> {
    let list = imp::list(dir);
    let picked = match which {
        Which::Default => pick_default(&list, dir, virt).ok_or(Loss::NotFound),
        Which::Id(id) if list.iter().any(|d| d.id == *id && !usable(d, dir, virt)) => {
            return Err(Loss::OwnDevice.into());
        }
        _ => resolve(&list, which),
    };
    imp::find(dir, &or_forget(picked)?, block)
}

/// Finds the virtual output. It may be hidden from enumeration.
pub fn find_virtual(which: &Which, block: u32) -> Result<Found, OpenError> {
    imp::find(Dir::Out, &or_forget(resolve(&imp::list(Dir::Out), which))?, block)
}

/// The wanted one is not in the list. The list may have come from the fallback ALSA while
/// PulseAudio was restarting, so next time we ask again.
fn or_forget(picked: Result<String, Loss>) -> Result<String, Loss> {
    picked.inspect_err(|_| imp::forget_lost())
}

/// The device that answers to "system default" right now.
pub fn default_id(dir: Dir, virt: Option<&Which>) -> Option<String> {
    pick_default(&imp::list(dir), dir, virt)
}

/// Whether the device of an open stream is missing from the list of all ids. A list that knows no
/// device of the same sound system says nothing: the connection to the server is lost, or this is
/// the fallback ALSA. Such a stream ends by itself.
pub fn is_gone(id: &str, all: &[String]) -> bool {
    let system = |id: &str| id.split_once(':').map(|(system, _)| system.to_owned());
    all.iter().any(|other| system(other) == system(id)) && all.iter().all(|other| other != id)
}

fn resolve(list: &[DeviceInfo], which: &Which) -> Result<String, Loss> {
    match which {
        Which::Id(id) => Ok(id.clone()),
        Which::Name(name) => {
            list.iter().find(|d| matches_name(name, d)).map(|d| d.id.clone()).ok_or(Loss::NotFound)
        }
        // Only the microphone and the headphones have a "default" of their own.
        Which::Default | Which::Effect(_) => Err(Loss::NotFound),
    }
}

/// Our own virtual microphone as the default would make a loop, and VB-Cable likes to
/// become the default output on install. Then we take the first one that is not ours.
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

/// Lists for the settings. Our own virtual devices are not in them.
pub fn all() -> Devices {
    let visible = |dir| imp::list(dir).into_iter().filter(|d| !is_own(dir, &d.id, &d.name)).collect();
    Devices { inputs: visible(Dir::In), outputs: visible(Dir::Out) }
}

/// On Windows a name looks like "CABLE Input (VB-Audio Virtual Cable)", on Linux
/// `hitpad_feed` is a part of the id and the name for people is different.
fn matches_name(wanted: &str, d: &DeviceInfo) -> bool {
    d.name == wanted
        || d.id.split_once(':').is_some_and(|(_, tail)| tail == wanted)
        || d.name.strip_prefix(wanted).is_some_and(|rest| rest.starts_with(" ("))
}

/// The ends of the virtual microphone of hitpad. The names are described in docs/driver.md.
fn is_own(dir: Dir, id: &str, name: &str) -> bool {
    match dir {
        Dir::In => {
            name.starts_with("Hitpad Microphone")
                || name.starts_with("CABLE Output")
                || [
                    "coreaudio:HitpadMicrophone_UID",
                    "pulseaudio:hitpad_microphone",
                    "pulseaudio:hitpad_feed.monitor",
                ]
                .contains(&id)
        }
        Dir::Out => {
            name.starts_with("CABLE Input")
                || ["coreaudio:HitpadFeed_UID", "pulseaudio:hitpad_feed"].contains(&id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    thread_local!(pub static FORGOTTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

    /// Otherwise the engine on Linux would stay on the fallback ALSA forever.
    #[test]
    #[cfg(target_os = "macos")]
    fn missing_name_makes_the_next_search_start_anew() {
        let absent = Which::Name("no such one".into());
        assert!(find_virtual(&absent, BLOCK).is_err_and(|e| e == Loss::NotFound.into()));
        assert!(FORGOTTEN.take());
        assert!(find(Dir::Out, &absent, BLOCK, None).is_err() && FORGOTTEN.take());
    }

    #[test]
    fn own_devices_are_recognised() {
        assert!(is_own(Dir::In, "wasapi:{0.0.1}", "CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_own(Dir::In, "coreaudio:HitpadMicrophone_UID", "Hitpad Microphone"));
        assert!(is_own(Dir::Out, "pulseaudio:hitpad_feed", "Null Output"));
        assert!(!is_own(Dir::In, "coreaudio:BuiltInMicrophoneDevice", "MacBook Pro Microphone"));
    }

    fn device(id: &str, name: &str, is_default: bool) -> DeviceInfo {
        DeviceInfo { id: id.into(), name: name.into(), is_default }
    }

    #[test]
    fn only_a_list_of_the_same_system_tells_of_a_loss() {
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let mic = "pulseaudio:mic";
        assert!(!is_gone(mic, &ids(&["pulseaudio:mic", "pulseaudio:hitpad_microphone"])));
        assert!(is_gone(mic, &ids(&["pulseaudio:hitpad_microphone"])));
        // The server does not answer, and the fallback has devices of its own.
        assert!(!is_gone(mic, &[]) && !is_gone(mic, &ids(&["alsa:default"])));
    }

    #[test]
    fn names_match_loosely_but_not_too_loosely() {
        let cable = device("wasapi:x", "CABLE Input (VB-Audio Virtual Cable)", false);
        assert!(matches_name("CABLE Input", &cable));
        assert!(!matches_name("CABLE", &cable));
        assert!(matches_name("hitpad_feed", &device("pulseaudio:hitpad_feed", "Hitpad", false)));
    }

    #[test]
    fn default_never_loops_into_own_microphone() {
        let list = [
            device("coreaudio:HitpadMicrophone_UID", "Hitpad Microphone", true),
            device("coreaudio:mic", "Microphone", false),
        ];
        assert_eq!(pick_default(&list, Dir::In, None).as_deref(), Some("coreaudio:mic"));
        assert_eq!(pick_default(&list[..1], Dir::In, None), None);

        let outs = [device("a", "CABLE Input (VB)", true), device("b", "Speakers", false)];
        assert_eq!(pick_default(&outs, Dir::Out, None).as_deref(), Some("b"));
        let same = Which::Id("b".into());
        assert_eq!(pick_default(&outs, Dir::Out, Some(&same)), None);
    }
}

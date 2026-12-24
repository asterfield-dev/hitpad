// SPDX-License-Identifier: Apache-2.0
//! The virtual microphone: one view of it for three systems.

#[cfg(target_os = "macos")]
pub(crate) mod cf;
#[cfg(target_os = "macos")]
mod hal;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as os;

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;
#[cfg(any(all(unix, not(target_os = "macos")), test))]
mod pactl;
#[cfg(all(unix, not(target_os = "macos")))]
use linux as os;
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod pulse;

#[cfg(not(windows))]
mod watch;
#[cfg(not(windows))]
pub use watch::watch;

#[cfg(any(windows, test))]
mod chain;
#[cfg(windows)]
pub mod effect;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as os;

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// `name`: what to choose as the microphone in Discord.
    Ready {
        target: Target,
        name: String,
    },
    /// Windows: our effect is not in the microphone asked about, and is in others. A program that
    /// listens to one of those hears the sounds.
    Elsewhere {
        target: Target,
    },
    Missing,
    NeedsRestart,
    Unsupported(Reason),
}

/// Why the virtual microphone does not work here. An enum and not text: the window has the
/// words for it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Reason {
    /// Linux: there is no `pactl` from the pulseaudio-utils package.
    #[error("pactl is not installed (package pulseaudio-utils)")]
    NoPactl,
    /// Linux: PulseAudio or pipewire-pulse does not answer.
    #[error("the PulseAudio sound server does not respond: {0}")]
    NoSoundServer(String),
    /// Windows: the system did not give the list of devices.
    #[error("cannot list the audio devices: {0}")]
    NoDeviceList(String),
    /// Windows: VB-CABLE is not ours, its own installer removes it.
    #[error("VB-CABLE is removed with its own installer: VBCABLE_Setup, Remove Driver")]
    OwnUninstaller,
}

/// Where the engine sends the sound for the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The UID of a Core Audio device. The device is hidden: no list has it.
    CoreAudioUid(String),
    /// Linux: the name of a sink in PulseAudio. Windows: `cpal::DeviceId::id()` without "wasapi:".
    DeviceNamed(String),
    /// Windows: the microphones of the person that have our effect, by the files that lead to it.
    Microphones(Vec<PathBuf>),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The person closed the password window: that is not a failure to show.
    #[error("installation cancelled")]
    Cancelled,
    #[error("driver files not found: {0}")]
    PayloadMissing(String),
    /// The files of the driver are not those the program was built with: damaged or replaced.
    #[error("the driver files do not match this build of hitpad")]
    PayloadChanged,
    #[error("the installer failed: {0}")]
    Failed(String),
    /// Windows: also when the effect did not work, and everything is back as it was.
    #[error("the installer finished, but the device did not appear")]
    DeviceNotAppeared,
    #[error("no microphone is connected")]
    NoMicrophone,
    #[error(transparent)]
    Unsupported(#[from] Reason),
}

/// A quick check that changes nothing in the system. `mic`: the microphone chosen in hitpad, by its
/// `cpal` id, or `None` for the one of the system. Here and below only Windows looks at it: there
/// the sounds go into that very microphone.
pub fn detect(mic: Option<&str>) -> State {
    #[cfg(windows)]
    return os::detect(mic);
    #[cfg(not(windows))]
    {
        let _ = mic;
        os::detect()
    }
}

/// What there is to say beside [`State`]. Only on Windows, elsewhere there is never a note. The
/// first three come with any state: with `Ready` another microphone or VB-CABLE works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// Our effect was in the microphone, and an update of Windows or of the sound driver took it
    /// out. [`install`] puts it back where it was.
    Lost,
    /// All effects of the microphone are off: in the settings of Windows, or Windows did it after
    /// a failure of one of them. [`install`] switches ours on.
    Off,
    /// The effect is from another hitpad and does not understand this one. [`install`] puts the
    /// right one in its place.
    Outdated,
    /// This Windows does not take our effect. What is left is VB-CABLE, see [`open_cable_page`].
    /// With `Ready` it is there already.
    OnlyCable,
    /// With `Ready`. Windows no longer cleans the voice of this microphone in calls. Removing the
    /// effect brings that back.
    CleanerLost,
    /// With `Ready`. Some programs hear the voice without the sounds.
    Partly,
}

/// As quick as [`detect`]. When several notes are true, this is the most important one: first
/// what is wrong with the microphone that programs take by themselves, then what is to say about
/// the one in use, then the others.
pub fn note(mic: Option<&str>) -> Option<Note> {
    #[cfg(windows)]
    return os::note(mic);
    #[cfg(not(windows))]
    {
        let _ = mic;
        None
    }
}

/// Call this first in `main`, with the arguments of the program. On Windows installing takes a
/// second copy of hitpad with the rights of an administrator: that one does its work here and ends.
/// The uninstaller of hitpad runs `hitpad.exe --microphone-effect remove`.
pub fn run_elevated(args: &[std::ffi::OsString]) {
    #[cfg(windows)]
    effect::run_elevated(args);
    #[cfg(not(windows))]
    let _ = args;
}

/// Opens the page of VB-CABLE in the browser, for a button. Nothing here opens it by itself.
pub fn open_cable_page() -> Result<(), Error> {
    crate::system::open_url("https://vb-audio.com/Cable/").map_err(|error| Error::Failed(error.to_string()))
}

/// Installs the virtual microphone. Blocks the thread while the person types the password, so
/// do not call it from the thread of the window. `prompt`: how to explain the password (only
/// macOS asks for it).
pub fn install(prompt: &str, mic: Option<&str>) -> Result<(), Error> {
    #[cfg(windows)]
    let prompt = {
        let _ = prompt;
        mic
    };
    #[cfg(not(windows))]
    let _ = mic;
    os::install(prompt)
}

pub fn uninstall(prompt: &str) -> Result<(), Error> {
    os::uninstall(prompt)
}

/// The programs that read the virtual microphone now, except for us.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listeners {
    pub count: usize,
    /// In the order of the alphabet. Shorter than `count` if the system does not tell some name.
    pub names: Vec<String>,
}

impl Listeners {
    /// Two streams of one program are one listener, those without a name are counted one by one.
    fn collect(found: impl Iterator<Item = Option<String>>) -> Self {
        let (mut names, mut unnamed) = (std::collections::BTreeSet::new(), 0);
        for name in found {
            match name {
                Some(name) => _ = names.insert(name),
                None => unnamed += 1,
            }
        }
        Self { count: names.len() + unnamed, names: names.into_iter().collect() }
    }
}

/// Cheap but not instant: once a second and not from the thread of the window. Any failure looks
/// like "nobody listens".
pub fn listeners() -> Listeners {
    os::listeners().unwrap_or_default()
}

/// Certain, unlike an empty answer of [`listeners`]: the system was asked and has answered.
pub fn nobody_listens() -> bool {
    os::listeners().is_some_and(|found| found.count == 0)
}

/// Says nothing, and that counts as "somebody listens": with VB-CABLE the voice goes through hitpad
/// all the time. IAudioSessionNotification and IAudioSessionEvents could tell, but nobody has
/// tried yet whether they are to be relied on.
#[cfg(windows)]
pub fn watch(_tell: impl FnMut(Option<bool>) + Send + 'static) {}

/// Keep it while the program runs and take it before `install`. On Linux the last running copy
/// removes the modules when it quits; on the other systems the driver stays and the guard does
/// nothing.
pub fn guard() -> Guard {
    Guard {
        #[cfg(all(unix, not(target_os = "macos")))]
        _share: os::Share::new(),
    }
}

#[must_use = "on Linux the devices go away when the guard is dropped"]
pub struct Guard {
    #[cfg(all(unix, not(target_os = "macos")))]
    _share: os::Share,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_program_is_one_listener() {
        let found = ["OBS", "Discord", "OBS"].map(|name| Some(name.to_owned()));
        let all = Listeners::collect(found.into_iter().chain([None]));
        assert_eq!(all, Listeners { count: 3, names: vec!["Discord".into(), "OBS".into()] });
        assert_eq!(Listeners::collect(std::iter::empty()), Listeners::default());
    }
}

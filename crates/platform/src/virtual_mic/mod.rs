//! Виртуальный микрофон: единый вид на три ОС.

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
    /// `name`: что выбирать микрофоном в Discord.
    Ready {
        target: Target,
        name: String,
    },
    Missing,
    NeedsRestart,
    Unsupported(Reason),
}

/// Почему виртуальный микрофон здесь не работает. Перечисление, а не строка:
/// переводит его интерфейс.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Reason {
    /// Linux: нет программы `pactl` из пакета pulseaudio-utils.
    #[error("pactl is not installed (package pulseaudio-utils)")]
    NoPactl,
    /// Linux: PulseAudio или pipewire-pulse не отвечает.
    #[error("the PulseAudio sound server does not respond: {0}")]
    NoSoundServer(String),
    /// Windows: система не отдала список устройств.
    #[error("cannot list the audio devices: {0}")]
    NoDeviceList(String),
    /// Windows: VB-CABLE чужой, удаляет его свой установщик.
    #[error("VB-CABLE is removed with its own installer: VBCABLE_Setup, Remove Driver")]
    OwnUninstaller,
}

/// Куда движку выводить звук для собеседников.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// UID устройства Core Audio. Устройство скрытое: в списках его нет.
    CoreAudioUid(String),
    /// Linux: имя sink в PulseAudio. Windows: `cpal::DeviceId::id()`, без "wasapi:".
    DeviceNamed(String),
    /// Windows: the microphones of the person that have our effect, by the files that lead to it.
    Microphones(Vec<PathBuf>),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Человек сам закрыл окно пароля: показывать это как сбой не нужно.
    #[error("installation cancelled")]
    Cancelled,
    #[error("driver files not found: {0}")]
    PayloadMissing(String),
    /// Файлы драйвера не те, с которыми собрана программа: испорчены или подменены.
    #[error("the driver files do not match this build of kvak")]
    PayloadChanged,
    #[error("the installer failed: {0}")]
    Failed(String),
    #[error("the installer finished, but the device did not appear")]
    DeviceNotAppeared,
    #[error(transparent)]
    Unsupported(#[from] Reason),
}

/// Быстрая проверка без изменений в системе.
pub fn detect() -> State {
    os::detect()
}

/// Ставит виртуальный микрофон. Блокирует поток, пока человек вводит пароль,
/// поэтому вызывать не из потока интерфейса. `prompt`: чем объяснить пароль
/// (спрашивает только macOS).
pub fn install(prompt: &str) -> Result<(), Error> {
    os::install(prompt)
}

pub fn uninstall(prompt: &str) -> Result<(), Error> {
    os::uninstall(prompt)
}

/// Программы, которые сейчас читают виртуальный микрофон, кроме нас.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listeners {
    pub count: usize,
    /// По алфавиту. Короче `count`, если система чьё-то имя не говорит.
    pub names: Vec<String>,
}

impl Listeners {
    /// Два потока одной программы это один слушатель, безымянные считаем каждого.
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

/// Дёшево, но не мгновенно (на Linux запускает `pactl`): раз в секунду и не из
/// потока интерфейса. Любой сбой выглядит как «никто не слушает».
pub fn listeners() -> Listeners {
    os::listeners()
}

/// Держать, пока приложение работает, и взять до `install`. На Linux модули при
/// выходе снимает последняя из работающих копий; на остальных системах драйвер
/// остаётся, и guard ничего не делает.
pub fn guard() -> Guard {
    Guard {
        #[cfg(all(unix, not(target_os = "macos")))]
        _share: os::Share::new(),
    }
}

#[must_use = "на Linux устройства снимаются, когда guard уничтожен"]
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

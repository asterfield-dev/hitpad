//! Виртуальный микрофон: единый вид на три ОС.

#[cfg(target_os = "macos")]
pub(crate) mod cf;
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

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as os;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// `name`: что выбирать микрофоном в Discord.
    Ready {
        target: Target,
        name: String,
    },
    Missing,
    NeedsRestart,
    Unsupported(String),
}

/// Куда движку выводить звук для собеседников.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// UID устройства Core Audio. Устройство скрытое: в списках его нет.
    CoreAudioUid(String),
    /// Linux: имя sink в PulseAudio. Windows: `cpal::DeviceId::id()`, без "wasapi:".
    DeviceNamed(String),
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Человек сам закрыл окно пароля: показывать это как сбой не нужно.
    #[error("Установка отменена")]
    Cancelled,
    #[error("Не найдены файлы драйвера: {0}")]
    PayloadMissing(String),
    #[error("Установщик завершился с ошибкой: {0}")]
    Failed(String),
    #[error("Установщик отработал, но устройство так и не появилось")]
    DeviceNotAppeared,
    #[error("{0}")]
    Unsupported(String),
}

/// Быстрая проверка без изменений в системе.
pub fn detect() -> State {
    os::detect()
}

/// Ставит виртуальный микрофон. Блокирует поток, пока человек вводит пароль,
/// поэтому вызывать не из потока интерфейса.
pub fn install() -> Result<(), Error> {
    os::install()
}

pub fn uninstall() -> Result<(), Error> {
    os::uninstall()
}

/// Держать, пока приложение работает. На Linux при выходе снимает созданные
/// модули; на остальных системах драйвер остаётся, и guard ничего не делает.
/// Брать только в первом экземпляре: второй снял бы устройства из-под него.
pub fn guard() -> Guard {
    Guard(())
}

#[must_use = "на Linux устройства снимаются, когда guard уничтожен"]
pub struct Guard(());

impl Drop for Guard {
    fn drop(&mut self) {
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = os::uninstall();
    }
}

//! Виртуальный микрофон: есть ли он, установка, плашка над плитками.

use std::time::Duration;

use kvak_engine::{Health, Link, VirtualOut};
use kvak_library::Notice;
use kvak_library::model::Device;
use kvak_platform::virtual_mic::{self, Error, Reason, State, Target};
use slint::{ComponentHandle, SharedString, Timer, TimerMode};

use crate::app::App;
use crate::{post, ui, with};

/// Как часто на Linux проверять, на месте ли устройство.
const WATCH: Duration = Duration::from_secs(5);
const WATCH_MAX: Duration = Duration::from_secs(60);

pub struct VirtualMic {
    pub state: State,
    /// It is being installed or removed right now.
    pub busy: bool,
    /// Почему не вышла последняя установка.
    error: Option<Error>,
    /// Микрофон только что поставили: объясняем, что выбрать в Discord.
    just_installed: bool,
    /// Плашка об устройстве, которую человек закрыл, до следующей перемены.
    hidden: Option<ui::BannerKind>,
    watch: Timer,
}

impl VirtualMic {
    pub fn new() -> Self {
        Self {
            state: virtual_mic::detect(),
            busy: false,
            error: None,
            just_installed: false,
            hidden: None,
            watch: Timer::default(),
        }
    }

    pub fn output(&self) -> VirtualOut {
        match &self.state {
            State::Ready { target: Target::CoreAudioUid(uid), .. } => VirtualOut::CoreAudioUid(uid.clone()),
            State::Ready { target: Target::DeviceNamed(name), .. } => VirtualOut::Device(name.clone()),
            _ => VirtualOut::None,
        }
    }
}

impl App {
    /// На Linux устройство создаём сами при каждом запуске: пароль не нужен.
    pub fn prepare_virtual_mic(&mut self) {
        if cfg!(target_os = "linux") {
            self.install_driver();
            self.mic.watch.start(TimerMode::Repeated, WATCH, || with(|a| a.revive_virtual_mic()));
        }
    }

    /// Перезапуск pipewire-pulse уносит наши модули. Потерю уже заметил движок,
    /// так что пока всё хорошо, проверка ничего не стоит.
    fn revive_virtual_mic(&mut self) {
        let lost = match &self.mic.state {
            State::Ready { .. } => matches!(self.engine.snapshot().health.virtual_out, Link::Lost(_)),
            State::Unsupported(Reason::NoSoundServer(_)) => true,
            // Удалил сам человек, или ставить нечем.
            _ => false,
        };
        // Не помогло: в следующий раз ждём вдвое дольше.
        let wait = if lost { (self.mic.watch.interval() * 2).min(WATCH_MAX) } else { WATCH };
        if wait != self.mic.watch.interval() {
            self.mic.watch.set_interval(wait);
        }
        if lost {
            self.install_driver();
        }
    }

    pub fn install_driver(&mut self) {
        self.change_driver(virtual_mic::install, |tr| tr.invoke_install_prompt());
    }

    pub fn remove_driver(&mut self) {
        self.change_driver(virtual_mic::uninstall, |tr| tr.invoke_uninstall_prompt());
    }

    /// `prompt`: чем macOS объяснит запрос пароля.
    fn change_driver(&mut self, job: fn(&str) -> Result<(), Error>, prompt: fn(&ui::Tr) -> SharedString) {
        if self.mic.busy {
            return;
        }
        self.mic.busy = true;
        self.mic.error = None;
        self.show_driver();
        // Без окна ставит только Linux, а там пароля не спрашивают.
        let prompt = self.ui.as_ref().map(|ui| prompt(&ui.global::<ui::Tr>())).unwrap_or_default();
        // Человек вводит пароль: ждать этого в потоке интерфейса нельзя.
        std::thread::spawn(move || {
            let result = job(&prompt);
            let state = virtual_mic::detect();
            post(move |a| a.driver_changed(result, state));
        });
    }

    fn driver_changed(&mut self, result: Result<(), Error>, state: State) {
        self.mic.busy = false;
        match result {
            Ok(()) | Err(Error::Cancelled) => {}
            Err(e) => self.mic.error = Some(e),
        }
        let was_ready = matches!(self.mic.state, State::Ready { .. });
        self.set_driver_state(state);
        let ready = matches!(self.mic.state, State::Ready { .. });
        if ready && !was_ready && !self.lib.settings.seen_discord_hint {
            self.mic.just_installed = true;
        }
        self.show_driver();
    }

    fn set_driver_state(&mut self, state: State) {
        if self.mic.state != state {
            self.mic.state = state;
            self.apply_devices();
        }
    }

    /// Окно снова в фокусе: возможно, драйвер поставили или убрали снаружи.
    pub fn recheck_driver(&mut self) {
        // На Linux проверка запускает pactl, а устройство там наше собственное.
        if self.mic.busy || cfg!(target_os = "linux") {
            return;
        }
        let was_ready = matches!(self.mic.state, State::Ready { .. });
        self.set_driver_state(virtual_mic::detect());
        if !was_ready && matches!(self.mic.state, State::Ready { .. }) {
            self.mic.just_installed = !self.lib.settings.seen_discord_hint;
        }
        self.show_driver();
    }

    pub fn show_driver(&self) {
        let Some(ui) = &self.ui else { return };
        let prefs = ui.global::<ui::Prefs>();
        prefs.set_driver(match &self.mic.state {
            _ if self.mic.busy => ui::DriverState::Installing,
            State::Ready { .. } => ui::DriverState::Ready,
            State::Missing => ui::DriverState::Missing,
            State::NeedsRestart => ui::DriverState::Restart,
            State::Unsupported(_) => ui::DriverState::Unsupported,
        });
        prefs.set_driver_name(self.driver_name().into());
        prefs.set_driver_error(self.driver_error());
        self.show_banner(&self.engine.snapshot().health);
    }

    /// Почему микрофона нет, словами. Виды ошибок описаны у `Tr.driver-error`.
    fn driver_error(&self) -> SharedString {
        let Some(ui) = &self.ui else { return SharedString::default() };
        let (kind, detail) = match (&self.mic.state, &self.mic.error) {
            (State::Unsupported(reason), _) => unsupported(reason),
            (_, None) => return SharedString::default(),
            (_, Some(Error::PayloadMissing(_))) => (0, String::new()),
            (_, Some(Error::Failed(detail))) => (1, detail.clone()),
            (_, Some(Error::DeviceNotAppeared)) => (2, String::new()),
            (_, Some(Error::PayloadChanged)) => (4, String::new()),
            (_, Some(Error::Unsupported(reason))) => unsupported(reason),
            // The person closed the password dialog: nobody has to be told.
            (_, Some(Error::Cancelled)) => return SharedString::default(),
        };
        ui.global::<ui::Tr>().invoke_driver_error(kind, detail.into())
    }

    fn driver_name(&self) -> &str {
        match &self.mic.state {
            State::Ready { name, .. } => name,
            _ if cfg!(windows) => "CABLE Output",
            _ => "Kvak Microphone",
        }
    }

    // ---- Плашка ----

    pub fn bind_banner(&self, window: &ui::AppWindow) {
        let banner = window.global::<ui::Banner>();
        banner.on_act(|| with(|a| a.banner_acted()));
        banner.on_dismiss(|| with(|a| a.banner_dismissed()));
    }

    /// Одна плашка, самая важная. Зовётся с каждым кадром индикаторов, но
    /// Slint перерисует её, только если что-то изменилось.
    pub fn show_banner(&self, health: &Health) {
        let Some(ui) = &self.ui else { return };
        let (kind, detail) = self.banner(health);
        let banner = ui.global::<ui::Banner>();
        let hidden = self.mic.hidden == Some(kind);
        banner.set_kind(if hidden { ui::BannerKind::None } else { kind });
        banner.set_detail(detail);
        banner.set_busy(self.mic.busy);
    }

    fn banner(&self, health: &Health) -> (ui::BannerKind, SharedString) {
        use ui::BannerKind::*;
        if let Some(notice) = self.lib.notices.first() {
            return (Error, self.explain_notice(notice));
        }
        if self.mic.just_installed {
            return (PickInDiscord, self.driver_name().into());
        }
        let name = |device: &Device| match device {
            Device::Id { name, .. } => SharedString::from(name.as_str()),
            _ => SharedString::default(),
        };
        match (&self.mic.state, &health.mic, &health.monitor) {
            (_, Link::Denied, _) => (MicDenied, SharedString::default()),
            (State::NeedsRestart, ..) => (Restart, SharedString::default()),
            (_, Link::Lost(_), _) => (MicLost, name(&self.lib.settings.mic)),
            (_, _, Link::Lost(_)) => (OutputLost, name(&self.lib.settings.monitor)),
            (State::Missing, ..) if !self.lib.settings.dismissed_mic_banner || self.mic.busy => {
                (InstallMic, self.driver_error())
            }
            _ => (None, SharedString::default()),
        }
    }

    fn explain_notice(&self, notice: &Notice) -> SharedString {
        let Some(ui) = &self.ui else { return SharedString::default() };
        let tr = ui.global::<ui::Tr>();
        let file = |path: &std::path::Path| -> SharedString {
            path.file_name().unwrap_or_default().to_string_lossy().as_ref().into()
        };
        match notice {
            Notice::LibraryBroken { backup, recovered } => {
                tr.invoke_library_broken(*recovered as i32, file(backup))
            }
            Notice::SettingsBroken { backup } => tr.invoke_settings_broken(file(backup)),
            Notice::Damaged { backup } => tr.invoke_partly_broken(file(backup)),
        }
    }

    fn banner_acted(&mut self) {
        let Some(ui) = &self.ui else { return };
        match ui.global::<ui::Banner>().get_kind() {
            ui::BannerKind::InstallMic => self.install_driver(),
            ui::BannerKind::MicDenied => open_mic_privacy(),
            ui::BannerKind::MicLost | ui::BannerKind::OutputLost => {
                self.open_prefs(ui::SettingsPage::Devices);
            }
            _ => self.banner_dismissed(),
        }
    }

    fn banner_dismissed(&mut self) {
        let Some(ui) = &self.ui else { return };
        let kind = ui.global::<ui::Banner>().get_kind();
        match kind {
            ui::BannerKind::InstallMic => {
                self.lib.settings.dismissed_mic_banner = true;
                self.save_settings();
            }
            ui::BannerKind::PickInDiscord => {
                self.mic.just_installed = false;
                self.lib.settings.seen_discord_hint = true;
                self.save_settings();
            }
            ui::BannerKind::Error => {
                self.lib.notices.remove(0);
            }
            kind => self.mic.hidden = Some(kind),
        }
        self.show_banner(&self.engine.snapshot().health);
    }

    pub fn discord_explained(&mut self) {
        self.mic.just_installed = false;
    }

    /// Устройства сменили в настройках: старую «закрыл» больше не помним.
    pub fn forget_hidden_banner(&mut self) {
        self.mic.hidden = None;
    }
}

/// The kind for `Tr.driver-error` and what the system said.
fn unsupported(reason: &Reason) -> (i32, String) {
    match reason {
        Reason::NoPactl => (5, String::new()),
        Reason::NoSoundServer(detail) => (6, detail.clone()),
        Reason::NoDeviceList(detail) => (7, detail.clone()),
        Reason::OwnUninstaller => (8, String::new()),
    }
}

fn open_mic_privacy() {
    let url = if cfg!(target_os = "macos") {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
    } else if cfg!(windows) {
        "ms-settings:privacy-microphone"
    } else {
        return;
    };
    if let Err(e) = kvak_platform::system::open_url(url) {
        eprintln!("kvak: {e}");
    }
}

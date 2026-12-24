//! Виртуальный микрофон: есть ли он, установка, плашка над плитками.

use kvak_engine::{Health, Link, VirtualOut};
use kvak_library::Notice;
use kvak_library::model::Device;
use kvak_platform::virtual_mic::{self, Error, State, Target};
use slint::{ComponentHandle, SharedString};

use crate::app::App;
use crate::{post, ui, with};

pub struct VirtualMic {
    state: State,
    busy: bool,
    /// Почему не вышла последняя установка.
    error: String,
    /// Микрофон только что поставили: объясняем, что выбрать в Discord.
    just_installed: bool,
    /// Плашка об устройстве, которую человек закрыл, до следующей перемены.
    hidden: Option<ui::BannerKind>,
}

impl VirtualMic {
    pub fn new() -> Self {
        Self {
            state: virtual_mic::detect(),
            busy: false,
            error: String::new(),
            just_installed: false,
            hidden: None,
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
            self.change_driver(virtual_mic::install);
        }
    }

    pub fn install_driver(&mut self) {
        self.change_driver(virtual_mic::install);
    }

    pub fn remove_driver(&mut self) {
        self.change_driver(virtual_mic::uninstall);
    }

    fn change_driver(&mut self, job: fn() -> Result<(), Error>) {
        if self.mic.busy {
            return;
        }
        self.mic.busy = true;
        self.mic.error.clear();
        self.show_driver();
        // Человек вводит пароль: ждать этого в потоке интерфейса нельзя.
        std::thread::spawn(move || {
            let result = job();
            let state = virtual_mic::detect();
            post(move |a| a.driver_changed(result, state));
        });
    }

    fn driver_changed(&mut self, result: Result<(), Error>, state: State) {
        self.mic.busy = false;
        match result {
            Ok(()) | Err(Error::Cancelled) => {}
            Err(e) => self.mic.error = e.to_string(),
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
        prefs.set_driver_error(match &self.mic.state {
            State::Unsupported(reason) => reason.as_str().into(),
            _ => self.mic.error.as_str().into(),
        });
        self.show_banner(&self.engine.snapshot().health);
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
                (InstallMic, self.mic.error.as_str().into())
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

    /// Устройства сменили в настройках: старую «закрыл» больше не помним.
    pub fn forget_hidden_banner(&mut self) {
        self.mic.hidden = None;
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

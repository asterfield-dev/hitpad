// SPDX-License-Identifier: Apache-2.0
//! The virtual microphone: whether it is there, how it is installed, the banner above the tiles.

use std::cell::RefCell;
use std::time::Duration;

use hitpad_engine::{Health, Link, VirtualOut};
use hitpad_library::Notice;
use hitpad_library::model::{Device, Settings};
use hitpad_platform::system;
use hitpad_platform::virtual_mic::{self, Error, Note, Reason, State, Target};
use slint::{ComponentHandle, SharedString, Timer, TimerMode};

use crate::app::App;
use crate::{post, ui, with};

/// How often to check on Linux that the device is in its place.
const WATCH: Duration = Duration::from_secs(5);
const WATCH_MAX: Duration = Duration::from_secs(60);

pub struct VirtualMic {
    pub state: State,
    /// What there is to say beside the state (Windows).
    note: Option<Note>,
    /// It is being installed or removed right now.
    pub busy: bool,
    /// Why the last installation failed.
    error: Option<Error>,
    /// The microphone was installed just now: explain what to choose in Discord.
    just_installed: bool,
    /// There was another way before, so Discord has the wrong microphone chosen now.
    moved: bool,
    /// What the person has closed is not said again until it works and breaks once more.
    hidden: RefCell<Vec<ui::BannerKind>>,
    watch: Timer,
}

impl VirtualMic {
    /// `mic`: the microphone the person chose, see [`chosen`].
    pub fn new(mic: Option<&str>) -> Self {
        Self {
            state: virtual_mic::detect(mic),
            note: virtual_mic::note(mic),
            busy: false,
            error: None,
            just_installed: false,
            moved: false,
            hidden: RefCell::default(),
            watch: Timer::default(),
        }
    }

    pub fn output(&self) -> VirtualOut {
        match &self.state {
            State::Ready { target, .. } | State::Elsewhere { target } => match target {
                Target::CoreAudioUid(uid) => VirtualOut::CoreAudioUid(uid.clone()),
                Target::DeviceNamed(name) => VirtualOut::Device(name.clone()),
                Target::Microphones(files) => VirtualOut::Microphones(files.clone()),
            },
            State::Missing | State::NeedsRestart | State::Unsupported(_) => VirtualOut::None,
        }
    }

    /// How the sounds get to the others on this system.
    pub fn way(&self) -> ui::MicSetup {
        match &self.state {
            _ if cfg!(target_os = "macos") => ui::MicSetup::Driver,
            _ if !cfg!(windows) => ui::MicSetup::Builtin,
            State::Ready { target: Target::DeviceNamed(_), .. } => ui::MicSetup::Download,
            _ if self.note == Some(Note::OnlyCable) => ui::MicSetup::Download,
            _ => ui::MicSetup::Inline,
        }
    }

    /// VB-CABLE works, but the effect would do without it.
    fn could_do_without_cable(&self) -> bool {
        self.way() == ui::MicSetup::Download
            && matches!(self.state, State::Ready { .. })
            && self.note != Some(Note::OnlyCable)
    }

    /// The voice goes to the others through hitpad, so hitpad can switch it off and make it louder.
    /// With our effect on Windows it goes by itself.
    pub fn has_voice(&self) -> bool {
        self.way() != ui::MicSetup::Inline
    }
}

/// The microphone the person chose, or `None` for the one of the system.
pub fn chosen(settings: &Settings) -> Option<&str> {
    if let Device::Id { id, .. } = &settings.mic { Some(id) } else { None }
}

impl App {
    /// On Linux we make the device ourselves at every start: no password is needed.
    pub fn prepare_virtual_mic(&mut self) {
        if cfg!(target_os = "linux") {
            self.install_driver();
            self.mic.watch.start(TimerMode::Repeated, WATCH, || with(|a| a.revive_virtual_mic()));
        }
    }

    /// A restart of pipewire-pulse takes our modules away. The engine has noticed the loss
    /// already, so while all is well this check costs nothing.
    fn revive_virtual_mic(&mut self) {
        let lost = match &self.mic.state {
            State::Ready { .. } => matches!(self.engine.snapshot().health.virtual_out, Link::Lost(_)),
            State::Unsupported(Reason::NoSoundServer(_)) => true,
            // The person removed it, or there is nothing to install it with.
            _ => false,
        };
        // It did not help: wait twice as long the next time.
        let wait = if lost { (self.mic.watch.interval() * 2).min(WATCH_MAX) } else { WATCH };
        if wait != self.mic.watch.interval() {
            self.mic.watch.set_interval(wait);
        }
        if lost {
            self.install_driver();
        }
    }

    pub fn install_driver(&mut self) {
        if self.mic.way() == ui::MicSetup::Download {
            return self.open_cable_page();
        }
        self.install_inline();
    }

    /// The same though VB-CABLE is there.
    pub fn install_inline(&mut self) {
        self.change_driver(virtual_mic::install, |tr| tr.invoke_install_prompt());
    }

    pub fn remove_driver(&mut self) {
        self.change_driver(|prompt, _| virtual_mic::uninstall(prompt), |tr| tr.invoke_uninstall_prompt());
    }

    pub fn open_cable_page(&mut self) {
        if let Err(e) = virtual_mic::open_cable_page() {
            self.toast_error(|tr| tr.invoke_page_not_opened(e.to_string().into()));
        }
    }

    /// `prompt`: how macOS explains why it asks for the password.
    fn change_driver(
        &mut self,
        job: fn(&str, Option<&str>) -> Result<(), Error>,
        prompt: fn(&ui::Tr) -> SharedString,
    ) {
        if self.mic.busy {
            return;
        }
        self.mic.busy = true;
        self.mic.error = None;
        self.show_driver();
        // Without the window only Linux installs, and there no password is asked for.
        let prompt = self.ui.as_ref().map(|ui| prompt(&ui.global::<ui::Tr>())).unwrap_or_default();
        let mic = chosen(&self.lib.settings).map(str::to_owned);
        // A person types the password: the thread of the window cannot wait for that.
        std::thread::spawn(move || {
            let result = job(&prompt, mic.as_deref());
            let found = (virtual_mic::detect(mic.as_deref()), virtual_mic::note(mic.as_deref()));
            post(move |a| a.driver_changed(result, found));
        });
    }

    fn driver_changed(&mut self, result: Result<(), Error>, found: (State, Option<Note>)) {
        self.mic.busy = false;
        match result {
            Ok(()) | Err(Error::Cancelled) => {}
            Err(e) => self.mic.error = Some(e),
        }
        let was_ready = matches!(self.mic.state, State::Ready { .. });
        let old_way = self.mic.way();
        self.set_driver_state(found);
        let ready = matches!(self.mic.state, State::Ready { .. });
        self.mic.moved = was_ready && self.mic.way() != old_way;
        if ready && (self.mic.moved || !was_ready && !self.lib.settings.seen_discord_hint) {
            self.mic.just_installed = true;
        }
        self.show_driver();
    }

    fn set_driver_state(&mut self, (state, note): (State, Option<Note>)) {
        self.mic.note = note;
        if self.mic.state != state {
            self.mic.state = state;
            self.apply_devices();
        }
    }

    /// The window has the focus again, or another microphone was chosen: the driver may have been
    /// installed or removed elsewhere.
    pub fn recheck_driver(&mut self) {
        // On Linux the check starts pactl, and the device there is our own.
        if self.mic.busy || cfg!(target_os = "linux") {
            return;
        }
        let was_ready = matches!(self.mic.state, State::Ready { .. });
        let mic = chosen(&self.lib.settings);
        let found = (virtual_mic::detect(mic), virtual_mic::note(mic));
        self.set_driver_state(found);
        if !was_ready && matches!(self.mic.state, State::Ready { .. }) {
            self.mic.just_installed = !self.lib.settings.seen_discord_hint;
        }
        self.show_driver();
    }

    pub fn show_driver(&self) {
        let Some(ui) = &self.ui else { return };
        let prefs = ui.global::<ui::Prefs>();
        let offered = self.mic.could_do_without_cable();
        prefs.set_inline(match offered {
            true if self.mic.busy => ui::DriverState::Installing,
            true => ui::DriverState::Missing,
            false => ui::DriverState::Unsupported,
        });
        prefs.set_driver(match &self.mic.state {
            _ if self.mic.busy && !offered => ui::DriverState::Installing,
            State::Ready { .. } => ui::DriverState::Ready,
            State::Missing | State::Elsewhere { .. } => ui::DriverState::Missing,
            State::NeedsRestart => ui::DriverState::Restart,
            State::Unsupported(_) => ui::DriverState::Unsupported,
        });
        prefs.set_driver_name(self.driver_name().into());
        prefs.set_driver_error(self.driver_error());
        let tr = ui.global::<ui::Tr>();
        prefs.set_driver_note(self.mic.note.map_or_else(SharedString::default, |note| {
            tr.invoke_driver_note(match note {
                Note::Lost | Note::Off | Note::Outdated => 0,
                Note::CleanerLost => 1,
                Note::Partly => 2,
                Note::OnlyCable => 3,
            })
        }));
        let setup = ui.global::<ui::Setup>();
        let way = self.mic.way();
        setup.set_kind(way);
        // Where our own way has failed there is still the other one.
        setup.set_spare(way == ui::MicSetup::Inline && self.mic.error.is_some());
        self.show_voice();
        self.show_banner(&self.engine.snapshot().health);
    }

    /// Why there is no microphone, in words. The kinds are described at `Tr.driver-error`.
    fn driver_error(&self) -> SharedString {
        let Some(ui) = &self.ui else { return SharedString::default() };
        let (kind, detail) = match (&self.mic.state, &self.mic.error) {
            (State::Unsupported(reason), _) => unsupported(reason),
            (_, None) => return SharedString::default(),
            (_, Some(Error::PayloadMissing(_))) => (0, String::new()),
            (_, Some(Error::Failed(detail))) => (1, detail.clone()),
            (_, Some(Error::DeviceNotAppeared)) => (if cfg!(windows) { 9 } else { 2 }, String::new()),
            (_, Some(Error::NoMicrophone)) => (10, String::new()),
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
            _ => match self.mic.way() {
                // The page of the setup shows what is chosen now.
                ui::MicSetup::Inline => match &self.lib.settings.mic {
                    Device::Id { name, .. } => name,
                    _ => "",
                },
                ui::MicSetup::Download => "CABLE Output",
                _ => "Hitpad Microphone",
            },
        }
    }

    // ---- The banner ----

    pub fn bind_banner(&self, window: &ui::AppWindow) {
        let banner = window.global::<ui::Banner>();
        banner.on_act(|| with(|a| a.banner_acted()));
        banner.on_dismiss(|| with(|a| a.banner_dismissed()));
    }

    /// One banner, the most important one. Called with every frame of the meters, but Slint draws
    /// it again only if something has changed.
    pub fn show_banner(&self, health: &Health) {
        let Some(ui) = &self.ui else { return };
        self.mic.hidden.borrow_mut().retain(|kind| !self.mended(*kind, health));
        let (kind, detail) = self.banner(health);
        let banner = ui.global::<ui::Banner>();
        banner.set_kind(kind);
        banner.set_detail(detail);
        banner.set_busy(self.mic.busy);
        banner.set_moved(self.mic.moved);
    }

    fn banner(&self, health: &Health) -> (ui::BannerKind, SharedString) {
        use ui::BannerKind as Kind;
        if let Some(notice) = self.lib.notices.first() {
            return (Kind::Error, self.explain_notice(notice));
        }
        if self.mic.just_installed {
            return (Kind::PickInDiscord, self.driver_name().into());
        }
        let missing = matches!(self.mic.state, State::Missing | State::Elsewhere { .. });
        // Somebody took the sounds out of the microphone: that is news, whatever was closed before.
        let taken = matches!(self.mic.note, Some(Note::Lost | Note::Off | Note::Outdated));
        let offer = taken || self.mic.busy || !self.lib.settings.dismissed_mic_banner;
        let causes = [
            (Kind::MicDenied, health.mic == Link::Denied),
            (Kind::Restart, self.mic.state == State::NeedsRestart),
            (Kind::MicLost, matches!(health.mic, Link::Lost(_))),
            (Kind::OutputLost, matches!(health.monitor, Link::Lost(_))),
            (Kind::InstallMic, missing && offer),
        ];
        let hidden = self.mic.hidden.borrow();
        let first = causes.into_iter().find(|(kind, now)| *now && !hidden.contains(kind));
        // What does not work comes before what could be better.
        let rest = if self.update_is_news() { Kind::Update } else { Kind::None };
        let kind = first.map_or(rest, |(kind, _)| kind);
        // Empty for the default device: there is no name to say.
        let name = |device: &Device| match device {
            Device::Id { name, .. } => SharedString::from(name.as_str()),
            _ => SharedString::default(),
        };
        let detail = match kind {
            Kind::MicLost => name(&self.lib.settings.mic),
            Kind::OutputLost => name(&self.lib.settings.monitor),
            Kind::InstallMic => self.driver_error(),
            _ => SharedString::default(),
        };
        (kind, detail)
    }

    /// A device that is only not needed now is not a device that works.
    fn mended(&self, kind: ui::BannerKind, health: &Health) -> bool {
        match kind {
            ui::BannerKind::MicDenied | ui::BannerKind::MicLost => health.mic == Link::Ok,
            ui::BannerKind::OutputLost => health.monitor == Link::Ok,
            ui::BannerKind::Restart => self.mic.state != State::NeedsRestart,
            ui::BannerKind::InstallMic => matches!(self.mic.state, State::Ready { .. }),
            _ => false,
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
            ui::BannerKind::MicDenied => {
                if let Err(e) = system::open_microphone_access() {
                    self.toast_error(|tr| tr.invoke_system_settings_closed(e.to_string().into()));
                }
            }
            ui::BannerKind::MicLost | ui::BannerKind::OutputLost => {
                self.open_prefs(ui::SettingsPage::Devices);
            }
            ui::BannerKind::Update => self.update_now(),
            _ => self.banner_dismissed(),
        }
    }

    fn banner_dismissed(&mut self) {
        let Some(ui) = &self.ui else { return };
        let kind = ui.global::<ui::Banner>().get_kind();
        match kind {
            ui::BannerKind::InstallMic => {
                self.lib.settings.dismissed_mic_banner = true;
                self.mic.hidden.get_mut().push(kind);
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
            ui::BannerKind::Update => self.dismiss_update(),
            kind => self.mic.hidden.get_mut().push(kind),
        }
        self.show_banner(&self.engine.snapshot().health);
    }

    pub fn discord_explained(&mut self) {
        self.mic.just_installed = false;
    }

    /// The devices were changed in the settings: forget what was closed before.
    pub fn forget_hidden_banner(&mut self) {
        self.mic.hidden.get_mut().clear();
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

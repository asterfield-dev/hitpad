// SPDX-License-Identifier: Apache-2.0
//! A newer hitpad: when to ask for it, when to bring it here and when to put it in.
//!
//! It is never put in while somebody hears hitpad. The good moments are when the person closes it, and
//! when it rests in the tray: no window, no sound, and no program listens to the microphone.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use hitpad_library::model::{Settings, Updates as Wish};
use hitpad_platform::update::{self, Error, Memory, Ready, Start, Version};
use hitpad_platform::{system, virtual_mic};
use slint::{ComponentHandle, SharedString, Timer, TimerMode};

use crate::app::App;
use crate::cli::skill;
use crate::{post, ui, with};

/// The start is not the time to go online: at login there may be no network yet.
const FIRST: Duration = Duration::from_secs(60);
/// How often to look whether a day has passed. One timer of a day would stand still while the
/// computer sleeps.
const LOOK: Duration = Duration::from_secs(60 * 60);
/// How often to look whether nobody needs hitpad, once the new one is here.
const REST: Duration = Duration::from_secs(5 * 60);

/// The last start has begun to install and nobody has written down how it went.
const CUT_SHORT: &str = "the installer did not finish";

pub struct Updates {
    stage: Stage,
    memory: Memory,
    timer: Timer,
    /// A thread asks, downloads or looks who listens.
    busy: bool,
    /// The person has pressed the button: put it in as soon as it is here.
    wanted: bool,
    /// The first start of a new version, the person has not been told yet.
    fresh: bool,
    /// The last thing hitpad does, when all else is closed.
    pub then: Option<(Ready, Start)>,
    /// A beta counts as newer. Kept from the settings, see [`wants_betas`].
    betas: bool,
}

/// `Memory::newest` says which version it is about.
enum Stage {
    None,
    Checking,
    Found,
    Loading,
    Ready(Ready),
    /// `Error` in its own words, also from the start before, or `CUT_SHORT`.
    Failed(String),
}

impl Updates {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            stage: Stage::None,
            memory: Memory::load(&dir),
            timer: Timer::default(),
            busy: false,
            wanted: false,
            fresh: false,
            then: None,
            betas: false,
        }
    }

    /// A beta that GitHub named before betas were turned off is no longer newer.
    pub fn newer(&self) -> Option<Version> {
        self.memory.newest.filter(|newest| *newest > Version::current() && (self.betas || newest.is_stable()))
    }

    /// What was tried once and went wrong is left to the person.
    fn has_failed(&self) -> bool {
        self.memory.tried.is_some() && self.memory.tried == self.newer()
    }

    /// The new version is here and nobody has to press anything.
    fn comes_by_itself(&self, settings: &Settings) -> bool {
        settings.updates == Wish::Auto
            && !self.has_failed()
            && matches!(&self.stage, Stage::Ready(ready) if ready.same_author && Some(ready.version) == self.newer())
    }
}

/// A build of a developer has nothing to update to.
fn is_official() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("HITPAD_RELEASES").is_some()
}

/// Whether a beta counts as a newer version. Unless the person has chosen, a beta takes betas and a
/// stable version does not.
pub fn wants_betas(settings: &Settings) -> bool {
    settings.betas.unwrap_or(!Version::current().is_stable())
}

impl App {
    pub fn start_updates(&mut self) {
        self.update.betas = wants_betas(&self.lib.settings);
        let current = Version::current();
        let memory = &mut self.update.memory;
        self.update.fresh = memory.ran.is_some_and(|ran| ran < current);
        if memory.tried.is_some_and(|tried| tried <= current) {
            memory.tried = None;
            memory.why = None;
        }
        if memory.ran != Some(current) {
            memory.ran = Some(current);
            memory.save();
        }
        let why = memory.why.clone();
        if self.update.has_failed() {
            self.update.stage = Stage::Failed(why.unwrap_or_else(|| CUT_SHORT.into()));
        } else if self.update.newer().is_some() {
            self.update.stage = Stage::Found;
        }
        let newer = self.update.newer();
        let fresh = self.update.fresh;
        thread::spawn(move || {
            update::clean(&update::dir(), newer);
            if fresh {
                skill::refresh();
            }
        });
        self.follow_updates();
    }

    /// The program has started, or the setting is another one.
    pub fn follow_updates(&mut self) {
        if self.lib.settings.updates == Wish::Off || !is_official() {
            self.update.timer.stop();
        } else {
            self.update.timer.start(TimerMode::Repeated, FIRST, || with(|a| a.update_tick()));
        }
        self.show_update();
    }

    fn update_tick(&mut self) {
        if self.update.comes_by_itself(&self.lib.settings) {
            self.update.timer.set_interval(REST);
            return self.install_at_rest();
        }
        self.update.timer.set_interval(LOOK);
        if self.update.memory.is_due() {
            self.check_updates(false);
        } else if matches!(self.update.stage, Stage::Found) {
            self.load_by_itself();
        }
    }

    /// Betas have been turned on or off. What GitHub named before may not count any more, and there
    /// may be something else to find.
    pub fn follow_betas(&mut self) {
        self.update.betas = wants_betas(&self.lib.settings);
        if matches!(self.update.stage, Stage::Found | Stage::Ready(_) | Stage::Failed(_)) {
            self.update.stage = if self.update.newer().is_some() { Stage::Found } else { Stage::None };
        }
        if self.lib.settings.updates != Wish::Off && is_official() {
            self.check_updates(false);
        }
        self.show_update();
    }

    // ---- Asking ----

    /// `person`: they wait for the answer and want to know when there is none.
    fn check_updates(&mut self, person: bool) {
        if self.update.busy {
            return;
        }
        self.update.busy = true;
        if person {
            self.update.stage = Stage::Checking;
            self.show_update();
        }
        let betas = self.update.betas;
        thread::spawn(move || {
            let found = update::newer(betas);
            post(move |a| a.update_checked(found, person));
        });
    }

    fn update_checked(&mut self, found: Result<Option<Version>, Error>, person: bool) {
        self.update.busy = false;
        // The button was pressed while GitHub was being asked. Without an answer it is forgotten: an
        // hour later nobody expects hitpad to start again.
        let wanted = std::mem::take(&mut self.update.wanted);
        match found {
            Ok(newest) => {
                self.update_found(newest);
                if wanted {
                    self.update_now();
                } else if matches!(self.update.stage, Stage::Found) {
                    self.load_by_itself();
                }
            }
            Err(error) if person || wanted => self.update.stage = Stage::Failed(error.to_string()),
            // No network now. The next look is in an hour.
            Err(_) => {}
        }
        self.show_update();
    }

    /// GitHub has answered.
    pub fn update_found(&mut self, newest: Option<Version>) {
        let memory = &mut self.update.memory;
        memory.checked_now();
        memory.newest = newest;
        memory.save();
        match &self.update.stage {
            Stage::Ready(ready) if Some(ready.version) == newest => {}
            _ if newest.is_none() => self.update.stage = Stage::None,
            _ if self.update.has_failed() => {
                let why = self.update.memory.why.clone();
                self.update.stage = Stage::Failed(why.unwrap_or_else(|| CUT_SHORT.into()));
            }
            _ => self.update.stage = Stage::Found,
        }
        self.show_update();
    }

    // ---- Bringing it here ----

    fn loads_by_itself(&self) -> bool {
        self.lib.settings.updates == Wish::Auto && !self.update.has_failed() && update::can_replace_itself()
    }

    fn load_by_itself(&mut self) {
        if self.loads_by_itself() {
            self.load_update(true);
        }
    }

    fn load_update(&mut self, gentle: bool) {
        let Some(version) = self.update.newer() else { return };
        if self.update.busy {
            return;
        }
        self.update.busy = true;
        self.update.stage = Stage::Loading;
        self.show_update();
        thread::spawn(move || {
            let result = update::fetch(version, gentle);
            post(move |a| a.update_loaded(version, result));
        });
    }

    pub fn update_loaded(&mut self, version: Version, result: Result<Ready, Error>) {
        self.update.busy = false;
        let wanted = std::mem::take(&mut self.update.wanted);
        match result {
            // Betas were turned off while it came.
            Ok(_) if self.update.newer() != Some(version) => {
                self.update.stage = if self.update.newer().is_some() { Stage::Found } else { Stage::None };
            }
            Ok(ready) if wanted => return self.install_update(ready),
            Ok(ready) => {
                self.update.stage = Stage::Ready(ready);
                self.update.timer.set_interval(REST);
            }
            // The network is gone, the version is not to blame.
            Err(Error::Unreachable(_)) if !wanted => self.update.stage = Stage::Found,
            Err(error) => {
                if !matches!(error, Error::Unreachable(_)) {
                    // Else it would be downloaded again every hour.
                    self.update.memory.tried = Some(version);
                    self.update.memory.why = Some(error.to_string());
                    self.update.memory.save();
                }
                self.update.stage = Stage::Failed(error.to_string());
            }
        }
        self.show_update();
    }

    /// The same work for a command: it is done on the thread of the command. `false`: it is being
    /// done already.
    pub fn claim_update(&mut self) -> bool {
        if self.update.busy {
            return false;
        }
        self.update.busy = true;
        self.update.stage = Stage::Loading;
        self.show_update();
        true
    }

    // ---- Putting it in ----

    /// "Update now".
    pub fn update_now(&mut self) {
        let Some(version) = self.update.newer() else { return self.check_updates(true) };
        if !update::can_replace_itself() {
            return self.open_page(&update::page(version));
        }
        match std::mem::replace(&mut self.update.stage, Stage::Found) {
            Stage::Ready(ready) if ready.version == version => self.install_update(ready),
            stage => {
                self.update.stage = stage;
                self.update.wanted = true;
                self.load_update(false);
                self.show_update();
            }
        }
    }

    pub fn install_update(&mut self, ready: Ready) {
        let start = if self.ui.is_some() { Start::Window } else { Start::Tray };
        self.update.then = Some((ready, start));
        self.quit();
    }

    fn install_at_rest(&mut self) {
        if self.update.busy || !self.is_at_rest() {
            return;
        }
        self.update.busy = true;
        thread::spawn(|| {
            let quiet = virtual_mic::nobody_listens();
            post(move |a| {
                a.update.busy = false;
                if !quiet || !a.is_at_rest() || !a.update.comes_by_itself(&a.lib.settings) {
                    return;
                }
                if let Stage::Ready(ready) = std::mem::replace(&mut a.update.stage, Stage::Found) {
                    a.install_update(ready);
                }
            });
        });
    }

    /// Nothing would be lost and nobody would notice if hitpad was gone for a moment.
    fn is_at_rest(&self) -> bool {
        self.ui.is_none()
            && self.mini.is_none()
            && !self.mic.busy
            && self.editing.is_idle()
            && self.editing.queue.is_empty()
            && self.removed.is_empty()
            && self.engine.snapshot().voices.is_empty()
    }

    /// The person closes hitpad. A command does not come here: installers send it, and two of them at
    /// once would be one too many.
    pub fn leave(&mut self) {
        if self.update.comes_by_itself(&self.lib.settings)
            && let Stage::Ready(ready) = std::mem::replace(&mut self.update.stage, Stage::Found)
        {
            self.update.then = Some((ready, Start::Nothing));
        }
        self.quit();
    }

    // ---- What is seen ----

    pub fn bind_update(&self, update: &ui::Update) {
        update.on_check(|| with(|a| a.check_updates(true)));
        update.on_act(|| with(|a| a.update_now()));
    }

    /// Both windows and the menu of the icon tell about it.
    pub fn show_update(&self) {
        let stage = match &self.update.stage {
            Stage::None => ui::UpdateStage::None,
            Stage::Checking => ui::UpdateStage::Checking,
            Stage::Found => ui::UpdateStage::Found,
            Stage::Loading => ui::UpdateStage::Loading,
            Stage::Ready(_) => ui::UpdateStage::Ready,
            Stage::Failed(_) => ui::UpdateStage::Failed,
        };
        let version: SharedString = self.update.newer().map(|v| v.to_string()).unwrap_or_default().into();
        let why = match (&self.update.stage, &self.ui) {
            (Stage::Failed(why), Some(ui)) => {
                let ours = [Error::Unsigned.to_string(), Error::NoCurl.to_string(), CUT_SHORT.to_owned()];
                let kind = ours.iter().position(|known| known == why).unwrap_or(ours.len());
                ui.global::<ui::Tr>().invoke_update_error(kind as i32, why.into())
            }
            _ => SharedString::default(),
        };
        let by_hand = !version.is_empty() && !update::can_replace_itself();
        let main = self.ui.iter().map(|w| w.global::<ui::Update>());
        for update in main.chain(self.mini.iter().map(|m| m.window.global::<ui::Update>())) {
            update.set_stage(stage);
            update.set_version(version.clone());
            update.set_why(why.clone());
            update.set_by_hand(by_hand);
            update.set_by_itself(self.update.comes_by_itself(&self.lib.settings));
            update.set_checked(self.update.memory.ever_checked());
        }
        self.tray.set_update(version);
        if self.ui.is_some() {
            self.show_banner(&self.engine.snapshot().health);
        }
    }

    /// Whether the banner has something to say about it. It pushes the sounds down, so it does not
    /// come for work that nobody waits for.
    pub fn update_is_news(&self) -> bool {
        let is_time = match &self.update.stage {
            Stage::None | Stage::Checking => false,
            Stage::Found => !self.loads_by_itself(),
            Stage::Loading => self.update.wanted,
            Stage::Ready(_) | Stage::Failed(_) => true,
        };
        is_time
            && self.lib.settings.updates != Wish::Off
            && self.update.newer().is_some_and(|newer| self.update.memory.dismissed != Some(newer))
    }

    pub fn dismiss_update(&mut self) {
        self.update.memory.dismissed = self.update.newer();
        self.update.memory.save();
    }

    /// The first window of a new version.
    pub fn tell_updated(&mut self) {
        if std::mem::take(&mut self.update.fresh) {
            let version = Version::current();
            self.toast_news(|tr| tr.invoke_updated(version.to_string().into()));
        }
    }

    pub fn open_page(&mut self, url: &str) {
        if let Err(e) = system::open_url(url) {
            self.toast_error(|tr| tr.invoke_page_not_opened(e.to_string().into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn updates(name: &str) -> Updates {
        let dir = std::env::temp_dir().join(format!("hitpad-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Updates::new(dir)
    }

    #[test]
    fn a_version_that_failed_is_left_to_the_person() {
        let mut updates = updates("failed");
        assert!(!updates.has_failed() && updates.newer().is_none());
        updates.memory.newest = Version::parse("99.0.0");
        updates.memory.tried = Version::parse("98.0.0");
        assert!(!updates.has_failed(), "there is a newer one than that");
        updates.memory.tried = Version::parse("99.0.0");
        assert!(updates.has_failed());
        updates.memory.newest = Version::parse("0.0.1");
        assert!(updates.newer().is_none() && !updates.has_failed());
    }

    #[test]
    fn a_beta_is_newer_only_with_betas() {
        let mut updates = updates("betas");
        updates.memory.newest = Version::parse("99.0.0-beta.1");
        assert_eq!(updates.newer(), None);
        updates.betas = true;
        assert_eq!(updates.newer(), Version::parse("99.0.0-beta.1"));
        updates.betas = false;
        updates.memory.newest = Version::parse("99.0.0");
        assert_eq!(updates.newer(), Version::parse("99.0.0"), "a release is newer either way");
    }

    #[test]
    fn betas_follow_the_version_until_chosen() {
        let mut settings = Settings::default();
        assert_eq!(wants_betas(&settings), !Version::current().is_stable());
        settings.betas = Some(true);
        assert!(wants_betas(&settings));
        settings.betas = Some(false);
        assert!(!wants_betas(&settings));
    }
}

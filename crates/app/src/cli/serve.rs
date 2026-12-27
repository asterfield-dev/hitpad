// SPDX-License-Identifier: Apache-2.0
//! The side that answers: does in the running hitpad what a command says.
//!
//! A command comes in a thread of its own. What needs the state of the program goes to the main
//! thread through [`ask`] and is short there. Files are read and measured in the first one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use hitpad_engine::{Engine, Link, PlayMode, Press, Route, Snapshot};
use hitpad_library::model::{Device, GroupId, Settings as Model, Sound, SoundId, View};
use hitpad_library::{ImportError, Prepared};
use hitpad_platform::hotkeys::{self, Combo, Support};
use hitpad_platform::instance::{
    self, Answer, Command, Failure, Group, Pair, Peer, Request, Settings, Switch, closest,
};
use hitpad_platform::update::{self, Version};
use hitpad_platform::virtual_mic::{self, State};
use hitpad_platform::{autostart, system};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::fields::{self, Change, Prefs, number, quoted};
use super::{shot, watch};
use crate::app::App;
use crate::{import, post, search, ui};

/// The main thread is never busy for that long, unless something is wrong.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long the work itself may take there: a large picture, a slow disk.
const WORK: Duration = Duration::from_secs(40);
/// On Linux the virtual microphone is made at every start. A sound waits for it.
const MIC_READY: Duration = Duration::from_secs(4);
/// So many fitting names help, more only fill the screen.
const FITTING: usize = 10;

/// Runs `f` with the state of the program and waits for what it returns.
pub fn ask<T: Send + 'static>(f: impl FnOnce(&mut App) -> T + Send + 'static) -> Result<T, Failure> {
    let (question, wait) = question();
    post(move |a| question.answer(|| f(a)));
    wait()
}

/// The same for what takes the state itself.
pub fn in_main_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Failure> {
    let (question, wait) = question();
    let _ = slint::invoke_from_event_loop(move || question.answer(f));
    wait()
}

struct Question<T> {
    tx: mpsc::Sender<T>,
    taken: Arc<AtomicBool>,
}

impl<T> Question<T> {
    fn answer(self, f: impl FnOnce() -> T) {
        if !self.taken.swap(true, Ordering::AcqRel) {
            let _ = self.tx.send(f());
        }
    }
}

/// When the main thread did not come to a question in time, it will not answer it later
/// either: who asked has been told so.
fn question<T>() -> (Question<T>, impl FnOnce() -> Result<T, Failure>) {
    let (tx, rx) = mpsc::channel();
    let taken = Arc::new(AtomicBool::new(false));
    let question = Question { tx, taken: taken.clone() };
    let closing = || Failure::new("not_running", "hitpad is closing");
    let wait = move || match rx.recv_timeout(PATIENCE) {
        Ok(result) => Ok(result),
        Err(RecvTimeoutError::Disconnected) => Err(closing()),
        Err(RecvTimeoutError::Timeout) if taken.swap(true, Ordering::AcqRel) => {
            rx.recv_timeout(WORK).map_err(|_| closing())
        }
        Err(RecvTimeoutError::Timeout) => {
            Err(Failure::new("busy", "hitpad did not answer in time").hint("hitpad status"))
        }
    };
    (question, wait)
}

pub fn answer(request: Request, peer: &mut Peer) {
    let large = matches!(request.command, Command::Shot(_) | Command::Theme(_) | Command::Add { .. });
    let result = match request.command {
        Command::Watch { levels } => return watch::serve(peer, levels),
        Command::Quit => return quit(peer),
        Command::Update { check: false } => return install_update(peer),
        Command::Update { check: true } => look_for_update().map(|(answer, _)| answer),
        Command::Status => status(),
        Command::Doctor => doctor(),
        Command::Play { sound, me, wait } => play(peer, sound, me, wait, request.person),
        Command::Stop(sound) => ask(move |a| a.stop_sounds(sound.as_deref(), request.person)).flatten(),
        Command::Add { files, set, group } => add(peer, files, set, group),
        Command::Open(files) => open(files),
        Command::Set { sound, set } => set_sound(sound, set),
        Command::Settings(settings) => change_settings(settings),
        Command::Devices => devices(),
        Command::Theme(theme) => ask(move |a| a.theme_command(theme)).flatten(),
        Command::Shot(shot) => shot::serve(shot),
        Command::List { words, group, favorites, full } => {
            ask(move |a| a.list_sounds(&words, group.as_deref(), favorites, full)).flatten()
        }
        Command::Sound(sound) => ask(move |a| a.show_sound(&sound)).flatten(),
        Command::Remove(sounds) => ask(move |a| a.remove_sounds(&sounds)).flatten(),
        Command::Restore(sounds) => ask(move |a| a.restore_sounds(&sounds)).flatten(),
        Command::Group(group) => ask(move |a| a.change_groups(group)).flatten(),
        Command::Mic(to) => ask(move |a| {
            if let Some(on) = switched(to, a.lib.settings.mic_on) {
                if !a.mic.has_voice() {
                    let why =
                        "your voice does not go through hitpad here: mute it in the program you talk in";
                    return Err(Failure::new("usage", why));
                }
                a.turn_mic(on);
                a.save_now()?;
            }
            Ok(json!({ "mic": a.lib.settings.mic_on || !a.mic.has_voice() }))
        })
        .flatten(),
        Command::Duck(to) => ask(move |a| {
            if let Some(on) = switched(to, a.lib.settings.duck) {
                a.turn_duck(on);
                a.save_now()?;
            }
            Ok(json!({ "duck": a.lib.settings.duck }))
        })
        .flatten(),
        Command::Show => ask(|a| {
            a.show_window();
            json!({ "window": a.ui.is_some() })
        }),
        Command::Mini => ask(|a| {
            a.toggle_mini(None);
            json!({ "mini": a.mini.is_some() })
        }),
    };
    peer.answer(&result);
    if large {
        system::give_back_memory();
    }
}

fn switched(to: Option<Switch>, now: bool) -> Option<bool> {
    Some(match to? {
        Switch::On => true,
        Switch::Off => false,
        Switch::Toggle => !now,
    })
}

/// Answers first. The connection stays open until the process is gone, and `hitpad quit` waits
/// for that: an installer then finds the files free.
fn quit(peer: &mut Peer) {
    peer.answer(&Ok(json!({ "closed": true })));
    post(|a| a.quit());
    let start = Instant::now();
    while !peer.is_gone() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Asks GitHub now, whatever the setting says: somebody wants to know. Returns the newer version
/// too, if this copy can replace itself with it.
fn look_for_update() -> Result<(Value, Option<Version>), Failure> {
    let betas = ask(|a| crate::update::wants_betas(&a.lib.settings))?;
    let newer = update::newer(betas)
        .map_err(|error| Failure::new("failed", format!("cannot look for a new version: {error}")))?;
    ask(move |a| a.update_found(newer))?;
    let current = Version::current();
    let mut answer =
        json!({ "version": current.to_string(), "newest": newer.unwrap_or(current).to_string() });
    let Some(newer) = newer else {
        answer["update"] = "none".into();
        return Ok((answer, None));
    };
    let alone = update::can_replace_itself();
    answer["update"] = if alone { "available" } else { "by_hand" }.into();
    answer["page"] = update::page(newer).into();
    Ok((answer, alone.then_some(newer)))
}

/// Answers when the new version is here and checked. Then hitpad closes, and the new one starts.
fn install_update(peer: &mut Peer) {
    let bring = || {
        let (mut answer, version) = look_for_update()?;
        let Some(version) = version else { return Ok((answer, None)) };
        if !ask(|a| a.claim_update())? {
            return Err(Failure::new("busy", "hitpad is downloading it already").hint("hitpad status"));
        }
        match update::fetch(version, false) {
            Ok(ready) => {
                answer["update"] = "installing".into();
                Ok((answer, Some(ready)))
            }
            Err(error) => {
                let failure = Failure::new("failed", format!("no update to {version}: {error}"));
                ask(move |a| a.update_loaded(version, Err(error)))?;
                Err(failure)
            }
        }
    };
    let (answer, ready) = match bring() {
        Ok((answer, ready)) => (Ok(answer), ready),
        Err(failure) => (Err(failure), None),
    };
    peer.answer(&answer);
    if let Some(ready) = ready {
        post(|a| a.install_update(ready));
    }
}

fn not_saved(error: std::io::Error) -> Failure {
    Failure::new("not_saved", format!("hitpad could not save it: {error}"))
}

pub fn link_json(device: Option<String>, link: &Link) -> Value {
    let (word, why) = match link {
        Link::Off => ("off", None),
        Link::Starting => ("starting", None),
        Link::Ok => ("ok", None),
        Link::Lost(why) => ("lost", Some(why.to_string())),
        Link::Denied => ("denied", None),
    };
    let mut json = json!({ "link": word });
    if let Some(device) = device {
        json["device"] = device.into();
    }
    if let Some(why) = why {
        json["why"] = why.into();
    }
    json
}

fn changes_json(changes: &[Change]) -> Value {
    let one = |c: &Change| (c.name.to_owned(), json!({ "old": c.old, "new": c.new }));
    Value::Object(changes.iter().map(one).collect())
}

/// Adds what the person should know though the command has done its work.
fn with_warnings(mut answer: Value, warnings: Vec<String>) -> Value {
    if !warnings.is_empty() {
        answer["warnings"] = warnings.into();
    }
    answer
}

fn brief(sound: &Sound) -> Value {
    json!({ "id": sound.id, "name": sound.name })
}

// ---- What there is ----

fn status() -> Answer {
    let listeners = virtual_mic::listeners();
    ask(move |a| {
        let snapshot = a.engine.snapshot();
        let settings = &a.lib.settings;
        let mut status = a.links_json(&snapshot.health);
        status["mic"]["on"] = (settings.mic_on || !a.mic.has_voice()).into();
        for (key, value) in [
            ("version", json!(env!("CARGO_PKG_VERSION"))),
            ("listeners", json!(listeners.names)),
            ("playing", a.playing_json(&snapshot)),
            ("duck", json!(settings.duck)),
            ("speaking", json!(snapshot.speaking)),
            ("sounds", json!(a.lib.sounds().len())),
            ("update", json!(a.update.newer().map(|version| version.to_string()))),
            ("window", json!(a.ui.is_some())),
            ("mini", json!(a.mini.is_some())),
            ("folder", json!(a.lib.dir().display().to_string())),
            ("address", json!(instance::address().display().to_string())),
            ("pid", json!(std::process::id())),
            (
                "memory_mb",
                system::memory_bytes().map_or(Value::Null, |b| number((b as f64 / 1e5).round() / 10.0)),
            ),
        ] {
            status[key] = value;
        }
        status
    })
}

/// Until the virtual microphone, if it is being made, is there.
fn mic_settled() -> Result<(), Failure> {
    let start = Instant::now();
    while ask(|a| a.mic.busy)? && start.elapsed() < MIC_READY {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

struct Check {
    name: &'static str,
    ok: bool,
    says: String,
    /// The command that helps.
    fix: Option<&'static str>,
}

fn doctor() -> Answer {
    mic_settled()?;
    let listeners = virtual_mic::listeners();
    let (state, has_voice, snapshot, settings, missing) = ask(|a| {
        let missing = a.lib.sounds().iter().filter(|s| !a.lib.wav_path(s.id).is_file());
        let missing: Vec<String> = missing.map(|s| format!("\"{}\"", s.name)).collect();
        (a.mic.state.clone(), a.mic.has_voice(), a.engine.snapshot(), a.lib.settings.clone(), missing)
    })?;
    let mut checks = Vec::new();
    let mut check = |name, ok, says: String, fix| checks.push(Check { name, ok, says, fix });
    let by_a_person = "a person does it in the window: Settings, Devices (the system asks them first)";
    let mut act = None;
    match &state {
        State::Ready { name, .. } => match &snapshot.health.virtual_out {
            Link::Lost(why) => check("virtual_mic", false, format!("\"{name}\" does not work: {why}"), None),
            _ => check("virtual_mic", true, format!("\"{name}\" is there"), None),
        },
        State::Missing | State::Elsewhere { .. } => {
            let what = match &state {
                State::Elsewhere { .. } => "the sounds go into another microphone, not into the one chosen",
                _ if has_voice => "there is no virtual microphone, others cannot hear you",
                _ => "the sounds are not in your microphone yet, others cannot hear them",
            };
            let why = format!("{what}; {by_a_person}");
            act = Some(("no_virtual_mic", why.clone(), Some("hitpad show")));
            check("virtual_mic", false, why, Some("hitpad show"));
        }
        State::NeedsRestart => {
            let why = "the virtual microphone is installed and appears after a restart of the computer";
            act = Some(("no_virtual_mic", why.into(), None));
            check("virtual_mic", false, why.into(), None);
        }
        State::Unsupported(reason) => {
            act = Some(("no_virtual_mic", format!("a virtual microphone cannot be made: {reason}"), None));
            check("virtual_mic", false, reason.to_string(), None);
        }
    }
    match (&snapshot.health.mic, settings.mic_on) {
        (Link::Denied, _) => {
            let why = "the system does not let hitpad use the microphone; a person allows it in the \
                       privacy settings of the system";
            act = act.or(Some(("no_microphone_access", why.into(), None)));
            check("microphone", false, why.into(), None);
        }
        (Link::Lost(why), _) => check("microphone", false, why.to_string(), Some("hitpad devices")),
        (_, _) if !has_voice => {
            check("microphone", true, "your voice goes to the others without hitpad".into(), None);
        }
        (_, false) => {
            let why = "your microphone is off: others hear the sounds and not you";
            check("microphone", false, why.into(), Some("hitpad mic on"));
        }
        (Link::Off, true) => check("microphone", true, "on, it opens when somebody listens".into(), None),
        (_, true) => check("microphone", true, "on".into(), None),
    }
    match &snapshot.health.monitor {
        Link::Lost(why) => check("headphones", false, why.to_string(), Some("hitpad devices")),
        _ => check("headphones", true, "ready".into(), None),
    }
    if settings.out_volume <= 0.0 {
        let why = "the volume for others is 0".into();
        check("others_volume", false, why, Some("hitpad settings others_volume 100"));
    }
    if let State::Ready { name, .. } = &state {
        let nobody = format!("no program listens now; in the call choose \"{name}\" as the microphone");
        let says = if listeners.count == 0 { nobody } else { listeners.names.join(", ") };
        check("listeners", listeners.count > 0, says, None);
    }
    if !missing.is_empty() {
        let list = missing.iter().take(FITTING).cloned().collect::<Vec<_>>().join(", ");
        check("files", false, format!("{} sounds have no file: {list}", missing.len()), None);
    }
    if hotkeys::support() == Support::WaylandNeedsCli {
        let why =
            "on Wayland keys work only in the window; bind hitpad play NAME in the settings of the desktop";
        check("hotkeys", false, why.into(), None);
    } else if !settings.hotkeys_on {
        check("hotkeys", false, "keys are off".into(), Some("hitpad settings hotkeys on"));
    }
    let checks: Value = checks
        .iter()
        .map(|c| {
            let mut json = json!({ "name": c.name, "ok": c.ok, "message": c.says });
            if let Some(fix) = c.fix {
                json["fix"] = fix.into();
            }
            json
        })
        .collect();
    match act {
        Some((code, why, hint)) => {
            let failure = Failure::new(code, why).with("checks", checks);
            Err(match hint {
                Some(hint) => failure.hint(hint),
                None => failure,
            })
        }
        None => Ok(json!({ "checks": checks })),
    }
}

fn devices() -> Answer {
    let devices = Engine::devices();
    ask(move |a| {
        let snapshot = a.engine.snapshot();
        let mut all = a.links_json(&snapshot.health);
        for (key, list) in [("mic", &devices.inputs), ("headphones", &devices.outputs)] {
            let list = list.iter().map(|d| json!({ "name": d.name, "default": d.is_default }));
            all[key]["devices"] = list.collect();
        }
        all
    })
}

impl App {
    pub fn virtual_mic_json(&self, health: &hitpad_engine::Health) -> Value {
        let (state, name, why) = match &self.mic.state {
            _ if self.mic.busy => ("preparing", None, None),
            State::Ready { name, .. } => ("ready", Some(name.clone()), None),
            State::Missing => ("missing", None, None),
            State::Elsewhere { .. } => {
                ("missing", None, Some("the sounds go into another microphone".into()))
            }
            State::NeedsRestart => ("needs_restart", None, None),
            State::Unsupported(reason) => ("unsupported", None, Some(reason.to_string())),
        };
        let mut json = link_json(name, &health.virtual_out);
        json["state"] = state.into();
        if let Some(why) = why {
            json["why"] = why.into();
        }
        json
    }

    pub fn groups_json(&self) -> Value {
        let count = |id: GroupId| self.lib.sounds().iter().filter(|s| s.group == Some(id)).count();
        self.lib
            .groups()
            .iter()
            .map(|g| json!({ "id": g.id, "name": g.name, "sounds": count(g.id) }))
            .collect()
    }

    fn list_sounds(&self, words: &str, group: Option<&str>, favorites: bool, full: bool) -> Answer {
        let group = group.map(|name| self.find_group(name)).transpose()?;
        let mut found: Vec<(u8, &Sound)> = self
            .lib
            .sounds()
            .iter()
            .filter(|s| group.is_none_or(|group| s.group == Some(group)) && (s.favorite || !favorites))
            .filter_map(|s| search::rank(&s.name, words).map(|rank| (rank, s)))
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        let sounds: Value = found
            .iter()
            .map(|(_, sound)| {
                let mut all = fields::sound(sound, self.lib.groups(), self.target_lufs());
                if !full {
                    let short = ["id", "name", "group", "length", "hotkey", "favorite", "missing"];
                    all.retain(|key, _| short.contains(&key.as_str()));
                }
                Value::Object(all)
            })
            .collect();
        Ok(json!({ "sounds": sounds, "total": self.lib.sounds().len() }))
    }

    fn show_sound(&self, words: &str) -> Answer {
        let sound = self.find(words, false)?;
        let mut new = fresh(&self.lib.settings);
        (new.frames, new.end) = (sound.frames, sound.frames);
        Ok(fields::describe_sound(sound, &new, self.lib.groups(), self.target_lufs()))
    }

    // ---- Names ----

    /// `person` gets the best fit, everybody else has to be exact.
    fn find(&self, words: &str, person: bool) -> Result<&Sound, Failure> {
        find_in(self.lib.sounds().iter(), words, person)
    }

    fn find_group(&self, name: &str) -> Result<GroupId, Failure> {
        let wanted = name.trim().to_lowercase();
        let groups = self.lib.groups();
        if let Some(group) = groups.iter().find(|g| g.name.to_lowercase() == wanted) {
            return Ok(group.id);
        }
        let near = closest(name, groups.iter().map(|g| g.name.as_str()));
        let tail = near.map(|near| format!(", did you mean \"{near}\"?")).unwrap_or_default();
        let names: Vec<_> = groups.iter().map(|g| g.name.clone()).collect();
        let failure = Failure::new("not_found", format!("there is no group \"{name}\"{tail}"));
        Err(failure.with("allowed", names).hint("hitpad group"))
    }

    /// A sound that is open in the editor would come back as it was with its Save.
    fn not_in_editor(&self, sound: &Sound) -> Result<(), Failure> {
        if self.editing.edits(sound.id) {
            let why = format!("\"{}\" is open in the editor, a person has to close it", sound.name);
            return Err(Failure::new("busy", why));
        }
        Ok(())
    }

    // ---- Playing ----

    fn stop_sounds(&mut self, words: Option<&str>, person: bool) -> Answer {
        let playing = self.engine.snapshot().voices;
        let plays = |sound: &&Sound| playing.iter().any(|v| v.id == sound.id);
        let sounds: Vec<&Sound> = self.lib.sounds().iter().filter(plays).collect();
        let stopped: Vec<SoundId> = match words {
            None => sounds.iter().map(|s| s.id).collect(),
            // What plays comes first: "stop horn" is clear when only one horn is heard.
            Some(words) => match find_in(sounds.iter().copied(), words, person) {
                Ok(sound) => vec![sound.id],
                Err(failure) if failure.code == "ambiguous" => return Err(failure),
                Err(_) => self.find(words, person).map(|_| Vec::new())?,
            },
        };
        let answer: Value = stopped.iter().filter_map(|id| self.lib.get(*id)).map(brief).collect();
        match words {
            // Also what is only tried in the editor.
            None => self.engine.stop_all(),
            Some(_) => stopped.iter().for_each(|id| self.engine.stop(*id)),
        }
        self.tell_pressed();
        Ok(json!({ "stopped": answer }))
    }

    /// Presses a sound for `hitpad play`. What it does follows from the mode, as with a key.
    fn play_sound(&mut self, id: SoundId, me: bool) -> Answer {
        let Some(sound) = self.lib.get(id) else { return Err(gone()) };
        let route = if me { Route::OnlyMe } else { Route::Everyone };
        let mut voice = self.voice(sound, route);
        if !voice.path.is_file() {
            return Err(Failure::new("unreadable", format!("the file of \"{}\" is missing", sound.name)));
        }
        if me {
            // To listen is not to press: it always plays, and nothing else stops for it.
            (voice.mode, voice.solo) = (PlayMode::Restart, false);
        }
        if voice.mode == PlayMode::Hold {
            // Nobody holds the key of a command.
            voice.mode = PlayMode::Restart;
        }
        let snapshot = self.engine.snapshot();
        let now = snapshot.voices.iter().rfind(|v| v.id == id && v.only_me == me);
        let action = match (voice.mode, now) {
            (PlayMode::Toggle, Some(_)) => "stopped",
            (PlayMode::Pause, Some(voice)) if voice.paused => "resumed",
            (PlayMode::Pause, Some(_)) => "paused",
            _ => "started",
        };
        let answer = json!({
            "id": id, "name": sound.name, "action": action, "me": me,
            "length": number(f64::from(sound.seconds())), "loop": sound.looped,
        });
        let warnings = self.cannot_hear(&snapshot, me);
        self.engine.trigger(voice, Press::Down);
        self.wake_live();
        Ok(with_warnings(answer, warnings))
    }

    /// Why nobody may hear a sound that has just started.
    fn cannot_hear(&self, snapshot: &Snapshot, me: bool) -> Vec<String> {
        let settings = &self.lib.settings;
        let monitor = &snapshot.health.monitor;
        let deaf = settings.monitor == Device::Off || matches!(monitor, Link::Lost(_));
        let mut warnings = Vec::new();
        if !me && !matches!(self.mic.state, State::Ready { .. }) {
            warnings.push("others do not hear it, there is no virtual microphone: hitpad doctor".to_owned());
        } else if !me && settings.out_volume <= 0.0 {
            warnings.push("others do not hear it: hitpad settings others_volume 100".to_owned());
        }
        if deaf {
            warnings.push("you do not hear it, the headphones are off or lost: hitpad devices".to_owned());
        } else if settings.monitor_volume <= 0.0 {
            warnings.push("you do not hear it: hitpad settings headphones_volume 70".to_owned());
        }
        warnings
    }

    // ---- The trash ----

    fn remove_sounds(&mut self, words: &[String]) -> Answer {
        let mut ids: Vec<SoundId> = Vec::new();
        for words in words {
            let sound = self.find(words, false)?;
            self.not_in_editor(sound)?;
            if !ids.contains(&sound.id) {
                ids.push(sound.id);
            }
        }
        let (mut removed, mut error) = (Vec::new(), None);
        for id in ids {
            self.engine.stop(id);
            match self.lib.remove(id) {
                Ok(Some(trash)) => {
                    removed.push(brief(&trash.sound));
                    self.removed.push(trash);
                }
                Ok(None) => {}
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        self.library_changed();
        let ids: Vec<String> = removed.iter().map(|sound| sound["id"].to_string()).collect();
        match error {
            Some(error) => Err(not_saved(error).with("removed", removed)),
            None => Ok(json!({ "removed": removed, "undo": format!("hitpad restore {}", ids.join(" ")) })),
        }
    }

    fn restore_sounds(&mut self, words: &[String]) -> Answer {
        if words.is_empty() {
            let trash: Value = self.removed.iter().map(|trash| brief(&trash.sound)).collect();
            return Ok(json!({ "trash": trash }));
        }
        let mut ids = Vec::new();
        for words in words {
            let found = find_in(self.removed.iter().map(|trash| &trash.sound), words, false);
            ids.push(found.map_err(|f| Failure { hint: Some("hitpad restore".into()), ..f })?.id);
        }
        // The last removed goes first: every one remembers its place among those that were there.
        let mut wanted = Vec::new();
        for at in (0..self.removed.len()).rev() {
            if ids.contains(&self.removed[at].sound.id) {
                wanted.push(self.removed.remove(at));
            }
        }
        let (mut restored, mut error) = (Vec::new(), None);
        for trash in wanted {
            restored.push(brief(&trash.sound));
            // The sound is in the library in any case. What failed is its file or the list.
            error = self.lib.restore(trash).err().or(error);
        }
        self.library_changed();
        match error {
            Some(error) => Err(not_saved(error).with("restored", restored)),
            None => Ok(json!({ "restored": restored })),
        }
    }

    // ---- Groups ----

    fn change_groups(&mut self, group: Group) -> Answer {
        let clean = |name: &str| -> Result<String, Failure> {
            let name: String = name.trim().chars().filter(|c| !c.is_control()).collect();
            // "none" is how a sound leaves its group.
            if name.is_empty() || name.eq_ignore_ascii_case("none") {
                return Err(Failure::new("bad_value", format!("a group cannot be called \"{name}\"")));
            }
            Ok(name)
        };
        match group {
            Group::List => Ok(json!({ "groups": self.groups_json() })),
            Group::Add(name) => {
                let name = clean(&name)?;
                if let Ok(id) = self.find_group(&name) {
                    return Ok(json!({ "id": id, "name": name, "created": false }));
                }
                let id = self.lib.add_group(name.clone());
                self.save_groups()?;
                Ok(json!({ "id": id, "name": name, "created": true }))
            }
            Group::Rename(old, new) => {
                let (id, new) = (self.find_group(&old)?, clean(&new)?);
                if self.find_group(&new).is_ok_and(|other| other != id) {
                    let why = format!("there is a group \"{new}\" already");
                    return Err(Failure::new("bad_value", why).hint("hitpad group"));
                }
                self.lib.rename_group(id, new.clone());
                self.save_groups()?;
                Ok(json!({ "id": id, "name": new, "old": old }))
            }
            Group::Remove(name) => {
                let id = self.find_group(&name)?;
                let inside = self.lib.sounds().iter().filter(|s| s.group == Some(id));
                let sounds: Value = inside.map(|s| s.id).collect();
                self.remove_group(id);
                // It has told the window how that went. Who asked has to know too.
                self.save_groups()?;
                Ok(json!({ "id": id, "name": name, "sounds": sounds }))
            }
        }
    }

    fn save_groups(&mut self) -> Result<(), Failure> {
        let saved = self.lib.save().map_err(not_saved);
        self.show_groups();
        self.refresh_pads();
        saved
    }

    // ---- Keys ----

    /// Whose key it is already, as words for a person.
    fn key_taken(&self, combo: &str, but: Option<hotkeys::Action>) -> Option<String> {
        use hotkeys::Action;
        let combo: Combo = combo.parse().ok()?;
        let other = |(action, taken): &(Action, Combo)| *taken == combo && Some(*action) != but;
        let (action, _) = self.bindings().into_iter().find(other)?;
        Some(match action {
            Action::PlaySound(id) => format!("plays \"{}\"", self.lib.get(id)?.name),
            Action::StopAll => "stops all sounds".into(),
            Action::ToggleMic => "is that of hotkey_mic".into(),
            Action::ShowWindow => "is that of hotkey_show".into(),
            Action::ToggleDuck => "is that of hotkey_duck".into(),
            Action::ToggleMini => "is that of hotkey_mini".into(),
        })
    }

    fn key_is_free(
        &self,
        field: &str,
        combo: Option<&str>,
        but: Option<hotkeys::Action>,
    ) -> Result<(), Failure> {
        match combo.and_then(|combo| Some((combo, self.key_taken(combo, but)?))) {
            Some((combo, whose)) => {
                let key = combo.parse::<Combo>().map_or(combo.to_owned(), |c| c.words());
                Err(Failure::new("bad_value", format!("{key} already {whose}")).with("field", field))
            }
            None => Ok(()),
        }
    }

    /// Gives the keys to the system again. Returns why the new one may not work.
    fn renew_keys(&mut self, new: Option<&str>) -> Vec<String> {
        let refused = self.apply_hotkeys(false);
        let Some(new) = new.and_then(|combo| combo.parse::<Combo>().ok()) else { return Vec::new() };
        if hotkeys::support() == Support::WaylandNeedsCli {
            return vec!["on Wayland a key works only in the window of hitpad".into()];
        }
        if !self.lib.settings.hotkeys_on {
            return vec!["keys are off: hitpad settings hotkeys on".into()];
        }
        if refused.contains(&new) {
            return vec![format!("another program has {} already, it will not work", new.words())];
        }
        Vec::new()
    }

    // ---- Settings ----

    pub fn prefs(&self) -> Prefs {
        Prefs {
            settings: self.lib.settings.clone(),
            start_at_login: autostart::is_enabled(),
            hear_mix: self.hear_mix,
        }
    }

    /// Puts changed settings to work everywhere, also in the open windows. Returns warnings.
    fn adopt(&mut self, new: Prefs) -> Result<Vec<String>, Failure> {
        let keys = |s: &Model| {
            [&s.hotkey_stop_all, &s.hotkey_mic, &s.hotkey_show, &s.hotkey_duck, &s.hotkey_mini]
                .map(Clone::clone)
        };
        let old = self.lib.settings.clone();
        let names = ["hotkey_stop_all", "hotkey_mic", "hotkey_show", "hotkey_duck", "hotkey_mini"];
        let new_key = names.into_iter().zip(keys(&new.settings)).zip(keys(&old));
        let new_key = new_key.map(|((name, new), old)| (name, new, old)).find(|(_, new, old)| new != old);
        let (name, new_key) = new_key.map_or(("hotkey", None), |(name, new, _)| (name, new));
        self.key_is_free(name, new_key.as_deref(), None)?;
        if new.start_at_login != autostart::is_enabled() {
            autostart::set(new.start_at_login)
                .map_err(|e| Failure::new("not_saved", format!("cannot change the start at login: {e}")))?;
        }
        self.lib.settings = new.settings;
        self.hear_mix = new.hear_mix;
        self.apply_changes(&old);
        self.show_all_settings();
        let warnings = if keys(&old) == keys(&self.lib.settings) {
            Vec::new()
        } else {
            self.renew_keys(new_key.as_deref())
        };
        self.save_now()?;
        Ok(warnings)
    }

    /// The open windows after a change that did not come from them.
    pub fn show_all_settings(&mut self) {
        self.show_prefs();
        self.show_theme_choice();
        if let Some(mini) = &self.mini {
            mini.window.global::<ui::Mini>().set_pinned(self.lib.settings.mini_pinned);
        }
        let Some(ui) = &self.ui else { return };
        ui.global::<ui::Pads>().set_as_list(self.lib.settings.view == View::List);
        let prefs = ui.global::<ui::Prefs>();
        prefs.set_autostart(autostart::is_enabled());
        // Only this page reads its lists back, see `prefs_edited`.
        if prefs.get_page() == ui::SettingsPage::Devices {
            self.show_devices();
        }
    }

    /// Like `save_settings`, but the one who asked gets the error, not the window.
    pub fn save_now(&mut self) -> Result<(), Failure> {
        let saved = self.lib.save_settings().map_err(not_saved);
        self.tell_saved();
        saved
    }
}

fn gone() -> Failure {
    Failure::new("not_found", "the sound was removed meanwhile").hint("hitpad list")
}

/// By the id, the name or a part of the name.
fn find_in<'a>(
    sounds: impl Iterator<Item = &'a Sound> + Clone,
    words: &str,
    person: bool,
) -> Result<&'a Sound, Failure> {
    let words = words.trim();
    if words.is_empty() {
        return Err(Failure::usage("the name of a sound is empty").hint("hitpad list"));
    }
    if let Some(sound) = words.parse().ok().and_then(|id: SoundId| sounds.clone().find(|s| s.id == id)) {
        return Ok(sound);
    }
    let lower = words.to_lowercase();
    let mut fitting: Vec<(u8, &Sound)> =
        sounds.clone().filter(|s| s.name.to_lowercase() == lower).map(|s| (0, s)).collect();
    if fitting.is_empty() {
        fitting = sounds.clone().filter_map(|s| Some((search::rank(&s.name, words)?, s))).collect();
        fitting.sort_by_key(|(rank, _)| *rank);
    }
    match fitting.as_slice() {
        [(_, sound)] => Ok(sound),
        [(_, sound), ..] if person => Ok(sound),
        [] => {
            let near = closest(words, sounds.clone().map(|s| s.name.as_str()));
            let near = near.and_then(|name| sounds.clone().find(|s| s.name == name));
            let failure =
                |tail: String| Failure::new("not_found", format!("there is no sound \"{words}\"{tail}"));
            Err(match near {
                Some(near) => {
                    let tail = format!(", did you mean \"{}\"?", near.name);
                    failure(tail).with("closest", brief(near)).hint(format!("hitpad sound {}", near.id))
                }
                None => failure(String::new()).hint("hitpad list"),
            })
        }
        many => {
            let list: Vec<Value> = many.iter().take(FITTING).map(|(_, sound)| brief(sound)).collect();
            let why = format!("\"{words}\" fits {} sounds, use the id of one", many.len());
            Err(Failure::new("ambiguous", why)
                .with("matches", list)
                .hint(format!("hitpad list {}", quoted(words))))
        }
    }
}

// ---- Commands that wait ----

fn play(peer: &mut Peer, words: String, me: bool, wait: bool, person: bool) -> Answer {
    if !me {
        mic_settled()?;
    }
    let id = ask(move |a| a.find(&words, person).map(|sound| sound.id)).flatten()?;
    if !wait {
        return ask(move |a| a.play_sound(id, me)).flatten();
    }
    let (subscription, plays, answer) = ask(move |a| {
        let subscription = watch::Subscription::new(a.add_watcher(false, Some((id, me))));
        // Pressed again right after its start it begins anew, and that is too close to be told.
        let plays = a.engine.snapshot().voices.iter().any(|v| v.id == id && v.only_me == me);
        a.play_sound(id, me).map(|answer| (subscription, plays, answer))
    })
    .flatten()?;
    if answer["action"] == "stopped" || answer["action"] == "paused" {
        return Ok(answer);
    }
    watch::until_stopped(peer, &subscription, plays, answer)
}

fn existing(files: &[PathBuf]) -> Result<(), Failure> {
    let missing: Vec<String> =
        files.iter().filter(|f| !f.exists()).map(|f| f.display().to_string()).collect();
    match missing.first() {
        Some(first) => {
            Err(Failure::new("not_found", format!("there is no file {first}")).with("files", missing))
        }
        None => Ok(()),
    }
}

fn open(files: Vec<PathBuf>) -> Answer {
    existing(&files)?;
    let count = files.iter().map(|file| import::expand(file).len()).sum::<usize>();
    if count == 0 {
        return Err(Failure::new("not_found", "there are no sounds in the folder"));
    }
    ask(move |a| {
        a.show_window();
        a.import(files);
        json!({ "files": count })
    })
}

/// A sound as it is added now: with what the settings say about new ones.
pub fn fresh(settings: &Model) -> Sound {
    Sound {
        mode: settings.new_mode,
        fade_in_ms: settings.new_fade_in_ms,
        fade_out_ms: settings.new_fade_out_ms,
        ..Sound::default()
    }
}

fn add(peer: &mut Peer, files: Vec<PathBuf>, mut set: Vec<Pair>, group: Option<String>) -> Answer {
    existing(&files)?;
    let files: Vec<PathBuf> = files.iter().flat_map(|file| import::expand(file)).collect();
    if files.is_empty() {
        return Err(Failure::new("not_found", "there are no sounds in the folder"));
    }
    set.extend(group.map(|name| ("group".to_owned(), name)));
    let own = set.iter().find(|(field, _)| files.len() > 1 && (field == "name" || field == "hotkey"));
    if let Some((field, _)) = own {
        let why = format!("{field} is for one sound, and here are {} files", files.len());
        return Err(Failure::new("bad_value", why).with("field", field.as_str()));
    }
    // A mistake in the fields is told before the long work.
    let pairs = set.clone();
    let tmp = ask(move |a| {
        fields::check_sound(&pairs, a.lib.groups())?;
        let mut sound = fresh(&a.lib.settings);
        let keys: Vec<Pair> = pairs.into_iter().filter(|(field, _)| field == "hotkey").collect();
        fields::set_sound(&mut sound, &keys, &[])?;
        a.key_is_free("hotkey", sound.hotkey.as_deref(), None)?;
        Ok(a.lib.tmp_dir())
    })
    .flatten()?;

    let (mut added, mut failed, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for (index, file) in files.iter().enumerate() {
        match add_one(peer, file, &tmp, &set, (index + 1, files.len())) {
            Ok((sound, mut more)) => {
                added.push(sound);
                warnings.append(&mut more);
            }
            // Who asked is gone, or hitpad is closing: the rest is not wanted.
            Err(failure) if failure.code == "not_running" || failure.code == "busy" => {
                return Err(failure.with("added", added));
            }
            Err(failure) => {
                let mut line = json!({ "file": file.display().to_string(), "code": failure.code });
                line["message"] = failure.message.clone().into();
                failed.push((line, failure));
            }
        }
    }
    if failed.is_empty() {
        return Ok(with_warnings(json!({ "added": added }), warnings));
    }
    let count = failed.len();
    let (lines, mut failures): (Vec<Value>, Vec<Failure>) = failed.into_iter().unzip();
    let first = failures.remove(0);
    let message = match (files.len(), count) {
        (1, _) => first.message.clone(),
        (all, count) => format!("{count} of {all} files were not added: {}", first.message),
    };
    Err(Failure { message, ..first }.with("failed", lines).with("added", added))
}

/// The same way a file goes in the window, without the sheet in the middle.
fn add_one(
    peer: &mut Peer,
    file: &Path,
    tmp: &Path,
    set: &[Pair],
    (index, total): (usize, usize),
) -> Result<(Value, Vec<String>), Failure> {
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut told = -1;
    let prepared = hitpad_library::prepare(file, tmp, &mut |part| {
        let percent = (part * 100.0) as i32;
        if percent == told {
            return true;
        }
        told = percent;
        let line = json!({ "file": name, "percent": percent, "index": index, "total": total }).to_string();
        peer.send(&format!("{{\"event\":\"progress\",{}", &line[1..])).is_ok() && !peer.is_gone()
    });
    let prepared = prepared.map_err(|error| match error {
        ImportError::Cancelled => Failure::new("not_running", "nobody waits for it any more"),
        error => Failure::new("unreadable", format!("{name}: {error}")).with("reason", error.code()),
    })?;
    match fill(&prepared, set) {
        Ok(sound) => ask(move |a| a.add_prepared(prepared, sound)).flatten(),
        Err(failure) => {
            prepared.discard();
            Err(failure)
        }
    }
}

fn fill(prepared: &Prepared, set: &[Pair]) -> Result<Sound, Failure> {
    let set = set.to_vec();
    let whole = (prepared.name.clone(), prepared.frames, prepared.channels, prepared.sound.clone());
    let mut sound = ask(move |a| {
        let (name, frames, channels, inner) = whole;
        let range = if a.lib.settings.new_trim_silence { inner } else { 0..frames };
        let mut sound = Sound { name, frames, channels, ..fresh(&a.lib.settings) };
        (sound.start, sound.end) = (range.start, range.end);
        fields::set_sound(&mut sound, &set, a.lib.groups()).map(|_| sound)
    })
    .flatten()?;
    let loudness = hitpad_library::measure(&prepared.wav, sound.start..sound.end)
        .map_err(|e| Failure::new("failed", format!("cannot measure {}: {e}", sound.name)))?;
    (sound.lufs, sound.peak_db) = (loudness.lufs, loudness.peak_db);
    Ok(sound)
}

fn set_sound(words: String, set: Vec<Pair>) -> Answer {
    let pairs = set.clone();
    // First a try: a wrong value changes nothing, and a new range has to be measured.
    let (id, wav, range) = ask(move |a| {
        let old = a.find(&words, false)?;
        a.not_in_editor(old)?;
        let mut new = old.clone();
        fields::set_sound(&mut new, &pairs, a.lib.groups()).map_err(|failure| match failure.hint {
            Some(_) => failure,
            None => failure.hint(format!("hitpad sound {}", old.id)),
        })?;
        if new.hotkey != old.hotkey {
            let own = hotkeys::Action::PlaySound(old.id);
            a.key_is_free("hotkey", new.hotkey.as_deref(), Some(own))?;
        }
        let range = new.start..new.end;
        Ok((old.id, a.lib.wav_path(old.id), (range != (old.start..old.end)).then_some(range)))
    })
    .flatten()?;
    let loudness = range
        .map(|range| hitpad_library::measure(&wav, range))
        .transpose()
        .map_err(|e| Failure::new("unreadable", format!("cannot read the file of the sound: {e}")))?;
    ask(move |a| {
        let Some(old) = a.lib.get(id).cloned() else { return Err(gone()) };
        let mut new = old.clone();
        let changes = fields::set_sound(&mut new, &set, a.lib.groups())?;
        if let Some(loudness) = loudness {
            (new.lufs, new.peak_db) = (loudness.lufs, loudness.peak_db);
        }
        let key = new.hotkey.clone().filter(|_| new.hotkey != old.hotkey);
        a.lib.update(new);
        let saved = a.lib.save().map_err(not_saved);
        a.retune_playing();
        a.refresh_pads();
        let warnings = if a.lib.get(id).is_some_and(|s| s.hotkey != old.hotkey) {
            let warnings = a.renew_keys(key.as_deref());
            a.show_hotkeys();
            warnings
        } else {
            Vec::new()
        };
        saved?;
        let name = a.lib.get(id).map(|s| s.name.clone());
        Ok(with_warnings(json!({ "id": id, "name": name, "changed": changes_json(&changes) }), warnings))
    })
    .flatten()
}

fn change_settings(command: Settings) -> Answer {
    let key = match &command {
        Settings::All => None,
        Settings::One(key) | Settings::Reset(key) | Settings::Change(key, _) => Some(key.as_str()),
    };
    // To list the devices takes a while, so not in the main thread and only when it matters.
    let devices = key.is_none_or(fields::needs_devices).then(Engine::devices);
    let changed = |name: &str, changes: &[Change], warnings| {
        let mut answer = json!({ "name": name, "changed": !changes.is_empty() });
        if let [change] = changes {
            (answer["old"], answer["new"]) = (change.old.clone(), change.new.clone());
        }
        with_warnings(answer, warnings)
    };
    ask(move |a| {
        let mut prefs = a.prefs();
        match command {
            Settings::All => {
                let all = fields::SETTINGS.iter().map(|field| prefs.describe(field, devices.as_ref()));
                Ok(json!({ "settings": all.collect::<Value>() }))
            }
            Settings::One(key) => Ok(prefs.describe(fields::find(fields::SETTINGS, &key)?, devices.as_ref())),
            Settings::Change(key, value) => {
                let field = fields::find(fields::SETTINGS, &key)?;
                let changes =
                    uncovered(field.name, prefs.set(field.name, &value, devices.as_ref())?, &mut prefs);
                let warnings = if changes.is_empty() { Vec::new() } else { a.adopt(prefs)? };
                Ok(changed(field.name, &changes, warnings))
            }
            Settings::Reset(key) => {
                let field = fields::find(fields::SETTINGS, &key)?;
                let changes = uncovered(field.name, prefs.reset(field)?, &mut prefs);
                let warnings = if changes.is_empty() { Vec::new() } else { a.adopt(prefs)? };
                Ok(changed(field.name, &changes, warnings))
            }
        }
    })
    .flatten()
}

/// One of our own looks is seen only when no theme from a file stands over it. Whoever chooses
/// it wants to see it.
fn uncovered(key: &str, changes: Vec<Change>, prefs: &mut Prefs) -> Vec<Change> {
    if key != "theme" || prefs.settings.custom_theme.is_empty() {
        return changes;
    }
    let old = std::mem::take(&mut prefs.settings.custom_theme);
    vec![Change { name: "theme", old: old.into(), new: json!(prefs.settings.theme) }]
}

impl App {
    fn add_prepared(&mut self, prepared: Prepared, sound: Sound) -> Result<(Value, Vec<String>), Failure> {
        let key = sound.hotkey.clone();
        let id = self.lib.add(prepared, sound).map_err(not_saved)?;
        self.refresh_pads();
        let mut warnings = self.renew_keys(key.as_deref());
        let Some(sound) = self.lib.get(id) else { return Err(gone()) };
        if sound.lufs <= hitpad_dsp::FLOOR_DB {
            warnings.push(format!("\"{}\" is silence", sound.name));
        }
        // `hitpad sound` has the rest: a long answer costs an agent.
        Ok((brief(sound), warnings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sounds() -> Vec<Sound> {
        let sound = |id, name: &str| Sound { id, name: name.into(), ..Sound::default() };
        vec![
            sound(1, "Airhorn"),
            sound(2, "Big horn"),
            sound(3, "808"),
            sound(12, "Big"),
            sound(13, "Bigger"),
        ]
    }

    fn found(words: &str, person: bool) -> Result<SoundId, &'static str> {
        find_in(sounds().iter(), words, person).map(|s| s.id).map_err(|f| f.code)
    }

    #[test]
    fn an_agent_has_to_be_exact() {
        assert_eq!(found("2", false), Ok(2));
        assert_eq!(found("808", false), Ok(3), "a name of digits");
        assert_eq!(found("air", false), Ok(1), "a part that fits one");
        assert_eq!(found("big", false), Ok(12), "a whole name before the parts of others");
        assert_eq!(found("horn", false), Err("ambiguous"));
        assert_eq!(found("horn", true), Ok(2), "the start of a word fits best");
        assert_eq!(found("moon", true), Err("not_found"));
        assert_eq!(found(" ", true), Err("usage"));
    }

    #[test]
    fn a_miss_says_where_to_look() {
        let list = sounds();
        let miss = find_in(list.iter(), "arhorn", false).unwrap_err();
        assert!(miss.message.ends_with("did you mean \"Airhorn\"?"), "{}", miss.message);
        assert_eq!((miss.hint.as_deref(), &miss.more["closest"]["id"]), (Some("hitpad sound 1"), &json!(1)));
        let many = find_in(list.iter(), "big h", false).unwrap();
        assert_eq!(many.id, 2);
        let many = find_in(list.iter(), "orn", false).unwrap_err();
        assert_eq!(many.more["matches"].as_array().unwrap().len(), 2);
        assert_eq!(many.hint.as_deref(), Some("hitpad list orn"));
    }
}

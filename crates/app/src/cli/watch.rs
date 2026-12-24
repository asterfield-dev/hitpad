// SPDX-License-Identifier: Apache-2.0
//! `hitpad watch`: tells who asked what has changed, a line for each thing.
//!
//! While nobody watches there is no timer and nothing is compared. With a watcher one timer of
//! the main thread looks at the engine: often while something plays, else once in a second.
//! Every watcher has an [`Outbox`]. The main thread only puts a line there and goes on, and a
//! thread of the watcher takes it out as fast as the other side reads.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hitpad_dsp::RATE;
use hitpad_engine::{Health, Playing, Snapshot};
use hitpad_library::model::{Device, SoundId};
use hitpad_platform::instance::{Answer, Failure, Peer};
use hitpad_platform::virtual_mic;
use serde_json::{Map, Value, json};
use slint::{Timer, TimerMode};

use super::{fields, serve};
use crate::app::App;
use crate::{post, with};

/// While something sounds.
const FAST: Duration = Duration::from_millis(33);
const LEVELS: Duration = Duration::from_millis(100);
/// For what the engine notices itself: a device that was unplugged.
const SLOW: Duration = Duration::from_secs(1);
/// How long to look often after a press: the engine starts a sound in a thread of its own.
const AFTER_PRESS: Duration = Duration::from_millis(500);
/// Asking the system who listens is not free, on Linux it starts a program.
const LISTENERS: Duration = Duration::from_secs(5);
/// A few watchers must leave room for commands.
const MOST: usize = 8;

/// Lines that wait for one watcher, and no more than that: a reader that stands still gets the
/// whole state later in place of what it missed.
const MAX_LINES: usize = 256;
const MAX_BYTES: usize = 4 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Each one counts.
    Event,
    /// A new one says all that the old one did.
    Whole(&'static str),
}

#[derive(Default)]
struct Queue {
    lines: VecDeque<(Kind, Arc<str>)>,
    bytes: usize,
    behind: bool,
    closed: bool,
}

#[derive(Default)]
pub struct Outbox {
    queue: Mutex<Queue>,
    ready: Condvar,
}

enum Next {
    Line(Arc<str>),
    /// Lines were lost: ask for the state.
    Behind,
    Nothing,
    Closed,
}

impl Kind {
    fn is_whole(self) -> bool {
        self != Self::Event
    }
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, kind: Kind, line: &Arc<str>) {
        let mut queue = self.lock();
        if queue.behind || queue.closed {
            return;
        }
        if kind.is_whole()
            && let Some(at) = queue.lines.iter().position(|(old, _)| *old == kind)
            && let Some((_, old)) = queue.lines.remove(at)
        {
            queue.bytes -= old.len();
        }
        queue.bytes += line.len();
        queue.lines.push_back((kind, line.clone()));
        if queue.lines.len() > MAX_LINES || queue.bytes > MAX_BYTES {
            queue.lines = VecDeque::new();
            queue.bytes = 0;
            queue.behind = true;
        }
        self.ready.notify_one();
    }

    fn next(&self, patience: Duration) -> Next {
        let empty = |queue: &mut Queue| queue.lines.is_empty() && !queue.behind && !queue.closed;
        let waited = self.ready.wait_timeout_while(self.lock(), patience, empty);
        let (mut queue, _) = waited.unwrap_or_else(PoisonError::into_inner);
        if queue.behind {
            return Next::Behind;
        }
        match queue.lines.pop_front() {
            Some((_, line)) => {
                queue.bytes -= line.len();
                Next::Line(line)
            }
            None if queue.closed => Next::Closed,
            None => Next::Nothing,
        }
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_one();
    }
}

struct Reader {
    outbox: Arc<Outbox>,
    levels: bool,
    /// Only this sound: `play --wait`.
    only: Option<(SoundId, bool)>,
}

/// A sound as it was last told.
struct Told {
    frame: u64,
    at: Instant,
    paused: bool,
}

/// Which sound, and whether only the person hears it: these two play apart.
type Key = (SoundId, bool);

#[derive(Default)]
pub struct Hub {
    readers: Vec<Reader>,
    timer: Timer,
    playing: BTreeMap<Key, Told>,
    /// Keys of the state as they were last told, by the name of the event.
    told: BTreeMap<&'static str, String>,
    saved: Cell<bool>,
    fast_until: Cell<Option<Instant>>,
    levels_at: Option<Instant>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.readers.iter().for_each(|reader| reader.outbox.close());
    }
}

/// `"event"` stands first: a reader looks at it before the rest.
fn event(name: &str, body: &Value) -> String {
    let body = body.to_string();
    let rest = body.strip_prefix('{').filter(|rest| rest.len() > 1);
    format!("{{\"event\":\"{name}\"{}{}", if rest.is_some() { "," } else { "" }, rest.unwrap_or("}"))
}

impl App {
    /// Something in the library or in the settings was saved. Free while nobody watches.
    pub fn tell_saved(&self) {
        if !self.watch.readers.is_empty() {
            self.watch.saved.set(true);
            self.look_soon();
        }
    }

    /// A sound was pressed or moved. Free while nobody watches.
    pub fn tell_pressed(&self) {
        if !self.watch.readers.is_empty() {
            self.watch.fast_until.set(Some(Instant::now() + AFTER_PRESS));
            self.look_soon();
        }
    }

    fn look_soon(&self) {
        self.look_every(Duration::from_millis(1));
    }

    fn look_every(&self, interval: Duration) {
        let timer = &self.watch.timer;
        if !timer.running() || timer.interval() != interval {
            timer.start(TimerMode::Repeated, interval, || with(|a| a.look_for_changes()));
        }
    }

    /// Begins to tell. What is known now is not news.
    pub fn add_watcher(&mut self, levels: bool, only: Option<(SoundId, bool)>) -> Arc<Outbox> {
        if self.watch.readers.is_empty() {
            let snapshot = self.engine.snapshot();
            self.watch.playing = self.told_now(&snapshot);
            self.watch.told =
                self.parts(&snapshot.health).map(|(name, body)| (name, body.to_string())).into();
        }
        let outbox = Arc::new(Outbox::default());
        self.watch.readers.push(Reader { outbox: outbox.clone(), levels, only });
        self.look_soon();
        outbox
    }

    fn drop_watchers(&mut self) {
        self.watch.readers.retain(|reader| !reader.outbox.lock().closed);
        if self.watch.readers.is_empty() {
            self.watch = Hub::default();
        }
    }

    /// What is told as a whole when a part of it changes.
    fn parts(&self, health: &Health) -> [(&'static str, Value); 4] {
        let groups = self.lib.groups();
        let target = self.target_lufs();
        let sounds = self.lib.sounds().iter().map(|s| fields::sound(s, groups, target)).map(Value::Object);
        [
            ("sounds", json!({ "sounds": sounds.collect::<Value>() })),
            ("groups", json!({ "groups": self.groups_json() })),
            ("settings", {
                let settings = &self.lib.settings;
                json!({ "settings": self.prefs().values(), "mic": settings.mic_on, "duck": settings.duck })
            }),
            ("devices", json!({ "devices": self.links_json(health) })),
        ]
    }

    /// The first line, and the one for who fell behind. Without `listeners`: to ask who listens
    /// takes too long for this thread.
    fn whole_state(&self) -> Map<String, Value> {
        let snapshot = self.engine.snapshot();
        let mut state = Map::new();
        for (_, body) in self.parts(&snapshot.health) {
            if let Value::Object(body) = body {
                state.extend(body);
            }
        }
        state.insert("playing".into(), self.playing_json(&snapshot));
        state
    }

    pub fn playing_json(&self, snapshot: &Snapshot) -> Value {
        let last: BTreeMap<Key, &Playing> = snapshot.voices.iter().map(|v| ((v.id, v.only_me), v)).collect();
        let lines = last.into_values().filter_map(|voice| self.playing_line(voice));
        lines
            .filter_map(|line| serde_json::from_str::<Map<String, Value>>(&line).ok())
            .map(|mut playing| {
                playing.remove("event");
                Value::Object(playing)
            })
            .collect()
    }

    fn playing_line(&self, voice: &Playing) -> Option<String> {
        let sound = self.lib.get(voice.id)?;
        let position = voice.frame.saturating_sub(sound.start) as f64 / f64::from(RATE);
        let (position, length) = (fields::number(position), fields::number(f64::from(sound.seconds())));
        let mut line = format!(
            "{{\"event\":\"playing\",\"id\":{},\"position\":{position},\"length\":{length}",
            voice.id
        );
        for (on, key) in [(voice.only_me, "me"), (voice.paused, "paused"), (sound.looped, "loop")] {
            if on {
                line += &format!(",\"{key}\":true");
            }
        }
        Some(line + "}")
    }

    fn told_now(&self, snapshot: &Snapshot) -> BTreeMap<Key, Told> {
        let at = Instant::now();
        // Of several layers the last one counts, as on the tile.
        let known = snapshot.voices.iter().filter(|v| self.lib.get(v.id).is_some());
        known.map(|v| ((v.id, v.only_me), Told { frame: v.frame, at, paused: v.paused })).collect()
    }

    fn look_for_changes(&mut self) {
        self.drop_watchers();
        if self.watch.readers.is_empty() {
            return;
        }
        let snapshot = self.engine.snapshot();
        self.tell_parts(&snapshot.health);
        self.tell_playing(&snapshot);
        let levels = self.tell_levels(&snapshot);
        let sounding = snapshot.voices.iter().any(|v| !v.paused);
        let pressed = self.watch.fast_until.get().is_some_and(|until| until > Instant::now());
        self.look_every(match (sounding || pressed, levels) {
            (true, _) => FAST,
            (_, true) => LEVELS,
            _ => SLOW,
        });
    }

    fn tell(&self, kind: Kind, of: Option<Key>, line: String) {
        let line: Arc<str> = line.into();
        for reader in &self.watch.readers {
            if reader.only.is_none_or(|only| Some(only) == of) {
                reader.outbox.push(kind, &line);
            }
        }
    }

    fn tell_parts(&mut self, health: &Health) {
        let saved = self.watch.saved.take();
        for (name, body) in self.parts_to_compare(saved, health) {
            let text = body.to_string();
            if self.watch.told.get(name) != Some(&text) {
                self.tell(Kind::Whole(name), None, event(name, &body));
                self.watch.told.insert(name, text);
            }
        }
    }

    /// Of a library that nobody saved only the links can have changed.
    fn parts_to_compare(&self, saved: bool, health: &Health) -> Vec<(&'static str, Value)> {
        if saved {
            return self.parts(health).into();
        }
        vec![("devices", json!({ "devices": self.links_json(health) }))]
    }

    fn tell_playing(&mut self, snapshot: &Snapshot) {
        let now = self.told_now(snapshot);
        let last: BTreeMap<Key, &Playing> = snapshot.voices.iter().map(|v| ((v.id, v.only_me), v)).collect();
        for (id, me) in self.watch.playing.keys().filter(|key| !now.contains_key(key)) {
            let me_too = if *me { ",\"me\":true" } else { "" };
            self.tell(
                Kind::Event,
                Some((*id, *me)),
                format!("{{\"event\":\"stopped\",\"id\":{id}{me_too}}}"),
            );
        }
        for (key, told) in &now {
            if self.watch.playing.get(key).is_none_or(|old| old.is_news(told))
                && let Some(line) = last.get(key).and_then(|voice| self.playing_line(voice))
            {
                self.tell(Kind::Event, Some(*key), line);
            }
        }
        self.watch.playing = now;
    }

    /// Whether somebody wants the levels.
    fn tell_levels(&mut self, s: &Snapshot) -> bool {
        if !self.watch.readers.iter().any(|reader| reader.levels) {
            return false;
        }
        // Not more often than promised, also while something plays.
        let due = self.watch.levels_at.is_none_or(|at| at.elapsed() + FAST / 2 >= LEVELS);
        if due {
            self.watch.levels_at = Some(Instant::now());
            let db = |x: f32| fields::number(f64::from((x * 10.0).round()) / 10.0);
            let line: Arc<str> = event(
                "levels",
                &json!({
                    "mic_db": db(s.mic_db), "speaking": s.speaking, "duck_db": db(s.duck_db),
                    "others_db": db(s.out_db), "headphones_db": db(s.monitor_db),
                }),
            )
            .into();
            for reader in self.watch.readers.iter().filter(|reader| reader.levels) {
                reader.outbox.push(Kind::Whole("levels"), &line);
            }
        }
        true
    }

    /// The devices and how it goes with them.
    pub fn links_json(&self, health: &Health) -> Value {
        let name = |device: &Device| match device {
            Device::Default => "default".to_owned(),
            Device::Id { name, .. } => name.clone(),
            Device::Off => "off".to_owned(),
        };
        let settings = &self.lib.settings;
        json!({
            "mic": serve::link_json(Some(name(&settings.mic)), &health.mic),
            "headphones": serve::link_json(Some(name(&settings.monitor)), &health.monitor),
            "virtual_mic": self.virtual_mic_json(health),
        })
    }
}

impl Told {
    /// Whether who counts the time from the old one would be wrong by now.
    fn is_news(&self, new: &Self) -> bool {
        let passed = if self.paused { Duration::ZERO } else { new.at.duration_since(self.at) };
        let expected = self.frame + (passed.as_secs_f64() * f64::from(RATE)) as u64;
        // A sound never goes back by itself. A quarter of a second is a jump, less is a hiccup.
        self.paused != new.paused
            || new.frame < self.frame
            || new.frame.abs_diff(expected) > u64::from(RATE) / 4
    }
}

/// Takes the outbox away when the thread of the watcher ends, whatever the reason.
pub struct Subscription(Arc<Outbox>);

impl Subscription {
    pub fn new(outbox: Arc<Outbox>) -> Self {
        Self(outbox)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.close();
        post(|a| a.drop_watchers());
    }
}

fn listeners() -> Vec<String> {
    virtual_mic::listeners().names
}

/// One of `MOST`.
struct Place;

impl Place {
    fn take() -> Option<Self> {
        let place = Self;
        (WATCHERS.fetch_add(1, Ordering::AcqRel) < MOST).then_some(place)
    }
}

static WATCHERS: AtomicUsize = AtomicUsize::new(0);

impl Drop for Place {
    fn drop(&mut self) {
        WATCHERS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// `hitpad watch`, in the thread of the one who watches.
pub fn serve(peer: &mut Peer, levels: bool) {
    let Some(_place) = Place::take() else {
        let why = format!("{MOST} programs watch already");
        return peer.answer(&Err(Failure::new("busy", why)));
    };
    let mut heard = listeners();
    let begun = serve::ask(move |a| {
        let outbox = a.add_watcher(levels, None);
        (Subscription::new(outbox), a.whole_state())
    });
    let (subscription, state) = match begun {
        Ok(begun) => begun,
        Err(failure) => return peer.answer(&Err(failure)),
    };
    // Only this thread waits for a slow reader.
    peer.be_patient();
    if send_state(peer, state, &heard).is_err() {
        return;
    }
    let mut asked = Instant::now();
    loop {
        let sent = match subscription.0.next(SLOW) {
            Next::Line(line) => peer.send(&line),
            Next::Behind => {
                let outbox = subscription.0.clone();
                // In one turn of the main thread: nothing falls between the state and what follows.
                match serve::ask(move |a| {
                    outbox.lock().behind = false;
                    a.whole_state()
                }) {
                    Ok(state) => send_state(peer, state, &heard),
                    // Busy now, not for ever.
                    Err(_) => Ok(()),
                }
            }
            Next::Nothing if peer.is_gone() => return,
            Next::Nothing => Ok(()),
            Next::Closed => return,
        };
        if sent.is_err() {
            return;
        }
        if asked.elapsed() >= LISTENERS {
            asked = Instant::now();
            let now = listeners();
            if now != heard {
                heard = now;
                if peer.send(&event("listeners", &json!({ "listeners": heard }))).is_err() {
                    return;
                }
            }
        }
    }
}

fn send_state(peer: &mut Peer, mut state: Map<String, Value>, listeners: &[String]) -> std::io::Result<()> {
    state.insert("listeners".into(), json!(listeners));
    peer.send(&event("state", &Value::Object(state)))
}

/// `play --wait`: passes on what is told about one sound until it stops. `answer` comes when it
/// does, or an error when it never began. `heard`: it sounds already.
pub fn until_stopped(peer: &mut Peer, subscription: &Subscription, mut heard: bool, answer: Value) -> Answer {
    let began = Instant::now();
    loop {
        match subscription.0.next(SLOW / 4) {
            Next::Line(line) => {
                heard = true;
                if peer.send(&line).is_err() {
                    return Ok(answer);
                }
                if line.starts_with("{\"event\":\"stopped\"") {
                    return Ok(answer);
                }
            }
            Next::Behind | Next::Closed => return Err(Failure::new("not_running", "hitpad has closed")),
            Next::Nothing if peer.is_gone() => return Ok(answer),
            Next::Nothing if !heard && began.elapsed() > Duration::from_secs(3) => {
                let why = "the sound did not start: there may be nowhere to play it";
                return Err(Failure::new("failed", why).hint("hitpad doctor"));
            }
            Next::Nothing => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(outbox: &Outbox) -> Vec<String> {
        let mut lines = Vec::new();
        while let Next::Line(line) = outbox.next(Duration::ZERO) {
            lines.push(line.to_string());
        }
        lines
    }

    #[test]
    fn the_name_of_an_event_is_first() {
        assert_eq!(event("groups", &json!({ "groups": [] })), r#"{"event":"groups","groups":[]}"#);
        assert_eq!(event("x", &json!({})), r#"{"event":"x"}"#);
    }

    #[test]
    fn a_new_whole_replaces_the_old_one() {
        let outbox = Outbox::default();
        for (kind, line) in [
            (Kind::Whole("sounds"), "sounds 1"),
            (Kind::Event, "playing"),
            (Kind::Whole("levels"), "levels 1"),
            (Kind::Whole("sounds"), "sounds 2"),
            (Kind::Event, "stopped"),
            (Kind::Whole("levels"), "levels 2"),
        ] {
            outbox.push(kind, &line.into());
        }
        assert_eq!(lines(&outbox), ["playing", "sounds 2", "stopped", "levels 2"]);
    }

    #[test]
    fn a_reader_that_stands_still_costs_no_memory() {
        let outbox = Outbox::default();
        for _ in 0..100_000 {
            outbox.push(Kind::Event, &"x".repeat(100).into());
        }
        assert!(matches!(outbox.next(Duration::ZERO), Next::Behind));
        let queue = outbox.lock();
        assert_eq!((queue.lines.len(), queue.lines.capacity(), queue.bytes), (0, 0, 0));
    }

    #[test]
    fn a_closed_outbox_gives_the_rest_first() {
        let outbox = Outbox::default();
        outbox.push(Kind::Event, &"last".into());
        outbox.close();
        assert_eq!(lines(&outbox), ["last"]);
        assert!(matches!(outbox.next(Duration::from_secs(9)), Next::Closed));
    }

    #[test]
    fn only_a_jump_is_news() {
        let at = Instant::now();
        let told = |frame, ms, paused| Told { frame, at: at + Duration::from_millis(ms), paused };
        let old = told(48_000, 0, false);
        assert!(!old.is_news(&told(52_800, 100, false)), "it plays on");
        assert!(!old.is_news(&told(48_000, 100, false)), "a hiccup");
        assert!(old.is_news(&told(0, 100, false)), "again from the start");
        assert!(old.is_news(&told(96_000, 100, false)), "a jump");
        assert!(old.is_news(&told(48_100, 100, true)), "a pause");
        assert!(!told(48_000, 0, true).is_news(&told(48_000, 9000, true)), "still paused");
    }
}

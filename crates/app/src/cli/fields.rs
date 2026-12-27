// SPDX-License-Identifier: Apache-2.0
//! Every field of a sound and every setting, once: name, limits, meaning. `hitpad sound`,
//! `hitpad settings`, `hitpad help`, the checks of values and `watch` are made from these tables.
//!
//! Values travel as in the files of the library: a row knows its key there, and `Kind` turns
//! what is stored into what is shown and back.

use hitpad_engine::{DeviceInfo, Devices};
use hitpad_library::model::{Group, Settings, Sound};
use hitpad_platform::hotkeys::Combo;
use hitpad_platform::instance::{Failure, Pair, closest};
use hitpad_platform::update::Version;
use serde_json::{Map, Value, json};

mod languages {
    include!(concat!(env!("OUT_DIR"), "/languages.rs"));
}

const RATE: f64 = hitpad_dsp::RATE as f64;
/// Shorter is not a sound but a slip.
const SHORTEST: u64 = hitpad_dsp::RATE as u64 / 100;

pub struct Field {
    pub name: &'static str,
    /// The same in `library.json` or `settings.json`.
    key: &'static str,
    kind: Kind,
    pub about: &'static str,
}

enum Kind {
    Switch,
    /// A switch that is not stored until somebody sets it. Until then it is on in a beta.
    Betas,
    Number {
        min: f64,
        max: f64,
        unit: &'static str,
    },
    /// Stored as 0 to 1.
    Percent,
    /// Stored in milliseconds, shown in seconds.
    Time {
        max: f64,
    },
    /// A place in the file. Stored in frames, shown in seconds.
    Place,
    Choice(&'static [&'static str]),
    Name,
    Hotkey,
    Group,
    Device {
        input: bool,
    },
    Language,
    /// Only another command changes it.
    Elsewhere(&'static str),
}

const fn field(name: &'static str, key: &'static str, kind: Kind, about: &'static str) -> Field {
    Field { name, key, kind, about }
}

const DB: &str = "dB";
const MODES: Kind = Kind::Choice(&["restart", "overlap", "toggle", "pause", "hold"]);
const FADE: Kind = Kind::Time { max: 10.0 };
const VOLUME: Kind = Kind::Percent;

pub const SOUND: &[Field] = &[
    field("name", "name", Kind::Name, "The name on the tile"),
    field("group", "group", Kind::Group, "The group it is in"),
    field("favorite", "favorite", Kind::Switch, "Among the favorites, first in the mini panel"),
    field("hotkey", "hotkey", Kind::Hotkey, "The key that plays it from any program, as Ctrl+Shift+K"),
    field("start", "start", Kind::Place, "Where to begin, from the start of the file"),
    field("end", "end", Kind::Place, "Where to end, from the start of the file"),
    field("fade_in", "fade_in_ms", FADE, "How long the volume rises at the beginning"),
    field("fade_out", "fade_out_ms", FADE, "How long the volume falls at the end"),
    field(
        "mode",
        "mode",
        MODES,
        "What a second press does: restart begins again, overlap adds a layer, toggle stops, \
         pause pauses and goes on, hold plays only while the key is down",
    ),
    field("loop", "looped", Kind::Switch, "Play again and again until stopped"),
    field("solo", "solo", Kind::Switch, "Stop all other sounds when it starts"),
    field(
        "gain",
        "gain_db",
        Kind::Number { min: -24.0, max: 12.0, unit: DB },
        "Louder or quieter by taste, on top of the even loudness",
    ),
    field("normalize", "normalize", Kind::Switch, "Bring it to the loudness of target_lufs in the settings"),
];

/// What is known about a sound and not set: the key in the file, the name, the meaning.
const KNOWN: &[(&str, &str, &str)] = &[
    ("id", "id", "The number of the sound, never used again for another one"),
    ("frames", "file_length", "The length of the whole file, in seconds"),
    ("channels", "channels", "1 or 2"),
    ("lufs", "lufs", "The loudness of the part between start and end, null for silence"),
    ("peak_db", "peak", "The true peak of the same part, in dB"),
    ("added", "added", "When it was added, in seconds of Unix"),
];

pub const SETTINGS: &[Field] = &[
    field("mic", "mic", Kind::Device { input: true }, "The microphone"),
    field("mic_on", "mic_on", Kind::Switch, "Others hear your microphone"),
    field(
        "mic_gain",
        "mic_gain_db",
        Kind::Number { min: -12.0, max: 24.0, unit: DB },
        "Your voice louder or quieter for others",
    ),
    field("headphones", "monitor", Kind::Device { input: false }, "Where you hear the sounds yourself"),
    field("headphones_volume", "monitor_volume", VOLUME, "How loud the sounds are for you"),
    field("others_volume", "out_volume", VOLUME, "How loud the sounds are for others"),
    field("normalize", "normalize", Kind::Switch, "Bring all sounds to the same loudness"),
    field(
        "target_lufs",
        "target_lufs",
        Kind::Number { min: -30.0, max: -8.0, unit: "LUFS" },
        "That loudness; -18 is as loud as a voice in a call",
    ),
    field("duck", "duck", Kind::Switch, "Make the sounds quieter while you speak"),
    field("duck_depth", "duck_depth_db", Kind::Number { min: 0.0, max: 40.0, unit: DB }, "By how much"),
    field(
        "duck_sensitivity",
        "duck_sensitivity",
        VOLUME,
        "How quiet a voice still counts as speech, more is quieter",
    ),
    field("duck_attack", "duck_attack_ms", Kind::Time { max: 0.5 }, "How fast the sounds go down"),
    field("duck_hold", "duck_hold_ms", Kind::Time { max: 2.0 }, "How long they stay down in a pause"),
    field("duck_release", "duck_release_ms", Kind::Time { max: 3.0 }, "How fast they come back"),
    field("duck_headphones", "duck_monitor", Kind::Switch, "The same in your headphones"),
    field("stop_fade", "stop_fade_ms", Kind::Time { max: 1.0 }, "How long a stopped sound fades"),
    field("new_mode", "new_mode", MODES, "The mode of new sounds, see hitpad help set"),
    field("new_trim_silence", "new_trim_silence", Kind::Switch, "Cut the silence at the ends of new sounds"),
    field("new_fade_in", "new_fade_in_ms", FADE, "fade_in of new sounds"),
    field("new_fade_out", "new_fade_out_ms", FADE, "fade_out of new sounds"),
    field("hotkeys", "hotkeys_on", Kind::Switch, "Keys work in any program"),
    field("hotkey_stop_all", "hotkey_stop_all", Kind::Hotkey, "The key that stops all sounds"),
    field("hotkey_mic", "hotkey_mic", Kind::Hotkey, "The key that turns mic_on on and off"),
    field("hotkey_show", "hotkey_show", Kind::Hotkey, "The key that opens the window"),
    field("hotkey_duck", "hotkey_duck", Kind::Hotkey, "The key that turns duck on and off"),
    field("hotkey_mini", "hotkey_mini", Kind::Hotkey, "The key that opens the mini panel"),
    field(
        "theme",
        "theme",
        Kind::Choice(&["system", "dark", "light", "color"]),
        "One of the own looks of hitpad in place of a theme from a file, system follows the system",
    ),
    field(
        "custom_theme",
        "custom_theme",
        Kind::Elsewhere("hitpad theme use"),
        "A theme from a file, it stands over theme",
    ),
    field("language", "language", Kind::Language, "The language of the window"),
    field("view", "view", Kind::Choice(&["tiles", "list"]), "How the window shows the sounds"),
    field("compact", "compact", Kind::Switch, "Smaller tiles"),
    field("reduce_motion", "reduce_motion", Kind::Switch, "No animations"),
    field("close_to_tray", "close_to_tray", Kind::Switch, "A closed window leaves hitpad in the tray"),
    field(
        "updates",
        "updates",
        Kind::Choice(&["auto", "tell", "off"]),
        "A newer hitpad: auto installs it when nobody hears hitpad, tell only says so, off never asks GitHub",
    ),
    field(
        "betas",
        "betas",
        Kind::Betas,
        "Betas count as newer versions; until set, on in a beta and off in a release",
    ),
    field("mini_pinned", "mini_pinned", Kind::Switch, "The mini panel stays over other windows"),
    field("start_at_login", "start_at_login", Kind::Switch, "Start hitpad in the tray at login"),
    field(
        "hear_mix",
        "hear_mix",
        Kind::Switch,
        "Hear in your headphones what others hear, your voice too; forgotten when hitpad closes",
    ),
];

/// What the values of some fields are chosen from.
#[derive(Default)]
pub struct Around<'a> {
    /// Length of the file of the sound.
    pub frames: u64,
    pub groups: &'a [Group],
    pub devices: Option<&'a Devices>,
}

pub struct Change {
    pub name: &'static str,
    pub old: Value,
    pub new: Value,
}

/// Whether the devices have to be asked for before this field is read or changed.
pub fn needs_devices(name: &str) -> bool {
    find(SETTINGS, name).is_ok_and(|field| matches!(field.kind, Kind::Device { .. }))
}

pub fn find(table: &'static [Field], name: &str) -> Result<&'static Field, Failure> {
    let wanted = name.trim().to_lowercase().replace('-', "_");
    if let Some(field) = table.iter().find(|field| field.name == wanted) {
        return Ok(field);
    }
    let sound = std::ptr::eq(table, SOUND);
    if sound && (wanted == "length" || KNOWN.iter().any(|(_, known, _)| *known == wanted)) {
        let why = format!("{wanted} is measured, not set; the length follows from start and end");
        return Err(Failure::new("bad_value", why).with("field", wanted).hint("hitpad help set"));
    }
    let what = if sound { "field" } else { "setting" };
    let near = closest(&wanted, table.iter().map(|field| field.name));
    let tail = near.map(|near| format!(", did you mean \"{near}\"?")).unwrap_or_default();
    let failure = Failure::new("not_found", format!("there is no {what} \"{name}\"{tail}"));
    Err(match (near, sound) {
        (_, true) => failure.hint("hitpad help set"),
        (Some(near), false) => failure.hint(format!("hitpad settings {near}")),
        (None, false) => failure.hint("hitpad settings"),
    })
}

impl Field {
    /// How it is shown, from how it is stored.
    pub fn read(&self, stored: &Map<String, Value>, around: &Around) -> Value {
        self.shown(stored.get(self.key).unwrap_or(&Value::Null), around)
    }

    fn shown(&self, stored: &Value, around: &Around) -> Value {
        let scaled = |by: f64| stored.as_f64().map_or(Value::Null, |x| number(x * by));
        match &self.kind {
            Kind::Switch | Kind::Choice(_) | Kind::Name => stored.clone(),
            Kind::Betas => stored.as_bool().unwrap_or(!Version::current().is_stable()).into(),
            Kind::Number { .. } => scaled(1.0),
            Kind::Percent => scaled(100.0),
            Kind::Time { .. } => scaled(0.001),
            Kind::Place => scaled(1.0 / RATE),
            Kind::Hotkey => match stored.as_str() {
                Some(text) => {
                    text.parse::<Combo>().map_or_else(|_| text.into(), |combo| combo.words()).into()
                }
                None => Value::Null,
            },
            Kind::Group => {
                let group = around.groups.iter().find(|g| Some(u64::from(g.id)) == stored.as_u64());
                group.map_or(Value::Null, |g| g.name.as_str().into())
            }
            Kind::Device { .. } => match stored.pointer("/id/name") {
                Some(name) => name.clone(),
                None => stored.clone(),
            },
            Kind::Language if stored == "" => "system".into(),
            Kind::Elsewhere(_) if stored == "" => Value::Null,
            Kind::Language | Kind::Elsewhere(_) => stored.clone(),
        }
    }

    /// What may be typed, as a list; empty when it is not a list.
    fn allowed(&self, around: &Around) -> Vec<String> {
        let words = |list: &[&str]| list.iter().map(|word| (*word).to_owned()).collect();
        match &self.kind {
            Kind::Switch | Kind::Betas => words(&["on", "off"]),
            Kind::Choice(list) => words(list),
            Kind::Group => {
                let names = around.groups.iter().map(|g| g.name.clone());
                names.chain(["none".to_owned()]).collect()
            }
            Kind::Device { input } => {
                let names = devices(around, *input).iter().map(|d| d.name.clone());
                std::iter::once("default".to_owned()).chain(names).chain(["off".to_owned()]).collect()
            }
            Kind::Language => {
                let codes = languages::LANGUAGES.iter().map(|(code, _)| (*code).to_owned());
                std::iter::once("system".to_owned()).chain(codes).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The least, the most and the unit.
    fn range(&self, around: &Around) -> Option<(f64, f64, &'static str)> {
        match self.kind {
            Kind::Number { min, max, unit } => Some((min, max, unit)),
            Kind::Percent => Some((0.0, 100.0, "%")),
            Kind::Time { max } => Some((0.0, max, "s")),
            Kind::Place if around.frames > 0 => Some((0.0, round(around.frames as f64 / RATE), "s")),
            Kind::Place => Some((0.0, f64::INFINITY, "s")),
            _ => None,
        }
    }

    /// The limits as keys of an answer.
    fn limits(&self, around: &Around) -> Map<String, Value> {
        let mut limits = Map::new();
        if let Some((min, max, unit)) = self.range(around) {
            limits.insert("min".into(), number(min));
            if max.is_finite() {
                limits.insert("max".into(), number(max));
            }
            limits.insert("unit".into(), unit.into());
        }
        let allowed = self.allowed(around);
        if !allowed.is_empty() {
            limits.insert("allowed".into(), allowed.into());
        }
        limits
    }

    /// The limits in words, for a person.
    pub fn values(&self, around: &Around) -> String {
        match (&self.kind, self.range(around)) {
            (_, Some((min, max, unit))) if max.is_finite() => {
                let space = if unit == "%" { "" } else { " " };
                format!("{} to {}{space}{unit}", number(min), number(max))
            }
            (_, Some(_)) => "seconds, from 0 to the end of the file".into(),
            (Kind::Name, _) => "text".into(),
            (Kind::Hotkey, _) => "Ctrl+Shift+K, Mouse4, none".into(),
            (Kind::Group, _) if around.groups.is_empty() => "the name of a group, none".into(),
            (Kind::Device { .. }, _) if around.devices.is_none() => "default, a name, off".into(),
            (Kind::Elsewhere(command), _) => format!("see {command}"),
            _ => self.allowed(around).join(", "),
        }
    }

    /// All about it. `default`: the same store as it is before anybody changed it.
    pub fn describe(
        &self,
        stored: &Map<String, Value>,
        default: &Map<String, Value>,
        around: &Around,
    ) -> Value {
        let mut all = Map::new();
        all.insert("name".into(), self.name.into());
        all.insert("value".into(), self.read(stored, around));
        all.insert("default".into(), self.read(default, around));
        all.extend(self.limits(around));
        all.insert("about".into(), self.about.into());
        Value::Object(all)
    }

    /// How it is stored, from what was typed.
    fn parse(&self, text: &str, around: &Around) -> Result<Value, Failure> {
        let text = text.trim();
        let wrong = |why: String| {
            let mut failure = Failure::new("bad_value", why).with("field", self.name).with("value", text);
            failure.more.extend(self.limits(around));
            failure
        };
        let not_listed = || {
            let allowed = self.allowed(around);
            let near = closest(text, allowed.iter().map(String::as_str));
            let near = near.map(|near| format!(", did you mean \"{near}\"?")).unwrap_or_default();
            wrong(format!("{} is one of {}, not \"{text}\"{near}", self.name, allowed.join(", ")))
        };
        let same = |a: &str| a.to_lowercase() == text.to_lowercase();
        let none = text.is_empty() || same("none");
        if let Some((min, max, unit)) = self.range(around) {
            let given = amount(text, unit).ok_or_else(|| {
                let example = if unit == "s" { "0.35 or 350ms" } else { "a number" };
                wrong(format!("{} is {example}, not \"{text}\"", self.name))
            })?;
            // What `hitpad sound` shows is rounded: its own number for the end has to be good.
            if !(min - 0.001..=max + 0.001).contains(&given) {
                let mut why = format!("{} is {}, not {text}", self.name, self.values(around));
                if unit == "s" && given >= 10.0 && !text.ends_with('s') {
                    why += &format!("; milliseconds are written {text}ms");
                }
                return Err(wrong(why));
            }
            let given = given.clamp(min, max);
            return Ok(match self.kind {
                Kind::Percent => json!(given / 100.0),
                Kind::Time { .. } => json!((given * 1000.0).round() as u64),
                Kind::Place => {
                    let frame = (given * RATE).round() as u64;
                    // The last millisecond is the end.
                    let end = around.frames;
                    json!(if frame + 48 >= end && end > 0 && max - given < 0.001 { end } else { frame })
                }
                _ => json!(given),
            });
        }
        Ok(match &self.kind {
            Kind::Switch | Kind::Betas => match text.to_ascii_lowercase().as_str() {
                "on" | "true" | "yes" | "1" => true.into(),
                "off" | "false" | "no" | "0" => false.into(),
                _ => return Err(not_listed()),
            },
            Kind::Choice(list) => (*list.iter().find(|word| same(word)).ok_or_else(not_listed)?).into(),
            Kind::Name if text.is_empty() => return Err(wrong("a name cannot be empty".into())),
            Kind::Name => {
                text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().into()
            }
            Kind::Hotkey | Kind::Group if none => Value::Null,
            Kind::Hotkey => {
                let combo = Combo::from_words(text).and_then(|combo| combo.check().map(|()| combo));
                combo
                    .map_err(|e| wrong(format!("{} cannot be \"{text}\": {e}", self.name)))?
                    .to_string()
                    .into()
            }
            Kind::Group => match around.groups.iter().find(|g| same(&g.name)) {
                Some(group) => group.id.into(),
                None => {
                    let near = closest(text, around.groups.iter().map(|g| g.name.as_str()));
                    return Err(match near {
                        Some(near) => {
                            wrong(format!("there is no group \"{text}\", did you mean \"{near}\"?"))
                        }
                        None => wrong(format!("there is no group \"{text}\"")),
                    }
                    .hint(format!("hitpad group add {}", quoted(text))));
                }
            },
            Kind::Device { .. } if same("default") => "default".into(),
            Kind::Device { .. } if same("off") => "off".into(),
            Kind::Device { input } => {
                let device = device(devices(around, *input), text).ok_or_else(not_listed)?;
                json!({ "id": { "id": device.id, "name": device.name } })
            }
            Kind::Language if text.is_empty() || same("system") => "".into(),
            Kind::Language => {
                let known = languages::LANGUAGES.iter().map(|(code, _)| *code);
                known.into_iter().find(|code| same(code)).ok_or_else(not_listed)?.into()
            }
            Kind::Elsewhere(command) => {
                let why = format!("{} is changed with {command}", self.name);
                return Err(wrong(why).hint(format!("{command} {}", quoted(text))));
            }
            _ => unreachable!("{} has a range", self.name),
        })
    }
}

/// A word for a hint to copy into a shell.
pub fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_.,:+/".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.into();
    }
    format!("\"{}\"", text.replace(['"', '\\', '$', '`'], ""))
}

fn devices<'a>(around: &Around<'a>, input: bool) -> &'a [DeviceInfo] {
    around.devices.map_or(&[], |d| if input { &d.inputs } else { &d.outputs })
}

/// By the name, the id or a part of a name that fits only one.
fn device<'a>(list: &'a [DeviceInfo], text: &str) -> Option<&'a DeviceInfo> {
    let text = text.to_lowercase();
    let exact = list.iter().find(|d| d.name.to_lowercase() == text || d.id.to_lowercase() == text);
    exact.or_else(|| {
        let mut fits = list.iter().filter(|d| d.name.to_lowercase().contains(&text));
        fits.next().filter(|_| fits.next().is_none())
    })
}

/// A number, maybe with its unit. For seconds `ms` does too.
fn amount(text: &str, unit: &str) -> Option<f64> {
    let text = text.replace('−', "-").to_lowercase();
    let (text, by) = match text.strip_suffix("ms") {
        Some(rest) if unit == "s" => (rest, 0.001),
        _ => (text.strip_suffix(&unit.to_lowercase()).unwrap_or(&text), 1.0),
    };
    text.trim().parse::<f64>().ok().filter(|x| x.is_finite()).map(|x| x * by)
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Three digits after the point, and none when there is nothing there.
pub fn number(x: f64) -> Value {
    let x = round(x);
    if x.fract() == 0.0 && x.abs() < 1e15 { (x as i64).into() } else { x.into() }
}

/// Puts `pairs` into `stored`, all of them or none.
fn change(
    table: &'static [Field],
    stored: &mut Map<String, Value>,
    pairs: &[Pair],
    around: &Around,
) -> Result<Vec<Change>, Failure> {
    let given = pairs.iter().map(|(name, text)| {
        let field = find(table, name)?;
        Ok((field, field.parse(text, around)?))
    });
    let given: Vec<_> = given.collect::<Result<_, Failure>>()?;
    let mut changes: Vec<Change> = Vec::new();
    for (field, value) in given {
        let old = field.read(stored, around);
        stored.insert(field.key.into(), value);
        let new = field.read(stored, around);
        // The last word about the same field counts.
        match changes.iter_mut().find(|change| change.name == field.name) {
            Some(change) => change.new = new,
            None => changes.push(Change { name: field.name, old, new }),
        }
    }
    changes.retain(|change| change.old != change.new);
    Ok(changes)
}

fn store(value: impl Into<serde_json::Result<Value>>) -> Map<String, Value> {
    match value.into() {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn refused(error: serde_json::Error) -> Failure {
    Failure::new("failed", format!("hitpad cannot store it: {error}"))
}

// ---- A sound ----

/// Changes a sound. `around.frames` is taken from it.
pub fn set_sound(sound: &mut Sound, pairs: &[Pair], groups: &[Group]) -> Result<Vec<Change>, Failure> {
    let around = Around { frames: sound.frames, groups, devices: None };
    let mut stored = store(serde_json::to_value(&*sound));
    let changes = change(SOUND, &mut stored, pairs, &around)?;
    let new: Sound = serde_json::from_value(Value::Object(stored)).map_err(refused)?;
    if new.start + SHORTEST > new.end && changes.iter().any(|c| c.name == "start" || c.name == "end") {
        let field = if changes.iter().any(|c| c.name == "start") { "start" } else { "end" };
        let (start, end) = (seconds(new.start), seconds(new.end));
        let why = format!("start has to be before end, and here start is {start} and end is {end}");
        return Err(Failure::new("bad_value", why).with("field", field));
    }
    *sound = Sound { missing: sound.missing, ..new };
    Ok(changes)
}

/// Whether the fields and the values make sense, before the sound is there.
pub fn check_sound(pairs: &[Pair], groups: &[Group]) -> Result<(), Failure> {
    change(SOUND, &mut Map::new(), pairs, &Around { groups, ..Around::default() }).map(drop)
}

fn seconds(frames: u64) -> Value {
    number(frames as f64 / RATE)
}

/// Every value of a sound. `target`: the loudness of the settings, `None` when it is off.
pub fn sound(sound: &Sound, groups: &[Group], target: Option<f32>) -> Map<String, Value> {
    let around = Around { frames: sound.frames, groups, devices: None };
    let stored = store(serde_json::to_value(sound));
    let mut all = Map::new();
    for (key, name, _) in KNOWN {
        let value = stored.get(*key).cloned().unwrap_or_default();
        all.insert((*name).into(), if *key == "frames" { seconds(sound.frames) } else { value });
    }
    let silent = sound.lufs <= hitpad_dsp::FLOOR_DB;
    let level = |db: f32| if silent { Value::Null } else { number(f64::from((db * 10.0).round()) / 10.0) };
    all.insert("lufs".into(), level(sound.lufs));
    all.insert("peak".into(), level(sound.peak_db));
    all.insert("plays_at_lufs".into(), level(sound.lufs + sound.playback_gain_db(target)));
    all.insert("length".into(), seconds(sound.end.saturating_sub(sound.start)));
    all.extend(SOUND.iter().map(|field| (field.name.to_owned(), field.read(&stored, &around))));
    if sound.missing {
        all.insert("missing".into(), true.into());
    }
    all
}

/// The same with the meaning and the limits of each field. `new`: what a sound added now
/// would get.
pub fn describe_sound(it: &Sound, new: &Sound, groups: &[Group], target: Option<f32>) -> Value {
    let around = Around { frames: it.frames, groups, devices: None };
    let (stored, default) = (store(serde_json::to_value(it)), store(serde_json::to_value(new)));
    let mut all = sound(it, groups, target);
    // Each value is in `fields`, the name stays here as well.
    all.retain(|name, _| name == "name" || !SOUND.iter().any(|field| field.name == name));
    let fields = SOUND.iter().map(|field| field.describe(&stored, &default, &around)).collect();
    all.insert("fields".into(), Value::Array(fields));
    Value::Object(all)
}

// ---- The settings ----

/// The settings of the file and two that live elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub settings: Settings,
    pub start_at_login: bool,
    pub hear_mix: bool,
}

impl Prefs {
    fn store(&self) -> Map<String, Value> {
        let mut stored = store(serde_json::to_value(&self.settings));
        stored.insert("start_at_login".into(), self.start_at_login.into());
        stored.insert("hear_mix".into(), self.hear_mix.into());
        stored
    }

    fn fresh() -> Self {
        Self { settings: Settings::default(), start_at_login: false, hear_mix: false }
    }

    pub fn values(&self) -> Map<String, Value> {
        let (stored, around) = (self.store(), Around::default());
        SETTINGS.iter().map(|field| (field.name.to_owned(), field.read(&stored, &around))).collect()
    }

    pub fn describe(&self, field: &Field, devices: Option<&Devices>) -> Value {
        let around = Around { devices, ..Around::default() };
        field.describe(&self.store(), &Self::fresh().store(), &around)
    }

    pub fn set(
        &mut self,
        name: &str,
        value: &str,
        devices: Option<&Devices>,
    ) -> Result<Vec<Change>, Failure> {
        let around = Around { devices, ..Around::default() };
        let mut stored = self.store();
        let changes = change(SETTINGS, &mut stored, &[(name.into(), value.into())], &around).map_err(
            |failure| match (&failure.hint, failure.code) {
                (None, "bad_value") => failure.hint(format!("hitpad settings {}", quoted(name))),
                _ => failure,
            },
        )?;
        self.take(stored)?;
        Ok(changes)
    }

    pub fn reset(&mut self, field: &'static Field) -> Result<Vec<Change>, Failure> {
        let around = Around::default();
        let (mut stored, mut fresh) = (self.store(), Self::fresh().store());
        let old = field.read(&stored, &around);
        stored.insert(field.key.into(), fresh.remove(field.key).unwrap_or_default());
        let new = field.read(&stored, &around);
        self.take(stored)?;
        Ok(if old == new { Vec::new() } else { vec![Change { name: field.name, old, new }] })
    }

    fn take(&mut self, mut stored: Map<String, Value>) -> Result<(), Failure> {
        let mut switch = |key: &str| stored.remove(key).and_then(|value| value.as_bool()).unwrap_or(false);
        let (start_at_login, hear_mix) = (switch("start_at_login"), switch("hear_mix"));
        let settings = serde_json::from_value(Value::Object(stored)).map_err(refused)?;
        *self = Self { settings, start_at_login, hear_mix };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hitpad_library::model::{Device, PlayMode, Theme, View};

    /// Settings that no command shows, and why.
    const HIDDEN: &[(&str, &str)] = &[
        ("dismissed_mic_banner", "a notice of the window that a person has closed"),
        ("seen_discord_hint", "the same"),
        ("window", "the size of the window, follows the window"),
        ("mini_at", "the place of the mini panel, follows the panel"),
        ("setup_done", "the first setup asks for things only a person can do"),
    ];

    fn devices() -> Devices {
        let info = |id: &str, name: &str| DeviceInfo { id: id.into(), name: name.into(), is_default: false };
        Devices {
            inputs: vec![info("in:1", "Rode NT-USB Mini"), info("in:2", "MacBook Pro")],
            outputs: vec![info("out:1", "HD 560S"), info("out:2", "HD 25")],
        }
    }

    fn groups() -> Vec<Group> {
        vec![Group { id: 4, name: "Memes".into() }, Group { id: 9, name: "Big jokes".into() }]
    }

    fn some() -> Sound {
        Sound { id: 7, name: "Horn".into(), frames: 96_000, end: 96_000, ..Sound::default() }
    }

    fn prefs() -> Prefs {
        Prefs::fresh()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<Pair> {
        list.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
    }

    /// The rule of this file: what the model has, the table has.
    #[test]
    fn nothing_is_forgotten() {
        let sound = store(serde_json::to_value(some()));
        for key in sound.keys() {
            let known = SOUND.iter().map(|f| f.key).chain(KNOWN.iter().map(|(key, ..)| *key));
            assert_eq!(known.filter(|k| k == key).count(), 1, "\"{key}\" of Sound is not in SOUND or KNOWN");
        }
        let stored = prefs().store();
        for key in stored.keys() {
            let known = SETTINGS.iter().map(|f| f.key).chain(HIDDEN.iter().map(|(key, _)| *key));
            assert_eq!(
                known.filter(|k| k == key).count(),
                1,
                "\"{key}\" of Settings is not in SETTINGS or HIDDEN"
            );
        }
        for field in SOUND {
            assert!(sound.contains_key(field.key), "{} is not in Sound", field.name);
        }
        for key in SETTINGS.iter().map(|f| f.key).chain(HIDDEN.iter().map(|(key, _)| *key)) {
            assert!(stored.contains_key(key), "{key} is not in Settings");
        }
    }

    /// A new variant does not compile here until the table has its word.
    #[test]
    fn choices_are_those_of_the_model() {
        let mode = |mode| match mode {
            PlayMode::Restart => 0,
            PlayMode::Overlap => 1,
            PlayMode::Toggle => 2,
            PlayMode::Pause => 3,
            PlayMode::Hold => 4,
        };
        let theme = |theme| match theme {
            Theme::System => 0,
            Theme::Dark => 1,
            Theme::Light => 2,
            Theme::Color => 3,
        };
        let view = |view| match view {
            View::Tiles => 0,
            View::List => 1,
        };
        let words = |name: &str| match find(SETTINGS, name).unwrap().kind {
            Kind::Choice(list) => list,
            _ => panic!("{name}"),
        };
        let read = |word: &str| Value::from(word);
        for (at, word) in words("new_mode").iter().enumerate() {
            assert_eq!(mode(serde_json::from_value(read(word)).unwrap()), at, "{word}");
        }
        for (at, word) in words("theme").iter().enumerate() {
            assert_eq!(theme(serde_json::from_value(read(word)).unwrap()), at, "{word}");
        }
        for (at, word) in words("view").iter().enumerate() {
            assert_eq!(view(serde_json::from_value(read(word)).unwrap()), at, "{word}");
        }
    }

    /// Sets every field to something else and looks that nothing but its key has changed.
    #[test]
    fn a_field_changes_only_itself() {
        let (groups, devices) = (groups(), devices());
        let around = Around { frames: 96_000, groups: &groups, devices: Some(&devices) };
        let other = |field: &Field, now: &Value| -> String {
            match &field.kind {
                Kind::Switch => if now == true { "off" } else { "on" }.into(),
                // Not stored yet, it is on or off by the version.
                Kind::Betas => if field.shown(now, &around) == true { "off" } else { "on" }.into(),
                Kind::Number { min, .. } => min.to_string(),
                Kind::Percent => "35".into(),
                Kind::Time { .. } => "123ms".into(),
                Kind::Place => "1".into(),
                Kind::Choice(list) => (*list.iter().find(|word| now != **word).unwrap()).into(),
                Kind::Name => "Other".into(),
                Kind::Hotkey => "Ctrl+Shift+K".into(),
                Kind::Group => "big jokes".into(),
                Kind::Device { input } => if *input { "rode" } else { "HD 25" }.into(),
                Kind::Language => "ru".into(),
                Kind::Elsewhere(_) => String::new(),
            }
        };
        let check = |table: &'static [Field], before: Map<String, Value>| {
            for field in table.iter().filter(|field| !matches!(field.kind, Kind::Elsewhere(_))) {
                let text = other(field, &before[field.key]);
                let mut after = before.clone();
                let changes = change(table, &mut after, &pairs(&[(field.name, &text)]), &around);
                let changes = changes.unwrap_or_else(|e| panic!("{}: {}", field.name, e.message));
                assert_eq!(changes.len(), 1, "{}", field.name);
                let changed: Vec<_> = after.iter().filter(|(k, v)| before.get(*k) != Some(*v)).collect();
                assert_eq!(changed.len(), 1, "{}: {changed:?}", field.name);
                assert_eq!(changed[0].0, field.key);
                // What it shows can be typed again.
                let shown = field.read(&after, &around);
                let shown = shown.as_str().map_or_else(|| shown.to_string(), str::to_owned);
                let shown = shown.replace("true", "on").replace("false", "off");
                assert_eq!(field.parse(&shown, &around).ok().as_ref(), Some(changed[0].1), "{shown}");
            }
        };
        check(SOUND, store(serde_json::to_value(some())));
        check(SETTINGS, prefs().store());
        // And the model takes every one of them back.
        let mut sound = some();
        let all = [("gain", "-3.3 dB"), ("fade_out", "200ms"), ("start", "0.35"), ("mode", "Toggle")];
        assert_eq!(set_sound(&mut sound, &pairs(&all), &groups).unwrap().len(), 4);
        assert_eq!((sound.gain_db, sound.fade_out_ms, sound.start), (-3.3, 200, 16_800));
        assert_eq!(sound.mode, PlayMode::Toggle);
        let mut prefs = prefs();
        prefs.set("headphones", "560", Some(&devices)).unwrap();
        prefs.set("duck_hold", "0.5", None).unwrap();
        assert_eq!(prefs.settings.monitor, Device::Id { id: "out:1".into(), name: "HD 560S".into() });
        assert_eq!(prefs.settings.duck_hold_ms, 500.0);
        assert_eq!(prefs.reset(find(SETTINGS, "headphones").unwrap()).unwrap()[0].new, "default");
        assert_eq!(prefs.settings.monitor, Device::Default);
    }

    #[test]
    fn wrong_values_say_what_is_right() {
        let set = |name: &str, value: &str| {
            let failure = set_sound(&mut some(), &pairs(&[(name, value)]), &groups()).err().unwrap();
            (failure.code, failure.message.clone(), Value::Object(failure.more))
        };
        let (code, message, more) = set("gain", "40");
        assert_eq!((code, message.as_str()), ("bad_value", "gain is -24 to 12 dB, not 40"));
        assert_eq!((&more["field"], &more["min"], &more["max"]), (&json!("gain"), &json!(-24), &json!(12)));
        assert!(set("fade_out", "200").1.ends_with("milliseconds are written 200ms"));
        assert!(set("end", "2.5").1.contains("end is 0 to 2 s, not 2.5"));
        assert!(set("start", "2").1.contains("start has to be before end"));
        assert!(set("mode", "togle").1.contains("did you mean \"toggle\"?"));
        assert_eq!(set("mode", "x").2["allowed"][0], "restart");
        assert!(set("group", "Meme").1.contains("did you mean \"Memes\"?"));
        assert!(set("hotkey", "K").1.contains("would stop working for typing"));
        assert!(set("gian", "1").1.contains("did you mean \"gain\"?"));
        assert_eq!(set("gian", "1").0, "not_found");
        assert!(set("length", "1").1.contains("measured"));
        assert!(set("name", " ").1.contains("empty"));
        for bad in ["NaN", "inf", "", "1e400", "0x10"] {
            assert_eq!(set("gain", bad).0, "bad_value", "{bad}");
        }
        let mut sound = some();
        let both = pairs(&[("gain", "1"), ("mode", "x")]);
        assert!(set_sound(&mut sound, &both, &[]).is_err());
        assert_eq!(sound, some(), "all or none");
    }

    #[test]
    fn the_end_that_is_shown_can_be_set() {
        // 1.99996 s is shown as 2.
        let mut sound = Sound { frames: 95_998, end: 48_000, ..some() };
        assert_eq!(super::sound(&sound, &[], None)["file_length"], 2);
        set_sound(&mut sound, &pairs(&[("end", "2")]), &[]).unwrap();
        assert_eq!(sound.end, 95_998);
    }

    #[test]
    fn numbers_are_short() {
        let shown = |x: f64| number(x).to_string();
        assert_eq!(
            (shown(f64::from(-3.3f32)), shown(12.0), shown(0.1 + 0.2)),
            ("-3.3".into(), "12".into(), "0.3".into())
        );
    }

    #[test]
    fn hidden_and_elsewhere() {
        let failure = prefs().set("custom_theme", "Night shift", None).err().unwrap();
        assert_eq!(failure.hint.as_deref(), Some("hitpad theme use \"Night shift\""));
        assert_eq!(prefs().set("setup_done", "on", None).err().unwrap().code, "not_found");
    }
}

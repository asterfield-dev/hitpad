// SPDX-License-Identifier: Apache-2.0
//! What a person at a terminal reads: help, and answers as short text.
//!
//! An answer nobody has thought of here is printed as names and values, so a new one is never
//! silent.

use std::io::{IsTerminal, Write};

use hitpad_platform::instance::{COMMANDS, COMMON, Flag, Spec};
use serde_json::Value;

use super::fields::{Around, Field, SETTINGS, SOUND};

/// Longer lines are broken.
const WIDE: usize = 100;

const GROUPS: &[(&str, &[&str])] = &[
    ("Sounds", &["play", "stop", "list", "sound", "add", "open", "set", "remove", "restore", "group"]),
    ("What others hear", &["status", "doctor", "devices", "mic", "duck"]),
    ("hitpad itself", &["settings", "theme", "show", "mini", "shot", "update", "quit"]),
    ("For programs", &["watch", "skill", "help", "version"]),
];

/// The table whose fields a command takes.
pub fn table_of(spec: &Spec) -> Option<&'static [Field]> {
    match spec.name {
        "set" | "add" => Some(SOUND),
        "settings" => Some(SETTINGS),
        _ => None,
    }
}

pub fn help() -> String {
    let mut out =
        String::from("hitpad plays sounds to others through your microphone.\n\n  hitpad  open the window\n");
    for (title, names) in GROUPS {
        out += &format!("\n{title}\n");
        let specs = names.iter().filter_map(|name| COMMANDS.iter().find(|spec| spec.name == *name));
        out += &indented(&specs.map(|spec| vec![spec.name.into(), spec.about.into()]).collect::<Vec<_>>());
    }
    out + "\nhitpad help COMMAND tells more. SOUND is an id, a name or a part of one.\n\
           Every command takes --json and --text."
}

pub fn help_of(spec: &Spec) -> String {
    let usage = [spec.name, spec.args].join(" ");
    let mut out = format!("hitpad {}\n\n{}.\n", usage.trim_end(), capital(spec.about));
    let flags: Vec<&Flag> = spec.flags.iter().chain(COMMON).collect();
    let row =
        |flag: &&Flag| vec![format!("{} {}", flag.name, flag.value).trim_end().into(), flag.about.into()];
    out += &format!("\n{}", indented(&flags.iter().map(row).collect::<Vec<_>>()));
    if let Some(table) = table_of(spec) {
        out += "\nFields\n";
        let row = |f: &Field| vec![f.name.into(), f.values(&Around::default()), f.about.into()];
        out += &indented(&table.iter().map(row).collect::<Vec<_>>());
    }
    out + &format!("\nExample\n  {}", spec.example)
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

/// Columns, each as wide as its widest cell. Words of the last one go on below its beginning.
fn columns(rows: &[Vec<String>]) -> String {
    let width = |at: usize| rows.iter().filter_map(|row| row.get(at)).map(|c| c.chars().count()).max();
    let mut out = String::new();
    for row in rows {
        let Some((last, cells)) = row.split_last() else { continue };
        let mut line = String::new();
        for (at, cell) in cells.iter().enumerate() {
            line += &format!("{cell:wide$}", wide = width(at).unwrap_or(0) + 2);
        }
        let begin = line.chars().count();
        let room = WIDE.saturating_sub(begin).max(30);
        let mut used = 0;
        for word in last.split(' ') {
            let long = word.chars().count();
            if used > 0 && used + long > room {
                out += line.trim_end();
                out += "\n";
                line = " ".repeat(begin);
                used = 0;
            }
            line += word;
            line += " ";
            used += long + 1;
        }
        out += line.trim_end();
        out += "\n";
    }
    out
}

fn indented(rows: &[Vec<String>]) -> String {
    columns(rows).lines().map(|line| format!("  {line}\n")).collect()
}

/// Names come from files of others: what a terminal would obey is taken out.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n').collect()
}

/// Shows how far a long import is. `false` never comes: the work goes on without a reader.
pub fn progress(event: &str) -> bool {
    let mut stderr = std::io::stderr().lock();
    if let Ok(event) = serde_json::from_str::<Value>(event)
        && stderr.is_terminal()
    {
        let (index, total) = (number(&event["index"]), number(&event["total"]));
        let file = clean(event["file"].as_str().unwrap_or_default());
        let of = if total > 1.0 { format!("{index}/{total} ") } else { String::new() };
        let percent = number(&event["percent"]);
        let line = format!("{of}{} {percent}%", file.chars().take(50).collect::<String>());
        // Each one is written over the last.
        let _ = write!(stderr, "\r\x1b[K{line}");
        let _ = stderr.flush();
    }
    true
}

/// Takes the line away again, before the answer.
pub fn progress_ends() {
    let mut stderr = std::io::stderr().lock();
    if stderr.is_terminal() {
        let _ = write!(stderr, "\r\x1b[K");
        let _ = stderr.flush();
    }
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// A value as a person says it.
fn plain(value: &Value) -> String {
    match value {
        Value::Null => "none".into(),
        Value::Bool(on) => if *on { "on" } else { "off" }.into(),
        Value::String(text) => text.clone(),
        Value::Array(list) => list.iter().map(plain).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

/// 1.8 s, 2:05.
fn length(value: &Value) -> String {
    let seconds = number(value);
    if seconds < 60.0 {
        return format!("{} s", (seconds * 10.0).round() / 10.0);
    }
    let whole = seconds.round() as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn names(sounds: &Value) -> String {
    list(sounds).iter().map(|s| text(&s["name"])).collect::<Vec<_>>().join(", ")
}

/// The value of a described field with its unit.
fn valued(field: &Value) -> String {
    match field["unit"].as_str() {
        Some("%") => format!("{}%", plain(&field["value"])),
        Some(unit) => format!("{} {unit}", plain(&field["value"])),
        None => plain(&field["value"]),
    }
}

/// What may be typed there.
fn limits(field: &Value) -> String {
    match (field["min"].as_f64(), field["max"].as_f64()) {
        (Some(min), Some(max)) => format!("{min} to {max}"),
        _ => list(&field["allowed"]).iter().map(plain).collect::<Vec<_>>().join(", "),
    }
}

/// A failure, with what helps to fix it.
pub fn failure(error: &Value) -> String {
    let mut out = format!("hitpad: {}", plain(&error["message"]));
    for key in ["matches", "failed", "checks"] {
        let rows: Vec<Vec<String>> = match key {
            "matches" => {
                list(&error[key]).iter().map(|s| vec![s["id"].to_string(), text(&s["name"])]).collect()
            }
            // The first one is the message itself.
            "failed" => list(&error[key]).iter().skip(1).map(|f| vec![text(&f["message"])]).collect(),
            _ => checks(&error[key]),
        };
        if !rows.is_empty() {
            out += &format!("\n{}", indented(&rows).trim_end());
        }
    }
    if !list(&error["added"]).is_empty() {
        out += &format!("\nAdded: {}", names(&error["added"]));
    }
    if let Some(hint) = error["hint"].as_str() {
        out += &format!("\nTry: {hint}");
    }
    out
}

fn checks(checks: &Value) -> Vec<Vec<String>> {
    let row = |c: &Value| {
        let fix = c["fix"].as_str().map(|fix| format!(" ({fix})")).unwrap_or_default();
        let ok = if c["ok"] == true { "ok" } else { "no" };
        vec![ok.into(), text(&c["name"]).replace('_', " "), text(&c["message"]) + &fix]
    };
    list(checks).iter().map(row).collect()
}

fn sounds(sounds: &Value) -> String {
    let row = |s: &Value| {
        let mut notes = Vec::new();
        if s["missing"] == true {
            notes.push("no file".to_owned());
        }
        if s["favorite"] == true {
            notes.push("favorite".into());
        }
        notes.extend([&s["group"], &s["hotkey"]].into_iter().filter_map(Value::as_str).map(str::to_owned));
        vec![s["id"].to_string(), text(&s["name"]), length(&s["length"]), notes.join(", ")]
    };
    columns(&list(sounds).iter().map(row).collect::<Vec<_>>())
}

/// Only the id and the name of each.
fn numbered(sounds: &Value) -> String {
    let row = |s: &Value| vec![s["id"].to_string(), text(&s["name"])];
    columns(&list(sounds).iter().map(row).collect::<Vec<_>>())
}

/// 1 sound, 2 sounds.
fn counted(count: &Value) -> String {
    format!("{count} sound{}", if *count == 1 { "" } else { "s" })
}

fn changed(changed: &Value) -> Vec<Vec<String>> {
    let row = |(name, c): (&String, &Value)| {
        vec![name.clone(), format!("{} -> {}", plain(&c["old"]), plain(&c["new"]))]
    };
    changed.as_object().map(|all| all.iter().map(row).collect()).unwrap_or_default()
}

fn link(link: &Value) -> String {
    let why = link["why"].as_str().map(|why| format!(": {why}")).unwrap_or_default();
    let device = plain(&link["device"]);
    match link["link"].as_str() {
        Some("off") | None => device,
        Some("ok") => format!("{device}, works"),
        Some(word) => format!("{device}, {word}{why}"),
    }
}

fn virtual_mic(mic: &Value) -> String {
    let why = mic["why"].as_str().map(|why| format!(": {why}")).unwrap_or_default();
    match mic["state"].as_str() {
        Some("ready") => plain(&mic["device"]) + &why,
        Some(word) => word.replace('_', " ") + &why,
        None => String::new(),
    }
}

fn status(data: &Value) -> String {
    let playing = list(&data["playing"]).iter().map(|p| {
        let me = if p["me"] == true { ", only for you" } else { "" };
        let paused = if p["paused"] == true { ", paused" } else { "" };
        format!("{} at {} of {}{me}{paused}", p["id"], length(&p["position"]), length(&p["length"]))
    });
    let playing: Vec<String> = playing.collect();
    let or_nobody = |text: String, nobody: &str| if text.is_empty() { nobody.into() } else { text };
    let mic = if data["mic"]["on"] == true { "" } else { "off for others, " };
    let update = data["update"].as_str().map(|version| format!(", {version} is out")).unwrap_or_default();
    columns(&[
        vec![
            "hitpad".into(),
            format!("{}, {} MB{update}", plain(&data["version"]), plain(&data["memory_mb"])),
        ],
        vec!["microphone".into(), mic.to_owned() + &link(&data["mic"])],
        vec!["headphones".into(), link(&data["headphones"])],
        vec!["virtual mic".into(), virtual_mic(&data["virtual_mic"])],
        vec!["listens".into(), or_nobody(plain(&data["listeners"]), "nobody")],
        vec!["plays".into(), or_nobody(playing.join("; "), "nothing")],
        vec!["ducking".into(), plain(&data["duck"])],
        vec!["sounds".into(), format!("{} in {}", data["sounds"], plain(&data["folder"]))],
    ])
}

fn devices(data: &Value) -> String {
    let mut out = String::new();
    for (key, title) in [("mic", "Microphone"), ("headphones", "Headphones")] {
        out += &format!("{title}: {}\n", link(&data[key]));
        let row = |d: &Value| {
            format!("  {}{}\n", text(&d["name"]), if d["default"] == true { " (default)" } else { "" })
        };
        out.extend(list(&data[key]["devices"]).iter().map(row));
    }
    out + &format!("Virtual microphone: {}", virtual_mic(&data["virtual_mic"]))
}

/// A sound as `hitpad sound` shows it.
fn sound(data: &Value) -> String {
    let lufs = match data["lufs"].as_f64() {
        Some(lufs) => format!("{lufs} LUFS, plays at {}", plain(&data["plays_at_lufs"])),
        None => "silence".into(),
    };
    let missing = if data["missing"] == true { ", its file is missing" } else { "" };
    let mut out =
        format!("{} {}, {}, {lufs}{missing}\n\n", data["id"], text(&data["name"]), length(&data["length"]));
    out += &settings(&data["fields"]);
    out
}

fn settings(fields: &Value) -> String {
    let row = |f: &Value| vec![text(&f["name"]), valued(f), text(&f["about"])];
    columns(&list(fields).iter().map(row).collect::<Vec<_>>())
}

/// One setting, or what became of it.
fn setting(data: &Value) -> String {
    let name = text(&data["name"]);
    if let Some(changed) = data["changed"].as_bool() {
        return match changed {
            true => format!("{name}: {} -> {}", plain(&data["old"]), plain(&data["new"])),
            false => format!("{name} is so already"),
        };
    }
    let mut rows = vec![
        vec![name, valued(data)],
        vec!["default".into(), plain(&data["default"])],
        vec!["allowed".into(), limits(data)],
        vec!["about".into(), text(&data["about"])],
    ];
    rows.retain(|row| !row[1].is_empty());
    columns(&rows)
}

fn groups(data: &Value) -> String {
    let name = text(&data["name"]);
    if let Some(groups) = data["groups"].as_array() {
        let row = |g: &Value| vec![text(&g["name"]), counted(&g["sounds"])];
        let rows: Vec<_> = groups.iter().map(row).collect();
        return if rows.is_empty() { "No groups yet".into() } else { columns(&rows) };
    }
    if let Some(created) = data["created"].as_bool() {
        return format!("{} {name}", if created { "Added the group" } else { "There is a group" });
    }
    match data["old"].as_str() {
        Some(old) => format!("{old} is now {name}"),
        None => format!(
            "Removed the group {name}. Left without a group: {}",
            counted(&list(&data["sounds"]).len().into())
        ),
    }
}

fn theme(data: &Value) -> String {
    if let Some(themes) = data["themes"].as_array() {
        let row = |t: &Value| {
            let mark = if t["current"] == true { "*" } else { " " };
            let mistakes = plain(&t["mistakes"]);
            let about = match (&t["title"], t["ours"] == true) {
                _ if !t["mistakes"].is_null() => {
                    format!("mistakes: {}", mistakes.lines().next().unwrap_or_default())
                }
                (Value::String(title), _) => title.clone(),
                (_, true) => "own theme of hitpad".into(),
                _ => String::new(),
            };
            vec![format!("{mark} {}", text(&t["name"])), about]
        };
        return columns(&themes.iter().map(row).collect::<Vec<_>>());
    }
    if let Some(icons) = data["icons"].as_array() {
        return columns(&icons.iter().map(|i| vec![text(&i["name"]), text(&i["path"])]).collect::<Vec<_>>());
    }
    if let Some(parts) = data["parts"].as_array() {
        return parts.iter().map(|part| plain(part) + "\n").collect();
    }
    if let Some(path) = data["path"].as_str() {
        return path.into();
    }
    let name = text(&data["name"]);
    if let Some(warnings) = data["warnings"].as_array() {
        // They are printed as notes below.
        return if warnings.is_empty() { format!("{name} is fine") } else { format!("{name} works") };
    }
    format!("The theme is {name}")
}

fn played(data: &Value) -> String {
    let name = text(&data["name"]);
    match data["action"].as_str() {
        Some("started") if data["me"] == true => format!("{name}, {}, only for you", length(&data["length"])),
        Some("started") => format!("{name}, {}", length(&data["length"])),
        Some(action) => format!("{} {name}", capital(action)),
        None => name,
    }
}

fn update(data: &Value) -> String {
    let (version, newest, page) = (plain(&data["version"]), plain(&data["newest"]), plain(&data["page"]));
    match data["update"].as_str() {
        Some("none") => format!("hitpad {version} is the newest"),
        Some("available") => format!("hitpad {newest} is out, this is {version}\nInstall it: hitpad update"),
        Some("installing") => format!("hitpad {newest} is here. hitpad closes and starts again"),
        _ => format!("hitpad {newest} is out. This copy cannot replace itself, take it from\n{page}"),
    }
}

fn skill(data: &Value) -> String {
    let row = |place: &Value| {
        let what = match (place["action"].as_str(), place["installed"].as_bool()) {
            (Some(action), _) => action.replace('_', " "),
            (None, Some(true)) => format!("installed {}", place["version"].as_str().unwrap_or_default()),
            _ => "not installed".into(),
        };
        let why = place["why"].as_str().map(|why| format!(": {why}")).unwrap_or_default();
        vec![text(&place["path"]), what.trim_end().to_owned() + &why]
    };
    columns(&list(&data["places"]).iter().map(row).collect::<Vec<_>>())
}

/// The answer to a command and the warnings that belong to standard error.
pub fn answer(name: &str, data: &Value) -> (String, Vec<String>) {
    let or = |text: String, empty: &str| if text.is_empty() { empty.to_owned() } else { text };
    let text = match name {
        "status" => status(data),
        "doctor" => columns(&checks(&data["checks"])),
        "devices" => devices(data),
        "list" => match (sounds(&data["sounds"]), number(&data["total"])) {
            (found, _) if !found.is_empty() => found,
            (_, total) if total > 0.0 => format!("None of the {total} sounds"),
            _ => "No sounds yet: hitpad add FILE".into(),
        },
        "sound" => sound(data),
        "play" => played(data),
        "stop" => match names(&data["stopped"]) {
            names if names.is_empty() => "Nothing was playing".into(),
            names => format!("Stopped {names}"),
        },
        "add" => numbered(&data["added"]),
        "set" => {
            let rows = changed(&data["changed"]);
            let head = text(&data["name"]);
            if rows.is_empty() {
                format!("{head} is so already")
            } else {
                format!("{head}\n{}", indented(&rows))
            }
        }
        "remove" => format!("Removed {}\nBack with: {}", names(&data["removed"]), plain(&data["undo"])),
        "restore" if data["trash"].is_null() => format!("Back: {}", names(&data["restored"])),
        "restore" => or(numbered(&data["trash"]), "The trash is empty"),
        "group" => groups(data),
        "settings" if data["settings"].is_array() => settings(&data["settings"]),
        "settings" => setting(data),
        "theme" => theme(data),
        "skill" => skill(data),
        "shot" => format!("{}, {} x {}", plain(&data["file"]), data["width"], data["height"]),
        "mic" => format!("The microphone is {}", plain(&data["mic"])),
        "duck" => format!("The ducking is {}", plain(&data["duck"])),
        "mini" => format!("The mini panel is {}", if data["mini"] == true { "open" } else { "closed" }),
        "update" => update(data),
        "show" | "open" | "quit" | "watch" => String::new(),
        _ => other(data),
    };
    let warnings = list(&data["warnings"]).iter().map(plain).collect();
    (text.trim_end().to_owned(), warnings)
}

fn other(data: &Value) -> String {
    match data.as_object() {
        Some(all) => {
            columns(&all.iter().map(|(name, value)| vec![name.clone(), plain(value)]).collect::<Vec<_>>())
        }
        None if data.is_null() => String::new(),
        None => plain(data),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn help_names_every_command_once() {
        let mut listed: Vec<&str> = GROUPS.iter().flat_map(|(_, names)| names.iter().copied()).collect();
        let mut known: Vec<&str> = COMMANDS.iter().map(|spec| spec.name).collect();
        listed.sort_unstable();
        known.sort_unstable();
        assert_eq!(listed, known);
    }

    #[test]
    fn help_fits_a_terminal() {
        for line in help().lines() {
            assert!(line.chars().count() <= 80, "{line}");
        }
        let help = help_of(COMMANDS.iter().find(|spec| spec.name == "set").unwrap());
        assert!(help.contains("fade_out") && help.contains("0 to 10 s"), "{help}");
    }

    #[test]
    fn answers_are_short_text() {
        let sound = json!({ "id": 7, "name": "Airhorn", "length": 1.84, "group": "Memes", "hotkey": null });
        let (text, _) = answer("list", &json!({ "sounds": [sound], "total": 1 }));
        assert_eq!(text, "7  Airhorn  1.8 s  Memes");
        let (text, warnings) = answer(
            "set",
            &json!({ "name": "Airhorn", "changed": { "gain": { "old": 0, "new": -3 } }, "warnings": ["low"] }),
        );
        assert_eq!((text.as_str(), warnings), ("Airhorn\n  gain  0 -> -3", vec!["low".to_owned()]));
        let (text, _) =
            answer("settings", &json!({ "name": "duck", "changed": true, "old": true, "new": false }));
        assert_eq!(text, "duck: on -> off");
        assert_eq!(length(&json!(125.4)), "2:05");
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let error = json!({
            "code": "ambiguous", "message": "\"horn\" fits 2 sounds, use the id of one",
            "matches": [{ "id": 1, "name": "Airhorn" }, { "id": 12, "name": "Big horn" }],
            "hint": "hitpad list horn",
        });
        let text = failure(&error);
        assert!(text.ends_with("  1   Airhorn\n  12  Big horn\nTry: hitpad list horn"), "{text}");
    }

    #[test]
    fn a_name_cannot_drive_the_terminal() {
        assert_eq!(clean("a\x1b[2Jb\nc\r"), "a[2Jb\nc");
    }
}

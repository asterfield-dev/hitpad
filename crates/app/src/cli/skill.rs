// SPDX-License-Identifier: Apache-2.0
//! `hitpad skill`: puts the skill for agents where they look for it. The file is a part of the
//! program, so the skill and the commands are always of the same version.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hitpad_platform::instance::{Answer, Failure, Skill};
use hitpad_platform::update::Version;
use serde_json::{Value, json};

const TEXT: &str = include_str!("../../../../skill/hitpad/SKILL.md");
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The line that says the file is ours, and of which version.
const STAMP: &str = "hitpad-version:";

pub fn text() -> String {
    TEXT.replace("{{version}}", VERSION)
}

pub fn run(skill: &Skill) -> Answer {
    match skill {
        Skill::Show => Ok(json!({ "skill": text() })),
        Skill::Path => {
            let places = places(None)?.into_iter().map(|path| {
                let installed = fs::read_to_string(&path).ok();
                let version = installed.as_deref().and_then(stamp);
                json!({ "path": path.display().to_string(), "installed": installed.is_some(), "version": version })
            });
            Ok(json!({ "places": places.collect::<Value>() }))
        }
        Skill::Install { dir, force } => {
            let done: Vec<_> = places(dir.as_deref())?.into_iter().map(|p| install(p, *force)).collect();
            let failed = done.iter().find(|place| place["action"] == "failed").map(|place| {
                let why = format!("cannot write {}: {}", text_of(&place["path"]), text_of(&place["why"]));
                Failure::new("not_saved", why)
            });
            match failed {
                Some(failure) => Err(failure.with("places", done)),
                None => Ok(json!({ "places": done })),
            }
        }
    }
}

/// Whether the agents have the skill of this version.
pub fn is_installed() -> bool {
    let text = text();
    places(None)
        .is_ok_and(|places| places.iter().all(|path| fs::read_to_string(path).is_ok_and(|old| old == text)))
}

/// The button in the settings. The error is for a person to read.
pub fn install_for_all() -> Result<(), String> {
    let answer = run(&Skill::Install { dir: None, force: false }).map_err(|failure| failure.message)?;
    let places = answer["places"].as_array().into_iter().flatten();
    match places.into_iter().find(|place| place["action"] == "skipped") {
        Some(place) => Err(format!("{}: {}", text_of(&place["path"]), text_of(&place["why"]))),
        None => Ok(()),
    }
}

/// After an update: the files that hitpad has put there before are of the old version.
pub fn refresh() {
    for path in places(None).unwrap_or_default() {
        if path.exists() {
            let _ = write(&path, false);
        }
    }
}

fn text_of(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// The folder all agents share, and the one of Claude Code where it is installed.
fn places(dir: Option<&Path>) -> Result<Vec<PathBuf>, Failure> {
    let file = |folder: PathBuf| folder.join("hitpad").join("SKILL.md");
    if let Some(dir) = dir {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        return Ok(vec![file(dir)]);
    }
    let home = std::env::home_dir().filter(|home| home.is_absolute());
    let home = home.ok_or_else(|| {
        Failure::new("failed", "the home folder is not known").hint("hitpad skill install --dir FOLDER")
    })?;
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from);
    let mut places = vec![file(home.join(".agents").join("skills"))];
    if claude.is_dir() {
        places.push(file(claude.join("skills")));
    }
    Ok(places)
}

fn install(path: PathBuf, force: bool) -> Value {
    let (action, why) = match write(&path, force) {
        Ok(action) => (action, None),
        Err(Refusal::Skipped(why)) => ("skipped", Some(why)),
        Err(Refusal::Failed(error)) => ("failed", Some(error.to_string())),
    };
    let mut place = json!({ "path": path.display().to_string(), "action": action });
    if let Some(why) = why {
        place["why"] = why.into();
    }
    place
}

enum Refusal {
    Skipped(String),
    Failed(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

fn write(path: &Path, force: bool) -> Result<&'static str, Refusal> {
    let skip = |why: &str| Err(Refusal::Skipped(why.to_owned()));
    let link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
    let folder = path.parent().unwrap_or(path);
    if !force && (link(path) || link(folder)) {
        return skip("it is a link, somebody else looks after it");
    }
    let old = match fs::read(path) {
        Ok(old) => Some(String::from_utf8_lossy(&old).into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let new = text();
    if old.as_ref() == Some(&new) {
        return Ok("up_to_date");
    }
    if let Some(old) = old.as_deref().filter(|_| !force) {
        match stamp(old) {
            None => return skip("hitpad did not write this file"),
            Some(version) if Version::parse(version) > Some(Version::current()) => {
                return skip("it is of a newer hitpad");
            }
            Some(_) => {}
        }
    }
    fs::create_dir_all(folder)?;
    // An agent may be reading it.
    let fresh = folder.join(format!(".SKILL.md.{}", std::process::id()));
    let result = fs::write(&fresh, new).and_then(|()| fs::rename(&fresh, path));
    if result.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    result?;
    Ok(if old.is_some() { "updated" } else { "installed" })
}

/// The version in the head of a file of ours.
fn stamp(text: &str) -> Option<&str> {
    let head = text.strip_prefix("---")?.split("\n---").next()?;
    let line = head.lines().find_map(|line| line.trim().strip_prefix(STAMP))?;
    Some(line.trim().trim_matches('"'))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hitpad-skill-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn install_to(dir: &Path, force: bool) -> String {
        let answer = run(&Skill::Install { dir: Some(dir.into()), force }).unwrap();
        answer["places"][0]["action"].as_str().unwrap().to_owned()
    }

    #[test]
    fn installs_updates_and_keeps_what_is_not_ours() {
        let dir = Temp::new("install");
        let file = dir.0.join("hitpad/SKILL.md");
        assert_eq!(install_to(&dir.0, false), "installed");
        assert_eq!(stamp(&fs::read_to_string(&file).unwrap()), Some(VERSION));
        assert_eq!(install_to(&dir.0, false), "up_to_date");
        fs::write(&file, "---\nname: hitpad\nmetadata:\n  hitpad-version: \"0.0.1\"\n---\nold").unwrap();
        assert_eq!(install_to(&dir.0, false), "updated");
        for foreign in ["my own notes", "---\nmetadata:\n  hitpad-version: \"99.0.0\"\n---\n"] {
            fs::write(&file, foreign).unwrap();
            assert_eq!(install_to(&dir.0, false), "skipped");
            assert_eq!(fs::read_to_string(&file).unwrap(), foreign);
        }
        assert_eq!(install_to(&dir.0, true), "updated");
        assert_eq!(fs::read_dir(dir.0.join("hitpad")).unwrap().count(), 1, "nothing is left behind");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_left_alone() {
        let dir = Temp::new("link");
        fs::create_dir_all(dir.0.join("hitpad")).unwrap();
        let target = dir.0.join("target.md");
        fs::write(&target, "mine").unwrap();
        std::os::unix::fs::symlink(&target, dir.0.join("hitpad/SKILL.md")).unwrap();
        assert_eq!(install_to(&dir.0, false), "skipped");
        assert_eq!(install_to(&dir.0, true), "updated");
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine", "the link goes, what it led to stays");
    }

    #[test]
    fn a_folder_that_cannot_be_made() {
        let dir = Temp::new("failed");
        fs::write(dir.0.join("file"), "").unwrap();
        let failure = run(&Skill::Install { dir: Some(dir.0.join("file")), force: false }).unwrap_err();
        assert_eq!(failure.code, "not_saved");
        assert_eq!(failure.more["places"][0]["action"], "failed");
    }
}

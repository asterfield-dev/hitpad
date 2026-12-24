// SPDX-License-Identifier: Apache-2.0
//! The skill, docs/commands.md and the tables in the code say the same, or a test here fails.

use std::collections::BTreeSet;

use hitpad_platform::instance::{CODES, COMMANDS, COMMON, Cli, Command, parse_args};

use super::fields::{SETTINGS, SOUND};
use super::skill;

const PAGE: &str = include_str!("../../../../docs/commands.md");

/// What stands between backticks, line by line, and the lines of the blocks of code.
fn code(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut block = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            block = !block;
        } else if block {
            found.push(line.to_owned());
        } else {
            found.extend(line.split('`').skip(1).step_by(2).map(str::to_owned));
        }
    }
    found
}

fn page_and_skill() -> [(&'static str, String); 2] {
    [("docs/commands.md", PAGE.to_owned()), ("SKILL.md", skill::text())]
}

#[test]
fn every_command_is_on_the_page() {
    let code = code(PAGE);
    for spec in COMMANDS {
        let command = format!("hitpad {}", spec.name);
        let named = |text: &String| {
            text.strip_prefix(&command).is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
        };
        assert!(code.iter().any(named), "docs/commands.md does not know {command}");
        for flag in spec.flags {
            let known =
                PAGE.contains(&format!("`{}`", flag.name)) || PAGE.contains(&format!("`{} ", flag.name));
            assert!(known, "docs/commands.md does not know {} of {command}", flag.name);
        }
    }
}

/// `hitpad set SOUND FIELD=VALUE...` is not to be typed, `hitpad theme path` is.
#[test]
fn every_command_in_the_text_exists() {
    for (name, text) in page_and_skill() {
        for code in code(&text) {
            let Some(rest) = code.strip_prefix("hitpad ") else { continue };
            let rest = rest.split(" #").next().unwrap_or_default().trim();
            let word = rest.split(' ').next().unwrap_or_default();
            // A folder, as in `skills/hitpad`, or a flag of the program itself.
            let known = COMMANDS.iter().find(|spec| spec.name == word);
            assert!(known.is_some() || word == "--hidden", "{name}: there is no hitpad {word}");
            for flag in
                rest.split([' ', '[', ']']).filter(|word| word.starts_with("--") && *word != "--hidden")
            {
                let known = known.is_some_and(|spec| spec.flags.iter().chain(COMMON).any(|f| f.name == flag));
                assert!(known, "{name}: hitpad {word} has no {flag}");
            }
        }
    }
}

#[test]
fn every_code_is_told_with_its_exit() {
    for (name, text) in page_and_skill() {
        for (code, exit, _) in CODES {
            let row = text.lines().find(|line| line.starts_with(&format!("| {exit} |")));
            let row = row.unwrap_or_else(|| panic!("{name} has no exit {exit}"));
            assert!(row.contains(&format!("`{code}`")), "{name}: {code} is not at exit {exit}");
        }
    }
}

/// `FIELD=VALUE` in the text is a field there is.
#[test]
fn every_field_in_the_text_exists() {
    let known: BTreeSet<&str> = SOUND.iter().map(|field| field.name).collect();
    for (name, text) in page_and_skill() {
        let words = code(&text);
        let pairs = words.iter().flat_map(|code| code.split(' ')).filter_map(|word| word.split_once('='));
        for (field, _) in pairs.filter(|(field, _)| field.chars().all(|c| c.is_lowercase() || c == '_')) {
            assert!(known.contains(field), "{name}: a sound has no {field}");
        }
        for code in &words {
            let mut words = code.split(' ').skip_while(|word| *word != "settings").skip(1);
            let key = words.find(|word| *word != "reset").unwrap_or_default();
            if !key.is_empty() && key.chars().all(|c| c.is_lowercase() || c == '_') {
                assert!(SETTINGS.iter().any(|field| field.name == key), "{name}: no setting {key}");
            }
        }
    }
}

/// The names the page gives to fields and settings are those of the tables, all of them.
#[test]
fn the_page_lists_the_fields() {
    let row = |title: &str| {
        let row = PAGE.lines().find(|line| line.starts_with(&format!("| {title} |")));
        let row = row.unwrap_or_else(|| panic!("docs/commands.md has no row {title}"));
        code(row).into_iter().collect::<BTreeSet<_>>()
    };
    for (title, table) in [("A sound", SOUND), ("The settings", SETTINGS)] {
        let known: BTreeSet<String> = table.iter().map(|field| field.name.to_owned()).collect();
        assert_eq!(row(title), known, "{title}");
    }
}

/// What `hitpad help` shows to copy can be typed.
#[test]
fn examples_work() {
    for spec in COMMANDS {
        let words = spec.example.split(' ').skip(1);
        let line = parse_args(words).unwrap_or_else(|e| panic!("{}: {}", spec.example, e.message));
        if let Cli::Send(Command::Set { set, .. } | Command::Add { set, .. }) = line.cli {
            super::fields::check_sound(&set, &[])
                .unwrap_or_else(|e| panic!("{}: {}", spec.example, e.message));
        }
    }
}

#[test]
fn the_skill_has_a_good_head() {
    let text = skill::text();
    let head = text.strip_prefix("---\n").and_then(|rest| rest.split("\n---\n").next()).unwrap();
    let line = |key: &str| head.lines().find_map(|line| line.strip_prefix(key)).unwrap().trim();
    assert_eq!(line("name:"), "hitpad");
    let about = line("description:");
    assert!(about.len() <= 1024 && !about.contains(['<', '>', '"']) && !about.contains(": "), "{about}");
    assert!(!text.contains("{{") && !text.contains('—'), "a hole or a long dash");
}

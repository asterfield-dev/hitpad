// SPDX-License-Identifier: Apache-2.0
//! What is new, from CHANGELOG.md. It is a part of the program, so it can be read without a network
//! and always speaks of the version that runs.

use slint::{ModelRc, VecModel};

use crate::ui;

const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

#[derive(Debug, Default, PartialEq)]
struct Release {
    version: String,
    date: String,
    lead: String,
    parts: Vec<Part>,
}

#[derive(Debug, Default, PartialEq)]
struct Part {
    title: String,
    /// The bold beginning and the rest.
    items: Vec<(String, String)>,
}

/// The released versions, the newest first. What is under `Unreleased` nobody has yet.
fn releases(changelog: &str) -> Vec<Release> {
    let mut found: Vec<Release> = Vec::new();
    let mut open = false;
    for line in changelog.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            let (version, date) = head.split_once(" - ").unwrap_or((head, ""));
            let version =
                version.strip_prefix('v').filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
            open = version.is_some();
            if let Some(version) = version {
                found.push(Release { version: version.into(), date: date.into(), ..Release::default() });
            }
            continue;
        }
        let Some(release) = found.last_mut().filter(|_| open) else { continue };
        let words = line.trim();
        if let Some(title) = line.strip_prefix("### ") {
            release.parts.push(Part { title: title.into(), ..Part::default() });
        } else if let Some(item) = line.strip_prefix("- ") {
            let (title, text) = match item.strip_prefix("**").and_then(|rest| rest.split_once("**")) {
                Some((title, text)) => (title.trim_end_matches('.'), text.trim_start()),
                None => (item, ""),
            };
            if release.parts.is_empty() {
                release.parts.push(Part::default());
            }
            let part = release.parts.last_mut().expect("there is one now");
            part.items.push((plain(title), plain(text)));
        } else if !words.is_empty() {
            // A line that goes on.
            let last = release.parts.last_mut().and_then(|part| part.items.last_mut());
            let text =
                last.map_or(&mut release.lead, |(title, text)| if text.is_empty() { title } else { text });
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&plain(words));
        }
    }
    found
}

/// Without the signs of Markdown: `code`, **bold** and the address of a [link](address).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['`', '*', '[']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let link = rest.strip_prefix('[').and_then(|r| r.split_once("](")).and_then(|(name, r)| {
            let (_, after) = r.split_once(')')?;
            Some((name, after))
        });
        if let Some((name, after)) = link {
            out.push_str(name);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("**").or_else(|| rest.strip_prefix('`')) {
            rest = after;
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    out + rest
}

pub fn model() -> ModelRc<ui::NewsRelease> {
    let item = |(title, text): (String, String)| ui::NewsItem { title: title.into(), text: text.into() };
    let part = |part: Part| ui::NewsPart {
        title: part.title.into(),
        items: ModelRc::new(VecModel::from_iter(part.items.into_iter().map(item))),
    };
    let all = releases(CHANGELOG).into_iter().map(|release| ui::NewsRelease {
        version: release.version.into(),
        date: release.date.into(),
        lead: release.lead.into(),
        parts: ModelRc::new(VecModel::from_iter(release.parts.into_iter().map(part))),
    });
    ModelRc::new(VecModel::from_iter(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changelog_becomes_a_page() {
        let text = "# Changelog\n\nWords.\n\n## Unreleased\n\n- Not yet.\n\n## v0.2.0 - 2027-01-02\n\nA lead\nin two lines.\n\n\
            ### Fixed\n\n- **One thing.** It has `code` and a\n  [link](https://example.com) in it.\n- Without bold\n  words.\n\n\
            ## v0.1.0\n\n### Added\n\n- **All** of it, 2 * 2 [sic].\n";
        let item = |title: &str, text: &str| (title.to_owned(), text.to_owned());
        let part = |title: &str, items| Part { title: title.into(), items };
        assert_eq!(
            releases(text),
            [
                Release {
                    version: "0.2.0".into(),
                    date: "2027-01-02".into(),
                    lead: "A lead in two lines.".into(),
                    parts: vec![part(
                        "Fixed",
                        vec![
                            item("One thing", "It has code and a link in it."),
                            item("Without bold words.", "")
                        ]
                    )],
                },
                Release {
                    version: "0.1.0".into(),
                    parts: vec![part("Added", vec![item("All", "of it, 2 * 2 [sic].")])],
                    ..Release::default()
                },
            ]
        );
    }

    /// A person reads our changelog in the window: no sign of Markdown is left in it.
    #[test]
    fn ours_reads_well() {
        for release in releases(CHANGELOG) {
            assert!(!release.date.is_empty() && !release.parts.is_empty(), "{}", release.version);
            for (title, text) in release.parts.iter().flat_map(|part| &part.items) {
                assert!(!title.is_empty() && title.len() < 60, "too long for a title: {title}");
                assert!(!format!("{title}{text}").contains(['`', '*', ']']), "{title}: {text}");
            }
        }
        let version = env!("CARGO_PKG_VERSION");
        let newest = releases(CHANGELOG).first().map(|release| release.version.clone());
        assert_eq!(
            newest.as_deref(),
            Some(version),
            "CHANGELOG.md has to begin with the version of the program"
        );
    }
}

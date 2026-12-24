// SPDX-License-Identifier: Apache-2.0
//! The numbers of docs/versioning.md and their order.

use std::fmt;

/// `0.1.0-alpha.2` before `0.1.0-beta.1` before `0.1.0-rc.1` before `0.1.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    numbers: [u32; 3],
    stage: Stage,
    count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Alpha,
    Beta,
    Candidate,
    Release,
}

const STAGES: [(&str, Stage); 3] = [("alpha", Stage::Alpha), ("beta", Stage::Beta), ("rc", Stage::Candidate)];

impl Version {
    /// With or without the `v` of a tag. `None`: not a version of ours, whatever it is.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let (numbers, rest) = text.split_once('-').map_or((text, None), |(n, rest)| (n, Some(rest)));
        let mut parts = numbers.split('.').map(number);
        let numbers = [parts.next()??, parts.next()??, parts.next()??];
        if parts.next().is_some() {
            return None;
        }
        let (stage, count) = match rest {
            None => (Stage::Release, 0),
            Some(rest) => {
                let (name, count) = rest.split_once('.')?;
                (STAGES.iter().find(|(known, _)| *known == name)?.1, number(count)?)
            }
        };
        Some(Self { numbers, stage, count })
    }

    /// The version of this program.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the version in Cargo.toml follows docs/versioning.md")
    }

    pub fn is_stable(&self) -> bool {
        self.stage == Stage::Release
    }
}

/// One spelling of a number, so a version has one name too.
fn number(text: &str) -> Option<u32> {
    let plain = text.bytes().all(|byte| byte.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    if plain { text.parse().ok() } else { None }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.numbers;
        write!(f, "{major}.{minor}.{patch}")?;
        match STAGES.iter().find(|(_, stage)| *stage == self.stage) {
            Some((name, _)) => write!(f, "-{name}.{}", self.count),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_order_and_back_to_text() {
        let list =
            ["0.1.0-alpha.1", "0.1.0-alpha.12", "0.1.0-beta.1", "0.1.0-rc.1", "0.1.0", "0.1.1", "0.10.0"];
        let versions: Vec<_> = list.iter().map(|text| Version::parse(text).unwrap()).collect();
        assert!(versions.is_sorted() && versions.windows(2).all(|pair| pair[0] != pair[1]));
        for (text, version) in list.iter().zip(&versions) {
            assert_eq!(version.to_string(), *text);
            assert_eq!(Version::parse(&format!("v{text}")), Some(*version));
        }
        assert!(versions[4].is_stable() && !versions[3].is_stable());
    }

    #[test]
    fn nothing_else_is_a_version() {
        for text in [
            "",
            "v",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "01.2.3",
            "1.2.3-",
            "1.2.3-alpha",
            "1.2.3-alpha.",
            "1.2.3-nightly.1",
            "1.2.3-rc.1/../x",
            "+1.2.3",
            "1.2.99999999999",
            "1.2.3 ",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
        Version::current();
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What has to be known the next time hitpad starts. Not a setting: a person has no use for it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::Version;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Memory {
    file: PathBuf,
    /// When GitHub last answered, in seconds of Unix.
    checked: u64,
    /// The newest version it has named.
    pub newest: Option<Version>,
    /// The version of the last start.
    pub ran: Option<Version>,
    /// The version that was being installed, and why that went wrong if anybody could tell.
    pub tried: Option<Version>,
    pub why: Option<String>,
    /// The person has closed the notice about this one.
    pub dismissed: Option<Version>,
}

impl Memory {
    /// A file that is not there or not to be read is an empty memory: at worst GitHub is asked
    /// once more.
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("state.json");
        let text = std::fs::read(&file).unwrap_or_default();
        let stored: Value = serde_json::from_slice(&text).unwrap_or_default();
        let version = |key: &str| stored[key].as_str().and_then(Version::parse);
        Self {
            file,
            checked: stored["checked"].as_u64().unwrap_or(0),
            newest: version("newest"),
            ran: version("ran"),
            tried: version("tried"),
            why: stored["why"].as_str().map(str::to_owned),
            dismissed: version("dismissed"),
        }
    }

    pub fn save(&self) {
        let version = |version: Option<Version>| version.map(|v| v.to_string());
        let stored = json!({
            "checked": self.checked,
            "newest": version(self.newest),
            "ran": version(self.ran),
            "tried": version(self.tried),
            "why": self.why,
            "dismissed": version(self.dismissed),
        });
        let dir = self.file.parent().unwrap_or(Path::new("."));
        let result =
            std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&self.file, stored.to_string()));
        if let Err(error) = result {
            eprintln!("hitpad: cannot write {}: {error}", self.file.display());
        }
    }

    pub fn ever_checked(&self) -> bool {
        self.checked > 0
    }

    pub fn checked_now(&mut self) {
        self.checked = now();
    }

    /// A day has passed, or somebody has set the clock back.
    pub fn is_due(&self) -> bool {
        now().checked_sub(self.checked).is_none_or(|passed| passed >= DAY.as_secs())
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers() {
        let dir = std::env::temp_dir().join(format!("hitpad-update-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut memory = Memory::load(&dir);
        assert!(memory.is_due() && !memory.ever_checked() && memory.newest.is_none());
        memory.checked_now();
        memory.tried = Version::parse("0.2.0-rc.1");
        memory.why = Some("no \"room\"".into());
        memory.save();
        let mut memory = Memory::load(&dir);
        assert!(!memory.is_due() && memory.ever_checked());
        assert_eq!(
            (memory.tried, memory.why.as_deref()),
            (Version::parse("0.2.0-rc.1"), Some("no \"room\""))
        );
        memory.checked += 1000;
        assert!(memory.is_due(), "the clock was set back");
        std::fs::write(dir.join("state.json"), "{\"checked\":").unwrap();
        assert!(Memory::load(&dir).is_due());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

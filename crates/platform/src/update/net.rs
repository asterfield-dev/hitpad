// SPDX-License-Identifier: Apache-2.0
//! The only place of hitpad that goes online. It asks the `curl` of the system, so the program
//! carries no code for the network and no list of authorities of its own, and in the tray none of it
//! takes memory.
//!
//! Nothing about the person or the computer is sent: GitHub sees what it sees of any download.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::{Error, Version};

/// `HITPAD_RELEASES` replaces both, for tests. The files have to be signed there too.
const PAGES: &str = "https://github.com/asterfield-dev/hitpad/releases";
const API: &str = "https://api.github.com/repos/asterfield-dev/hitpad/releases";
/// Many times what they have today.
const MAX_TEXT: u64 = 8 << 20;
const MAX_FILE: u64 = 200 << 20;

struct Site {
    pages: String,
    api: String,
}

impl Site {
    fn new() -> Self {
        match std::env::var("HITPAD_RELEASES") {
            Ok(other) if !other.is_empty() => Self { api: format!("{other}/api"), pages: other },
            _ => Self { api: API.into(), pages: PAGES.into() },
        }
    }
}

/// Where a person reads what is new and takes the files.
pub fn page(version: Version) -> String {
    format!("{PAGES}/tag/v{version}")
}

/// The newest version for a program of version `current`. A pre-release hears of pre-releases too, a
/// stable version only of stable ones. `None`: there is no release.
pub(super) fn newest(current: Version) -> Result<Option<Version>, Error> {
    match look(current) {
        // The site has answered: nothing is published there.
        Err(Error::Unreachable(why)) if is_missing(&why) => Ok(None),
        answer => answer,
    }
}

fn look(current: Version) -> Result<Option<Version>, Error> {
    let site = Site::new();
    if current.is_stable() {
        // The page leads to the last stable release. Unlike the API it does not count who asks.
        let head = text(&["--head"], &format!("{}/latest", site.pages))?;
        return Ok(led_to(&head));
    }
    let list = text(&["--location"], &format!("{}?per_page=10", site.api))?;
    named(&list).ok_or_else(|| Error::Unreachable("GitHub gave an unexpected answer".into()))
}

/// The complaint of curl about a page that does not exist.
fn is_missing(why: &str) -> bool {
    why.contains("returned error: 404")
}

/// The version in the last `Location:` of an answer.
fn led_to(head: &str) -> Option<Version> {
    let to = head.lines().rev().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("location").then(|| value.trim())
    })?;
    Version::parse(to.rsplit_once("/tag/")?.1)
}

/// The newest of a list of releases. `None`: that is no list.
fn named(list: &str) -> Option<Option<Version>> {
    let list: Value = serde_json::from_str(list).ok()?;
    let published = list.as_array()?.iter().filter(|release| release["draft"] != true);
    Some(published.filter_map(|release| Version::parse(release["tag_name"].as_str()?)).max())
}

pub(super) fn signatures(version: Version) -> Result<String, Error> {
    text(&["--location"], &format!("{}/download/v{version}/SIGNATURES", Site::new().pages))
}

/// `gentle`: nobody waits for it, and somebody may be in a call on this line.
pub(super) fn download(version: Version, name: &str, to: &Path, gentle: bool) -> Result<(), Error> {
    let url = format!("{}/download/v{version}/{name}", Site::new().pages);
    let mut curl = curl(&url);
    curl.args(["--location", "--max-filesize", &MAX_FILE.to_string(), "--output"]).arg(to);
    if gentle {
        curl.args(["--limit-rate", "1M"]);
    }
    finish(curl.stdout(Stdio::null())).map(drop)
}

fn text(flags: &[&str], url: &str) -> Result<String, Error> {
    let bytes = finish(curl(url).args(flags).stdout(Stdio::piped()))?;
    String::from_utf8(bytes).map_err(|_| Error::Unreachable("GitHub gave an unexpected answer".into()))
}

fn curl(url: &str) -> Command {
    let mut curl = Command::new(program());
    // Not --retry: with it curl 8.14, which macOS has, calls a missing file a success.
    curl.args(["--fail", "--silent", "--show-error", "--max-redirs", "5", "--connect-timeout", "20"]);
    curl.args(["--speed-limit", "500", "--speed-time", "30"]);
    let allowed = if url.starts_with("http://") { "=http,https" } else { "=https" };
    curl.args(["--proto", allowed, "--proto-redir", allowed, "--url", url]);
    curl.stdin(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        curl.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    curl
}

/// The one of the system, not whatever stands first in the PATH. Windows has it since 2018.
fn program() -> PathBuf {
    if cfg!(target_os = "macos") {
        return "/usr/bin/curl".into();
    }
    let system = std::env::var_os("SystemRoot").filter(|_| cfg!(windows));
    system.map(|root| PathBuf::from(root).join("System32").join("curl.exe")).unwrap_or_else(|| "curl".into())
}

/// Waits for curl and returns what it printed.
fn finish(curl: &mut Command) -> Result<Vec<u8>, Error> {
    let mut child = curl.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => Error::NoCurl,
        _ => Error::Io(error),
    })?;
    // With --silent the complaint is a line or two, less than a pipe holds.
    let mut said = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout.take(MAX_TEXT).read_to_end(&mut said)?;
    }
    let output = child.wait_with_output()?;
    if output.status.success() {
        return Ok(said);
    }
    let words = String::from_utf8_lossy(&output.stderr);
    let line = words.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or("curl failed");
    Err(Error::Unreachable(line.strip_prefix("curl: ").unwrap_or(line).to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_the_page_leads() {
        let head = |to: &str| format!("HTTP/2 302 \r\nserver: github.com\r\nLocation: {to}\r\n\r\n");
        let to = "https://github.com/asterfield-dev/hitpad/releases/tag/v0.2.0";
        assert_eq!(led_to(&head(to)), Version::parse("0.2.0"));
        // There is no stable release yet.
        assert_eq!(led_to(&head("https://github.com/asterfield-dev/hitpad/releases")), None);
        assert_eq!(led_to("HTTP/2 200 \r\n\r\n"), None);
    }

    #[test]
    fn a_page_that_is_missing() {
        assert!(is_missing("(22) The requested URL returned error: 404"));
        assert!(is_missing("(22) The requested URL returned error: 404 Not Found"));
        assert!(!is_missing("(22) The requested URL returned error: 403"));
        assert!(!is_missing("(6) Could not resolve host: api.github.com"));
    }

    #[test]
    fn the_newest_of_a_list() {
        let list = r#"[{"tag_name":"v0.3.0","draft":true},{"tag_name":"v0.2.0-beta.2","draft":false},
            {"tag_name":"nightly"},{"tag_name":"v0.2.0-beta.10","draft":false},{"tag_name":"v0.1.9"}]"#;
        assert_eq!(named(list), Some(Version::parse("0.2.0-beta.10")));
        assert_eq!(named("[]"), Some(None));
        assert_eq!(named(r#"{"message":"API rate limit exceeded"}"#), None);
        assert_eq!(named("<html>"), None);
    }
}

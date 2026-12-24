// SPDX-License-Identifier: Apache-2.0
//! One line there, lines back.
//!
//! A request is the words of a command. As JSON:
//!
//! ```json
//! {"args": ["add", "horn.mp3", "--set", "gain=-3"], "cwd": "/home/me/Music"}
//! ```
//!
//! or simply `play "big horn" --me`, with double quotes around what has spaces. `cwd` is
//! needed only for paths that are not full. A path that is not UTF-8 is an array of its bytes
//! (on Windows of its UTF-16 units). `"person": true` asks for the best fit where a name fits
//! several sounds. On Windows a request also carries the token from the file next to the data:
//! `"token"` in JSON, the first word in a plain line.
//!
//! The answer is one line, `{"ok":true,"data":…}` or `{"ok":false,"error":{…}}`. Before it may
//! come lines with `"event"`: those of `watch`, of `play --wait`, and `progress` of long work.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::cli::{Cli, Command, parse_args};
use super::failure::Failure;

/// What the running hitpad gets.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub command: Command,
    /// Typed by a person: they mean the best fit, an agent has to be exact.
    pub person: bool,
}

/// `cwd`: what the paths in `args` start from.
pub(super) fn encode(args: &[OsString], cwd: &Path, person: bool, token: Option<&str>) -> String {
    let args: Vec<Value> = args.iter().map(|arg| to_json(arg)).collect();
    let mut value = json!({ "args": args, "cwd": to_json(cwd.as_os_str()) });
    if person {
        value["person"] = true.into();
    }
    if let Some(token) = token {
        value["token"] = token.into();
    }
    format!("{value}\n")
}

fn to_json(text: &OsStr) -> Value {
    if let Some(text) = text.to_str() {
        return text.into();
    }
    #[cfg(unix)]
    return std::os::unix::ffi::OsStrExt::as_bytes(text).into();
    // UTF-16 units: a name there can have half of a surrogate pair.
    #[cfg(windows)]
    return std::os::windows::ffi::OsStrExt::encode_wide(text).collect::<Vec<u16>>().into();
}

fn from_json(value: &Value) -> Option<OsString> {
    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;
    #[cfg(windows)]
    use std::os::windows::ffi::OsStringExt;
    if let Some(text) = value.as_str() {
        return Some(text.into());
    }
    let units = value.as_array()?.iter().map(|unit| unit.as_u64()?.try_into().ok());
    #[cfg(unix)]
    return Some(OsString::from_vec(units.collect::<Option<_>>()?));
    #[cfg(windows)]
    return Some(OsString::from_wide(&units.collect::<Option<Vec<u16>>>()?));
}

/// `token`: what the client has to show (TCP only).
pub(super) fn decode(line: &str, token: Option<&str>) -> Result<Request, Failure> {
    let bad = |why: &str| Failure::usage(format!("bad request: {why}")).hint("hitpad help");
    let line = line.trim();
    let (args, cwd, person, given) = if line.starts_with('{') {
        let value: Value = serde_json::from_str(line).map_err(|e| bad(&e.to_string()))?;
        let args = value.get("args").and_then(Value::as_array).ok_or_else(|| bad("no \"args\""))?;
        let args = args.iter().map(from_json).collect::<Option<Vec<_>>>();
        let cwd: Option<PathBuf> = match value.get("cwd") {
            Some(cwd) => Some(from_json(cwd).ok_or_else(|| bad("\"cwd\" is not a path"))?.into()),
            None => None,
        };
        let person = value.get("person").and_then(Value::as_bool).unwrap_or(false);
        let given = value.get("token").and_then(Value::as_str).map(str::to_owned);
        (args.ok_or_else(|| bad("\"args\" are not words"))?, cwd, person, given)
    } else {
        let mut words = split(line);
        let given = (token.is_some() && !words.is_empty()).then(|| words.remove(0));
        (words.into_iter().map(Into::into).collect(), None, false, given)
    };
    if token.is_some() && given.as_deref() != token {
        return Err(bad("the token is missing or wrong"));
    }
    let line = parse_args(args).map_err(|e| Failure::usage(e.message).hint(e.hint))?;
    match line.cli {
        Cli::Send(command) => Ok(Request { command: absolute(command, cwd.as_deref())?, person }),
        _ => Err(bad("this is not a command for the running hitpad")),
    }
}

/// Words between spaces, `"big horn"` is one.
fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let (mut word, mut quoted) = (None::<String>, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The folders of the two programs differ.
fn absolute(mut command: Command, cwd: Option<&Path>) -> Result<Command, Failure> {
    let files: Vec<&mut PathBuf> = match &mut command {
        Command::Add { files, .. } | Command::Open(files) => files.iter_mut().collect(),
        Command::Shot(shot) => vec![&mut shot.file],
        _ => Vec::new(),
    };
    for file in files {
        if let Some(cwd) = cwd {
            *file = cwd.join(&*file);
        }
        if !file.is_absolute() {
            let message = format!("\"{}\" is not a full path, and there is no \"cwd\"", file.display());
            return Err(Failure::usage(message));
        }
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: &str = if cfg!(windows) { r"C:\music" } else { "/music" };

    fn plain(line: &str) -> Result<Command, Failure> {
        decode(line, None).map(|request| request.command)
    }

    fn play(sound: &str, me: bool) -> Command {
        Command::Play { sound: sound.into(), me, wait: false }
    }

    #[test]
    fn roundtrip() {
        let args = ["add", "a b.mp3", "two\nlines.wav", "--set", "name=\"x\""].map(OsString::from);
        let line = encode(&args, HERE.as_ref(), true, Some("t0"));
        assert_eq!(line.matches('\n').count(), 1);
        let here = Path::new(HERE);
        let add = Command::Add {
            files: vec![here.join("a b.mp3"), here.join("two\nlines.wav")],
            set: vec![("name".into(), "\"x\"".into())],
            group: None,
        };
        assert_eq!(decode(&line, Some("t0")), Ok(Request { command: add, person: true }));
        assert!(decode(&line, Some("other")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn file_names_are_not_always_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let name = OsString::from_vec(b"/a/\xff\xfe\n\"b.mp3".to_vec());
        let line = encode(&["open".into(), name.clone()], HERE.as_ref(), false, None);
        assert_eq!(line.matches('\n').count(), 1);
        assert_eq!(plain(&line), Ok(Command::Open(vec![name.into()])));
    }

    #[test]
    fn plain_lines_and_the_token() {
        assert_eq!(plain("play big horn\r\n"), Ok(play("big horn", false)));
        assert_eq!(plain("play 7 --me"), Ok(play("7", true)));
        let json = r#"{"args":["group","rename","Old one","New"]}"#;
        assert_eq!(plain("group rename \"Old one\" New"), plain(json));
        assert_eq!(decode("abc show", Some("abc")).unwrap().command, Command::Show);
        for bad in ["show", "xyz show", r#"{"args":["show"]}"#, ""] {
            assert!(decode(bad, Some("abc")).unwrap_err().message.contains("token"), "{bad}");
        }
    }

    #[test]
    fn paths_need_a_place_to_start_from() {
        assert!(plain("open horn.mp3").unwrap_err().message.contains("not a full path"));
        assert!(plain("shot a.png").is_err());
    }

    #[test]
    fn garbage() {
        for line in [
            "",
            " ",
            "{",
            "{}",
            r#"{"args":5}"#,
            r#"{"args":[]}"#,
            r#"{"args":[5]}"#,
            r#"{"args":["open",[256000]]}"#,
            r#"{"args":["show"],"cwd":5}"#,
            "help",
            "--hidden",
            "version",
            "skill install",
            "rm -rf /",
            "\0\u{1}",
        ] {
            assert_eq!(decode(line, None).unwrap_err().code, "usage", "{line:?}");
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! What a command answers when it could not do its work.

use serde_json::{Map, Value, json};

/// The answer to a command: its data, or why there is none.
pub type Answer = Result<Value, Failure>;

/// Every code with the exit code it gives and what it means. `docs/commands.md` and the skill
/// are checked against this table.
pub const CODES: &[(&str, u8, &str)] = &[
    ("failed", 1, "hitpad could not do it"),
    ("unreadable", 1, "a file cannot be read or has no sound in it"),
    ("not_saved", 1, "a file cannot be written, the disk may be full"),
    ("usage", 2, "the command is wrong"),
    ("not_found", 2, "there is no such sound, group, file or setting"),
    ("ambiguous", 2, "the name fits several sounds"),
    ("bad_value", 2, "the value is not allowed"),
    ("no_virtual_mic", 3, "there is no virtual microphone, others cannot hear"),
    ("no_microphone_access", 3, "the system does not let hitpad use the microphone"),
    ("not_running", 6, "hitpad is not running or did not start"),
    ("busy", 6, "hitpad did not answer in time"),
];

/// A code nobody declared is a failure of hitpad itself.
pub fn exit_code(code: &str) -> u8 {
    CODES.iter().find(|(known, ..)| *known == code).map_or(1, |(_, exit, _)| *exit)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    /// The next command to run.
    pub hint: Option<String>,
    /// `field`, `allowed`, `min`, `max` and whatever else helps to fix it.
    pub more: Map<String, Value>,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), hint: None, more: Map::new() }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new("usage", message)
    }

    pub fn hint(mut self, command: impl Into<String>) -> Self {
        self.hint = Some(command.into());
        self
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.more.insert(key.into(), value.into());
        self
    }

    fn json(&self) -> Value {
        let mut error = self.more.clone();
        error.insert("code".into(), self.code.into());
        error.insert("message".into(), json!(self.message));
        if let Some(hint) = &self.hint {
            error.insert("hint".into(), json!(hint));
        }
        Value::Object(error)
    }
}

/// One line of JSON, `ok` first: that is what a reader looks for.
pub fn line(answer: &Answer) -> String {
    match answer {
        Ok(data) => format!("{{\"ok\":true,\"data\":{data}}}"),
        Err(failure) => format!("{{\"ok\":false,\"error\":{}}}", failure.json()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_json() {
        let read = |answer: &Answer| serde_json::from_str::<Value>(&line(answer)).unwrap();
        assert_eq!(read(&Ok(json!({"id": 1}))), json!({"ok": true, "data": {"id": 1}}));
        let failure = Failure::usage("two\nlines").hint("hitpad help").with("min", 3);
        let error = json!({"code": "usage", "message": "two\nlines", "hint": "hitpad help", "min": 3});
        assert!(!line(&Err(failure.clone())).contains('\n'));
        assert_eq!(read(&Err(failure)), json!({"ok": false, "error": error}));
    }

    #[test]
    fn unknown_codes_are_failures() {
        assert_eq!((exit_code("usage"), exit_code("busy"), exit_code("moon")), (2, 6, 1));
    }
}

//! Одна строка туда, одна строка обратно.
//!
//! Запрос: `{"cmd":"play","arg":"horn"}` или просто `play horn` (так удобно
//! из `nc` и чужих программ). Ответ: `{"ok":true,"text":"..."}`. На Windows
//! запрос начинается с токена из файла порта (в JSON это поле `token`).

use std::borrow::Cow;

use super::cli::{Cli, parse_args};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    Toggle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Полные пути: рабочая папка у экземпляров разная.
    Add(Vec<String>),
    /// Имя или id звука.
    Play(String),
    /// None: все звуки.
    Stop(Option<String>),
    Show,
    Mic(Switch),
    Duck(Switch),
    List,
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub ok: bool,
    pub text: String,
}

impl Reply {
    pub fn ok(text: impl Into<String>) -> Reply {
        Reply { ok: true, text: text.into() }
    }

    pub fn error(text: impl Into<String>) -> Reply {
        Reply { ok: false, text: text.into() }
    }

    pub(super) fn encode(&self) -> String {
        // JSON экранирует переводы строк: многострочный список остаётся одной строкой.
        format!("{}\n", json!({ "ok": self.ok, "text": self.text }))
    }

    pub(super) fn decode(line: &str) -> Option<Reply> {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        Some(Reply { ok: value.get("ok")?.as_bool()?, text: value.get("text")?.as_str()?.into() })
    }
}

impl Command {
    fn parts(&self) -> (&'static str, Option<Cow<'_, str>>) {
        let switch = |value: &Switch| match value {
            Switch::On => "on",
            Switch::Off => "off",
            Switch::Toggle => "toggle",
        };
        match self {
            Command::Add(files) => ("add", Some(files.join("\n").into())),
            Command::Play(sound) => ("play", Some(sound.into())),
            Command::Stop(sound) => ("stop", sound.as_deref().map(Into::into)),
            Command::Show => ("show", None),
            Command::Mic(value) => ("mic", Some(switch(value).into())),
            Command::Duck(value) => ("duck", Some(switch(value).into())),
            Command::List => ("list", None),
            Command::Status => ("status", None),
        }
    }

    pub(super) fn encode(&self, token: Option<&str>) -> String {
        let (name, arg) = self.parts();
        let mut value = json!({ "cmd": name });
        if let Some(arg) = arg {
            value["arg"] = arg.as_ref().into();
        }
        if let Some(token) = token {
            value["token"] = token.into();
        }
        format!("{value}\n")
    }
}

const BAD: &str = "bad request";

/// `token`: что обязан предъявить клиент (только TCP).
pub(super) fn decode_request(line: &str, token: Option<&str>) -> Result<Command, &'static str> {
    let line = line.trim();
    let (name, arg, given) = if line.starts_with('{') {
        let value: Value = serde_json::from_str(line).map_err(|_| BAD)?;
        let field = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        (field("cmd").ok_or(BAD)?, field("arg"), field("token"))
    } else {
        let (given, line) = match token {
            Some(_) => line.split_once(' ').map(|(a, b)| (Some(a.to_owned()), b)).ok_or(BAD)?,
            None => (None, line),
        };
        let (name, arg) = line.split_once(' ').map_or((line, None), |(a, b)| (a, Some(b.trim())));
        (name.to_owned(), arg.map(str::to_owned), given)
    };
    if token.is_some() && given.as_deref() != token {
        return Err("forbidden");
    }
    let args = std::iter::once(name).chain(arg.filter(|a| !a.is_empty()));
    match parse_args(args) {
        Ok(Cli::Send(command)) => Ok(command),
        _ => Err(BAD),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let commands = [
            Command::Add(vec!["/музыка/раз два.mp3".into(), "/b.wav".into()]),
            Command::Play("два слова \"и\"\nперенос".into()),
            Command::Stop(None),
            Command::Stop(Some("7".into())),
            Command::Show,
            Command::Mic(Switch::On),
            Command::Duck(Switch::Toggle),
            Command::List,
            Command::Status,
        ];
        for command in commands {
            let line = command.encode(None);
            assert_eq!(line.matches('\n').count(), 1);
            assert_eq!(decode_request(&line, None), Ok(command.clone()));
            assert_eq!(decode_request(&command.encode(Some("t0")), Some("t0")), Ok(command));
        }
        let reply = Reply::ok("1 horn\n2 quack");
        assert_eq!(Reply::decode(&reply.encode()), Some(reply));
    }

    #[test]
    fn plain_text_and_token() {
        assert_eq!(decode_request("play big horn\r\n", None), Ok(Command::Play("big horn".into())));
        assert_eq!(decode_request("abc show", Some("abc")), Ok(Command::Show));
        assert_eq!(decode_request("show", Some("abc")), Err("bad request"));
        assert_eq!(decode_request("xyz show", Some("abc")), Err("forbidden"));
        assert_eq!(decode_request(r#"{"cmd":"show"}"#, Some("abc")), Err("forbidden"));
    }

    #[test]
    fn garbage() {
        for line in ["", " ", "{", "{}", r#"{"cmd":5}"#, "help", "--hidden", "version", "rm -rf /", "\0\u{1}"]
        {
            assert!(decode_request(line, None).is_err(), "{line:?}");
        }
    }
}

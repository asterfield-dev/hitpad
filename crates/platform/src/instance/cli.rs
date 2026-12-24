//! Разбор командной строки. `clap` ради девяти команд не нужен.

use std::path::Path;

use super::{Command, Switch};
use crate::system::Lang;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cli {
    /// Запустить приложение. `hidden`: сразу в трей (автозапуск).
    Run {
        hidden: bool,
    },
    Send(Command),
    Help,
    Version,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    #[error("Неизвестная команда «{0}». Список: kvak help")]
    Unknown(String),
    #[error("Команде «{0}» нужен аргумент")]
    Missing(&'static str),
    #[error("Лишний аргумент «{0}»")]
    Extra(String),
    #[error("Ожидалось on, off или toggle, а не «{0}»")]
    BadSwitch(String),
}

/// `args` без имени программы.
pub fn parse_args<I>(args: I) -> Result<Cli, ArgsError>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let mut args = args
        .into_iter()
        .map(Into::into)
        // Finder на старых macOS добавляет номер процесса.
        .filter(|arg| !arg.starts_with("-psn_"));
    let Some(first) = args.next() else {
        return Ok(Cli::Run { hidden: false });
    };
    let rest: Vec<String> = args.collect();
    parse_command(&first, &rest)
}

fn parse_command(name: &str, rest: &[String]) -> Result<Cli, ArgsError> {
    // Имя звука можно не брать в кавычки.
    let joined = (!rest.is_empty()).then(|| rest.join(" "));
    let bare = |cli: Cli| match rest.first() {
        None => Ok(cli),
        Some(extra) => Err(ArgsError::Extra(extra.clone())),
    };
    let switch = |make: fn(Switch) -> Command| {
        if let Some(extra) = rest.get(1) {
            return Err(ArgsError::Extra(extra.clone()));
        }
        let value = match rest.first().map(String::as_str) {
            None | Some("toggle") => Switch::Toggle,
            Some("on") => Switch::On,
            Some("off") => Switch::Off,
            Some(other) => return Err(ArgsError::BadSwitch(other.into())),
        };
        Ok(Cli::Send(make(value)))
    };
    // Из протокола список файлов приходит одним аргументом.
    let files = || rest.iter().flat_map(|arg| arg.lines()).map(str::to_owned).collect::<Vec<_>>();
    match name {
        "add" if rest.is_empty() => Err(ArgsError::Missing("add")),
        "add" => Ok(Cli::Send(Command::Add(files()))),
        "--hidden" => bare(Cli::Run { hidden: true }),
        "play" => joined.map(|sound| Cli::Send(Command::Play(sound))).ok_or(ArgsError::Missing("play")),
        "stop" => Ok(Cli::Send(Command::Stop(joined))),
        "show" => bare(Cli::Send(Command::Show)),
        "list" => bare(Cli::Send(Command::List)),
        "status" => bare(Cli::Send(Command::Status)),
        "mic" => switch(Command::Mic),
        "duck" => switch(Command::Duck),
        "help" | "-h" | "--help" => Ok(Cli::Help),
        "version" | "-V" | "--version" => bare(Cli::Version),
        // «Открыть с помощью»: система передаёт просто пути.
        path if Path::new(path).exists() => {
            Ok(Cli::Send(Command::Add(std::iter::once(path.to_owned()).chain(files()).collect())))
        }
        other => Err(ArgsError::Unknown(other.into())),
    }
}

/// Текст справки.
pub fn help(lang: Lang) -> &'static str {
    lang.pick(
        "Саундпад kvak\n\
         \n\
         kvak                      открыть окно\n\
         kvak --hidden             запустить свёрнутым\n\
         kvak add <файлы>          добавить звуки\n\
         kvak play <имя или id>    сыграть звук\n\
         kvak stop [имя]           остановить звук или все звуки\n\
         kvak show                 показать окно\n\
         kvak mic [on|off|toggle]  микрофон\n\
         kvak duck [on|off|toggle] приглушение звуков, пока вы говорите\n\
         kvak list                 список звуков\n\
         kvak status               что сейчас происходит\n\
         kvak help                 эта справка\n\
         kvak version              версия\n",
        "kvak soundpad\n\
         \n\
         kvak                      open the window\n\
         kvak --hidden             start in the background\n\
         kvak add <files>          add sounds\n\
         kvak play <name or id>    play a sound\n\
         kvak stop [name]          stop one sound or all of them\n\
         kvak show                 show the window\n\
         kvak mic [on|off|toggle]  microphone\n\
         kvak duck [on|off|toggle] lower sounds while you speak\n\
         kvak list                 list sounds\n\
         kvak status               what is going on\n\
         kvak help                 this help\n\
         kvak version              version\n",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Cli, ArgsError> {
        parse_args(line.split_whitespace())
    }

    #[test]
    fn commands() {
        let send = |command| Ok(Cli::Send(command));
        assert_eq!(parse(""), Ok(Cli::Run { hidden: false }));
        assert_eq!(parse("--hidden"), Ok(Cli::Run { hidden: true }));
        assert_eq!(parse("-psn_0_1234"), Ok(Cli::Run { hidden: false }));
        assert_eq!(parse("play big  horn"), send(Command::Play("big horn".into())));
        assert_eq!(parse("add a.mp3 b.wav"), send(Command::Add(vec!["a.mp3".into(), "b.wav".into()])));
        assert_eq!(parse("Cargo.toml src"), send(Command::Add(vec!["Cargo.toml".into(), "src".into()])));
        assert_eq!(parse("stop"), send(Command::Stop(None)));
        assert_eq!(parse("stop 3"), send(Command::Stop(Some("3".into()))));
        assert_eq!(parse("mic"), send(Command::Mic(Switch::Toggle)));
        assert_eq!(parse("duck off"), send(Command::Duck(Switch::Off)));
        assert_eq!(parse("--help"), Ok(Cli::Help));
        assert_eq!(parse("-V"), Ok(Cli::Version));
    }

    #[test]
    fn errors() {
        assert_eq!(parse("add"), Err(ArgsError::Missing("add")));
        assert_eq!(parse("play"), Err(ArgsError::Missing("play")));
        assert_eq!(parse("show now"), Err(ArgsError::Extra("now".into())));
        assert_eq!(parse("mic maybe"), Err(ArgsError::BadSwitch("maybe".into())));
        assert_eq!(parse("mic on off"), Err(ArgsError::Extra("off".into())));
        assert_eq!(parse("dance"), Err(ArgsError::Unknown("dance".into())));
    }

    #[test]
    fn help_lists_every_command_in_both_languages() {
        for lang in [Lang::Ru, Lang::En] {
            for word in ["add", "play", "stop", "show", "mic", "duck", "list", "status", "help", "version"] {
                assert!(help(lang).contains(&format!("kvak {word}")), "{word}");
            }
        }
    }
}

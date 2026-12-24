// SPDX-License-Identifier: Apache-2.0
//! What is typed after `hitpad`. The same words go over the socket, so the running hitpad reads
//! them with the same rules. `clap` is not worth its size for this.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::closest::closest;

/// A command as `hitpad help` and `docs/commands.md` list it.
pub struct Spec {
    pub name: &'static str,
    /// What follows the name.
    pub args: &'static str,
    pub about: &'static str,
    pub flags: &'static [Flag],
    /// A command to copy.
    pub example: &'static str,
}

pub struct Flag {
    pub name: &'static str,
    /// The word after the flag, empty when it takes none.
    pub value: &'static str,
    pub about: &'static str,
}

const fn flag(name: &'static str, value: &'static str, about: &'static str) -> Flag {
    Flag { name, value, about }
}

const fn spec(
    name: &'static str,
    args: &'static str,
    about: &'static str,
    flags: &'static [Flag],
    example: &'static str,
) -> Spec {
    Spec { name, args, about, flags, example }
}

const SET: Flag = flag("--set", "FIELD=VALUE", "a field of the new sounds, may be repeated");

pub const COMMANDS: &[Spec] = &[
    spec("status", "", "what runs, the devices, who listens, what plays", &[], "hitpad status"),
    spec("doctor", "", "check that others can hear you", &[], "hitpad doctor"),
    spec(
        "list",
        "[WORDS]",
        "the sounds, all or those with these words",
        &[
            flag("--group", "NAME", "only of this group"),
            flag("--favorites", "", "only favorites"),
            flag("--full", "", "every field of each"),
        ],
        "hitpad list horn --group Memes",
    ),
    spec("sound", "SOUND", "one sound: every field, its value and limits", &[], "hitpad sound airhorn"),
    spec(
        "play",
        "SOUND",
        "play for everybody",
        &[
            flag("--me", "", "only in your headphones, others do not hear it"),
            flag("--wait", "", "end when the sound does"),
        ],
        "hitpad play airhorn --me",
    ),
    spec("stop", "[SOUND]", "stop one sound or all", &[], "hitpad stop"),
    spec(
        "add",
        "FILE...",
        "add sounds without the window",
        &[SET, flag("--group", "NAME", "put them into this group")],
        "hitpad add horn.mp3 --set gain=-3 --group Memes",
    ),
    spec("open", "FILE...", "add sounds in the editor", &[], "hitpad open horn.mp3"),
    spec(
        "set",
        "SOUND FIELD=VALUE...",
        "change a sound",
        &[],
        "hitpad set airhorn start=0.35 fade_out=200ms hotkey=Ctrl+Shift+K",
    ),
    spec("remove", "SOUND...", "move sounds to the trash", &[], "hitpad remove 7"),
    spec("restore", "[ID...]", "bring sounds back, or list the trash", &[], "hitpad restore 7"),
    spec(
        "group",
        "[list | add NAME | rename OLD NEW | remove NAME]",
        "groups; the sounds of a removed one stay",
        &[],
        "hitpad group rename Memes Jokes",
    ),
    spec(
        "settings",
        "[KEY [VALUE] | reset KEY]",
        "read the settings, change one",
        &[],
        "hitpad settings duck_depth 12",
    ),
    spec("devices", "", "microphones and headphones", &[], "hitpad devices"),
    spec(
        "theme",
        "[list | use NAME | new NAME | check [NAME] | reset | path | icons | parts]",
        "how the window looks",
        &[],
        "hitpad theme use night-shift",
    ),
    spec(
        "shot",
        "FILE.png",
        "a picture of the window",
        &[
            flag("--page", "NAME", "what to show, main if not given"),
            flag("--size", "WIDTHxHEIGHT", "as if the window were that big"),
            flag("--theme", "NAME", "as if this theme were on"),
            flag("--scale", "NUMBER", "pixels for each point, 2 if not given"),
        ],
        "hitpad shot main.png --size 900x600",
    ),
    spec("mic", "[on | off | toggle]", "the microphone, or whether it is on", &[], "hitpad mic off"),
    spec("duck", "[on | off | toggle]", "quieter sounds while you speak", &[], "hitpad duck on"),
    spec("show", "", "open the window", &[], "hitpad show"),
    spec("mini", "", "open or close the mini panel", &[], "hitpad mini"),
    spec("quit", "", "close hitpad", &[], "hitpad quit"),
    spec(
        "update",
        "",
        "install the newest version",
        &[flag("--check", "", "only tell whether there is a newer one")],
        "hitpad update --check",
    ),
    spec(
        "watch",
        "",
        "events, a line each, until stopped",
        &[flag("--levels", "", "the meters too, ten times a second")],
        "hitpad watch",
    ),
    spec(
        "skill",
        "install | show | path",
        "the skill for AI agents",
        &[
            flag("--dir", "FOLDER", "a folder of skills to install into"),
            flag("--force", "", "replace a file hitpad did not write"),
        ],
        "hitpad skill install",
    ),
    spec("help", "[COMMAND]", "this list, or one command", &[], "hitpad help set"),
    spec("version", "", "the version", &[], "hitpad version"),
];

/// Go with every command.
pub const COMMON: &[Flag] = &[
    flag("--json", "", "JSON, also in a terminal"),
    flag("--text", "", "text, also into a pipe"),
    flag("--help", "", "about the command"),
];

pub fn command(name: &str) -> Option<&'static Spec> {
    COMMANDS.iter().find(|spec| spec.name == name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
    Toggle,
}

/// `FIELD=VALUE`, not checked here: what fields there are only the library knows.
pub type Pair = (String, String);

/// What the running hitpad does.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Status,
    Doctor,
    List {
        words: String,
        group: Option<String>,
        favorites: bool,
        full: bool,
    },
    Sound(String),
    Play {
        sound: String,
        me: bool,
        wait: bool,
    },
    /// `None`: all sounds.
    Stop(Option<String>),
    Add {
        files: Vec<PathBuf>,
        set: Vec<Pair>,
        group: Option<String>,
    },
    Open(Vec<PathBuf>),
    Set {
        sound: String,
        set: Vec<Pair>,
    },
    Remove(Vec<String>),
    /// Empty: what is in the trash.
    Restore(Vec<String>),
    Group(Group),
    Settings(Settings),
    Devices,
    Theme(Theme),
    Shot(Shot),
    /// `None`: only tell.
    Mic(Option<Switch>),
    Duck(Option<Switch>),
    Show,
    Mini,
    Quit,
    /// `check`: only tell.
    Update {
        check: bool,
    },
    Watch {
        levels: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Group {
    List,
    Add(String),
    Rename(String, String),
    Remove(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Settings {
    All,
    One(String),
    Change(String, String),
    Reset(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Theme {
    List,
    Use(String),
    New(String),
    /// `None`: the one in use.
    Check(Option<String>),
    /// Back from a theme of the person to ours.
    Reset,
    /// The folder of the files.
    Path,
    /// Names for `icons` and `hide` in a file.
    Icons,
    Parts,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub file: PathBuf,
    pub page: Option<String>,
    pub size: Option<(u32, u32)>,
    pub theme: Option<String>,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Skill {
    Install { dir: Option<PathBuf>, force: bool },
    Show,
    Path,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cli {
    /// Be the program. `hidden`: straight to the tray, as at login.
    Run {
        hidden: bool,
    },
    Skill(Skill),
    Help(Option<&'static Spec>),
    Version,
    Send(Command),
}

impl PartialEq for Spec {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl std::fmt::Debug for Spec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Json,
    Text,
}

/// A command line taken apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub cli: Cli,
    /// `--json` or `--text`.
    pub output: Option<Output>,
    /// What to send to the running hitpad: the same words without what is only for this side.
    pub args: Vec<OsString>,
}

/// The command line makes no sense. Exit code 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgsError {
    pub message: String,
    /// The next command to run.
    pub hint: String,
    /// Asked for with a flag before the mistake.
    pub output: Option<Output>,
}

impl ArgsError {
    fn new(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self { message: message.into(), hint: hint.into(), output: None }
    }
}

/// `args` without the name of the program. Names of files are not always UTF-8.
pub fn parse_args<I>(args: I) -> Result<Line, ArgsError>
where
    I: IntoIterator,
    I::Item: Into<OsString>,
{
    let mut output = None;
    let mut help = false;
    let mut literal = false;
    let mut args: Vec<OsString> = args
        .into_iter()
        .map(Into::into)
        // Finder on an old macOS adds the number of the process.
        .filter(|arg| !arg.as_encoded_bytes().starts_with(b"-psn_"))
        .filter(|arg| {
            literal |= arg == "--";
            match arg.to_str() {
                Some("--json") if !literal => output = Some(Output::Json),
                Some("--text") if !literal => output = Some(Output::Text),
                Some("--help" | "-h") if !literal => help = true,
                _ => return true,
            }
            false
        })
        .collect();
    let first = args.first().map(|arg| arg.to_string_lossy().into_owned());
    // "Open with" gives nothing but paths.
    if let Some(name) = &first
        && !help
        && command(name).is_none()
        && Path::new(&args[0]).exists()
    {
        args.insert(0, "open".into());
    }
    let cli = match first.as_deref() {
        None if help => Ok(Cli::Help(None)),
        None => Ok(Cli::Run { hidden: false }),
        Some("--hidden") if !help => bare(&args).map(|()| Cli::Run { hidden: true }),
        Some("--version" | "-V") => Ok(Cli::Version),
        Some(name) if help => named(name).map(|spec| Cli::Help(Some(spec))),
        Some(_) => parse_command(&args),
    };
    match cli {
        Ok(cli) => Ok(Line { cli, output, args }),
        Err(error) => Err(ArgsError { output, ..error }),
    }
}

fn bare(args: &[OsString]) -> Result<(), ArgsError> {
    match args.get(1) {
        Some(extra) => {
            Err(ArgsError::new(format!("unexpected argument \"{}\"", extra.to_string_lossy()), "hitpad help"))
        }
        None => Ok(()),
    }
}

fn named(name: &str) -> Result<&'static Spec, ArgsError> {
    if let Some(spec) = command(name) {
        return Ok(spec);
    }
    let known = COMMANDS.iter().map(|spec| spec.name);
    Err(match closest(name, known) {
        Some(near) => ArgsError::new(
            format!("unknown command \"{name}\", did you mean \"{near}\"?"),
            format!("hitpad help {near}"),
        ),
        None => ArgsError::new(format!("unknown command \"{name}\""), "hitpad help"),
    })
}

/// Words and flags of one command, checked against its `Spec`.
struct Args {
    spec: &'static Spec,
    words: Vec<OsString>,
    flags: Vec<(&'static str, OsString)>,
}

impl Args {
    fn read(spec: &'static Spec, rest: &[OsString]) -> Result<Self, ArgsError> {
        let mut args = Self { spec, words: Vec::new(), flags: Vec::new() };
        let mut rest = rest.iter();
        while let Some(arg) = rest.next() {
            let text = arg.to_string_lossy();
            if arg == "--" {
                args.words.extend(rest.cloned());
                break;
            }
            if !text.starts_with("--") {
                args.words.push(arg.clone());
                continue;
            }
            let (name, value) = match text.split_once('=') {
                Some((name, value)) => (name, Some(OsString::from(value))),
                None => (&*text, None),
            };
            let Some(flag) = spec.flags.iter().find(|flag| flag.name == name) else {
                let near = closest(name, spec.flags.iter().map(|flag| flag.name));
                let near = near.map(|near| format!(", did you mean {near}?")).unwrap_or_default();
                return Err(args.wrong(format!("hitpad {} has no {name}{near}", spec.name)));
            };
            let value = match (flag.value, value) {
                ("", None) => OsString::new(),
                ("", Some(_)) => return Err(args.wrong(format!("{name} takes no value"))),
                (_, Some(value)) => value,
                (what, None) => match rest.next() {
                    Some(value) => value.clone(),
                    None => return Err(args.wrong(format!("{name} needs {what} after it"))),
                },
            };
            args.flags.push((flag.name, value));
        }
        Ok(args)
    }

    fn wrong(&self, message: impl Into<String>) -> ArgsError {
        ArgsError::new(message, format!("hitpad help {}", self.spec.name))
    }

    fn missing(&self) -> ArgsError {
        self.wrong(format!("not enough words: hitpad {} {}", self.spec.name, self.spec.args))
    }

    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(flag, _)| *flag == name)
    }

    fn value(&self, name: &str) -> Option<String> {
        let found = self.flags.iter().rev().find(|(flag, _)| *flag == name);
        found.map(|(_, value)| value.to_string_lossy().into_owned())
    }

    fn texts(&self) -> Vec<String> {
        self.words.iter().map(|word| word.to_string_lossy().into_owned()).collect()
    }

    /// The name of a sound needs no quotes.
    fn joined(&self) -> Option<String> {
        (!self.words.is_empty()).then(|| self.texts().join(" "))
    }

    fn files(&self) -> Result<Vec<PathBuf>, ArgsError> {
        if self.words.is_empty() {
            return Err(self.missing());
        }
        Ok(self.words.iter().map(PathBuf::from).collect())
    }

    fn none(&self) -> Result<(), ArgsError> {
        self.at_most(0)
    }

    fn at_most(&self, count: usize) -> Result<(), ArgsError> {
        match self.words.get(count) {
            Some(extra) => Err(self.wrong(format!("unexpected argument \"{}\"", extra.to_string_lossy()))),
            None => Ok(()),
        }
    }

    fn pair(&self, text: &str) -> Result<Pair, ArgsError> {
        match text.split_once('=') {
            Some((field, value)) if is_field(field) => Ok((field.to_owned(), value.to_owned())),
            _ => Err(self.wrong(format!(
                "\"{text}\" is not FIELD=VALUE; a value with spaces goes in quotes: \"name=Big horn\""
            ))),
        }
    }

    fn switch(&self) -> Result<Option<Switch>, ArgsError> {
        self.at_most(1)?;
        Ok(Some(match self.texts().first().map(String::as_str) {
            None => return Ok(None),
            Some("on") => Switch::On,
            Some("off") => Switch::Off,
            Some("toggle") => Switch::Toggle,
            Some(other) => return Err(self.wrong(format!("expected on, off or toggle, not \"{other}\""))),
        }))
    }
}

fn is_field(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn parse_command(args: &[OsString]) -> Result<Cli, ArgsError> {
    let spec = named(&args[0].to_string_lossy())?;
    let a = Args::read(spec, &args[1..])?;
    let command = match spec.name {
        "status" => a.none().map(|()| Command::Status)?,
        "doctor" => a.none().map(|()| Command::Doctor)?,
        "devices" => a.none().map(|()| Command::Devices)?,
        "show" => a.none().map(|()| Command::Show)?,
        "mini" => a.none().map(|()| Command::Mini)?,
        "quit" => a.none().map(|()| Command::Quit)?,
        "update" => a.none().map(|()| Command::Update { check: a.has("--check") })?,
        "watch" => a.none().map(|()| Command::Watch { levels: a.has("--levels") })?,
        "list" => Command::List {
            words: a.joined().unwrap_or_default(),
            group: a.value("--group"),
            favorites: a.has("--favorites"),
            full: a.has("--full"),
        },
        "sound" => Command::Sound(a.joined().ok_or_else(|| a.missing())?),
        "play" => Command::Play {
            sound: a.joined().ok_or_else(|| a.missing())?,
            me: a.has("--me"),
            wait: a.has("--wait"),
        },
        "stop" => Command::Stop(a.joined()),
        "add" => {
            let given = a.flags.iter().filter(|(flag, _)| *flag == "--set");
            let set = given.map(|(_, pair)| a.pair(&pair.to_string_lossy()));
            Command::Add { files: a.files()?, set: set.collect::<Result<_, _>>()?, group: a.value("--group") }
        }
        "open" => Command::Open(a.files()?),
        "set" => {
            let words = a.texts();
            // The first word is always of the sound, even if there is "=" in it.
            let is_pair = |word: &String| word.split_once('=').is_some_and(|(field, _)| is_field(field));
            let at = words.iter().skip(1).position(is_pair).map(|at| at + 1).ok_or_else(|| a.missing())?;
            let set = words[at..].iter().map(|word| a.pair(word)).collect::<Result<_, _>>()?;
            Command::Set { sound: words[..at].join(" "), set }
        }
        "remove" if a.words.is_empty() => return Err(a.missing()),
        "remove" => Command::Remove(a.texts()),
        "restore" => Command::Restore(a.texts()),
        "group" => Command::Group(group(&a)?),
        "settings" => Command::Settings(settings(&a)?),
        "theme" => Command::Theme(theme(&a)?),
        "shot" => Command::Shot(shot(&a)?),
        "mic" => Command::Mic(a.switch()?),
        "duck" => Command::Duck(a.switch()?),
        "skill" => return Ok(Cli::Skill(skill(&a)?)),
        "version" => return a.none().map(|()| Cli::Version),
        "help" => {
            a.at_most(1)?;
            return Ok(Cli::Help(a.texts().first().map(|name| named(name)).transpose()?));
        }
        other => unreachable!("{other} is in COMMANDS and has no parser"),
    };
    Ok(Cli::Send(command))
}

fn group(a: &Args) -> Result<Group, ArgsError> {
    let words = a.texts();
    let rest = words.get(1..).filter(|rest| !rest.is_empty()).map(|rest| rest.join(" "));
    match words.first().map(String::as_str) {
        None => Ok(Group::List),
        Some("list") => a.at_most(1).map(|()| Group::List),
        Some("add") => rest.map(Group::Add).ok_or_else(|| a.missing()),
        Some("remove") => rest.map(Group::Remove).ok_or_else(|| a.missing()),
        Some("rename") if words.len() < 3 => Err(a.missing()),
        Some("rename") if words.len() > 3 => {
            Err(a.wrong("names with spaces go in quotes: hitpad group rename \"Old name\" \"New name\""))
        }
        Some("rename") => Ok(Group::Rename(words[1].clone(), words[2].clone())),
        Some(other) => Err(a.wrong(unknown(other, &["list", "add", "rename", "remove"]))),
    }
}

fn theme(a: &Args) -> Result<Theme, ArgsError> {
    let words = a.texts();
    let name = words.get(1..).filter(|rest| !rest.is_empty()).map(|rest| rest.join(" "));
    let alone = |theme| a.at_most(1).map(|()| theme);
    match words.first().map(String::as_str) {
        None | Some("list") => alone(Theme::List),
        Some("use") => name.map(Theme::Use).ok_or_else(|| a.missing()),
        Some("new") => name.map(Theme::New).ok_or_else(|| a.missing()),
        Some("check") => Ok(Theme::Check(name)),
        Some("reset") => alone(Theme::Reset),
        Some("path") => alone(Theme::Path),
        Some("icons") => alone(Theme::Icons),
        Some("parts") => alone(Theme::Parts),
        Some(other) => {
            let known = ["list", "use", "new", "check", "reset", "path", "icons", "parts"];
            Err(a.wrong(unknown(other, &known)))
        }
    }
}

fn settings(a: &Args) -> Result<Settings, ArgsError> {
    let words = a.texts();
    Ok(match words.as_slice() {
        [] => Settings::All,
        [reset] if reset == "reset" => return Err(a.missing()),
        [reset, key] if reset == "reset" => Settings::Reset(key.clone()),
        [reset, _, extra, ..] if reset == "reset" => {
            return Err(a.wrong(format!("unexpected argument \"{extra}\"")));
        }
        [key] => match key.split_once('=') {
            Some((key, value)) => Settings::Change(key.into(), value.into()),
            None => Settings::One(key.clone()),
        },
        [key, value @ ..] => Settings::Change(key.clone(), value.join(" ")),
    })
}

fn shot(a: &Args) -> Result<Shot, ArgsError> {
    a.at_most(1)?;
    let file = a.words.first().map(PathBuf::from).ok_or_else(|| a.missing())?;
    let size = match a.value("--size") {
        None => None,
        Some(text) => {
            let size = text.split_once(['x', '×', 'X']);
            let size = size.and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)));
            Some(size.ok_or_else(|| a.wrong(format!("a size is written as 900x600, not \"{text}\"")))?)
        }
    };
    let scale = match a.value("--scale") {
        None => 2.0,
        Some(text) => match text.parse() {
            Ok(scale) if (0.5..=4.0).contains(&scale) => scale,
            _ => return Err(a.wrong(format!("a scale is from 0.5 to 4, not \"{text}\""))),
        },
    };
    Ok(Shot { file, page: a.value("--page"), size, theme: a.value("--theme"), scale })
}

fn skill(a: &Args) -> Result<Skill, ArgsError> {
    a.at_most(1)?;
    let what = a.texts().first().cloned().ok_or_else(|| a.missing())?;
    match what.as_str() {
        "install" => {
            let dir = a.flags.iter().rev().find(|(flag, _)| *flag == "--dir");
            Ok(Skill::Install { dir: dir.map(|(_, dir)| dir.into()), force: a.has("--force") })
        }
        "show" | "path" if !a.flags.is_empty() => {
            Err(a.wrong(format!("{} goes only with install", a.flags[0].0)))
        }
        "show" => Ok(Skill::Show),
        "path" => Ok(Skill::Path),
        other => Err(a.wrong(unknown(other, &["install", "show", "path"]))),
    }
}

fn unknown(word: &str, known: &[&'static str]) -> String {
    match closest(word, known.iter().copied()) {
        Some(near) => format!("unknown word \"{word}\", did you mean \"{near}\"?"),
        None => format!("expected {}, not \"{word}\"", known.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Cli, ArgsError> {
        parse_args(line.split_whitespace()).map(|line| line.cli)
    }

    fn sent(line: &str) -> Command {
        match parse(line) {
            Ok(Cli::Send(command)) => command,
            other => panic!("{line}: {other:?}"),
        }
    }

    fn message(line: &str) -> String {
        parse(line).expect_err(line).message
    }

    #[test]
    fn every_example_is_right() {
        for spec in COMMANDS {
            let words = spec.example.split(' ').skip(1);
            let cli = parse_args(words).unwrap_or_else(|e| panic!("{}: {}", spec.example, e.message)).cli;
            assert!(spec.example.starts_with(&format!("hitpad {}", spec.name)), "{}", spec.example);
            assert!(!matches!(cli, Cli::Run { .. }), "{}", spec.example);
        }
    }

    #[test]
    fn runs_and_opens() {
        assert_eq!(parse(""), Ok(Cli::Run { hidden: false }));
        assert_eq!(parse("--hidden"), Ok(Cli::Run { hidden: true }));
        assert_eq!(parse("-psn_0_1234"), Ok(Cli::Run { hidden: false }));
        assert_eq!(parse("--version"), Ok(Cli::Version));
        assert_eq!(sent("Cargo.toml src"), Command::Open(vec!["Cargo.toml".into(), "src".into()]));
        let line = parse_args(["src"]).unwrap();
        assert_eq!(line.args, ["open", "src"], "the other side must not guess again");
    }

    #[test]
    fn names_need_no_quotes() {
        let play = |sound: &str, me, wait| Command::Play { sound: sound.into(), me, wait };
        assert_eq!(sent("play big  horn"), play("big horn", false, false));
        assert_eq!(sent("play --me big horn --wait"), play("big horn", true, true));
        assert_eq!(sent("play -- --me"), play("--me", false, false));
        assert_eq!(sent("stop"), Command::Stop(None));
        assert_eq!(sent("stop 3"), Command::Stop(Some("3".into())));
    }

    #[test]
    fn fields_and_flags() {
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            sent("set big horn gain=-3 name=a=b"),
            Command::Set { sound: "big horn".into(), set: vec![pair("gain", "-3"), pair("name", "a=b")] }
        );
        assert_eq!(
            sent("set 2=2 gain=1"),
            Command::Set { sound: "2=2".into(), set: vec![pair("gain", "1")] }
        );
        assert_eq!(
            sent("add a.mp3 --set gain=-3 b.wav --group=Memes --set mode=toggle"),
            Command::Add {
                files: vec!["a.mp3".into(), "b.wav".into()],
                set: vec![pair("gain", "-3"), pair("mode", "toggle")],
                group: Some("Memes".into()),
            }
        );
        let list = |words: &str, group: Option<&str>, favorites, full| Command::List {
            words: words.into(),
            group: group.map(Into::into),
            favorites,
            full,
        };
        assert_eq!(sent("list"), list("", None, false, false));
        assert_eq!(sent("list big horn --group Memes --full"), list("big horn", Some("Memes"), false, true));
    }

    #[test]
    fn settings_groups_and_switches() {
        use Settings::*;
        let settings = |line| match sent(line) {
            Command::Settings(settings) => settings,
            other => panic!("{other:?}"),
        };
        assert_eq!(settings("settings"), All);
        assert_eq!(settings("settings duck"), One("duck".into()));
        assert_eq!(settings("settings mic Rode NT"), Change("mic".into(), "Rode NT".into()));
        assert_eq!(settings("settings duck_depth=12"), Change("duck_depth".into(), "12".into()));
        assert_eq!(settings("settings reset duck"), Reset("duck".into()));
        assert_eq!(sent("group"), Command::Group(Group::List));
        assert_eq!(sent("group add Big jokes"), Command::Group(Group::Add("Big jokes".into())));
        assert_eq!(sent("group rename a b"), Command::Group(Group::Rename("a".into(), "b".into())));
        assert_eq!(sent("mic"), Command::Mic(None), "looking must not turn a microphone on");
        assert_eq!(sent("duck toggle"), Command::Duck(Some(Switch::Toggle)));
    }

    #[test]
    fn themes() {
        let theme = |line| match sent(line) {
            Command::Theme(theme) => theme,
            other => panic!("{other:?}"),
        };
        assert_eq!((theme("theme"), theme("theme list")), (Theme::List, Theme::List));
        assert_eq!(theme("theme new Night shift"), Theme::New("Night shift".into()));
        assert_eq!(
            (theme("theme check"), theme("theme check a")),
            (Theme::Check(None), Theme::Check(Some("a".into())))
        );
        assert_eq!(theme("theme reset"), Theme::Reset);
        assert!(message("theme use").contains("not enough words"));
        assert!(message("theme rest").contains("did you mean \"reset\"?"));
        assert!(message("theme path now").contains("unexpected argument \"now\""));
    }

    #[test]
    fn shots() {
        let shot = |line| match sent(line) {
            Command::Shot(shot) => shot,
            other => panic!("{other:?}"),
        };
        let plain = shot("shot a.png");
        assert_eq!((plain.size, plain.scale, plain.page), (None, 2.0, None));
        let full = shot("shot a.png --page look --size 640x420 --theme light --scale 1.5");
        assert_eq!((full.size, full.scale), (Some((640, 420)), 1.5));
        assert_eq!((full.page.as_deref(), full.theme.as_deref()), (Some("look"), Some("light")));
        for bad in ["shot", "shot a.png b.png", "shot a.png --size big", "shot a.png --scale 9"] {
            assert_eq!(parse(bad).expect_err(bad).hint, "hitpad help shot", "{bad}");
        }
    }

    #[test]
    fn help_and_output_go_anywhere() {
        assert_eq!(parse("help"), Ok(Cli::Help(None)));
        assert_eq!(parse("-h"), Ok(Cli::Help(None)));
        assert_eq!(parse("help set"), Ok(Cli::Help(command("set"))));
        assert_eq!(parse("play --help"), Ok(Cli::Help(command("play"))));
        let line = parse_args(["--json", "play", "horn", "--text"]).unwrap();
        assert_eq!(line.output, Some(Output::Text), "the last one wins");
        assert_eq!(line.args, ["play", "horn"]);
        assert_eq!(parse_args(["dance", "--json"]).unwrap_err().output, Some(Output::Json));
    }

    #[cfg(unix)]
    #[test]
    fn strange_file_names() {
        use std::os::unix::ffi::OsStringExt;
        let raw = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
        let names = [raw(b"\xff.mp3"), raw(b"two\nlines.mp3")];
        let files: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        let args = std::iter::once(raw(b"open")).chain(names);
        assert_eq!(parse_args(args).unwrap().cli, Cli::Send(Command::Open(files)));
        assert!(parse_args([raw(b"\xff")]).is_err());
        assert!(parse_args([raw(b"mic"), raw(b"\xff")]).is_err());
    }

    #[test]
    fn errors_tell_what_to_do() {
        for (line, expected) in [
            ("paly horn", "did you mean \"play\"?"),
            ("dance", "unknown command \"dance\""),
            ("play", "not enough words: hitpad play SOUND"),
            ("add", "not enough words: hitpad add FILE..."),
            ("set horn", "not enough words"),
            ("set horn gain=1 loud", "\"loud\" is not FIELD=VALUE"),
            ("add a.mp3 --set gain", "\"gain\" is not FIELD=VALUE"),
            ("add a.mp3 --grup x", "did you mean --group?"),
            ("add a.mp3 --group", "--group needs NAME after it"),
            ("play horn --me=1", "--me takes no value"),
            ("show now", "unexpected argument \"now\""),
            ("mic maybe", "expected on, off or toggle"),
            ("group rename a b c", "quotes"),
            ("group remvoe a", "did you mean \"remove\"?"),
            ("settings reset", "not enough words"),
            ("skill instal", "did you mean \"install\"?"),
            ("skill show --force", "--force goes only with install"),
            ("theme --x", "hitpad theme has no --x"),
            ("--hidden now", "unexpected argument \"now\""),
        ] {
            assert!(message(line).contains(expected), "{line}: {}", message(line));
        }
        assert_eq!(parse("paly horn").unwrap_err().hint, "hitpad help play");
        assert_eq!(parse("play horn --loud").unwrap_err().hint, "hitpad help play");
    }
}

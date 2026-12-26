// SPDX-License-Identifier: Apache-2.0
//! A shortcut: reading, writing and checking it.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::fmt;
use std::str::FromStr;

/// What a shortcut ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A key with its W3C code (`KeyboardEvent.code`).
    Board(Code),
    /// A button at the side of the mouse, one of [`SIDE_BUTTONS`]. The others click and scroll.
    Mouse(u8),
}

/// The numbers people and games know them by: 4 goes back in a browser, 5 forward.
pub const SIDE_BUTTONS: [u8; 2] = [4, 5];

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Board(code) => code.fmt(f),
            Key::Mouse(button) => write!(f, "Mouse{button}"),
        }
    }
}

/// Modifiers and one key or button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on macOS, Win on Windows.
    pub super_key: bool,
    pub key: Key,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ComboError {
    #[error("no key given")]
    NoKey,
    #[error("unknown key \"{0}\"")]
    UnknownKey(String),
    #[error("a shortcut can have only one regular key")]
    TwoKeys,
    #[error("without Ctrl, Alt or {super_name} this key would stop working for typing",
        super_name = super_name(Os::current()))]
    NeedsModifier,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

fn super_name(os: Os) -> &'static str {
    match os {
        Os::Mac => "Command",
        Os::Windows => "Win",
        Os::Linux => "Super",
    }
}

impl Combo {
    /// From a physical key of winit: `format!("{:?}", key_code)` is the same as the W3C code.
    pub fn from_winit(
        key: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        super_key: bool,
    ) -> Result<Combo, ComboError> {
        Ok(Combo { ctrl, alt, shift, super_key, key: parse_key(key)? })
    }

    /// Whether the system can have this shortcut all to itself. Shift does not count:
    /// Shift+A is a plain capital letter.
    pub fn check(&self) -> Result<(), ComboError> {
        if self.ctrl || self.alt || self.super_key || works_alone(self.key) {
            Ok(())
        } else {
            Err(ComboError::NeedsModifier)
        }
    }

    /// The label for a person.
    pub fn display(&self) -> String {
        self.display_for(Os::current())
    }

    fn display_for(&self, os: Os) -> String {
        let modifiers = [
            (self.ctrl, "⌃", "Ctrl"),
            (self.alt, "⌥", "Alt"),
            (self.shift, "⇧", "Shift"),
            (self.super_key, "⌘", super_name(os)),
        ];
        let mut parts: Vec<String> = modifiers
            .iter()
            .filter(|(on, ..)| *on)
            .map(|(_, symbol, word)| if os == Os::Mac { symbol } else { word }.to_string())
            .collect();
        parts.push(key_label(self.key));
        parts.join(if os == Os::Mac { "" } else { " + " })
    }

    /// As it is typed in a terminal: `Ctrl+Shift+K`, `Alt+Num1`, `Cmd+Up`. What the window
    /// shows on macOS (`⌃⇧K`) and the names of the settings file do too.
    pub fn from_words(text: &str) -> Result<Combo, ComboError> {
        let mut words = text.trim().to_owned();
        for (symbol, name) in [("⌃", "Ctrl+"), ("⌥", "Alt+"), ("⇧", "Shift+"), ("⌘", "Super+")] {
            words = words.replace(symbol, name);
        }
        parse(&words, |word| {
            parse_key(&key_name(word)).map_err(|e| match e {
                ComboError::UnknownKey(_) => ComboError::UnknownKey(word.into()),
                e => e,
            })
        })
    }

    /// The same in one spelling.
    pub fn words(&self) -> String {
        let command = if cfg!(target_os = "macos") { "Cmd" } else { super_name(Os::current()) };
        let modifiers =
            [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.super_key, command)];
        let mut words: Vec<&str> = modifiers.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
        let name = self.key.to_string();
        let numpad = name.strip_prefix("Numpad").map(|rest| format!("Num{rest}"));
        let known = WORDS.iter().find(|(_, code)| *code == name).map(|(word, _)| *word);
        let plain = name.strip_prefix("Key").or_else(|| name.strip_prefix("Digit"));
        words.push(known.or(plain).or(numpad.as_deref()).unwrap_or(&name));
        words.join("+")
    }

    pub(super) fn modifiers(&self) -> Modifiers {
        let mut mods = Modifiers::empty();
        mods.set(Modifiers::CONTROL, self.ctrl);
        mods.set(Modifiers::ALT, self.alt);
        mods.set(Modifiers::SHIFT, self.shift);
        mods.set(Modifiers::META, self.super_key);
        mods
    }

    /// The number under which its presses come.
    pub(super) fn id(&self) -> u32 {
        match self.key {
            Key::Board(code) => HotKey::new(Some(self.modifiers()), code).id(),
            // Those of the keys never reach the highest bit.
            Key::Mouse(button) => 1 << 31 | self.modifiers().bits() << 16 | u32::from(button),
        }
    }
}

/// Words for keys that have another name in W3C.
const WORDS: &[(&str, &str)] = &[
    ("Up", "ArrowUp"),
    ("Down", "ArrowDown"),
    ("Left", "ArrowLeft"),
    ("Right", "ArrowRight"),
    ("Esc", "Escape"),
    ("Del", "Delete"),
    ("`", "Backquote"),
    ("-", "Minus"),
    ("=", "Equal"),
    ("[", "BracketLeft"),
    ("]", "BracketRight"),
    ("\\", "Backslash"),
    (";", "Semicolon"),
    ("'", "Quote"),
    (",", "Comma"),
    (".", "Period"),
    ("/", "Slash"),
];

/// Our name of a key typed as a word: that of W3C, or `Mouse4`.
fn key_name(word: &str) -> String {
    if let Some((_, code)) = WORDS.iter().find(|(known, _)| known.eq_ignore_ascii_case(word)) {
        return (*code).into();
    }
    match word.as_bytes() {
        [letter] if letter.is_ascii_alphabetic() => return format!("Key{}", word.to_ascii_uppercase()),
        [digit] if digit.is_ascii_digit() => return format!("Digit{word}"),
        _ => {}
    }
    let lower = word.to_ascii_lowercase();
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if let Some(button) = lower.strip_prefix("mouse").map(str::trim_start).filter(|rest| number(rest)) {
        return format!("Mouse{button}");
    }
    if let Some(digit) = lower.strip_prefix("num").filter(|rest| number(rest)) {
        return format!("Numpad{digit}");
    }
    if let Some(rest) = word.strip_prefix("Num").filter(|rest| !rest.starts_with("pad") && *rest != "Lock") {
        return format!("Numpad{rest}");
    }
    if lower.strip_prefix('f').is_some_and(number) {
        return word.to_ascii_uppercase();
    }
    match lower.as_str() {
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        // space, tab, home
        _ if word == lower && word.is_ascii() => word[..1].to_ascii_uppercase() + &word[1..],
        _ => word.into(),
    }
}

fn parse_key(name: &str) -> Result<Key, ComboError> {
    if let Some(button) = SIDE_BUTTONS.into_iter().map(Key::Mouse).find(|button| button.to_string() == name) {
        return Ok(button);
    }
    let code = Code::from_str(name).map_err(|_| ComboError::UnknownKey(name.into()))?;
    let text = code.to_string();
    if ["Control", "Alt", "Shift", "Meta", "Super", "Fn"].iter().any(|m| text.starts_with(m)) {
        return Err(ComboError::NoKey);
    }
    if code == Code::Unidentified {
        return Err(ComboError::UnknownKey(name.into()));
    }
    Ok(Key::Board(code))
}

/// Keys nobody types text with: they can be taken without modifiers.
fn works_alone(key: Key) -> bool {
    let Key::Board(code) = key else { return true };
    let name = code.to_string();
    let function = name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
    let numpad = name.starts_with("Numpad");
    function
        || numpad
        || name.starts_with("Media")
        || name.starts_with("AudioVolume")
        || matches!(code, Code::Pause | Code::ScrollLock | Code::PrintScreen)
}

fn key_label(key: Key) -> String {
    let code = match key {
        Key::Board(code) => code,
        Key::Mouse(button) => return format!("Mouse {button}"),
    };
    let name = code.to_string();
    if let Some(rest) = name.strip_prefix("Key").or_else(|| name.strip_prefix("Digit")) {
        return rest.into();
    }
    let symbol = match code {
        Code::ArrowUp => "↑",
        Code::ArrowDown => "↓",
        Code::ArrowLeft => "←",
        Code::ArrowRight => "→",
        Code::Backquote => "`",
        Code::Minus => "-",
        Code::Equal => "=",
        Code::BracketLeft => "[",
        Code::BracketRight => "]",
        Code::Backslash | Code::IntlBackslash => "\\",
        Code::Semicolon => ";",
        Code::Quote => "'",
        Code::Comma => ",",
        Code::Period => ".",
        Code::Slash => "/",
        Code::Escape => "Esc",
        Code::PageUp => "Page Up",
        Code::PageDown => "Page Down",
        Code::NumpadAdd => "Num +",
        Code::NumpadSubtract => "Num -",
        Code::NumpadMultiply => "Num *",
        Code::NumpadDivide => "Num /",
        Code::NumpadDecimal => "Num .",
        Code::NumpadEqual => "Num =",
        Code::NumpadEnter => "Num Enter",
        _ => "",
    };
    if !symbol.is_empty() {
        symbol.into()
    } else if let Some(rest) = name.strip_prefix("Numpad") {
        format!("Num {rest}")
    } else {
        name
    }
}

impl FromStr for Combo {
    type Err = ComboError;

    /// "Ctrl+Shift+KeyA". Modifiers are read in any order and written in one.
    fn from_str(text: &str) -> Result<Self, ComboError> {
        parse(text, parse_key)
    }
}

fn parse(text: &str, read: impl Fn(&str) -> Result<Key, ComboError>) -> Result<Combo, ComboError> {
    let (mut ctrl, mut alt, mut shift, mut super_key, mut key) = (false, false, false, false, None);
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "super" | "cmd" | "command" | "meta" | "win" => super_key = true,
            "" => return Err(ComboError::NoKey),
            _ if key.is_some() => return Err(ComboError::TwoKeys),
            _ => key = Some(read(part)?),
        }
    }
    let key = key.ok_or(ComboError::NoKey)?;
    Ok(Combo { ctrl, alt, shift, super_key, key })
}

/// The spelling in the settings file.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in
            [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.super_key, "Super")]
        {
            if on {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        text.parse().unwrap()
    }

    #[test]
    fn roundtrip_is_canonical() {
        for text in
            ["Ctrl+Shift+KeyA", "Alt+Numpad1", "F13", "Mouse4", "Shift+Mouse5", "Ctrl+Alt+Shift+Super+Digit0"]
        {
            assert_eq!(combo(text).to_string(), text);
        }
        assert_eq!(combo("shift + cmd+control+KeyA").to_string(), "Ctrl+Shift+Super+KeyA");
    }

    #[test]
    fn typed_words() {
        for (typed, stored) in [
            ("ctrl+shift+k", "Ctrl+Shift+KeyK"),
            ("⌃⇧K", "Ctrl+Shift+KeyK"),
            ("Alt + 5", "Alt+Digit5"),
            ("f13", "F13"),
            ("num7", "Numpad7"),
            ("NumAdd", "NumpadAdd"),
            ("Ctrl+up", "Ctrl+ArrowUp"),
            ("Ctrl+=", "Ctrl+Equal"),
            ("ctrl+space", "Ctrl+Space"),
            ("ctrl+PageUp", "Ctrl+PageUp"),
            ("Ctrl+KeyA", "Ctrl+KeyA"),
            ("mouse4", "Mouse4"),
            ("Ctrl + Mouse 5", "Ctrl+Mouse5"),
        ] {
            let combo = Combo::from_words(typed).unwrap_or_else(|e| panic!("{typed}: {e}"));
            assert_eq!(combo.to_string(), stored, "{typed}");
            assert_eq!(Combo::from_words(&combo.words()), Ok(combo), "{}", combo.words());
        }
        assert_eq!(Combo::from_words("ctrl+shift+k").unwrap().words(), "Ctrl+Shift+K");
        assert_eq!(Combo::from_words("Ctrl+hello"), Err(ComboError::UnknownKey("hello".into())));
        assert_eq!(Combo::from_words("Ctrl+я"), Err(ComboError::UnknownKey("я".into())));
        assert_eq!(Combo::from_words("Ctrl+"), Err(ComboError::NoKey));
        assert_eq!(Combo::from_words("Mouse1"), Err(ComboError::UnknownKey("Mouse1".into())));
    }

    #[test]
    fn parse_errors() {
        let parse = |text: &str| text.parse::<Combo>().unwrap_err();
        assert_eq!(parse(""), ComboError::NoKey);
        assert_eq!(parse("Ctrl+Shift"), ComboError::NoKey);
        assert_eq!(parse("Ctrl+ControlLeft"), ComboError::NoKey);
        assert_eq!(parse("KeyA+KeyB"), ComboError::TwoKeys);
        assert_eq!(parse("Ctrl+A"), ComboError::UnknownKey("A".into()));
    }

    #[test]
    fn typing_keys_need_a_modifier() {
        for bad in ["KeyA", "Digit1", "Comma", "Space", "Enter", "ArrowUp", "Shift+KeyA", "Backspace"] {
            assert_eq!(combo(bad).check(), Err(ComboError::NeedsModifier), "{bad}");
        }
        for good in [
            "Mouse4",
            "Shift+Mouse5",
            "F1",
            "F24",
            "Numpad0",
            "NumpadAdd",
            "Ctrl+KeyA",
            "Alt+Space",
            "Super+Comma",
        ] {
            assert_eq!(combo(good).check(), Ok(()), "{good}");
        }
        assert_eq!(combo("Fn+F5".trim_start_matches("Fn+")).check(), Ok(()));
    }

    #[test]
    fn labels() {
        let a = combo("Ctrl+Alt+Shift+Super+KeyA");
        assert_eq!(a.display_for(Os::Mac), "⌃⌥⇧⌘A");
        assert_eq!(a.display_for(Os::Windows), "Ctrl + Alt + Shift + Win + A");
        assert_eq!(a.display_for(Os::Linux), "Ctrl + Alt + Shift + Super + A");
        let label = |text: &str| combo(text).display_for(Os::Linux);
        assert_eq!(label("Numpad1"), "Num 1");
        assert_eq!(label("NumpadAdd"), "Num +");
        assert_eq!(label("ArrowLeft"), "←");
        assert_eq!(label("Space"), "Space");
        assert_eq!(label("F13"), "F13");
        assert_eq!(label("Ctrl+Mouse4"), "Ctrl + Mouse 4");
    }

    #[test]
    fn every_shortcut_has_a_number_of_its_own() {
        let list = ["F4", "Ctrl+F4", "Mouse4", "Mouse5", "Ctrl+Mouse4", "Super+Mouse4", "Ctrl+Super+Mouse4"];
        let mut ids = list.map(|text| combo(text).id()).to_vec();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), list.len());
    }

    #[test]
    fn winit_names() {
        let built = Combo::from_winit("Numpad7", true, false, true, false).unwrap();
        assert_eq!(built.to_string(), "Ctrl+Shift+Numpad7");
        assert_eq!(
            Combo::from_winit("SuperLeft", false, false, false, true),
            Err(ComboError::UnknownKey("SuperLeft".into()))
        );
        assert_eq!(Combo::from_winit("ShiftLeft", false, false, true, false), Err(ComboError::NoKey));
    }
}

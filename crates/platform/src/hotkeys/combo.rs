//! Сочетание клавиш: разбор, печать, проверка.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::fmt;
use std::str::FromStr;

/// Модификаторы и одна клавиша с кодом W3C (`KeyboardEvent.code`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command на macOS, Win на Windows.
    pub super_key: bool,
    pub code: Code,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ComboError {
    #[error("Не указана клавиша")]
    NoKey,
    #[error("Неизвестная клавиша «{0}»")]
    UnknownKey(String),
    #[error("В сочетании может быть только одна обычная клавиша")]
    TwoKeys,
    #[error("Без Ctrl, Alt или {super_name} эта клавиша перестанет работать при наборе текста",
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
    /// Из физической клавиши winit: `format!("{:?}", key_code)` совпадает с кодом W3C.
    pub fn from_winit(
        key: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        super_key: bool,
    ) -> Result<Combo, ComboError> {
        Ok(Combo { ctrl, alt, shift, super_key, code: parse_code(key)? })
    }

    /// Можно ли отдать это сочетание системе целиком. Shift не считается:
    /// Shift+A это обычная заглавная буква.
    pub fn check(&self) -> Result<(), ComboError> {
        if self.ctrl || self.alt || self.super_key || works_alone(self.code) {
            Ok(())
        } else {
            Err(ComboError::NeedsModifier)
        }
    }

    /// Подпись для человека.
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
        parts.push(key_label(self.code));
        parts.join(if os == Os::Mac { "" } else { " + " })
    }

    pub(crate) fn hotkey(&self) -> HotKey {
        let mut mods = Modifiers::empty();
        mods.set(Modifiers::CONTROL, self.ctrl);
        mods.set(Modifiers::ALT, self.alt);
        mods.set(Modifiers::SHIFT, self.shift);
        mods.set(Modifiers::META, self.super_key);
        HotKey::new(Some(mods), self.code)
    }
}

fn parse_code(name: &str) -> Result<Code, ComboError> {
    let code = Code::from_str(name).map_err(|_| ComboError::UnknownKey(name.into()))?;
    let text = code.to_string();
    if ["Control", "Alt", "Shift", "Meta", "Super", "Fn"].iter().any(|m| text.starts_with(m)) {
        return Err(ComboError::NoKey);
    }
    if code == Code::Unidentified {
        return Err(ComboError::UnknownKey(name.into()));
    }
    Ok(code)
}

/// Клавиши, которыми не набирают текст: их можно занять без модификаторов.
fn works_alone(code: Code) -> bool {
    let name = code.to_string();
    let function = name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
    let numpad = name.starts_with("Numpad");
    function
        || numpad
        || name.starts_with("Media")
        || name.starts_with("AudioVolume")
        || matches!(code, Code::Pause | Code::ScrollLock | Code::PrintScreen)
}

fn key_label(code: Code) -> String {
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

    /// "Ctrl+Shift+KeyA". Порядок модификаторов любой, печатаются в каноническом.
    fn from_str(text: &str) -> Result<Self, ComboError> {
        let (mut ctrl, mut alt, mut shift, mut super_key, mut code) = (false, false, false, false, None);
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "option" => alt = true,
                "shift" => shift = true,
                "super" | "cmd" | "command" | "meta" | "win" => super_key = true,
                "" => return Err(ComboError::NoKey),
                _ if code.is_some() => return Err(ComboError::TwoKeys),
                _ => code = Some(parse_code(part)?),
            }
        }
        let code = code.ok_or(ComboError::NoKey)?;
        Ok(Combo { ctrl, alt, shift, super_key, code })
    }
}

/// Вид для файла настроек.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in
            [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.super_key, "Super")]
        {
            if on {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", self.code)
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
        for text in ["Ctrl+Shift+KeyA", "Alt+Numpad1", "F13", "Ctrl+Alt+Shift+Super+Digit0"] {
            assert_eq!(combo(text).to_string(), text);
        }
        assert_eq!(combo("shift + cmd+control+KeyA").to_string(), "Ctrl+Shift+Super+KeyA");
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
        for good in ["F1", "F24", "Numpad0", "NumpadAdd", "Ctrl+KeyA", "Alt+Space", "Super+Comma"] {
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

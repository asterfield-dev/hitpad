// SPDX-License-Identifier: Apache-2.0
//! The keyboard layout of the person.
//!
//! A shortcut is kept under the name of a place on a US keyboard, and the systems understand that
//! name in two ways. macOS and X11 take the place. Windows takes a virtual key, which goes with the
//! letter: there `KeyZ` is the key with Z on it, and on a German keyboard it stands where a US one
//! has Y.

use slint::winit_030::winit::keyboard::KeyCode;

/// The name that brings the system to the key that was pressed. None if no name does.
pub fn name(code: KeyCode) -> Option<String> {
    let place = format!("{code:?}");
    #[cfg(windows)]
    if types(&place) {
        return system::name(code);
    }
    Some(place)
}

/// What is written on the key with this name. None if that is not known, or is the same everywhere.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_variables))]
pub fn letter(name: &str) -> Option<String> {
    #[cfg(any(target_os = "macos", windows))]
    if types(name) && !name.starts_with("Digit") {
        return system::letter(name);
    }
    None
}

/// Keys that type something. The others are the same in every layout.
#[cfg(any(target_os = "macos", windows, test))]
fn types(name: &str) -> bool {
    let row = |start| name.strip_prefix(start).is_some_and(|rest: &str| rest.len() == 1);
    let signs = || SIGNS.iter().map(|(_, sign)| *sign).chain(["IntlRo", "IntlYen"]);
    row("Key") || row("Digit") || signs().any(|sign| sign == name)
}

/// The names of the keys with signs and what `global-hotkey` makes of them on Windows.
#[cfg(any(target_os = "macos", windows, test))]
const SIGNS: [(u32, &str); 12] = [
    (0xBA, "Semicolon"),
    (0xBB, "Equal"),
    (0xBC, "Comma"),
    (0xBD, "Minus"),
    (0xBE, "Period"),
    (0xBF, "Slash"),
    (0xC0, "Backquote"),
    (0xDB, "BracketLeft"),
    (0xDC, "Backslash"),
    (0xDD, "BracketRight"),
    (0xDE, "Quote"),
    (0xE2, "IntlBackslash"),
];

/// A key such as the `!` of a French keyboard is in no table: it cannot be a shortcut.
#[cfg(any(windows, test))]
fn name_of(virtual_key: u32) -> Option<String> {
    match u8::try_from(virtual_key).ok()? {
        letter @ b'A'..=b'Z' => Some(format!("Key{}", letter as char)),
        digit @ b'0'..=b'9' => Some(format!("Digit{}", digit as char)),
        _ => SIGNS.iter().find(|(key, _)| *key == virtual_key).map(|(_, name)| (*name).to_owned()),
    }
}

/// As on the key: `ß` has no single capital.
#[cfg(any(target_os = "macos", windows, test))]
fn capital(letter: char) -> String {
    let capital: String = letter.to_uppercase().collect();
    if capital.chars().count() == 1 { capital } else { letter.into() }
}

#[cfg(windows)]
mod system {
    use super::{SIGNS, capital, name_of};
    use slint::winit_030::winit::keyboard::KeyCode;
    use slint::winit_030::winit::platform::scancode::PhysicalKeyExtScancode;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAP_VIRTUAL_KEY_TYPE, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW,
    };

    fn map(key: u32, how: MAP_VIRTUAL_KEY_TYPE) -> u32 {
        // SAFETY: both only look into the layout of this thread and take no pointers.
        unsafe { MapVirtualKeyExW(key, how, Some(GetKeyboardLayout(0))) }
    }

    pub fn name(code: KeyCode) -> Option<String> {
        name_of(map(code.to_scancode()?, MAPVK_VSC_TO_VK_EX))
    }

    /// The names of letters are right as they are.
    pub fn letter(name: &str) -> Option<String> {
        let (key, _) = SIGNS.iter().find(|(_, sign)| *sign == name)?;
        // The top bit says that the key is a dead one.
        let letter = char::from_u32(map(*key, MAPVK_VK_TO_CHAR) & 0xffff)?;
        // A Russian keyboard has its own letters there and the US signs next to them.
        (letter > ' ' && letter < '\u{250}').then(|| capital(letter))
    }
}

#[cfg(target_os = "macos")]
pub mod system {
    use super::capital;
    use objc2::MainThreadMarker;
    use slint::winit_030::winit::keyboard::PhysicalKey;
    use slint::winit_030::winit::platform::scancode::PhysicalKeyExtScancode;
    use std::ffi::c_void;
    use std::ptr;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;
        fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *const c_void;
        fn TISGetInputSourceProperty(source: *const c_void, key: *const c_void) -> *const c_void;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const u8,
            key: u16,
            action: u16,
            modifiers: u32,
            keyboard: u32,
            options: u32,
            dead_keys: *mut u32,
            room: usize,
            length: *mut usize,
            text: *mut u16,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(object: *const c_void);
    }

    /// In the layout with Latin letters used last. With a Russian one it is that of the Latin
    /// letters next to it, as in the menus of the system.
    pub fn letter(name: &str) -> Option<String> {
        // The system stops a program that asks for a layout in another thread.
        MainThreadMarker::new()?;
        // SAFETY: we are in the main thread. The object is ours and is released once.
        unsafe {
            let layout = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
            if layout.is_null() {
                return None;
            }
            let letter = letter_in(layout, name);
            CFRelease(layout);
            letter
        }
    }

    /// # Safety
    /// `layout` is a live `TISInputSourceRef`, and this is the main thread.
    pub unsafe fn letter_in(layout: *const c_void, name: &str) -> Option<String> {
        const DISPLAY: u16 = 3;
        const NO_DEAD_KEYS: u32 = 1;
        let named = |key: &u16| {
            let code = PhysicalKey::from_scancode((*key).into());
            matches!(code, PhysicalKey::Code(code) if format!("{code:?}") == name)
        };
        let key = (0..0x80).find(named)?;
        let (mut dead_keys, mut length, mut text) = (0, 0, [0; 4]);
        // SAFETY: the data belongs to `layout` and lives as long. The text goes into an array whose
        // length is given.
        unsafe {
            let data = TISGetInputSourceProperty(layout, kTISPropertyUnicodeKeyLayoutData);
            let table = if data.is_null() { ptr::null() } else { CFDataGetBytePtr(data) };
            if table.is_null() {
                return None;
            }
            let keyboard = LMGetKbdType().into();
            let (dead_keys, length, room) = (&mut dead_keys, &mut length, text.len());
            let text = text.as_mut_ptr();
            UCKeyTranslate(table, key, DISPLAY, 0, keyboard, NO_DEAD_KEYS, dead_keys, room, length, text);
        }
        let text = String::from_utf16(text.get(..length)?).ok()?;
        let mut letters = text.chars();
        let letter = letters.next().filter(|letter| *letter > ' ')?;
        letters.next().is_none().then(|| capital(letter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_virtual_key_has_the_name_that_leads_back_to_it() {
        // Where a US keyboard has Y, a German one gives the virtual key of Z.
        assert_eq!(name_of(0x5A).as_deref(), Some("KeyZ"));
        assert_eq!(name_of(0x31).as_deref(), Some("Digit1"));
        // The key of `ö`, which stands where a US keyboard has the semicolon.
        assert_eq!(name_of(0xC0).as_deref(), Some("Backquote"));
        // `!` of a French keyboard, and a key that types nothing.
        assert_eq!((name_of(0xDF), name_of(0x70)), (None, None));
    }

    #[test]
    fn only_keys_that_type_depend_on_the_layout() {
        for name in ["KeyA", "Digit0", "Slash", "IntlBackslash", "Backslash", "IntlYen"] {
            assert!(types(name), "{name}");
        }
        for name in ["Numpad1", "NumpadAdd", "F5", "Space", "Enter", "ArrowUp", "KanaMode"] {
            assert!(!types(name), "{name}");
        }
    }

    #[test]
    fn capitals() {
        assert_eq!(["z", "ö", "ß", ";"].map(|s| capital(s.chars().next().unwrap())), ["Z", "Ö", "ß", ";"]);
    }
}

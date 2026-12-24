//! Несколько функций CoreFoundation: ради них крейт `core-foundation` не нужен.

use std::ffi::{CStr, c_char, c_void};

pub const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRelease(object: *const c_void);
    pub fn CFStringCreateWithCString(
        allocator: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
}

/// # Safety
/// `string` должен быть живой CFString или null.
pub unsafe fn to_string(string: *const c_void) -> Option<String> {
    if string.is_null() {
        return None;
    }
    let mut buffer = [0 as c_char; 256];
    // SAFETY: размер буфера передан, при успехе строка завершена нулём.
    unsafe {
        (CFStringGetCString(string, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0)
            .then(|| CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned())
    }
}

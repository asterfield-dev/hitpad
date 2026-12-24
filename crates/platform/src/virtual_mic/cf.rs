// SPDX-License-Identifier: Apache-2.0
//! A few functions of CoreFoundation: they do not need the `core-foundation` crate.

use std::ffi::{CStr, CString, c_char, c_void};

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

/// Null when the text has a zero in it. Release it with `CFRelease`.
pub fn from_str(text: &str) -> *const c_void {
    let Ok(text) = CString::new(text) else { return std::ptr::null() };
    // SAFETY: the text ends with a zero and is copied.
    unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) }
}

/// # Safety
/// `string` must be a live CFString or null.
pub unsafe fn to_string(string: *const c_void) -> Option<String> {
    if string.is_null() {
        return None;
    }
    let mut buffer = [0 as c_char; 256];
    // SAFETY: the buffer size is passed, on success the string ends with a zero.
    unsafe {
        (CFStringGetCString(string, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0)
            .then(|| CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned())
    }
}

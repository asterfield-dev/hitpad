// SPDX-License-Identifier: Apache-2.0
//! Reading Core Audio HAL properties. A few calls do not need a separate crate.

use super::cf;
use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::mpsc::Sender;

pub const SYSTEM: u32 = 1;
pub const GLOBAL: &[u8; 4] = b"glob";
pub const INPUT: &[u8; 4] = b"inpt";

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

type Listener = extern "C" fn(u32, u32, *const Address, *const c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectAddPropertyListener(
        object: u32,
        address: *const Address,
        listener: Listener,
        context: *const c_void,
    ) -> i32;
    fn AudioObjectRemovePropertyListener(
        object: u32,
        address: *const Address,
        listener: Listener,
        context: *const c_void,
    ) -> i32;
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
}

fn address(selector: &[u8; 4], scope: &[u8; 4]) -> Address {
    Address { selector: u32::from_be_bytes(*selector), scope: u32::from_be_bytes(*scope), element: 0 }
}

/// A device by UID. Enumeration will not do: Feed is hidden.
pub fn device_by_uid(uid: &CStr) -> Option<u32> {
    // SAFETY: the qualifier is a pointer to a CFStringRef, the answer is an AudioObjectID;
    // the string is released after the call.
    unsafe {
        let string = cf::CFStringCreateWithCString(ptr::null(), uid.as_ptr(), cf::UTF8);
        if string.is_null() {
            return None;
        }
        let mut device = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = AudioObjectGetPropertyData(
            SYSTEM,
            &address(b"uidd", GLOBAL), // kAudioHardwarePropertyTranslateUIDToDevice
            size_of::<*const c_void>() as u32,
            (&raw const string).cast(),
            &mut size,
            (&raw mut device).cast(),
        );
        cf::CFRelease(string);
        (status == 0 && device != 0).then_some(device)
    }
}

/// A property of one number: a flag, a process number, an object number.
pub fn number(object: u32, selector: &[u8; 4]) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the HAL writes no more than `size` bytes, and `value` has exactly that much room.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address(selector, GLOBAL),
            0,
            ptr::null(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    (status == 0 && size == size_of::<u32>() as u32).then_some(value)
}

/// A property that is a list of object numbers. No such property: empty.
pub fn numbers(object: u32, selector: &[u8; 4], scope: &[u8; 4]) -> Vec<u32> {
    let address = address(selector, scope);
    let mut size = 0u32;
    // SAFETY: we ask only for the size.
    let status = unsafe { AudioObjectGetPropertyDataSize(object, &address, 0, ptr::null(), &mut size) };
    if status != 0 {
        return Vec::new();
    }
    let mut list = vec![0u32; size as usize / size_of::<u32>()];
    size = size_of_val(list.as_slice()) as u32;
    // SAFETY: the HAL writes no more than `size` bytes, and the list has exactly that much room.
    let status = unsafe {
        AudioObjectGetPropertyData(object, &address, 0, ptr::null(), &mut size, list.as_mut_ptr().cast())
    };
    // Between the two calls the list may have become shorter.
    list.truncate(if status == 0 { size as usize / size_of::<u32>() } else { 0 });
    list
}

extern "C" fn changed(_object: u32, _count: u32, _list: *const Address, context: *const c_void) -> i32 {
    // SAFETY: `on_change` passes a sender that lives as long as the program.
    let _ = unsafe { &*context.cast::<Sender<()>>() }.send(());
    0
}

/// Sends to `wake` whenever a property changes. Safe to call again for an object that it was
/// called for before. False: the system refuses.
pub fn on_change(object: u32, selector: &[u8; 4], wake: &'static Sender<()>) -> bool {
    let (address, context) = (address(selector, GLOBAL), ptr::from_ref(wake).cast());
    // SAFETY: the address lives for both calls, the function and the sender for ever.
    unsafe {
        AudioObjectRemovePropertyListener(object, &address, changed, context);
        AudioObjectAddPropertyListener(object, &address, changed, context) == 0
    }
}

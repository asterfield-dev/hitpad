//! Чтение свойств Core Audio HAL. Ради нескольких вызовов отдельный крейт не нужен.

use super::cf;
use std::ffi::{CStr, c_void};
use std::ptr;

pub const SYSTEM: u32 = 1;
pub const GLOBAL: &[u8; 4] = b"glob";
pub const INPUT: &[u8; 4] = b"inpt";

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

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

/// Устройство по UID. Перечисление не годится: Feed скрытое.
pub fn device_by_uid(uid: &CStr) -> Option<u32> {
    // SAFETY: квалификатор это указатель на CFStringRef, ответ это AudioObjectID;
    // строку освобождаем после вызова.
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

/// Свойство из одного числа: флаг, номер процесса, номер объекта.
pub fn number(object: u32, selector: &[u8; 4]) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: HAL пишет не больше `size` байт, и ровно столько места в `value`.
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

/// Свойство-список номеров объектов. Нет такого свойства: пусто.
pub fn numbers(object: u32, selector: &[u8; 4], scope: &[u8; 4]) -> Vec<u32> {
    let address = address(selector, scope);
    let mut size = 0u32;
    // SAFETY: спрашиваем только размер.
    let status = unsafe { AudioObjectGetPropertyDataSize(object, &address, 0, ptr::null(), &mut size) };
    if status != 0 {
        return Vec::new();
    }
    let mut list = vec![0u32; size as usize / size_of::<u32>()];
    size = size_of_val(list.as_slice()) as u32;
    // SAFETY: HAL пишет не больше `size` байт, а в списке места ровно столько.
    let status = unsafe {
        AudioObjectGetPropertyData(object, &address, 0, ptr::null(), &mut size, list.as_mut_ptr().cast())
    };
    // Между двумя вызовами список мог стать короче.
    list.truncate(if status == 0 { size as usize / size_of::<u32>() } else { 0 });
    list
}

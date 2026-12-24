// SPDX-License-Identifier: Apache-2.0
//! The parts of Windows this DLL touches, declared here from the documentation. The harness
//! talks to the finished file through the declarations of Microsoft, so a mistake shows there.

use std::ffi::c_void;

pub type Hresult = i32;

pub const S_OK: Hresult = 0;
pub const S_FALSE: Hresult = 1;
pub const E_POINTER: Hresult = 0x8000_4003_u32 as i32;
pub const E_NOINTERFACE: Hresult = 0x8000_4002_u32 as i32;
pub const E_OUTOFMEMORY: Hresult = 0x8007_000E_u32 as i32;
pub const CLASS_E_NOAGGREGATION: Hresult = 0x8004_0110_u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: Hresult = 0x8004_0111_u32 as i32;
pub const APOERR_ALREADY_INITIALIZED: Hresult = 0x887D_0001_u32 as i32;
pub const APOERR_FORMAT_NOT_SUPPORTED: Hresult = 0x887D_0003_u32 as i32;
pub const APOERR_ALREADY_UNLOCKED: Hresult = 0x887D_0006_u32 as i32;
pub const APOERR_NUM_CONNECTIONS_INVALID: Hresult = 0x887D_0007_u32 as i32;
pub const APOERR_APO_LOCKED: Hresult = 0x887D_000A_u32 as i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}

impl Guid {
    /// From the usual spelling, read as one number.
    pub const fn new(x: u128) -> Self {
        Self { a: (x >> 96) as u32, b: (x >> 80) as u16, c: (x >> 64) as u16, d: (x as u64).to_be_bytes() }
    }
}

pub const IID_UNKNOWN: Guid = Guid::new(0x00000000_0000_0000_c000_000000000046);
pub const IID_CLASS_FACTORY: Guid = Guid::new(0x00000001_0000_0000_c000_000000000046);
pub const IID_OBJECT: Guid = Guid::new(0xfd7f2b29_24d0_4b5c_b177_592c39f9ca10);
pub const IID_OBJECT_RT: Guid = Guid::new(0x9e1d6a6d_ddbc_4e95_a4c7_ad64ba37846c);
pub const IID_CONFIGURATION: Guid = Guid::new(0x0e5ed805_aba6_49c3_8f9a_2b8c889c4fa8);
pub const IID_EFFECTS: Guid = Guid::new(0x5fa00f27_add6_499a_8a9d_6b98521fa75b);
pub const IID_EFFECTS_2: Guid = Guid::new(0xbafe99d2_7436_44ce_9e0e_4d89afbfff56);

pub const MODE_RAW: Guid = Guid::new(0x9e90ea20_b493_4fd1_a1a8_7e1361a956cf);
pub const FORMAT_PCM: Guid = Guid::new(0x00000001_0000_0010_8000_00aa00389b71);
pub const FORMAT_FLOAT: Guid = Guid::new(0x00000003_0000_0010_8000_00aa00389b71);

/// Every interface starts with these three.
#[repr(C)]
pub struct Unknown {
    pub query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
pub struct ClassFactory {
    pub unknown: Unknown,
    pub create_instance:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    pub lock_server: unsafe extern "system" fn(*mut c_void, i32) -> Hresult,
}

type Supported =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, *mut *mut c_void) -> Hresult;

/// IAudioProcessingObject.
#[repr(C)]
pub struct Object {
    pub unknown: Unknown,
    pub reset: unsafe extern "system" fn(*mut c_void) -> Hresult,
    pub get_latency: unsafe extern "system" fn(*mut c_void, *mut i64) -> Hresult,
    pub get_registration_properties:
        unsafe extern "system" fn(*mut c_void, *mut *mut Registration) -> Hresult,
    pub initialize: unsafe extern "system" fn(*mut c_void, u32, *const u8) -> Hresult,
    pub is_input_format_supported: Supported,
    pub is_output_format_supported: Supported,
    pub get_input_channel_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
}

/// IAudioProcessingObjectRT.
#[repr(C)]
pub struct ObjectRt {
    pub unknown: Unknown,
    pub process:
        unsafe extern "system" fn(*mut c_void, u32, *const *const Connection, u32, *const *mut Connection),
    pub calc_input_frames: unsafe extern "system" fn(*mut c_void, u32) -> u32,
    pub calc_output_frames: unsafe extern "system" fn(*mut c_void, u32) -> u32,
}

/// IAudioProcessingObjectConfiguration.
#[repr(C)]
pub struct Configuration {
    pub unknown: Unknown,
    pub lock_for_process: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const *const Descriptor,
        u32,
        *const *const Descriptor,
    ) -> Hresult,
    pub unlock_for_process: unsafe extern "system" fn(*mut c_void) -> Hresult,
}

/// IAudioSystemEffects2. IAudioSystemEffects is the same without the last one.
#[repr(C)]
pub struct Effects2 {
    pub unknown: Unknown,
    pub get_effects_list:
        unsafe extern "system" fn(*mut c_void, *mut *mut Guid, *mut u32, *mut c_void) -> Hresult,
}

/// IAudioMediaType, which Windows gives to us.
#[repr(C)]
pub struct MediaType {
    pub unknown: Unknown,
    pub is_compressed_format: unsafe extern "system" fn(*mut c_void, *mut i32) -> Hresult,
    pub is_equal: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u32) -> Hresult,
    pub get_audio_format: unsafe extern "system" fn(*mut c_void) -> *const c_void,
    pub get_uncompressed_audio_format: unsafe extern "system" fn(*mut c_void, *mut Uncompressed) -> Hresult,
}

/// IPropertyStore, also theirs.
#[repr(C)]
pub struct PropertyStore {
    pub unknown: Unknown,
    pub get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> Hresult,
    pub get_at: unsafe extern "system" fn(*mut c_void, u32, *mut PropertyKey) -> Hresult,
    pub get_value: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut Variant) -> Hresult,
}

#[repr(C)]
pub struct PropertyKey {
    pub set: Guid,
    pub id: u32,
}

/// PKEY_AudioEndpoint_GUID: the name of the endpoint in the registry, as a string.
pub const ENDPOINT_GUID: PropertyKey =
    PropertyKey { set: Guid::new(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), id: 4 };

/// PROPVARIANT.
#[repr(C)]
pub struct Variant {
    pub kind: u16,
    _reserved: [u16; 3],
    pub value: [usize; 2],
}

impl Variant {
    pub const EMPTY: Self = Self { kind: 0, _reserved: [0; 3], value: [0; 2] };
    /// VT_LPWSTR.
    pub const STRING: u16 = 31;
}

/// UNCOMPRESSEDAUDIOFORMAT.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Uncompressed {
    pub kind: Guid,
    pub channels: u32,
    pub container_bytes: u32,
    pub valid_bits: u32,
    pub rate: f32,
    pub mask: u32,
}

/// APO_CONNECTION_DESCRIPTOR.
#[repr(C)]
pub struct Descriptor {
    pub kind: i32,
    pub buffer: usize,
    pub max_frames: u32,
    pub format: *mut c_void,
    pub signature: u32,
}

/// APO_CONNECTION_PROPERTY.
#[repr(C)]
pub struct Connection {
    pub buffer: *mut u8,
    pub valid_frames: u32,
    pub flags: u32,
    pub signature: u32,
}

pub const BUFFER_VALID: u32 = 1;
pub const BUFFER_SILENT: u32 = 2;

/// APO_REG_PROPERTIES.
#[repr(C)]
pub struct Registration {
    pub class: Guid,
    pub flags: u32,
    pub name: [u16; 256],
    pub copyright: [u16; 256],
    pub major: u32,
    pub minor: u32,
    pub min_inputs: u32,
    pub max_inputs: u32,
    pub min_outputs: u32,
    pub max_outputs: u32,
    pub max_instances: u32,
    pub interfaces: u32,
    pub interface: Guid,
}

/// Channels, rate and bits of the output are those of the input.
pub const REG_FLAGS: u32 = 0xE;

/// APOInitSystemEffects2. The older structure is its beginning, and the newer one is told apart
/// by its size.
#[repr(C)]
pub struct Init {
    pub size: u32,
    pub class: Guid,
    pub endpoint: *mut c_void,
    pub properties: *mut c_void,
    pub reserved: *mut c_void,
    pub devices: *mut c_void,
    pub device: u32,
    pub connector: u32,
    pub mode: Guid,
    pub discovery: i32,
}

/// APOInitSystemEffects3.
#[repr(C)]
pub struct Init3 {
    pub size: u32,
    pub class: Guid,
    pub endpoint: *mut c_void,
    pub services: *mut c_void,
    pub devices: *mut c_void,
    pub device: u32,
    pub connector: u32,
    pub mode: Guid,
    pub discovery: i32,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Init>() == 88 && size_of::<Init3>() == 80);
    assert!(std::mem::offset_of!(Init, endpoint) == 24 && std::mem::offset_of!(Init, device) == 56);
    assert!(size_of::<Variant>() == 24 && size_of::<Uncompressed>() == 36);
    assert!(size_of::<Connection>() == 24 && size_of::<Descriptor>() == 40);
    assert!(size_of::<Registration>() == 1092);
};

#[repr(C)]
pub struct UnicodeString {
    pub bytes: u16,
    pub room: u16,
    pub text: *const u16,
}

#[repr(C)]
pub struct ObjectAttributes {
    pub size: u32,
    pub root: *mut c_void,
    pub name: *const UnicodeString,
    pub attributes: u32,
    pub security: *const c_void,
    pub quality: *const c_void,
}

pub const PAGE_READWRITE: u32 = 4;
pub const FILE_MAP_READ_WRITE: u32 = 6;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn CloseHandle(handle: *mut c_void) -> i32;
    pub fn CreateFileMappingW(
        file: *mut c_void,
        security: *const c_void,
        protect: u32,
        size_high: u32,
        size_low: u32,
        name: *const u16,
    ) -> *mut c_void;
    pub fn GetFileSizeEx(file: *mut c_void, size: *mut i64) -> i32;
    pub fn GetModuleFileNameW(module: *mut c_void, path: *mut u16, room: u32) -> u32;
    pub fn MapViewOfFile(section: *mut c_void, access: u32, high: u32, low: u32, size: usize) -> *mut c_void;
    pub fn UnmapViewOfFile(start: *const c_void) -> i32;
    pub fn VirtualLock(start: *const c_void, size: usize) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    pub fn CoTaskMemAlloc(size: usize) -> *mut c_void;
    pub fn CoTaskMemFree(start: *mut c_void);
    pub fn PropVariantClear(variant: *mut Variant) -> Hresult;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    /// Unlike CreateFileW it can refuse to wait for whoever holds an oplock on the file.
    pub fn NtOpenFile(
        file: *mut *mut c_void,
        access: u32,
        attributes: *const ObjectAttributes,
        status: *mut [usize; 2],
        share: u32,
        options: u32,
    ) -> i32;
}

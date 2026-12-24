// SPDX-License-Identifier: Apache-2.0
//! The minimum of CoreAudio/AudioServerPlugIn.h, AudioHardwareBase.h, CoreAudioBaseTypes.h
//! and CoreFoundation. `harness/harness.c` checks selectors, layouts and the order of
//! methods against the SDK headers: it is built with them and calls the finished driver.

use std::ffi::c_void;

pub type OsStatus = i32;
pub type ObjectId = u32;
pub type Boolean = u8;
pub type CfRef = *const c_void;

const fn cc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}
const fn err(code: &[u8; 4]) -> OsStatus {
    cc(code) as OsStatus
}

pub const OK: OsStatus = 0;
pub const ERR_UNKNOWN_PROPERTY: OsStatus = err(b"who?");
pub const ERR_BAD_SIZE: OsStatus = err(b"!siz");
pub const ERR_ILLEGAL: OsStatus = err(b"nope");
pub const ERR_BAD_OBJECT: OsStatus = err(b"!obj");
pub const ERR_UNSUPPORTED: OsStatus = err(b"unop");
pub const ERR_FORMAT: OsStatus = err(b"!dat");
/// Not 0x80004002 as on Windows: the value is from CFPlugInCOM.h.
pub const E_NOINTERFACE: OsStatus = 0x8000_0004_u32 as OsStatus;

pub const SCOPE_GLOBAL: u32 = cc(b"glob");
pub const SCOPE_INPUT: u32 = cc(b"inpt");
pub const SCOPE_OUTPUT: u32 = cc(b"outp");

pub const CLASS_OBJECT: u32 = cc(b"aobj");
pub const CLASS_PLUGIN: u32 = cc(b"aplg");
pub const CLASS_DEVICE: u32 = cc(b"adev");
pub const CLASS_STREAM: u32 = cc(b"astr");

/// Selectors `kAudio…Property…`.
pub mod prop {
    use super::cc;
    pub const BASE_CLASS: u32 = cc(b"bcls");
    pub const CLASS: u32 = cc(b"clas");
    pub const OWNER: u32 = cc(b"stdv");
    pub const NAME: u32 = cc(b"lnam");
    pub const MANUFACTURER: u32 = cc(b"lmak");
    pub const OWNED_OBJECTS: u32 = cc(b"ownd");
    pub const CUSTOM_PROPERTIES: u32 = cc(b"cust");

    pub const DEVICE_LIST: u32 = cc(b"dev#");
    pub const UID_TO_DEVICE: u32 = cc(b"uidd");
    pub const BOX_LIST: u32 = cc(b"box#");
    pub const UID_TO_BOX: u32 = cc(b"uidb");
    pub const CLOCK_LIST: u32 = cc(b"clk#");
    pub const UID_TO_CLOCK: u32 = cc(b"uidc");
    pub const RESOURCE_BUNDLE: u32 = cc(b"rsrc");

    pub const DEVICE_UID: u32 = cc(b"uid ");
    pub const MODEL_UID: u32 = cc(b"muid");
    pub const TRANSPORT: u32 = cc(b"tran");
    pub const RELATED_DEVICES: u32 = cc(b"akin");
    pub const CLOCK_DOMAIN: u32 = cc(b"clkd");
    pub const IS_ALIVE: u32 = cc(b"livn");
    pub const IS_RUNNING: u32 = cc(b"goin");
    pub const CAN_BE_DEFAULT: u32 = cc(b"dflt");
    pub const CAN_BE_SYSTEM: u32 = cc(b"sflt");
    /// A device and a stream have the same selector.
    pub const LATENCY: u32 = cc(b"ltnc");
    pub const STREAMS: u32 = cc(b"stm#");
    pub const CONTROLS: u32 = cc(b"ctrl");
    pub const SAFETY_OFFSET: u32 = cc(b"saft");
    pub const SAMPLE_RATE: u32 = cc(b"nsrt");
    pub const SAMPLE_RATES: u32 = cc(b"nsr#");
    pub const IS_HIDDEN: u32 = cc(b"hidn");
    pub const STEREO_CHANNELS: u32 = cc(b"dch2");
    pub const CHANNEL_LAYOUT: u32 = cc(b"srnd");
    pub const RESTORE_CONTROLS: u32 = cc(b"resc");
    pub const RESTORE_FORMATS: u32 = cc(b"resf");
    pub const ZERO_STAMP_PERIOD: u32 = cc(b"ring");
    pub const CLOCK_ALGORITHM: u32 = cc(b"clok");
    pub const CLOCK_IS_STABLE: u32 = cc(b"cstb");

    pub const IS_ACTIVE: u32 = cc(b"sact");
    pub const DIRECTION: u32 = cc(b"sdir");
    pub const TERMINAL: u32 = cc(b"term");
    pub const STARTING_CHANNEL: u32 = cc(b"schn");
    pub const VIRTUAL_FORMAT: u32 = cc(b"sfmt");
    pub const VIRTUAL_FORMATS: u32 = cc(b"sfma");
    pub const PHYSICAL_FORMAT: u32 = cc(b"pft ");
    pub const PHYSICAL_FORMATS: u32 = cc(b"pfta");
}

pub const TRANSPORT_VIRTUAL: u32 = cc(b"virt");
pub const CLOCK_RAW: u32 = cc(b"raww");
pub const TERMINAL_MICROPHONE: u32 = cc(b"micr");
pub const TERMINAL_LINE: u32 = cc(b"line");
pub const OP_READ_INPUT: u32 = cc(b"read");
pub const OP_WRITE_MIX: u32 = cc(b"rite");

pub const FORMAT_PCM: u32 = cc(b"lpcm");
/// kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, native byte order.
pub const FORMAT_FLOAT_PACKED: u32 = 1 | 8;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Address {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct StreamFormat {
    pub sample_rate: f64,
    pub format_id: u32,
    pub flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub bytes_per_frame: u32,
    pub channels: u32,
    pub bits: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ValueRange {
    pub min: f64,
    pub max: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RangedFormat {
    pub format: StreamFormat,
    pub rates: ValueRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ChannelDescription {
    pub label: u32,
    pub flags: u32,
    pub coordinates: [f32; 3],
}

/// AudioChannelLayout with two descriptions in place of the variable length array.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct StereoLayout {
    pub tag: u32,
    pub bitmap: u32,
    pub count: u32,
    pub channels: [ChannelDescription; 2],
}

#[repr(C)]
pub struct TimeStamp {
    pub sample_time: f64,
    pub host_time: u64,
    pub rate_scalar: f64,
    pub word_clock: u64,
    pub smpte: [u32; 6],
    pub flags: u32,
    pub reserved: u32,
}

#[repr(C)]
pub struct IoCycle {
    pub counter: u64,
    pub nominal_frames: u32,
    pub current: TimeStamp,
    pub input: TimeStamp,
    pub output: TimeStamp,
    pub main_ticks_per_frame: f64,
    pub device_ticks_per_frame: f64,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct UuidBytes(pub [u8; 16]);

pub const UUID_PLUGIN_TYPE: UuidBytes = UuidBytes(0x443ABAB8_E7B3_491A_B985_BEB9187030DB_u128.to_be_bytes());
pub const UUID_DRIVER_INTERFACE: UuidBytes =
    UuidBytes(0xEEA5773D_CC43_49F1_8E00_8F96E7D23B17_u128.to_be_bytes());
pub const UUID_IUNKNOWN: UuidBytes = UuidBytes(0x00000000_0000_0000_C000_000000000046_u128.to_be_bytes());

#[repr(C)]
pub struct Host {
    pub properties_changed: unsafe extern "C" fn(*const Host, ObjectId, u32, *const Address) -> OsStatus,
    _storage: [*const c_void; 3],
    _request_configuration_change: *const c_void,
}

/// AudioServerPlugInDriverRef: a pointer to a pointer to the method table.
pub type DriverRef = *const *const Driver;
type Pid = i32;

#[repr(C)]
pub struct Driver {
    pub reserved: *const c_void,
    pub query_interface: unsafe extern "C" fn(DriverRef, UuidBytes, *mut DriverRef) -> OsStatus,
    pub add_ref: unsafe extern "C" fn(DriverRef) -> u32,
    pub release: unsafe extern "C" fn(DriverRef) -> u32,
    pub initialize: unsafe extern "C" fn(DriverRef, *const Host) -> OsStatus,
    pub create_device: unsafe extern "C" fn(DriverRef, CfRef, *const c_void, *mut ObjectId) -> OsStatus,
    pub destroy_device: unsafe extern "C" fn(DriverRef, ObjectId) -> OsStatus,
    pub add_client: unsafe extern "C" fn(DriverRef, ObjectId, *const c_void) -> OsStatus,
    pub remove_client: unsafe extern "C" fn(DriverRef, ObjectId, *const c_void) -> OsStatus,
    pub perform_change: unsafe extern "C" fn(DriverRef, ObjectId, u64, *mut c_void) -> OsStatus,
    pub abort_change: unsafe extern "C" fn(DriverRef, ObjectId, u64, *mut c_void) -> OsStatus,
    pub has_property: unsafe extern "C" fn(DriverRef, ObjectId, Pid, *const Address) -> Boolean,
    pub is_settable: unsafe extern "C" fn(DriverRef, ObjectId, Pid, *const Address, *mut Boolean) -> OsStatus,
    pub get_size: unsafe extern "C" fn(
        DriverRef,
        ObjectId,
        Pid,
        *const Address,
        u32,
        *const c_void,
        *mut u32,
    ) -> OsStatus,
    pub get_data: unsafe extern "C" fn(
        DriverRef,
        ObjectId,
        Pid,
        *const Address,
        u32,
        *const c_void,
        u32,
        *mut u32,
        *mut c_void,
    ) -> OsStatus,
    pub set_data: unsafe extern "C" fn(
        DriverRef,
        ObjectId,
        Pid,
        *const Address,
        u32,
        *const c_void,
        u32,
        *const c_void,
    ) -> OsStatus,
    pub start_io: unsafe extern "C" fn(DriverRef, ObjectId, u32) -> OsStatus,
    pub stop_io: unsafe extern "C" fn(DriverRef, ObjectId, u32) -> OsStatus,
    pub zero_time_stamp:
        unsafe extern "C" fn(DriverRef, ObjectId, u32, *mut f64, *mut u64, *mut u64) -> OsStatus,
    pub will_do: unsafe extern "C" fn(DriverRef, ObjectId, u32, u32, *mut Boolean, *mut Boolean) -> OsStatus,
    pub begin_io: unsafe extern "C" fn(DriverRef, ObjectId, u32, u32, u32, *const IoCycle) -> OsStatus,
    pub do_io: unsafe extern "C" fn(
        DriverRef,
        ObjectId,
        ObjectId,
        u32,
        u32,
        u32,
        *const IoCycle,
        *mut c_void,
        *mut c_void,
    ) -> OsStatus,
    pub end_io: unsafe extern "C" fn(DriverRef, ObjectId, u32, u32, u32, *const IoCycle) -> OsStatus,
}

// SAFETY: the table never changes, its only raw pointer is always null.
unsafe impl Sync for Driver {}

#[repr(C)]
#[derive(Default)]
pub struct Timebase {
    pub numer: u32,
    pub denom: u32,
}

pub const CF_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFStringCreateWithBytes(
        allocator: CfRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: Boolean,
    ) -> CfRef;
    pub fn CFEqual(a: CfRef, b: CfRef) -> Boolean;
    pub fn CFRelease(object: CfRef);
    pub fn CFUUIDGetUUIDBytes(uuid: CfRef) -> UuidBytes;
}

unsafe extern "C" {
    pub fn mach_absolute_time() -> u64;
    pub fn mach_timebase_info(info: *mut Timebase) -> i32;
    /// os_unfair_lock: a struct of one u32, zero means "free".
    pub fn os_unfair_lock_lock(lock: *mut u32);
    pub fn os_unfair_lock_unlock(lock: *mut u32);
}

// The numbers come from sizeof/offsetof with the macOS 27.3 SDK, the same on arm64 and x86_64.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<Address>() == 12);
    assert!(size_of::<StreamFormat>() == 40 && offset_of!(StreamFormat, bits) == 32);
    assert!(size_of::<RangedFormat>() == 56 && offset_of!(RangedFormat, rates) == 40);
    assert!(size_of::<ChannelDescription>() == 20);
    assert!(size_of::<StereoLayout>() == 52 && offset_of!(StereoLayout, channels) == 12);
    assert!(size_of::<TimeStamp>() == 64 && offset_of!(TimeStamp, flags) == 56);
    assert!(size_of::<IoCycle>() == 224 && offset_of!(IoCycle, main_ticks_per_frame) == 208);
    assert!(offset_of!(IoCycle, input) == 80 && offset_of!(IoCycle, output) == 144);
    assert!(size_of::<Host>() == 40);
    assert!(size_of::<Driver>() == 184 && offset_of!(Driver, has_property) == 88);
    assert!(offset_of!(Driver, zero_time_stamp) == 144 && offset_of!(Driver, do_io) == 168);
};

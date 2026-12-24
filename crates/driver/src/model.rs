// SPDX-License-Identifier: Apache-2.0
//! The tree of objects: the plug-in, two devices, one stream in each. Whether a property
//! exists, how large it is and what it equals is decided by one function, `get`, so the
//! answers of HasProperty, GetPropertyDataSize and GetPropertyData cannot disagree.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::clock::PERIOD;
use crate::ffi::*;

/// The only rate. The HAL itself (AUHAL, AVAudioEngine) converts apps with another one,
/// as for any device with one rate, while a second rate would cost us a stop of IO for
/// everybody at every switch.
pub const SAMPLE_RATE: u32 = 48_000;

pub const PLUGIN: ObjectId = 1;

pub struct Device {
    pub id: ObjectId,
    pub stream: ObjectId,
    pub is_input: bool,
    name: &'static str,
    uid: &'static str,
    model_uid: &'static str,
    /// There is no hardware or DMA, so zero would do. A millisecond on Feed forgives the
    /// audio thread of the HAL a late wakeup: a late write is still ahead of the reading.
    safety_offset: u32,
    active: AtomicBool,
}

pub static DEVICES: [Device; 2] = [
    Device {
        id: 2,
        stream: 3,
        is_input: true,
        name: "Hitpad Microphone",
        uid: "HitpadMicrophone_UID",
        model_uid: "HitpadMicrophone_ModelUID",
        safety_offset: 0,
        active: AtomicBool::new(true),
    },
    Device {
        id: 4,
        stream: 5,
        is_input: false,
        name: "Hitpad Feed",
        uid: "HitpadFeed_UID",
        model_uid: "HitpadFeed_ModelUID",
        safety_offset: SAMPLE_RATE / 1000,
        active: AtomicBool::new(true),
    },
];

const FORMAT: StreamFormat = StreamFormat {
    sample_rate: SAMPLE_RATE as f64,
    format_id: FORMAT_PCM,
    flags: FORMAT_FLOAT_PACKED,
    bytes_per_packet: 8,
    frames_per_packet: 1,
    bytes_per_frame: 8,
    channels: 2,
    bits: 32,
    reserved: 0,
};
const RATES: ValueRange = ValueRange { min: SAMPLE_RATE as f64, max: SAMPLE_RATE as f64 };

const fn speaker(label: u32) -> ChannelDescription {
    ChannelDescription { label, flags: 0, coordinates: [0.0; 3] }
}
/// Tag 0: the channels are described one by one, labels 1 and 2 mean left and right.
const LAYOUT: StereoLayout = StereoLayout { tag: 0, bitmap: 0, count: 2, channels: [speaker(1), speaker(2)] };

pub enum Value {
    U32(u32),
    F64(f64),
    Text(&'static str),
    /// Up to two ids: there are no longer lists here.
    Ids([ObjectId; 2], usize),
    Channels([u32; 2]),
    Layout(StereoLayout),
    Format(StreamFormat),
    Formats(RangedFormat),
    Rates(ValueRange),
}

const NONE: Value = Value::Ids([0; 2], 0);
const fn one(id: ObjectId) -> Value {
    Value::Ids([id, 0], 1)
}

pub enum Object {
    Plugin,
    Device(usize, &'static Device),
    Stream(&'static Device),
}

pub fn find(id: ObjectId) -> Option<Object> {
    if id == PLUGIN {
        return Some(Object::Plugin);
    }
    DEVICES.iter().enumerate().find_map(|(index, device)| match id {
        _ if id == device.id => Some(Object::Device(index, device)),
        _ if id == device.stream => Some(Object::Stream(device)),
        _ => None,
    })
}

pub fn get(object: &Object, address: &Address, is_running: impl Fn(usize) -> bool) -> Option<Value> {
    match object {
        Object::Plugin => plugin(address.selector),
        Object::Device(index, device) => device.get(address, || is_running(*index)),
        Object::Stream(device) => device.stream(address.selector),
    }
}

fn plugin(selector: u32) -> Option<Value> {
    let [microphone, feed] = &DEVICES;
    Some(match selector {
        prop::BASE_CLASS => Value::U32(CLASS_OBJECT),
        prop::CLASS => Value::U32(CLASS_PLUGIN),
        prop::OWNER => Value::U32(0),
        prop::MANUFACTURER => Value::Text("Asterfield"),
        prop::OWNED_OBJECTS | prop::DEVICE_LIST => Value::Ids([microphone.id, feed.id], 2),
        prop::BOX_LIST | prop::CLOCK_LIST | prop::CUSTOM_PROPERTIES => NONE,
        // The real answer depends on the UID in the qualifier, `translate` puts it in.
        prop::UID_TO_DEVICE | prop::UID_TO_BOX | prop::UID_TO_CLOCK => Value::U32(0),
        // An empty path: the resources are in the bundle itself.
        prop::RESOURCE_BUNDLE => Value::Text(""),
        _ => return None,
    })
}

impl Device {
    fn get(&self, address: &Address, is_running: impl Fn() -> bool) -> Option<Value> {
        let own_scope = if self.is_input { SCOPE_INPUT } else { SCOPE_OUTPUT };
        let other_scope = if self.is_input { SCOPE_OUTPUT } else { SCOPE_INPUT };
        let here = address.scope == own_scope || address.scope == SCOPE_GLOBAL;
        let sided = here || address.scope == other_scope;
        Some(match address.selector {
            prop::BASE_CLASS => Value::U32(CLASS_OBJECT),
            prop::CLASS => Value::U32(CLASS_DEVICE),
            prop::OWNER => Value::U32(PLUGIN),
            prop::NAME => Value::Text(self.name),
            prop::MANUFACTURER => Value::Text("Asterfield"),
            prop::DEVICE_UID => Value::Text(self.uid),
            prop::MODEL_UID => Value::Text(self.model_uid),
            prop::TRANSPORT => Value::U32(TRANSPORT_VIRTUAL),
            prop::OWNED_OBJECTS | prop::STREAMS if here => one(self.stream),
            prop::OWNED_OBJECTS | prop::STREAMS | prop::CONTROLS => NONE,
            // The second device is not named: otherwise browsers take the hidden Feed for the
            // speakers of this microphone and turn echo cancellation on for it.
            prop::RELATED_DEVICES => one(self.id),
            // Any common nonzero number: the devices really do share a clock.
            prop::CLOCK_DOMAIN => Value::U32(u32::from_be_bytes(*b"hitp")),
            prop::IS_ALIVE => Value::U32(1),
            prop::IS_RUNNING => Value::U32(is_running().into()),
            prop::IS_HIDDEN => Value::U32((!self.is_input).into()),
            prop::CAN_BE_DEFAULT if sided => Value::U32((self.is_input && here).into()),
            // This is about the output of system sounds, neither device needs it.
            prop::CAN_BE_SYSTEM | prop::LATENCY if sided => Value::U32(0),
            prop::SAFETY_OFFSET if sided => Value::U32(if here { self.safety_offset } else { 0 }),
            prop::STEREO_CHANNELS if here => Value::Channels([1, 2]),
            prop::CHANNEL_LAYOUT if here => Value::Layout(LAYOUT),
            prop::SAMPLE_RATE => Value::F64(SAMPLE_RATE.into()),
            prop::SAMPLE_RATES => Value::Rates(RATES),
            prop::ZERO_STAMP_PERIOD => Value::U32(PERIOD),
            // The stamps are computed exactly. Smoothing would pull the two timelines apart.
            prop::CLOCK_ALGORITHM => Value::U32(CLOCK_RAW),
            prop::CLOCK_IS_STABLE => Value::U32(1),
            // There are no controls and no second format, nothing to restore after a reboot.
            prop::RESTORE_CONTROLS | prop::RESTORE_FORMATS => Value::U32(0),
            _ => return None,
        })
    }

    fn stream(&self, selector: u32) -> Option<Value> {
        Some(match selector {
            prop::BASE_CLASS => Value::U32(CLASS_OBJECT),
            prop::CLASS => Value::U32(CLASS_STREAM),
            prop::OWNER => Value::U32(self.id),
            prop::OWNED_OBJECTS => NONE,
            prop::NAME => Value::Text(self.name),
            prop::IS_ACTIVE => Value::U32(self.active.load(Relaxed).into()),
            prop::DIRECTION => Value::U32(self.is_input.into()),
            prop::TERMINAL => Value::U32(if self.is_input { TERMINAL_MICROPHONE } else { TERMINAL_LINE }),
            prop::STARTING_CHANNEL => Value::U32(1),
            prop::LATENCY => Value::U32(0),
            prop::VIRTUAL_FORMAT | prop::PHYSICAL_FORMAT => Value::Format(FORMAT),
            prop::VIRTUAL_FORMATS | prop::PHYSICAL_FORMATS => {
                Value::Formats(RangedFormat { format: FORMAT, rates: RATES })
            }
            _ => return None,
        })
    }
}

/// The rate and the format are declared settable although there is one option: many
/// programs set them unconditionally and take a refusal for a broken device.
pub fn is_settable(object: &Object, selector: u32) -> bool {
    match object {
        Object::Plugin => false,
        Object::Device(..) => selector == prop::SAMPLE_RATE,
        Object::Stream(_) => {
            matches!(selector, prop::IS_ACTIVE | prop::VIRTUAL_FORMAT | prop::PHYSICAL_FORMAT)
        }
    }
}

/// True in the answer means that the value changed and this must be reported.
///
/// # Safety
/// `data` points to `size` readable bytes.
pub unsafe fn set(object: &Object, selector: u32, size: u32, data: *const c_void) -> Result<bool, OsStatus> {
    match (object, selector) {
        (Object::Device(..), prop::SAMPLE_RATE) => {
            // SAFETY: the condition of the function.
            let rate: f64 = unsafe { read(size, data)? };
            if rate == f64::from(SAMPLE_RATE) { Ok(false) } else { Err(ERR_ILLEGAL) }
        }
        (Object::Stream(_), prop::VIRTUAL_FORMAT | prop::PHYSICAL_FORMAT) => {
            // SAFETY: the condition of the function.
            let format: StreamFormat = unsafe { read(size, data)? };
            if (StreamFormat { reserved: 0, ..format }) == FORMAT { Ok(false) } else { Err(ERR_FORMAT) }
        }
        (Object::Stream(device), prop::IS_ACTIVE) => {
            // SAFETY: the condition of the function.
            let active = unsafe { read::<u32>(size, data)? } != 0;
            Ok(device.active.swap(active, Relaxed) != active)
        }
        _ => Err(ERR_ILLEGAL),
    }
}

/// # Safety
/// `data` points to `size` readable bytes, any bits are valid for `T`.
unsafe fn read<T: Copy>(size: u32, data: *const c_void) -> Result<T, OsStatus> {
    if size as usize != size_of::<T>() {
        return Err(ERR_BAD_SIZE);
    }
    // SAFETY: the size is checked, no alignment is required.
    Ok(unsafe { data.cast::<T>().read_unaligned() })
}

/// The device by the UID in the qualifier. 0 if there is none: that is not an error.
///
/// # Safety
/// `data` points to `size` readable bytes with a CFStringRef in them.
pub unsafe fn translate(size: u32, data: *const c_void) -> Result<Value, OsStatus> {
    if data.is_null() {
        return Err(ERR_BAD_SIZE);
    }
    // SAFETY: the condition of the function.
    let wanted: CfRef = unsafe { read(size, data)? };
    let found = DEVICES.iter().find(|device| {
        let uid = cf_string(device.uid);
        if uid.is_null() || wanted.is_null() {
            return false;
        }
        // SAFETY: both references are live and non-null. Ours is released exactly once.
        unsafe {
            let same = CFEqual(uid, wanted) != 0;
            CFRelease(uid);
            same
        }
    });
    Ok(Value::U32(found.map_or(0, |device| device.id)))
}

/// A new string every time: by the rules of CoreAudio the receiver releases it.
fn cf_string(text: &str) -> CfRef {
    // SAFETY: the pointer and length come from a live &str, it is UTF-8.
    unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, CF_UTF8, 0) }
}

impl Value {
    pub fn size(&self) -> u32 {
        let bytes = match self {
            Value::U32(_) => size_of::<u32>(),
            Value::F64(_) => size_of::<f64>(),
            Value::Text(_) => size_of::<CfRef>(),
            Value::Ids(_, count) => count * size_of::<ObjectId>(),
            Value::Channels(_) => size_of::<[u32; 2]>(),
            Value::Layout(_) => size_of::<StereoLayout>(),
            Value::Format(_) => size_of::<StreamFormat>(),
            Value::Formats(_) => size_of::<RangedFormat>(),
            Value::Rates(_) => size_of::<ValueRange>(),
        };
        bytes as u32
    }

    /// How many bytes were written. A list goes into a small buffer in part, in whole
    /// elements, the rest with an error: Apple's example does the same.
    ///
    /// # Safety
    /// `out` points to `capacity` writable bytes.
    pub unsafe fn write(&self, out: *mut c_void, capacity: u32) -> Result<u32, OsStatus> {
        // SAFETY: the condition of the function. `item` and `list` stay within capacity.
        unsafe {
            match self {
                Value::U32(v) => item(v, out, capacity),
                Value::F64(v) => item(v, out, capacity),
                Value::Channels(v) => item(v, out, capacity),
                Value::Layout(v) => item(v, out, capacity),
                Value::Format(v) => item(v, out, capacity),
                Value::Ids(ids, count) => Ok(list(ids.get(..*count).unwrap_or(ids), out, capacity)),
                Value::Formats(v) => Ok(list(&[*v], out, capacity)),
                Value::Rates(v) => Ok(list(&[*v], out, capacity)),
                // Check before creating the string, or it leaks when there is no room.
                Value::Text(_) if capacity < self.size() => Err(ERR_BAD_SIZE),
                Value::Text(text) => item(&cf_string(text), out, capacity),
            }
        }
    }
}

/// # Safety
/// `out` points to `capacity` writable bytes.
unsafe fn item<T: Copy>(value: &T, out: *mut c_void, capacity: u32) -> Result<u32, OsStatus> {
    if (capacity as usize) < size_of::<T>() {
        return Err(ERR_BAD_SIZE);
    }
    // SAFETY: the room is checked, no alignment is required.
    unsafe { out.cast::<T>().write_unaligned(*value) };
    Ok(size_of::<T>() as u32)
}

/// # Safety
/// `out` points to `capacity` writable bytes.
unsafe fn list<T: Copy>(items: &[T], out: *mut c_void, capacity: u32) -> u32 {
    let mut written = 0;
    for value in items {
        // SAFETY: `item` writes only if the element fits into what is left.
        match unsafe { item(value, out.wrapping_byte_add(written as usize), capacity - written) } {
            Ok(size) => written += size,
            Err(_) => break,
        }
    }
    written
}

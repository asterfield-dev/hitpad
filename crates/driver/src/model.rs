//! Дерево объектов: плагин, два устройства, по потоку в каждом. Есть ли свойство,
//! сколько оно занимает и чему равно, решает одна функция `get`, поэтому ответы
//! HasProperty, GetPropertyDataSize и GetPropertyData не могут разойтись.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::clock::PERIOD;
use crate::ffi::*;

/// Единственная частота. Приложения с другой пересчитывает сам HAL (AUHAL,
/// AVAudioEngine), как для любых устройств с одной частотой, а нам вторая частота
/// стоила бы остановки IO у всех при каждом переключении.
pub const SAMPLE_RATE: u32 = 48_000;

pub const PLUGIN: ObjectId = 1;

pub struct Device {
    pub id: ObjectId,
    pub stream: ObjectId,
    pub is_input: bool,
    name: &'static str,
    uid: &'static str,
    model_uid: &'static str,
    /// Железа и DMA нет, поэтому хватило бы нуля. Миллисекунда у Feed прощает
    /// аудиопотоку HAL позднее пробуждение: опоздавшая запись всё ещё впереди чтения.
    safety_offset: u32,
    active: AtomicBool,
}

pub static DEVICES: [Device; 2] = [
    Device {
        id: 2,
        stream: 3,
        is_input: true,
        name: "Kvak Microphone",
        uid: "KvakMicrophone_UID",
        model_uid: "KvakMicrophone_ModelUID",
        safety_offset: 0,
        active: AtomicBool::new(true),
    },
    Device {
        id: 4,
        stream: 5,
        is_input: false,
        name: "Kvak Feed",
        uid: "KvakFeed_UID",
        model_uid: "KvakFeed_ModelUID",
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
/// Тег 0: каналы описаны поштучно, метки 1 и 2 означают левый и правый.
const LAYOUT: StereoLayout = StereoLayout { tag: 0, bitmap: 0, count: 2, channels: [speaker(1), speaker(2)] };

pub enum Value {
    U32(u32),
    F64(f64),
    Text(&'static str),
    /// До двух идентификаторов: длиннее списков здесь нет.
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
        // Настоящий ответ зависит от UID в квалификаторе, его подставляет `translate`.
        prop::UID_TO_DEVICE | prop::UID_TO_BOX | prop::UID_TO_CLOCK => Value::U32(0),
        // Пустой путь: ресурсы лежат в самом бандле.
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
            // Второе устройство не называем: иначе браузеры примут скрытый Feed за
            // динамики этого микрофона и включат на нём подавление эха.
            prop::RELATED_DEVICES => one(self.id),
            // Любое общее ненулевое число: часы у устройств действительно одни.
            prop::CLOCK_DOMAIN => Value::U32(u32::from_be_bytes(*b"kvak")),
            prop::IS_ALIVE => Value::U32(1),
            prop::IS_RUNNING => Value::U32(is_running().into()),
            prop::IS_HIDDEN => Value::U32((!self.is_input).into()),
            prop::CAN_BE_DEFAULT if sided => Value::U32((self.is_input && here).into()),
            // Это про вывод системных звуков, ни одному из устройств он не нужен.
            prop::CAN_BE_SYSTEM | prop::LATENCY if sided => Value::U32(0),
            prop::SAFETY_OFFSET if sided => Value::U32(if here { self.safety_offset } else { 0 }),
            prop::STEREO_CHANNELS if here => Value::Channels([1, 2]),
            prop::CHANNEL_LAYOUT if here => Value::Layout(LAYOUT),
            prop::SAMPLE_RATE => Value::F64(SAMPLE_RATE.into()),
            prop::SAMPLE_RATES => Value::Rates(RATES),
            prop::ZERO_STAMP_PERIOD => Value::U32(PERIOD),
            // Отметки вычислены точно. Сглаживание развело бы шкалы двух устройств.
            prop::CLOCK_ALGORITHM => Value::U32(CLOCK_RAW),
            prop::CLOCK_IS_STABLE => Value::U32(1),
            // Ручек и второго формата нет, восстанавливать после перезагрузки нечего.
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

/// Частота и формат объявлены изменяемыми, хотя вариант один: многие программы ставят
/// их безусловно и считают отказ поломкой устройства.
pub fn is_settable(object: &Object, selector: u32) -> bool {
    match object {
        Object::Plugin => false,
        Object::Device(..) => selector == prop::SAMPLE_RATE,
        Object::Stream(_) => {
            matches!(selector, prop::IS_ACTIVE | prop::VIRTUAL_FORMAT | prop::PHYSICAL_FORMAT)
        }
    }
}

/// Истина в ответе означает, что значение изменилось и о нём надо сообщить.
///
/// # Safety
/// `data` указывает на `size` читаемых байт.
pub unsafe fn set(object: &Object, selector: u32, size: u32, data: *const c_void) -> Result<bool, OsStatus> {
    match (object, selector) {
        (Object::Device(..), prop::SAMPLE_RATE) => {
            // SAFETY: условие функции.
            let rate: f64 = unsafe { read(size, data)? };
            if rate == f64::from(SAMPLE_RATE) { Ok(false) } else { Err(ERR_ILLEGAL) }
        }
        (Object::Stream(_), prop::VIRTUAL_FORMAT | prop::PHYSICAL_FORMAT) => {
            // SAFETY: условие функции.
            let format: StreamFormat = unsafe { read(size, data)? };
            if (StreamFormat { reserved: 0, ..format }) == FORMAT { Ok(false) } else { Err(ERR_FORMAT) }
        }
        (Object::Stream(device), prop::IS_ACTIVE) => {
            // SAFETY: условие функции.
            let active = unsafe { read::<u32>(size, data)? } != 0;
            Ok(device.active.swap(active, Relaxed) != active)
        }
        _ => Err(ERR_ILLEGAL),
    }
}

/// # Safety
/// `data` указывает на `size` читаемых байт, для `T` годятся любые биты.
unsafe fn read<T: Copy>(size: u32, data: *const c_void) -> Result<T, OsStatus> {
    if size as usize != size_of::<T>() {
        return Err(ERR_BAD_SIZE);
    }
    // SAFETY: размер проверен, выравнивание не требуется.
    Ok(unsafe { data.cast::<T>().read_unaligned() })
}

/// Устройство по UID из квалификатора; 0, если такого нет: это не ошибка.
///
/// # Safety
/// `data` указывает на `size` читаемых байт, внутри которых CFStringRef.
pub unsafe fn translate(size: u32, data: *const c_void) -> Result<Value, OsStatus> {
    if data.is_null() {
        return Err(ERR_BAD_SIZE);
    }
    // SAFETY: условие функции.
    let wanted: CfRef = unsafe { read(size, data)? };
    let found = DEVICES.iter().find(|device| {
        let uid = cf_string(device.uid);
        if uid.is_null() || wanted.is_null() {
            return false;
        }
        // SAFETY: обе ссылки живые и ненулевые; свою освобождаем ровно один раз.
        unsafe {
            let same = CFEqual(uid, wanted) != 0;
            CFRelease(uid);
            same
        }
    });
    Ok(Value::U32(found.map_or(0, |device| device.id)))
}

/// Новая строка каждый раз: по правилам CoreAudio её освобождает получатель.
fn cf_string(text: &str) -> CfRef {
    // SAFETY: указатель и длина от живого &str, он в UTF-8.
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

    /// Сколько байт записано. Списки в маленький буфер отдаются частично, целыми
    /// элементами, остальное с ошибкой: так делает и пример Apple.
    ///
    /// # Safety
    /// `out` указывает на `capacity` байт, доступных для записи.
    pub unsafe fn write(&self, out: *mut c_void, capacity: u32) -> Result<u32, OsStatus> {
        // SAFETY: условие функции; `item` и `list` не выходят за capacity.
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
                // Проверка до создания строки, иначе при нехватке места она утечёт.
                Value::Text(_) if capacity < self.size() => Err(ERR_BAD_SIZE),
                Value::Text(text) => item(&cf_string(text), out, capacity),
            }
        }
    }
}

/// # Safety
/// `out` указывает на `capacity` байт, доступных для записи.
unsafe fn item<T: Copy>(value: &T, out: *mut c_void, capacity: u32) -> Result<u32, OsStatus> {
    if (capacity as usize) < size_of::<T>() {
        return Err(ERR_BAD_SIZE);
    }
    // SAFETY: место проверено, выравнивание не требуется.
    unsafe { out.cast::<T>().write_unaligned(*value) };
    Ok(size_of::<T>() as u32)
}

/// # Safety
/// `out` указывает на `capacity` байт, доступных для записи.
unsafe fn list<T: Copy>(items: &[T], out: *mut c_void, capacity: u32) -> u32 {
    let mut written = 0;
    for value in items {
        // SAFETY: `item` пишет, только если элемент помещается в остаток.
        match unsafe { item(value, out.wrapping_byte_add(written as usize), capacity - written) } {
            Ok(size) => written += size,
            Err(_) => break,
        }
    }
    written
}

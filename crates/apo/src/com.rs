//! The object Windows talks to: a class factory and the interfaces of an APO.
//!
//! One rule goes through all of it: an error here can cost a person the microphone, so whatever
//! is wrong with our own part, the answer to Windows is "fine", and the effect passes the voice
//! through as it is.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::mem::offset_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::*};

use kvak_dsp::link::{ENDPOINT_EFFECT, Memory, Mouth, Place, RAW_EFFECT, SIZE, STREAM_EFFECT, Stream};

use crate::effect::{self, Ear, Format, Sample};
use crate::sys::*;

/// What keeps the DLL loaded: objects and factories.
static ALIVE: AtomicU32 = AtomicU32::new(0);
static MODULE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: *mut c_void, reason: u32, _: *mut c_void) -> i32 {
    const PROCESS_ATTACH: u32 = 1;
    if reason == PROCESS_ATTACH {
        MODULE.store(module, Relaxed);
    }
    1
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> Hresult {
    if ALIVE.load(Acquire) == 0 { S_OK } else { S_FALSE }
}

/// # Safety
/// The pointers are those of COM.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    class: *const Guid,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> Hresult {
    if class.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null, and COM gives pointers to whole values.
    unsafe {
        *out = null_mut();
        let factory = match *class {
            class if class == Guid::new(STREAM_EFFECT) => &STREAM_FACTORY,
            class if class == Guid::new(RAW_EFFECT) => &RAW_FACTORY,
            class if class == Guid::new(ENDPOINT_EFFECT) => &ENDPOINT_FACTORY,
            _ => return CLASS_E_CLASSNOTAVAILABLE,
        };
        factory_query(std::ptr::from_ref(factory).cast_mut().cast(), iid, out)
    }
}

// ---- The factory ----

/// Lives in the DLL itself, so counting only keeps the DLL loaded.
#[repr(C)]
struct Factory {
    table: &'static ClassFactory,
    place: Place,
}

static STREAM_FACTORY: Factory = Factory { table: &FACTORY, place: Place::Stream };
static RAW_FACTORY: Factory = Factory { table: &FACTORY, place: Place::Raw };
static ENDPOINT_FACTORY: Factory = Factory { table: &FACTORY, place: Place::Endpoint };

static FACTORY: ClassFactory = ClassFactory {
    unknown: Unknown { query_interface: factory_query, add_ref: factory_add_ref, release: factory_release },
    create_instance: factory_create,
    lock_server: factory_lock,
};

unsafe extern "system" fn factory_query(
    this: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> Hresult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM gives pointers to whole values.
    unsafe {
        *out = null_mut();
        if *iid != IID_UNKNOWN && *iid != IID_CLASS_FACTORY {
            return E_NOINTERFACE;
        }
        *out = this;
    }
    ALIVE.fetch_add(1, AcqRel);
    S_OK
}

unsafe extern "system" fn factory_add_ref(_: *mut c_void) -> u32 {
    ALIVE.fetch_add(1, AcqRel);
    2
}

unsafe extern "system" fn factory_release(_: *mut c_void) -> u32 {
    ALIVE.fetch_sub(1, AcqRel);
    1
}

unsafe extern "system" fn factory_lock(_: *mut c_void, lock: i32) -> Hresult {
    if lock != 0 {
        ALIVE.fetch_add(1, AcqRel);
    } else {
        ALIVE.fetch_sub(1, AcqRel);
    }
    S_OK
}

/// `outer`: the audio engine wraps every APO into an object of its own.
unsafe extern "system" fn factory_create(
    this: *mut c_void,
    outer: *mut c_void,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> Hresult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is one of the two factories. The new object is written whole before
    // anybody sees it.
    unsafe {
        *out = null_mut();
        // The rule of COM: an object with an outer one shows only its own IUnknown at first.
        if !outer.is_null() && *iid != IID_UNKNOWN {
            return CLASS_E_NOAGGREGATION;
        }
        let object = CoTaskMemAlloc(size_of::<Effect>()).cast::<Effect>();
        if object.is_null() {
            return E_OUTOFMEMORY;
        }
        object.write(Effect::new((*this.cast::<Factory>()).place));
        (*object).outer = if outer.is_null() { object.cast() } else { outer };
        ALIVE.fetch_add(1, AcqRel);
        let result = inner_query(object.cast(), iid, out);
        inner_release(object.cast());
        result
    }
}

// ---- The object ----

/// Every interface is a field with a table of functions. A pointer to an interface is the
/// address of its field.
#[repr(C)]
struct Effect {
    inner: &'static Unknown,
    object: &'static Object,
    rt: &'static ObjectRt,
    configuration: &'static Configuration,
    effects: &'static Effects2,
    /// Whoever counts the references: the outer object, or `inner`.
    outer: *mut c_void,
    count: AtomicU32,
    initialized: AtomicBool,
    locked: AtomicBool,
    place: Place,
    /// Windows calls Initialize, LockForProcess, APOProcess and UnlockForProcess one after
    /// another, never at once. The other functions do not come here.
    state: UnsafeCell<State>,
}

struct State {
    endpoint: Option<Name>,
    raw: bool,
    /// What a block looks like. Known from LockForProcess to UnlockForProcess.
    frame_bytes: usize,
    max_frames: usize,
    /// Set if we know how to add a sound to this format and the memory is there.
    voice: Option<Voice>,
}

struct Voice {
    format: Format,
    mouth: Mouth<'static>,
    ear: Ear,
    /// The memory `mouth` looks into.
    view: *mut c_void,
}

/// "{0a1b...}", 38 characters.
type Name = [u16; 38];

impl Effect {
    fn new(place: Place) -> Self {
        Self {
            inner: &INNER,
            object: &OBJECT,
            rt: &OBJECT_RT,
            configuration: &CONFIGURATION,
            effects: &EFFECTS,
            outer: null_mut(),
            count: AtomicU32::new(1),
            initialized: AtomicBool::new(false),
            locked: AtomicBool::new(false),
            place,
            state: UnsafeCell::new(State {
                endpoint: None,
                raw: false,
                frame_bytes: 0,
                max_frames: 0,
                voice: None,
            }),
        }
    }
}

/// The object around the interface `$field`.
macro_rules! effect {
    ($this:expr, $field:ident) => {
        $this.byte_sub(offset_of!(Effect, $field)).cast::<Effect>()
    };
}

static INNER: Unknown =
    Unknown { query_interface: inner_query, add_ref: inner_add_ref, release: inner_release };

unsafe extern "system" fn inner_query(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> Hresult {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the start of an `Effect`, the rest are whole values from COM.
    unsafe {
        let offset = match *iid {
            iid if iid == IID_UNKNOWN => offset_of!(Effect, inner),
            iid if iid == IID_OBJECT => offset_of!(Effect, object),
            iid if iid == IID_OBJECT_RT => offset_of!(Effect, rt),
            iid if iid == IID_CONFIGURATION => offset_of!(Effect, configuration),
            iid if iid == IID_EFFECTS || iid == IID_EFFECTS_2 => offset_of!(Effect, effects),
            _ => {
                *out = null_mut();
                return E_NOINTERFACE;
            }
        };
        let found = this.byte_add(offset);
        *out = found;
        // Through the found interface: all but our own IUnknown are counted by the outer object.
        ((**found.cast::<*const Unknown>()).add_ref)(found);
    }
    S_OK
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is the start of a living `Effect`.
    unsafe { (*this.cast::<Effect>()).count.fetch_add(1, AcqRel) }.wrapping_add(1)
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    let object = this.cast::<Effect>();
    // SAFETY: `this` is the start of a living `Effect`. The last one to leave frees it.
    unsafe {
        let left = (*object).count.fetch_sub(1, AcqRel).wrapping_sub(1);
        if left == 0 {
            close(&mut *(*object).state.get());
            CoTaskMemFree(this);
            ALIVE.fetch_sub(1, AcqRel);
        }
        left
    }
}

/// IUnknown of the interface in `$field`: hands everything over to the outer object.
macro_rules! delegate {
    ($field:ident) => {{
        unsafe extern "system" fn query(
            this: *mut c_void,
            iid: *const Guid,
            out: *mut *mut c_void,
        ) -> Hresult {
            // SAFETY: `this` is the field of a living `Effect`, and `outer` outlives it.
            unsafe {
                let outer = (*effect!(this, $field)).outer;
                ((**outer.cast::<*const Unknown>()).query_interface)(outer, iid, out)
            }
        }
        unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
            // SAFETY: as above.
            unsafe {
                let outer = (*effect!(this, $field)).outer;
                ((**outer.cast::<*const Unknown>()).add_ref)(outer)
            }
        }
        unsafe extern "system" fn release(this: *mut c_void) -> u32 {
            // SAFETY: as above.
            unsafe {
                let outer = (*effect!(this, $field)).outer;
                ((**outer.cast::<*const Unknown>()).release)(outer)
            }
        }
        Unknown { query_interface: query, add_ref, release }
    }};
}

// ---- IAudioProcessingObject ----

static OBJECT: Object = Object {
    unknown: delegate!(object),
    reset,
    get_latency,
    get_registration_properties,
    initialize,
    is_input_format_supported: is_format_supported,
    is_output_format_supported: is_format_supported,
    get_input_channel_count,
};

unsafe extern "system" fn reset(_: *mut c_void) -> Hresult {
    S_OK
}

unsafe extern "system" fn get_latency(_: *mut c_void, latency: *mut i64) -> Hresult {
    if latency.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null.
    unsafe { *latency = 0 };
    S_OK
}

unsafe extern "system" fn get_registration_properties(
    this: *mut c_void,
    out: *mut *mut Registration,
) -> Hresult {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the field of a living `Effect`, the memory is written whole.
    unsafe {
        let class = Guid::new(match (*effect!(this, object)).place {
            Place::Stream => STREAM_EFFECT,
            Place::Raw => RAW_EFFECT,
            Place::Endpoint => ENDPOINT_EFFECT,
        });
        *out = CoTaskMemAlloc(size_of::<Registration>()).cast();
        if (*out).is_null() {
            return E_OUTOFMEMORY;
        }
        (*out).write(Registration {
            class,
            flags: REG_FLAGS,
            name: wide(b"kvak"),
            copyright: wide(b"Apache-2.0"),
            major: 1,
            minor: 0,
            min_inputs: 1,
            max_inputs: 1,
            min_outputs: 1,
            max_outputs: 1,
            max_instances: u32::MAX,
            interfaces: 1,
            interface: IID_OBJECT,
        });
    }
    S_OK
}

fn wide(text: &[u8]) -> [u16; 256] {
    let mut out = [0; 256];
    for (to, &from) in out.iter_mut().zip(text) {
        *to = from as u16;
    }
    out
}

/// Never refuses. What it does not understand makes the effect pass the voice through.
unsafe extern "system" fn initialize(this: *mut c_void, size: u32, data: *const u8) -> Hresult {
    // SAFETY: `this` is the field of a living `Effect`; Windows calls this before anything that
    // uses the state. `data` has `size` bytes, and its beginning says the same.
    unsafe {
        let effect = &*effect!(this, object);
        if effect.initialized.swap(true, AcqRel) {
            return APOERR_ALREADY_INITIALIZED;
        }
        let state = &mut *effect.state.get();
        if data.is_null() || size < 4 || data.cast::<u32>().read_unaligned() != size {
            return S_OK;
        }
        const V1: usize = offset_of!(Init, device);
        let (endpoint, mode, discovery) = match size as usize {
            V1 => ((*data.cast::<Init>()).endpoint, None, 0),
            n if n == size_of::<Init>() => {
                let init = &*data.cast::<Init>();
                (init.endpoint, Some(init.mode), init.discovery)
            }
            n if n == size_of::<Init3>() => {
                let init = &*data.cast::<Init3>();
                (init.endpoint, Some(init.mode), init.discovery)
            }
            _ => return S_OK,
        };
        state.raw = mode == Some(MODE_RAW);
        // For discovery Windows only wants to know which effects there are.
        if discovery == 0 && !endpoint.is_null() {
            state.endpoint = endpoint_name(endpoint);
        }
    }
    S_OK
}

unsafe fn endpoint_name(store: *mut c_void) -> Option<Name> {
    let mut value = Variant::EMPTY;
    // SAFETY: `store` is a living IPropertyStore. A string in the value ends with a zero, and
    // reading stops there.
    unsafe {
        let table = &**store.cast::<*const PropertyStore>();
        if (table.get_value)(store, &ENDPOINT_GUID, &mut value) < 0 {
            return None;
        }
        let text = value.value[0] as *const u16;
        let mut name = None;
        if value.kind == Variant::STRING && !text.is_null() {
            let mut copy: Name = [0; 38];
            let mut length = 0;
            for to in &mut copy {
                *to = *text.add(length);
                if *to == 0 {
                    break;
                }
                length += 1;
            }
            // Only what a GUID is made of: the name becomes a part of a path.
            let sane = |&x: &u16| {
                x < 128 && matches!(x as u8, b'{' | b'}' | b'-' | b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F')
            };
            if length == copy.len() && *text.add(length) == 0 && copy.iter().all(sane) {
                name = Some(copy);
            }
        }
        PropVariantClear(&mut value);
        name
    }
}

/// Any format is fine as long as it is the same on both sides.
unsafe extern "system" fn is_format_supported(
    _: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    supported: *mut *mut c_void,
) -> Hresult {
    if requested.is_null() || supported.is_null() {
        return E_POINTER;
    }
    // SAFETY: the formats are living IAudioMediaType, `opposite` may be null.
    unsafe {
        *supported = null_mut();
        let Some(wanted) = uncompressed(requested) else { return APOERR_FORMAT_NOT_SUPPORTED };
        let (answer, result) = match uncompressed(opposite) {
            Some(other) if !same(&wanted, &other) => (opposite, S_FALSE),
            _ => (requested, S_OK),
        };
        ((**answer.cast::<*const Unknown>()).add_ref)(answer);
        *supported = answer;
        result
    }
}

unsafe fn uncompressed(media: *mut c_void) -> Option<Uncompressed> {
    if media.is_null() {
        return None;
    }
    let mut format = Uncompressed {
        kind: IID_UNKNOWN,
        channels: 0,
        container_bytes: 0,
        valid_bits: 0,
        rate: 0.0,
        mask: 0,
    };
    // SAFETY: `media` is a living IAudioMediaType.
    let result = unsafe {
        let table = &**media.cast::<*const MediaType>();
        (table.get_uncompressed_audio_format)(media, &mut format)
    };
    (result >= 0 && (1..=64).contains(&format.channels) && (1..=8).contains(&format.container_bytes))
        .then_some(format)
}

fn same(a: &Uncompressed, b: &Uncompressed) -> bool {
    a.kind == b.kind
        && a.channels == b.channels
        && a.container_bytes == b.container_bytes
        && a.valid_bits == b.valid_bits
        && a.rate == b.rate
}

unsafe extern "system" fn get_input_channel_count(this: *mut c_void, count: *mut u32) -> Hresult {
    if count.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the field of a living `Effect`. Windows asks between LockForProcess and
    // UnlockForProcess, when nobody writes here.
    unsafe {
        let state = &*(*effect!(this, object)).state.get();
        *count = state.voice.as_ref().map_or(2, |voice| voice.format.channels as u32);
    }
    S_OK
}

// ---- IAudioProcessingObjectConfiguration ----

static CONFIGURATION: Configuration =
    Configuration { unknown: delegate!(configuration), lock_for_process, unlock_for_process };

unsafe extern "system" fn lock_for_process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const Descriptor,
    outputs: u32,
    output: *const *const Descriptor,
) -> Hresult {
    if inputs != 1 || outputs != 1 {
        return APOERR_NUM_CONNECTIONS_INVALID;
    }
    if input.is_null() || output.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the field of a living `Effect`, and nothing else uses the state until
    // this returns. The descriptors are whole values.
    unsafe {
        let effect = &*effect!(this, configuration);
        let (Some(input), Some(output)) = ((*input).as_ref(), (*output).as_ref()) else { return E_POINTER };
        // Without the size of a frame we could not even copy a block.
        let Some(format) = uncompressed(input.format) else { return APOERR_FORMAT_NOT_SUPPORTED };
        if effect.locked.swap(true, AcqRel) {
            return APOERR_APO_LOCKED;
        }
        let state = &mut *effect.state.get();
        state.frame_bytes = format.channels as usize * format.container_bytes as usize;
        state.max_frames = input.max_frames.min(output.max_frames) as usize;
        // Whoever Windows also loads where the other one works keeps still, or a program would hear
        // a sound twice. Between the endpoint and the other two kvak decides.
        let works = match effect.place {
            Place::Stream => !state.raw,
            Place::Raw => state.raw,
            Place::Endpoint => true,
        };
        if works && let (Some(format), Some(endpoint)) = (known(&format), &state.endpoint) {
            state.voice = connect(endpoint, format, state.max_frames, effect.place);
        }
    }
    S_OK
}

fn known(format: &Uncompressed) -> Option<Format> {
    let sample = match (format.kind, format.container_bytes) {
        (FORMAT_FLOAT, 4) => Sample::F32,
        (FORMAT_PCM, 2) => Sample::I16,
        (FORMAT_PCM, 3) => Sample::I24,
        (FORMAT_PCM, 4) => Sample::I32,
        _ => return None,
    };
    let sane = (8_000.0..=384_000.0).contains(&format.rate);
    sane.then_some(Format { sample, channels: format.channels as usize, rate: format.rate as u32 })
}

unsafe extern "system" fn unlock_for_process(this: *mut c_void) -> Hresult {
    // SAFETY: `this` is the field of a living `Effect`, and Windows has stopped the blocks.
    unsafe {
        let effect = &*effect!(this, configuration);
        if !effect.locked.swap(false, AcqRel) {
            return APOERR_ALREADY_UNLOCKED;
        }
        close(&mut *effect.state.get());
    }
    S_OK
}

fn close(state: &mut State) {
    if let Some(Voice { mouth, view, .. }) = state.voice.take() {
        mouth.close();
        // SAFETY: the view is from `connect`, and the only one who looked there is gone.
        unsafe { UnmapViewOfFile(view) };
    }
}

/// Opens the memory of this microphone, `<guid>.link` next to the DLL.
fn connect(endpoint: &Name, format: Format, block: usize, place: Place) -> Option<Voice> {
    const PREFIX: &[u8; 4] = br"\??\";
    const SUFFIX: &[u8; 5] = b".link";
    const ROOM: usize = 1024;
    // Read and write the data, read the attributes, wait.
    const ACCESS: u32 = 0x0010_0083;
    const SHARE_ALL: u32 = 7;
    const SYNCHRONOUS: u32 = 0x20;
    const NOT_A_FOLDER: u32 = 0x40;
    // A program of the person can hold an oplock on the file. Without this option we would wait
    // for its answer, and the microphone with us.
    const DO_NOT_WAIT_FOR_OPLOCK: u32 = 0x100;
    const IGNORE_CASE: u32 = 0x40;

    let mut path = [0u16; ROOM];
    // SAFETY: `length` stays below what the call was told, and that leaves room for the rest.
    // Every handle is closed, and the view is given away or unmapped.
    unsafe {
        let start = path.as_mut_ptr();
        for (at, &x) in PREFIX.iter().enumerate() {
            *start.add(at) = x as u16;
        }
        let room = ROOM - PREFIX.len() - endpoint.len() - SUFFIX.len();
        let length = GetModuleFileNameW(MODULE.load(Relaxed), start.add(PREFIX.len()), room as u32) as usize;
        if length == 0 || length >= room {
            return None;
        }
        let mut end = PREFIX.len() + length;
        while end > PREFIX.len() && *start.add(end - 1) != b'\\' as u16 {
            end -= 1;
        }
        start.add(end).copy_from_nonoverlapping(endpoint.as_ptr(), endpoint.len());
        end += endpoint.len();
        for &x in SUFFIX {
            *start.add(end) = x as u16;
            end += 1;
        }

        let name = UnicodeString { bytes: (end * 2) as u16, room: (end * 2) as u16, text: start };
        let attributes = ObjectAttributes {
            size: size_of::<ObjectAttributes>() as u32,
            root: null_mut(),
            name: &name,
            attributes: IGNORE_CASE,
            security: null(),
            quality: null(),
        };
        let mut file = null_mut();
        let options = SYNCHRONOUS | NOT_A_FOLDER | DO_NOT_WAIT_FOR_OPLOCK;
        let status = NtOpenFile(&mut file, ACCESS, &attributes, &mut [0; 2], SHARE_ALL, options);
        if status < 0 {
            return None;
        }
        let mut size = 0;
        let mut view = null_mut();
        // Any other success means that somebody was asked to give the file up first.
        if status == 0 && GetFileSizeEx(file, &mut size) != 0 && size == SIZE as i64 {
            let section = CreateFileMappingW(file, null(), PAGE_READWRITE, 0, 0, null());
            if !section.is_null() {
                view = MapViewOfFile(section, FILE_MAP_READ_WRITE, 0, 0, SIZE);
                CloseHandle(section);
            }
        }
        CloseHandle(file);
        if view.is_null() {
            return None;
        }

        let stream = Stream { rate: format.rate, block: block as u32, place };
        let mouth = Memory::at(view.cast(), SIZE)
            .ok()
            .and_then(|memory| Mouth::open(memory, stream, GetTickCount64()));
        let Some(mouth) = mouth else {
            UnmapViewOfFile(view);
            return None;
        };
        let (start, size) = mouth.place();
        // So that a block never waits for the disk. If it is refused, the pages stay in memory
        // anyway while they are in use.
        VirtualLock(start.cast(), size);
        Some(Voice { format, mouth, ear: Ear::new(format.rate), view })
    }
}

// ---- IAudioProcessingObjectRT ----

static OBJECT_RT: ObjectRt = ObjectRt {
    unknown: delegate!(rt),
    process,
    calc_input_frames: same_frames,
    calc_output_frames: same_frames,
};

unsafe extern "system" fn same_frames(_: *mut c_void, frames: u32) -> u32 {
    frames
}

/// One block of the microphone. No calls to the system from here on.
unsafe extern "system" fn process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const Connection,
    outputs: u32,
    output: *const *mut Connection,
) {
    if inputs == 0 || outputs == 0 || input.is_null() || output.is_null() {
        return;
    }
    // SAFETY: `this` is the field of a living `Effect`, and between LockForProcess and
    // UnlockForProcess the state belongs to this call. The buffers hold `max_frames` frames of
    // the format given there.
    unsafe {
        let state = &mut *(*effect!(this, rt)).state.get();
        let (Some(input), Some(output)) = ((*input).as_ref(), (*output).as_mut()) else { return };
        let (from, to, flags) = (input.buffer, output.buffer, input.flags);
        let frames = (input.valid_frames as usize).min(state.max_frames);
        output.valid_frames = frames as u32;
        output.flags = flags;
        let bytes = frames * state.frame_bytes;
        let has_voice = flags == BUFFER_VALID && !from.is_null();
        if to.is_null() || !(has_voice || flags == BUFFER_SILENT) {
            return;
        }
        if has_voice {
            if from != to {
                std::ptr::copy(from, to, bytes);
            }
        } else if from != to {
            to.write_bytes(0, bytes);
        }
        let Some(Voice { format, mouth, ear, .. }) = &mut state.voice else { return };
        if mouth.is_heard() {
            ear.hear(*format, if has_voice { to } else { null() }, frames, mouth);
        }
        if !has_voice && mouth.has_sound() {
            // What a silent buffer holds is anything, and we are about to add to it.
            to.write_bytes(0, bytes);
            output.flags = BUFFER_VALID;
        }
        effect::add(*format, to, frames, mouth);
    }
}

// ---- IAudioSystemEffects2 ----

static EFFECTS: Effects2 = Effects2 { unknown: delegate!(effects), get_effects_list };

/// The list is what Windows shows to programs, such as "noise suppression". Ours is not one of
/// those, and a voice without kvak stays as it was.
unsafe extern "system" fn get_effects_list(
    _: *mut c_void,
    effects: *mut *mut Guid,
    count: *mut u32,
    _: *mut c_void,
) -> Hresult {
    if effects.is_null() || count.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null.
    unsafe {
        *effects = null_mut();
        *count = 0;
    }
    S_OK
}

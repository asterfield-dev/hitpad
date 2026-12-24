// SPDX-License-Identifier: Apache-2.0
//! CoreAudio directly, with no go-between.
//!
//! Why not cpal: the virtual microphone is hidden from enumeration, and one would have to
//! talk to it from here anyway. This way there are also no two or three service threads
//! per stream, and it is certain that nobody changes the rate or the physical format of a
//! device (cpal does that on opening).

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Dir, Found, InFn, MicAccess, OpenError, OutFn, Trouble};
use crate::{DeviceInfo, Loss};

type Id = u32;
pub type Device = Id;
const SYSTEM: Id = 1;

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const GLOBAL: u32 = code(b"glob");
const DEVICES: u32 = code(b"dev#");
const DEFAULT_IN: u32 = code(b"dIn ");
const DEFAULT_OUT: u32 = code(b"dOut");
const UID_TO_DEVICE: u32 = code(b"uidd");
const DEVICE_UID: u32 = code(b"uid ");
const NAME: u32 = code(b"lnam");
const RATE: u32 = code(b"nsrt");
const ALIVE: u32 = code(b"livn");
const FORMAT: u32 = code(b"sfmt");
const LAYOUT: u32 = code(b"slay");
const BLOCK: u32 = code(b"fsiz");
const BLOCK_RANGE: u32 = code(b"fsz#");
const STREAM_USAGE: u32 = code(b"suse");

#[repr(C)]
#[derive(Clone, Copy)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Format {
    rate: f64,
    kind: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut c_void,
}

#[repr(C)]
struct BufferList {
    count: u32,
    first: [Buffer; 1],
}

type ProcId = *mut c_void;
type IoProc = extern "C" fn(
    Id,
    *const c_void,
    *const BufferList,
    *const c_void,
    *mut BufferList,
    *const c_void,
    *mut c_void,
) -> i32;
type Listener = extern "C" fn(Id, u32, *const Address, *mut c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        id: Id,
        a: *const Address,
        qn: u32,
        q: *const c_void,
        n: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        id: Id,
        a: *const Address,
        qn: u32,
        q: *const c_void,
        n: *mut u32,
        out: *mut c_void,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        id: Id,
        a: *const Address,
        qn: u32,
        q: *const c_void,
        n: u32,
        data: *const c_void,
    ) -> i32;
    fn AudioObjectAddPropertyListener(id: Id, a: *const Address, f: Listener, ctx: *mut c_void) -> i32;
    fn AudioObjectRemovePropertyListener(id: Id, a: *const Address, f: Listener, ctx: *mut c_void) -> i32;
    fn AudioDeviceCreateIOProcID(id: Id, f: IoProc, ctx: *mut c_void, out: *mut ProcId) -> i32;
    fn AudioDeviceDestroyIOProcID(id: Id, p: ProcId) -> i32;
    fn AudioDeviceStart(id: Id, p: ProcId) -> i32;
    fn AudioDeviceStop(id: Id, p: ProcId) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(o: *const c_void);
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        bom: u8,
    ) -> *const c_void;
    fn CFStringGetCString(s: *const c_void, buf: *mut c_char, len: isize, encoding: u32) -> u8;
}
const UTF8: u32 = 0x0800_0100;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
}

// ---- Properties ----

fn scope(dir: Dir) -> u32 {
    match dir {
        Dir::In => code(b"inpt"),
        Dir::Out => code(b"outp"),
    }
}

fn at(selector: u32, scope: u32) -> Address {
    Address { selector, scope, element: 0 }
}

/// Reads a property value. `T` must be a plain type from Apple's headers.
fn get<T: Copy>(id: Id, a: Address, mut value: T) -> Option<T> {
    let mut n = size_of::<T>() as u32;
    // SAFETY: the buffer is exactly `n` bytes, CoreAudio writes no more.
    let status = unsafe { AudioObjectGetPropertyData(id, &a, 0, null(), &mut n, (&raw mut value).cast()) };
    (status == 0 && n as usize == size_of::<T>()).then_some(value)
}

/// Reads a property of variable length in words: that is enough both for lists of ids
/// and for structures aligned to 8.
fn get_words(id: Id, a: Address) -> Vec<u64> {
    let mut n = 0;
    // SAFETY: the size was asked of the system, the buffer is no smaller.
    unsafe {
        if AudioObjectGetPropertyDataSize(id, &a, 0, null(), &mut n) != 0 {
            return Vec::new();
        }
        let mut words = vec![0u64; (n as usize).div_ceil(8)];
        if AudioObjectGetPropertyData(id, &a, 0, null(), &mut n, words.as_mut_ptr().cast()) != 0 {
            return Vec::new();
        }
        words.truncate((n as usize).div_ceil(8));
        words
    }
}

fn get_string(id: Id, selector: u32) -> Option<String> {
    let s: *const c_void = get(id, at(selector, GLOBAL), null())?;
    if s.is_null() {
        return None;
    }
    let mut buf = [0 as c_char; 512];
    // SAFETY: the string is ours (+1), the buffer has room to spare, on failure we do not read.
    unsafe {
        let ok = CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0;
        CFRelease(s);
        ok.then(|| CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn cf_string(s: &str) -> *const c_void {
    // SAFETY: the pointer and length come from a live string.
    unsafe { CFStringCreateWithBytes(null(), s.as_ptr(), s.len() as isize, UTF8, 0) }
}

/// Works for hidden devices too.
fn by_uid(uid: &str) -> Option<Id> {
    let s = cf_string(uid);
    let mut id: Id = 0;
    let mut n = 4;
    // SAFETY: the qualifier is a pointer to a CFString, the answer is an id.
    unsafe {
        let a = at(UID_TO_DEVICE, GLOBAL);
        let status =
            AudioObjectGetPropertyData(SYSTEM, &a, 8, (&raw const s).cast(), &mut n, (&raw mut id).cast());
        CFRelease(s);
        (status == 0 && id != 0).then_some(id)
    }
}

/// Channels by stream of a device in one direction. Empty: there is no such side.
fn streams(id: Id, dir: Dir) -> Vec<u32> {
    let words = get_words(id, at(LAYOUT, scope(dir)));
    if words.is_empty() {
        return Vec::new();
    }
    // SAFETY: this is a BufferList that CoreAudio wrote in full.
    unsafe { buffers(words.as_ptr().cast()).iter().map(|b| b.channels).collect() }
}

/// SAFETY: `list` points to a whole BufferList or is null.
unsafe fn buffers<'a>(list: *const BufferList) -> &'a [Buffer] {
    if list.is_null() {
        return &[];
    }
    // The address of the first buffer is taken without a reference to `first`: that
    // would cover only one element.
    unsafe { std::slice::from_raw_parts((&raw const (*list).first).cast(), (*list).count as usize) }
}

// ---- Search ----

/// There is no fallback sound system here, nothing to forget.
pub fn forget_lost() {
    #[cfg(test)]
    super::tests::FORGOTTEN.set(true);
}

pub fn list(dir: Dir) -> Vec<DeviceInfo> {
    let default: Id =
        get(SYSTEM, at(if dir == Dir::In { DEFAULT_IN } else { DEFAULT_OUT }, GLOBAL), 0).unwrap_or(0);
    let words = get_words(SYSTEM, at(DEVICES, GLOBAL));
    let ids = words.iter().flat_map(|w| [*w as Id, (*w >> 32) as Id]).filter(|&id| id != 0);
    ids.filter(|&id| streams(id, dir).iter().sum::<u32>() > 0)
        .filter_map(|id| {
            let uid = get_string(id, DEVICE_UID)?;
            let name = get_string(id, NAME).unwrap_or_else(|| uid.clone());
            Some(DeviceInfo { id: format!("coreaudio:{uid}"), name, is_default: id == default })
        })
        .collect()
}

/// Only for streams that do not tell of their loss, and here all do.
pub fn all_ids() -> Vec<String> {
    Vec::new()
}

pub fn find(dir: Dir, id: &str, block: u32) -> Result<Found, OpenError> {
    let uid = id.strip_prefix("coreaudio:").unwrap_or(id);
    let device = by_uid(uid).ok_or(Loss::NotFound)?;
    let f: Format = get(device, at(FORMAT, scope(dir)), Format::default()).ok_or(Loss::NotResponding)?;
    // The system always gives programs f32 unless somebody has taken the whole
    // device for themselves.
    if f.kind != code(b"lpcm") || f.flags & 1 == 0 || f.bits != 32 || !(8000.0..=768_000.0).contains(&f.rate)
    {
        return Err(Loss::Busy.into());
    }
    let rate = f.rate.round() as u32;
    let block = set_block(device, (block as f64 * f.rate / 48_000.0) as u32);
    Ok(Found { device, id: id.to_string(), rate, block, tells_default: true, tells_loss: true })
}

/// Every program has its own block size, it does not bother the others.
fn set_block(id: Id, wanted: u32) -> u32 {
    let a = at(BLOCK, GLOBAL);
    let [min, max]: [f64; 2] = get(id, at(BLOCK_RANGE, GLOBAL), [0.0; 2]).unwrap_or([16.0, 4096.0]);
    let size = wanted.clamp(min as u32, (max as u32).max(min as u32));
    // SAFETY: we write one u32.
    unsafe { AudioObjectSetPropertyData(id, &a, 0, null(), 4, (&raw const size).cast()) };
    get(id, a, 0u32).filter(|&n| n > 0).unwrap_or(512)
}

// ---- Stream ----

enum Callback {
    Out(OutFn),
    In(InFn),
}

struct Context {
    callback: Callback,
    /// Stereo for output or mono from input, when the layout of the device is different.
    scratch: Vec<f32>,
    running: AtomicBool,
    closed: AtomicBool,
}

pub struct Stream {
    device: Id,
    proc_id: ProcId,
    context: *mut Context,
    _watch: Watch,
}

// SAFETY: CoreAudio calls these functions from any thread, and from outside only
// Drop touches `context`, when there will be no more callbacks.
unsafe impl Send for Stream {}

impl Found {
    pub fn open_out(self, f: OutFn, trouble: impl Fn(Trouble) + Send + 'static) -> Result<Stream, OpenError> {
        Stream::open(self.device, Dir::Out, Callback::Out(f), Box::new(trouble))
    }

    pub fn open_in(self, f: InFn, trouble: impl Fn(Trouble) + Send + 'static) -> Result<Stream, OpenError> {
        Stream::open(self.device, Dir::In, Callback::In(f), Box::new(trouble))
    }
}

impl Stream {
    fn open(device: Id, dir: Dir, callback: Callback, trouble: TroubleFn) -> Result<Self, OpenError> {
        let context = Box::into_raw(Box::new(Context {
            callback,
            scratch: vec![0.0; 1024],
            running: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }));
        let mut proc_id = null_mut();
        // SAFETY: `context` lives until Drop, which stops the stream first.
        let status = unsafe { AudioDeviceCreateIOProcID(device, io_proc, context.cast(), &mut proc_id) };
        let stream = Self { device, proc_id, context, _watch: Watch::device(device, trouble) };
        if status != 0 {
            return Err(loss(status).into());
        }
        // On a headset input and output are often one device. Without this, output to
        // the headphones would turn the microphone on too, with the orange dot.
        let other = if dir == Dir::Out { Dir::In } else { Dir::Out };
        stream.disable(other);
        // SAFETY: proc_id was just created.
        let status = unsafe { AudioDeviceStart(device, proc_id) };
        if status != 0 && dir == Dir::In && mic_access() == MicAccess::Denied {
            return Err(OpenError::Denied);
        }
        if status != 0 {
            return Err(loss(status).into());
        }
        Ok(stream)
    }

    fn disable(&self, dir: Dir) {
        let count = streams(self.device, dir).len();
        if count == 0 {
            return;
        }
        // AudioHardwareIOProcStreamUsage: a pointer, a count, then u32 flags.
        let mut words = vec![0u64; 2 + count.div_ceil(2)];
        words[0] = self.proc_id as u64;
        words[1] = count as u64;
        let bytes = 12 + 4 * count as u32;
        // SAFETY: the buffer is no smaller than `bytes`, the layout is as in the header.
        unsafe {
            let a = at(STREAM_USAGE, scope(dir));
            AudioObjectSetPropertyData(self.device, &a, 0, null(), bytes, words.as_ptr().cast());
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: after Stop and Destroy there are no new calls, and we wait for the last
        // one already started. If it hangs, a leak is better than memory corruption.
        unsafe {
            (*self.context).closed.store(true, Ordering::SeqCst);
            if !self.proc_id.is_null() {
                AudioDeviceStop(self.device, self.proc_id);
                AudioDeviceDestroyIOProcID(self.device, self.proc_id);
            }
            for _ in 0..200 {
                if !(*self.context).running.load(Ordering::SeqCst) {
                    drop(Box::from_raw(self.context));
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

extern "C" fn io_proc(
    _: Id,
    _: *const c_void,
    input: *const BufferList,
    _: *const c_void,
    output: *mut BufferList,
    _: *const c_void,
    context: *mut c_void,
) -> i32 {
    let context: *mut Context = context.cast();
    // SAFETY: Drop waits for `running` to fall. Only this callback touches the fields
    // `callback` and `scratch`, and CoreAudio does not call it concurrently with itself.
    unsafe {
        (*context).running.store(true, Ordering::SeqCst);
        if !(*context).closed.load(Ordering::SeqCst) {
            let scratch = &mut (*context).scratch;
            match &mut (*context).callback {
                Callback::Out(f) => play(buffers(output), scratch, f),
                Callback::In(f) => record(buffers(input), scratch, f),
            }
        }
        (*context).running.store(false, Ordering::SeqCst);
    }
    0
}

/// SAFETY: the buffers describe live CoreAudio memory with f32 samples.
unsafe fn play(list: &[Buffer], scratch: &mut [f32], f: &mut OutFn) {
    let samples = |b: &Buffer| b.bytes as usize / 4;
    let used = |b: &&Buffer| !b.data.is_null() && b.channels > 0;
    if let [only] = list
        && only.channels == 2
        && !only.data.is_null()
    {
        return f(unsafe { std::slice::from_raw_parts_mut(only.data.cast(), samples(only)) }, 0);
    }
    let frames = list.iter().filter(used).map(|b| samples(b) / b.channels as usize).min().unwrap_or(0);
    let total: u32 = list.iter().filter(used).map(|b| b.channels).sum();
    let mut done = 0;
    while done < frames {
        let n = (frames - done).min(scratch.len() / 2);
        let stereo = &mut scratch[..n * 2];
        f(stereo, frames - done - n);
        let mut channel = 0;
        for b in list.iter().filter(used) {
            let ch = b.channels as usize;
            // SAFETY: the buffer has at least `frames` frames.
            let to = unsafe { std::slice::from_raw_parts_mut(b.data.cast::<f32>().add(done * ch), n * ch) };
            for (frame, s) in to.chunks_exact_mut(ch).zip(stereo.chunks_exact(2)) {
                for (c, v) in frame.iter_mut().enumerate() {
                    *v = match channel + c {
                        0 if total == 1 => (s[0] + s[1]) * 0.5,
                        c @ (0 | 1) => s[c],
                        _ => 0.0,
                    };
                }
            }
            channel += ch;
        }
        done += n;
    }
}

/// SAFETY: as for [`play`].
unsafe fn record(list: &[Buffer], scratch: &mut [f32], f: &mut InFn) {
    // Take the first stream: headsets may have a second one with echo for cancelling.
    let Some(b) = list.iter().find(|b| !b.data.is_null() && b.channels > 0) else { return };
    let data = unsafe { std::slice::from_raw_parts(b.data.cast::<f32>(), b.bytes as usize / 4) };
    if b.channels == 1 {
        return f(data);
    }
    let ch = b.channels as usize;
    for part in data.chunks(scratch.len() * ch) {
        let n = part.len() / ch;
        for (to, frame) in scratch.iter_mut().zip(part.chunks_exact(ch)) {
            *to = (frame[0] + frame[1]) * 0.5;
        }
        f(&scratch[..n]);
    }
}

fn loss(status: i32) -> Loss {
    let bytes = status.to_be_bytes();
    match &bytes {
        b"!hog" => Loss::Busy,
        b"!dev" | b"!obj" => Loss::NotFound,
        _ if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') => {
            Loss::Other(format!("CoreAudio error '{}'", String::from_utf8_lossy(&bytes)))
        }
        _ => Loss::Other(format!("CoreAudio error {status}")),
    }
}

// ---- Watching ----

type TroubleFn = Box<dyn Fn(Trouble) + Send>;
type WatchFn = Box<dyn Fn(Id, u32) + Send>;

/// Subscriptions by number. CoreAudio gets a number and not a pointer, so a late
/// notification never lands in freed memory.
static WATCHERS: Mutex<Vec<(usize, WatchFn)>> = Mutex::new(Vec::new());

/// Watches properties while it lives.
pub struct Watch {
    key: usize,
    what: Vec<(Id, Address)>,
}

impl Watch {
    fn new(what: Vec<(Id, Address)>, f: WatchFn) -> Self {
        let mut all = WATCHERS.lock().unwrap_or_else(|e| e.into_inner());
        let key = all.iter().map(|w| w.0).max().unwrap_or(0) + 1;
        all.push((key, f));
        drop(all);
        for (id, a) in &what {
            // SAFETY: `on_change` lives forever, the context is just a number.
            unsafe { AudioObjectAddPropertyListener(*id, a, on_change, key as *mut c_void) };
        }
        Self { key, what }
    }

    fn device(id: Id, trouble: TroubleFn) -> Self {
        let what = [ALIVE, RATE].map(|s| (id, at(s, GLOBAL))).to_vec();
        Self::new(
            what,
            Box::new(move |id, selector| match selector {
                ALIVE if get(id, at(ALIVE, GLOBAL), 1u32) != Some(1) => {
                    trouble(Trouble::Gone(Loss::Unplugged));
                }
                RATE => trouble(Trouble::Changed),
                _ => {}
            }),
        )
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for (id, a) in &self.what {
            // SAFETY: the same arguments as on subscribing.
            unsafe { AudioObjectRemovePropertyListener(*id, a, on_change, self.key as *mut c_void) };
        }
        WATCHERS.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| w.0 != self.key);
    }
}

extern "C" fn on_change(id: Id, count: u32, list: *const Address, key: *mut c_void) -> i32 {
    let all = WATCHERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, f)) = all.iter().find(|w| w.0 == key as usize) {
        // SAFETY: CoreAudio passes `count` addresses.
        for a in unsafe { std::slice::from_raw_parts(list, count as usize) } {
            f(id, a.selector);
        }
    }
    0
}

/// Reports changes of the device list or of the default device.
pub fn watch_system(f: impl Fn() + Send + 'static) -> Watch {
    let what = [DEVICES, DEFAULT_IN, DEFAULT_OUT].map(|s| (SYSTEM, at(s, GLOBAL))).to_vec();
    Watch::new(what, Box::new(move |_, _| f()))
}

/// Whether there is permission for the microphone. AVFoundation drags in several
/// megabytes, so it is loaded only when a ban is suspected.
pub fn mic_access() -> MicAccess {
    // SAFETY: the signature of [AVCaptureDevice authorizationStatusForMediaType:] is
    // an NSInteger from an NSString, and CFString and NSString are interchangeable.
    unsafe {
        const PATH: &CStr = c"/System/Library/Frameworks/AVFoundation.framework/AVFoundation";
        const RTLD_LAZY: c_int = 1;
        dlopen(PATH.as_ptr(), RTLD_LAZY);
        let class = objc_getClass(c"AVCaptureDevice".as_ptr());
        if class.is_null() {
            return MicAccess::Granted;
        }
        let ask: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> isize =
            std::mem::transmute(objc_msgSend as *const ());
        let audio = cf_string("soun");
        let status = ask(class, sel_registerName(c"authorizationStatusForMediaType:".as_ptr()), audio);
        CFRelease(audio);
        match status {
            0 => MicAccess::Unknown,
            1 | 2 => MicAccess::Denied,
            _ => MicAccess::Granted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a machine with no sound the lists are empty, but nothing crashes.
    #[test]
    fn talks_to_the_system() {
        for dir in [Dir::In, Dir::Out] {
            for d in list(dir) {
                let uid = d.id.strip_prefix("coreaudio:").unwrap();
                assert!(by_uid(uid).is_some(), "{d:?}");
            }
            assert!(find(dir, "coreaudio:no-such-device", 256).is_err());
        }
        let _ = mic_access();
        drop(watch_system(|| {}));
    }
}

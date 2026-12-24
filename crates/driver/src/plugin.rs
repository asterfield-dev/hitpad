// SPDX-License-Identifier: Apache-2.0
//! The method table of AudioServerPlugInDriverInterface and the CFPlugIn factory.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering::Relaxed};

use crate::clock::Clock;
use crate::ffi::*;
use crate::model::{self, Device, Object, Value};
use crate::ring::{Frame, Ring};

static CLOCK: Clock = Clock::new();
static RING: Ring = Ring::new();
static HOST: AtomicPtr<Host> = AtomicPtr::new(ptr::null_mut());
static REFERENCES: AtomicU32 = AtomicU32::new(0);

static DRIVER: Driver = Driver {
    reserved: ptr::null(),
    query_interface,
    add_ref,
    release,
    initialize,
    create_device,
    destroy_device,
    add_client: client_changed,
    remove_client: client_changed,
    perform_change: configuration_change,
    abort_change: configuration_change,
    has_property,
    is_settable,
    get_size,
    get_data,
    set_data,
    start_io,
    stop_io,
    zero_time_stamp,
    will_do,
    begin_io: io_boundary,
    do_io,
    end_io: io_boundary,
};

/// A COM object: the HAL holds the address of this pointer.
static INSTANCE: &Driver = &DRIVER;

fn driver_ref() -> DriverRef {
    (&raw const INSTANCE).cast()
}

fn check(driver: DriverRef) -> Result<(), OsStatus> {
    if ptr::eq(driver, driver_ref()) { Ok(()) } else { Err(ERR_BAD_OBJECT) }
}

fn device(driver: DriverRef, id: ObjectId) -> Result<(usize, &'static Device), OsStatus> {
    check(driver)?;
    match model::find(id) {
        Some(Object::Device(index, device)) => Ok((index, device)),
        _ => Err(ERR_BAD_OBJECT),
    }
}

fn status(result: Result<(), OsStatus>) -> OsStatus {
    result.err().unwrap_or(OK)
}

/// The name is written in CFPlugInFactories in Info.plist.
///
/// # Safety
/// `kind` is null or a live CFUUIDRef.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Hitpad_Create(_allocator: CfRef, kind: CfRef) -> *const c_void {
    // SAFETY: the condition of the function.
    if !kind.is_null() && unsafe { CFUUIDGetUUIDBytes(kind) } == UUID_PLUGIN_TYPE {
        driver_ref().cast()
    } else {
        ptr::null()
    }
}

// Below, SAFETY is the same for all functions of the table: only the HAL calls them, by the
// contract of AudioServerPlugIn.h, so non-null pointers live for the whole call and point
// to data of the stated type and size. Null ones are checked through as_ref and as_mut.

unsafe extern "C" fn query_interface(driver: DriverRef, id: UuidBytes, out: *mut DriverRef) -> OsStatus {
    // SAFETY: the HAL contract.
    let Some(out) = (unsafe { out.as_mut() }) else { return ERR_ILLEGAL };
    *out = ptr::null();
    if let Err(error) = check(driver) {
        return error;
    }
    if id != UUID_DRIVER_INTERFACE && id != UUID_IUNKNOWN {
        return E_NOINTERFACE;
    }
    REFERENCES.fetch_add(1, Relaxed);
    *out = driver_ref();
    OK
}

// The counter is needed only for a correct answer: all state is static, nothing to free.
unsafe extern "C" fn add_ref(driver: DriverRef) -> u32 {
    if check(driver).is_err() {
        return 0;
    }
    REFERENCES.fetch_add(1, Relaxed).wrapping_add(1)
}

unsafe extern "C" fn release(driver: DriverRef) -> u32 {
    if check(driver).is_err() {
        return 0;
    }
    match REFERENCES.fetch_update(Relaxed, Relaxed, |count| count.checked_sub(1)) {
        Ok(before) => before.wrapping_sub(1),
        Err(_) => 0,
    }
}

unsafe extern "C" fn initialize(driver: DriverRef, host: *const Host) -> OsStatus {
    if let Err(error) = check(driver) {
        return error;
    }
    HOST.store(host.cast_mut(), Relaxed);
    CLOCK.calibrate();
    OK
}

unsafe extern "C" fn create_device(
    _: DriverRef,
    _description: CfRef,
    _client: *const c_void,
    _id: *mut ObjectId,
) -> OsStatus {
    ERR_UNSUPPORTED
}

unsafe extern "C" fn destroy_device(_: DriverRef, _: ObjectId) -> OsStatus {
    ERR_UNSUPPORTED
}

/// No need to tell clients apart: the HAL mixes Feed, and readers do not disturb each other.
unsafe extern "C" fn client_changed(driver: DriverRef, id: ObjectId, _client: *const c_void) -> OsStatus {
    status(device(driver, id).map(drop))
}

/// We never ask for a reconfiguration, there is nothing to change here.
unsafe extern "C" fn configuration_change(
    driver: DriverRef,
    id: ObjectId,
    _action: u64,
    _info: *mut c_void,
) -> OsStatus {
    status(device(driver, id).map(drop))
}

/// The common part of the four property methods.
///
/// # Safety
/// `address` is null or points to a live property address.
unsafe fn property(
    driver: DriverRef,
    id: ObjectId,
    address: *const Address,
) -> Result<(Object, Address, Value), OsStatus> {
    check(driver)?;
    // SAFETY: the condition of the function.
    let address = *unsafe { address.as_ref() }.ok_or(ERR_ILLEGAL)?;
    let object = model::find(id).ok_or(ERR_BAD_OBJECT)?;
    let value = model::get(&object, &address, |index| CLOCK.is_running(index)).ok_or(ERR_UNKNOWN_PROPERTY)?;
    Ok((object, address, value))
}

unsafe extern "C" fn has_property(
    driver: DriverRef,
    id: ObjectId,
    _pid: i32,
    address: *const Address,
) -> Boolean {
    // SAFETY: the HAL contract.
    unsafe { property(driver, id, address) }.is_ok().into()
}

unsafe extern "C" fn is_settable(
    driver: DriverRef,
    id: ObjectId,
    _pid: i32,
    address: *const Address,
    out: *mut Boolean,
) -> OsStatus {
    // SAFETY: the HAL contract.
    status(unsafe { property(driver, id, address) }.and_then(|(object, address, _)| {
        // SAFETY: the HAL contract.
        let out = unsafe { out.as_mut() }.ok_or(ERR_ILLEGAL)?;
        *out = model::is_settable(&object, address.selector).into();
        Ok(())
    }))
}

unsafe extern "C" fn get_size(
    driver: DriverRef,
    id: ObjectId,
    _pid: i32,
    address: *const Address,
    _qualifier_size: u32,
    _qualifier: *const c_void,
    out: *mut u32,
) -> OsStatus {
    // SAFETY: the HAL contract.
    status(unsafe { property(driver, id, address) }.and_then(|(_, _, value)| {
        // SAFETY: the HAL contract.
        *unsafe { out.as_mut() }.ok_or(ERR_ILLEGAL)? = value.size();
        Ok(())
    }))
}

unsafe extern "C" fn get_data(
    driver: DriverRef,
    id: ObjectId,
    _pid: i32,
    address: *const Address,
    qualifier_size: u32,
    qualifier: *const c_void,
    capacity: u32,
    out_size: *mut u32,
    out: *mut c_void,
) -> OsStatus {
    // SAFETY: the HAL contract.
    status(unsafe { property(driver, id, address) }.and_then(|(object, address, value)| {
        // SAFETY: the HAL contract.
        let out_size = unsafe { out_size.as_mut() }.ok_or(ERR_ILLEGAL)?;
        if out.is_null() {
            return Err(ERR_ILLEGAL);
        }
        let value = match (object, address.selector) {
            // SAFETY: the HAL contract: the qualifier holds a CFStringRef.
            (Object::Plugin, prop::UID_TO_DEVICE) => unsafe { model::translate(qualifier_size, qualifier)? },
            _ => value,
        };
        // SAFETY: the HAL contract: out has capacity bytes.
        *out_size = unsafe { value.write(out, capacity)? };
        Ok(())
    }))
}

unsafe extern "C" fn set_data(
    driver: DriverRef,
    id: ObjectId,
    _pid: i32,
    address: *const Address,
    _qualifier_size: u32,
    _qualifier: *const c_void,
    size: u32,
    data: *const c_void,
) -> OsStatus {
    // SAFETY: the HAL contract.
    status(unsafe { property(driver, id, address) }.and_then(|(object, address, _)| {
        if data.is_null() {
            return Err(ERR_ILLEGAL);
        }
        // SAFETY: the HAL contract: data has size bytes.
        if unsafe { model::set(&object, address.selector, size, data)? } {
            // SAFETY: the HAL promises that the host table lives as long as the plug-in.
            if let Some(host) = unsafe { HOST.load(Relaxed).as_ref() } {
                // SAFETY: the address lives for the whole call.
                unsafe { (host.properties_changed)(host, id, 1, &address) };
            }
        }
        Ok(())
    }))
}

unsafe extern "C" fn start_io(driver: DriverRef, id: ObjectId, _client: u32) -> OsStatus {
    status(
        device(driver, id).and_then(|(index, _)| {
            if CLOCK.start(index, || RING.clear()) { Ok(()) } else { Err(ERR_ILLEGAL) }
        }),
    )
}

unsafe extern "C" fn stop_io(driver: DriverRef, id: ObjectId, _client: u32) -> OsStatus {
    status(
        device(driver, id).and_then(|(index, _)| if CLOCK.stop(index) { Ok(()) } else { Err(ERR_ILLEGAL) }),
    )
}

unsafe extern "C" fn zero_time_stamp(
    driver: DriverRef,
    id: ObjectId,
    _client: u32,
    sample_time: *mut f64,
    host_time: *mut u64,
    seed: *mut u64,
) -> OsStatus {
    if let Err(error) = device(driver, id) {
        return error;
    }
    // SAFETY: the HAL contract, all three pointers are to different variables.
    let (Some(sample_time), Some(host_time), Some(seed)) =
        (unsafe { (sample_time.as_mut(), host_time.as_mut(), seed.as_mut()) })
    else {
        return ERR_ILLEGAL;
    };
    (*sample_time, *host_time, *seed) = CLOCK.zero_stamp();
    OK
}

fn operation(device: &Device) -> u32 {
    if device.is_input { OP_READ_INPUT } else { OP_WRITE_MIX }
}

unsafe extern "C" fn will_do(
    driver: DriverRef,
    id: ObjectId,
    _client: u32,
    wanted: u32,
    out: *mut Boolean,
    in_place: *mut Boolean,
) -> OsStatus {
    status(device(driver, id).map(|(_, device)| {
        // SAFETY: the HAL contract.
        if let Some(out) = unsafe { out.as_mut() } {
            *out = (wanted == operation(device)).into();
        }
        // SAFETY: the HAL contract.
        if let Some(in_place) = unsafe { in_place.as_mut() } {
            *in_place = 1;
        }
    }))
}

unsafe extern "C" fn io_boundary(
    driver: DriverRef,
    id: ObjectId,
    _client: u32,
    _operation: u32,
    _frames: u32,
    _cycle: *const IoCycle,
) -> OsStatus {
    status(device(driver, id).map(drop))
}

unsafe extern "C" fn do_io(
    driver: DriverRef,
    id: ObjectId,
    stream: ObjectId,
    _client: u32,
    wanted: u32,
    frames: u32,
    cycle: *const IoCycle,
    main: *mut c_void,
    _secondary: *mut c_void,
) -> OsStatus {
    let device = match device(driver, id) {
        Ok((_, device)) if device.stream == stream => device,
        _ => return ERR_BAD_OBJECT,
    };
    if wanted != operation(device) {
        return OK;
    }
    // SAFETY: the HAL contract.
    let Some(cycle) = (unsafe { cycle.as_ref() }) else { return ERR_ILLEGAL };
    if main.is_null() {
        return ERR_ILLEGAL;
    }
    let buffer = main.cast::<Frame>();
    // The time is whole but comes in a fractional type. Rounding guards against 511.9999.
    let start = if device.is_input { &cycle.input } else { &cycle.output }.sample_time.round() as i64;
    for index in 0..frames as usize {
        let time = start.wrapping_add(index as i64);
        // SAFETY: the HAL contract: the buffer has frames frames of 8 bytes. It is
        // aligned only to f32, hence unaligned.
        unsafe {
            let frame = buffer.add(index);
            if device.is_input {
                frame.write_unaligned(RING.get(time));
            } else {
                RING.put(time, frame.read_unaligned());
            }
        }
    }
    OK
}

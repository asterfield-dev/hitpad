//! The macOS backend on top of `IOSurface`. Added in hitpad, softbuffer 0.4.8 does not have it.
//!
//! Why: `cg.rs` allocates a new `Vec` for every frame, and CoreAnimation copies it to itself. A
//! frame lives in the memory of the process several times over, and `age()` is always 0, so the
//! renderer draws the whole window each time. The compositor reads `IOSurface` with no copy.
//!
//! How it works:
//! - `front` is shown on the screen and must not be written to;
//! - we draw into a free surface, after bringing it up to `front` by copying the stale
//!   rectangles. So `age()` is almost always 1, and the renderer does not have to remember what
//!   changed two frames ago;
//! - after [`IDLE`] with no new frames the spare surfaces are freed, one stays.
//!
//! The layer, KVO and geometry come from `cg.rs`. The `IOSurface` approach, the color space
//! through `IOSurfaceSetValue` and the choice of any free surface come from the drafts
//! <https://github.com/rust-windowing/softbuffer/pull/329> and
//! <https://github.com/rust-windowing/softbuffer/pull/389> (MIT OR Apache-2.0).
use crate::backend_interface::*;
use crate::error::InitError;
use crate::{Rect, SoftBufferError};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool};
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, Message};
use objc2_core_foundation::{
    CFDictionary, CFMutableDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint,
};
use objc2_core_graphics::CGColorSpace;
use objc2_foundation::{
    ns_string, NSDictionary, NSKeyValueChangeKey, NSKeyValueChangeNewKey,
    NSKeyValueObservingOptions, NSNotification, NSNotificationCenter, NSNumber, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSString, NSValue,
};
use objc2_io_surface::{
    kIOSurfaceBytesPerElement, kIOSurfaceBytesPerRow, kIOSurfaceColorSpace, kIOSurfaceHeight,
    kIOSurfacePixelFormat, kIOSurfaceWidth, IOSurfaceLockOptions, IOSurfacePurgeabilityState,
    IOSurfaceRef,
};
use objc2_quartz_core::{kCAGravityTopLeft, CALayer, CATransaction};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};

use std::ffi::c_void;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::ops::Deref;
use std::ptr::{self, NonNull};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long to wait with no new frames before freeing the spare surfaces.
///
/// No less: a pause between frames of a normal animation must not lead to recreating them. No
/// need for more: recreating with a frame copy for a 980×660 Retina window takes about 2 ms.
const IDLE: Duration = Duration::from_millis(500);

/// The most surfaces: the shown one, the one the compositor still holds, and the working one.
const MAX_SURFACES: usize = 3;

/// How many ms to wait for the compositor to free the second surface before making a third.
///
/// Usually it is free already. A short wait now and then saves an extra 10 MB, a long one would
/// be seen as a stutter.
const COMPOSITOR_LATE: u32 = 4;

/// How many ms to wait if all are taken. A bit more than a frame at 60 Hz.
const GIVE_UP: u32 = 20;

/// The third surface is needed only while the compositor is late. Not used for this many frames
/// in a row means it is time to let it go without waiting for the animation to end.
const UNUSED_FRAMES: u8 = 60;

/// How many stale rectangles to keep per surface, past that copying the whole frame is easier.
const MAX_STALE_RECTS: usize = 16;

/// `kCVPixelFormatType_32BGRA`. CoreAnimation does not show formats without alpha (`BGRX` etc).
const PIXEL_FORMAT_BGRA: i32 = 0x42475241;

/// `NSWindowOcclusionStateVisible`.
const OCCLUSION_STATE_VISIBLE: usize = 1 << 1;

// winit links AppKit anyway; one constant is no reason for a dependency on objc2-app-kit.
#[link(name = "AppKit", kind = "framework")]
extern "C" {
    static NSWindowDidChangeOcclusionStateNotification: &'static NSString;
}

/// The layout of a frame in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    width: usize,
    height: usize,
    /// Bytes per row for the user: softbuffer 0.4 promises one solid slice of `width * height`.
    tight: usize,
    /// Bytes per row of the `IOSurface`.
    stride: usize,
}

impl Layout {
    fn new(width: usize, height: usize) -> Self {
        let tight = width * 4;
        // An IOSurface is created with any row stride but not shown with any: with an unaligned
        // stride the layer stays empty (checked on M1, macOS 27). Apple GPUs are fine with 16
        // bytes, that is 4 pixels. For other GPUs we take what the system advises.
        let align = if cfg!(target_arch = "aarch64") {
            16
        } else {
            // SAFETY: A framework constant, lives as long as the process.
            IOSurfaceRef::align_property(unsafe { kIOSurfaceBytesPerRow }, 1).max(16)
        };
        Self {
            width,
            height,
            tight,
            stride: (tight + align - 1) / align * align,
        }
    }

    fn is_tight(&self) -> bool {
        self.tight == self.stride
    }

    /// The rectangle within the frame: `(x, y, width, height)`.
    fn clamp(&self, rect: &Rect) -> Option<(usize, usize, usize, usize)> {
        let (x, y) = (rect.x as usize, rect.y as usize);
        let width = (rect.width.get() as usize).min(self.width.checked_sub(x)?);
        let height = (rect.height.get() as usize).min(self.height.checked_sub(y)?);
        (width > 0 && height > 0).then_some((x, y, width, height))
    }
}

/// How far a surface is behind the shown frame.
#[derive(Debug)]
enum Stale {
    Rects(Vec<Rect>),
    All,
}

impl Stale {
    /// `None` means everything changed.
    fn add(&mut self, damage: Option<&[Rect]>) {
        match (&mut *self, damage) {
            (Self::Rects(rects), Some(damage)) if rects.len() + damage.len() <= MAX_STALE_RECTS => {
                rects.extend_from_slice(damage);
            }
            _ => *self = Self::All,
        }
    }
}

/// One surface.
#[derive(Debug)]
struct Frame {
    surface: CFRetained<IOSurfaceRef>,
    stale: Stale,
    /// How many frames in a row the surface was not taken for work.
    unused: u8,
}

// SAFETY: IOSurface is thread safe (marked NS_SWIFT_SENDABLE in the SDK), and we change its
// pixels only through `BufferImpl`, which is the sole owner of the `Frame`.
unsafe impl Send for Frame {}
// SAFETY: See above.
unsafe impl Sync for Frame {}

impl Frame {
    fn new(layout: &Layout) -> Result<Self, SoftBufferError> {
        let properties = CFMutableDictionary::<CFString, CFType>::empty();
        // SAFETY: Framework constants, live as long as the process.
        let entries = unsafe {
            [
                (kIOSurfaceWidth, layout.width as i64),
                (kIOSurfaceHeight, layout.height as i64),
                (kIOSurfaceBytesPerElement, 4),
                (kIOSurfaceBytesPerRow, layout.stride as i64),
                (kIOSurfacePixelFormat, PIXEL_FORMAT_BGRA as i64),
            ]
        };
        for (key, value) in entries {
            properties.add(key, &CFNumber::new_i64(value));
        }

        let properties: &CFDictionary = properties.as_opaque();
        // SAFETY: The keys and value types match the `IOSurfaceCreate` documentation.
        let surface = unsafe { IOSurfaceRef::new(properties) }
            .filter(|surface| surface.bytes_per_row() == layout.stride)
            .ok_or_else(|| {
                platform_error(format!(
                    "IOSurfaceCreate failed for {}x{}",
                    layout.width, layout.height
                ))
            })?;

        // Without this the compositor takes the pixels to be in the screen's space already, and
        // on a P3 display the colors turn garish. Device RGB because `cg.rs` uses it too.
        if let Some(list) = CGColorSpace::new_device_rgb().and_then(|space| space.property_list()) {
            // SAFETY: This key expects a property list of a color space.
            unsafe { surface.set_value(kIOSurfaceColorSpace, &list) };
        }

        Ok(Self {
            surface,
            stale: Stale::All,
            unused: 0,
        })
    }

    fn lock(&self, options: IOSurfaceLockOptions) -> Result<(), SoftBufferError> {
        // SAFETY: `seed` may be left out.
        match unsafe { self.surface.lock(options, ptr::null_mut()) } {
            0 => Ok(()),
            code => Err(platform_error(format!("IOSurfaceLock failed: {code:#x}"))),
        }
    }

    fn unlock(&self, options: IOSurfaceLockOptions) {
        // SAFETY: `seed` may be left out. Each call pairs with a `lock` with the same flags.
        let code = unsafe { self.surface.unlock(options, ptr::null_mut()) };
        debug_assert_eq!(code, 0, "IOSurfaceUnlock failed");
    }

    /// The address of the first pixel. Valid while the surface is locked.
    fn base(&self) -> *mut u8 {
        self.surface.base_address().as_ptr().cast()
    }

    /// Lets the system take the memory. Until it does, the content is intact but no longer
    /// counts against the process (`phys_footprint`).
    fn set_volatile(&self) {
        // SAFETY: The previous state need not be asked for.
        let code = unsafe {
            self.surface.set_purgeable(
                IOSurfacePurgeabilityState::PurgeableVolatile.0,
                ptr::null_mut(),
            )
        };
        debug_assert_eq!(code, 0, "IOSurfaceSetPurgeable failed");
    }

    /// Takes the memory back. `false` if the system already gave it away and the content is lost.
    fn set_resident(&self) -> bool {
        let mut old = IOSurfacePurgeabilityState::PurgeableEmpty.0;
        // SAFETY: `old` outlives the call.
        let code = unsafe {
            self.surface
                .set_purgeable(IOSurfacePurgeabilityState::PurgeableNonVolatile.0, &mut old)
        };
        code == 0 && old != IOSurfacePurgeabilityState::PurgeableEmpty.0
    }

    /// Brings the content up to the state of `front`. `self` must be locked for writing.
    ///
    /// On return the rows are packed tight, as the user expects them.
    fn catch_up(&mut self, front: &Frame, layout: &Layout) -> Result<(), SoftBufferError> {
        front.lock(IOSurfaceLockOptions::ReadOnly)?;
        let (src, dst) = (front.base(), self.base());
        let copy = |x: usize, y: usize, width: usize, height: usize| {
            for row in y..y + height {
                // SAFETY: `x + width <= layout.width` and `row < layout.height`, both offsets are
                // within `stride * height`. The surfaces differ, so the areas do not overlap. No
                // one writes `front`: the compositor only reads, and we write only to free ones.
                unsafe {
                    ptr::copy_nonoverlapping(
                        src.add(row * layout.stride + x * 4),
                        dst.add(row * layout.tight + x * 4),
                        width * 4,
                    );
                }
            }
        };
        match &self.stale {
            // With an unaligned width the last present spread the rows of this surface, and it
            // holds no solid frame: take the whole of it from `front`.
            Stale::Rects(rects) if layout.is_tight() => {
                for (x, y, width, height) in rects.iter().filter_map(|rect| layout.clamp(rect)) {
                    copy(x, y, width, height);
                }
            }
            _ => copy(0, 0, layout.width, layout.height),
        }
        front.unlock(IOSurfaceLockOptions::ReadOnly);
        self.stale = Stale::Rects(Vec::new());
        Ok(())
    }
}

/// The surfaces of a window. Shared by `IOSurfaceImpl` and the observer that frees them on a timer.
#[derive(Debug, Default)]
struct Pool {
    /// The last shown frame.
    front: Option<Frame>,
    /// The rest. The compositor may still hold some of them.
    back: Vec<Frame>,
    /// The content cannot be trusted: the scale changed.
    invalid: bool,
    /// The window is off the screen.
    hidden: bool,
    /// The idle timer is set.
    timer: bool,
    last_present: Option<Instant>,
}

impl Pool {
    /// Forgets the surfaces. The layer holds the shown one until it gets a new one.
    fn clear(&mut self) {
        self.front = None;
        self.back.clear();
    }

    /// The surface for the next frame: the free one that is least behind.
    fn take_back(&mut self, layout: &Layout) -> Result<Frame, SoftBufferError> {
        for attempt in 0..GIVE_UP {
            let free = (0..self.back.len())
                .filter(|&index| !self.back[index].surface.is_in_use())
                .min_by_key(|&index| self.back[index].unused);
            if let Some(index) = free {
                return Ok(self.back.swap_remove(index));
            }
            let late = attempt >= COMPOSITOR_LATE && self.back.len() + 1 < MAX_SURFACES;
            if self.back.is_empty() || late {
                return Frame::new(layout);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        // The compositor frees nothing. A torn frame is better than memory that grows without
        // limit, so take the oldest one.
        let oldest = (0..self.back.len()).max_by_key(|&index| self.back[index].unused);
        match oldest {
            Some(index) => Ok(self.back.swap_remove(index)),
            None => Frame::new(layout),
        }
    }

    fn present(&mut self, mut frame: Frame, damage: Option<&[Rect]>) {
        for old in &mut self.back {
            old.stale.add(damage);
            old.unused = old.unused.saturating_add(1);
        }
        frame.unused = 0;
        if let Some(mut old) = self.front.replace(frame) {
            old.stale.add(damage);
            self.back.push(old);
        }
        if self.back.len() > 1 {
            self.back.retain(|old| old.unused < UNUSED_FRAMES);
        }
        self.last_present = Some(Instant::now());
    }
}

#[derive(Debug)]
struct Ivars {
    layer: SendCALayer,
    view: SendView,
    pool: Mutex<Pool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    // The name differs from `cg.rs`: Objective-C classes are shared by the whole process, and a
    // second copy of softbuffer in the program must not clash with it.
    #[name = "HitpadSoftbufferObserver"]
    #[ivars = Ivars]
    #[derive(Debug)]
    struct Observer;

    /// NSKeyValueObserving
    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            self.update(key_path, change);
        }
    }

    impl Observer {
        #[unsafe(method(hitpadIdle:))]
        fn idle(&self, _: Option<&AnyObject>) {
            self.release_spares();
        }

        #[unsafe(method(hitpadOcclusionChanged:))]
        fn occlusion_changed(&self, notification: &NSNotification) {
            self.update_occlusion(notification.object().as_deref());
        }
    }
);

impl Observer {
    fn new(layer: &CALayer, view: &NSObject) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars {
            layer: SendCALayer(layer.retain()),
            view: SendView(Weak::new(view)),
            pool: Mutex::default(),
        });
        // SAFETY: A plain `-[NSObject init]`.
        unsafe { msg_send![super(this), init] }
    }

    /// Do not call AppKit or CoreAnimation under this lock: they may call back into us.
    fn pool(&self) -> MutexGuard<'_, Pool> {
        self.ivars()
            .pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn update(
        &self,
        key_path: Option<&NSString>,
        change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
    ) {
        let layer = &self.ivars().layer;

        let change =
            change.expect("requested a change dictionary in `addObserver`, but none was provided");
        let new = change
            .objectForKey(unsafe { NSKeyValueChangeNewKey })
            .expect("requested change dictionary did not contain `NSKeyValueChangeNewKey`");

        // NOTE: Setting these values usually causes a quarter second animation to occur, which is
        // undesirable.
        //
        // However, since we're setting them inside an observer, there already is a transaction
        // ongoing, and as such we don't need to wrap this in a `CATransaction` ourselves.

        if key_path == Some(ns_string!("contentsScale")) {
            let new = new.downcast::<NSNumber>().unwrap();
            let scale_factor = new.as_cgfloat();

            // With the same size in pixels and a new scale the old frame is drawn wrong, and it
            // cannot be redrawn part by part.
            if layer.contentsScale() != scale_factor {
                self.pool().invalid = true;
            }

            // Set the scale factor of the layer to match the root layer when it changes (e.g. if
            // moved to a different monitor, or monitor settings changed).
            layer.setContentsScale(scale_factor);
        } else if key_path == Some(ns_string!("bounds")) {
            let new = new.downcast::<NSValue>().unwrap();
            let bounds = new.get_rect().expect("new bounds value was not CGRect");

            // Set `bounds` and `position` so that the new layer is inside the superlayer.
            //
            // This differs from just setting the `bounds`, as it also takes into account any
            // translation that the superlayer may have that we'd want to preserve.
            layer.setFrame(bounds);
        } else {
            panic!("unknown observed keypath {key_path:?}");
        }
    }

    /// Sets the idle timer if it is not set yet.
    ///
    /// One timer per run of frames: setting it again 60 times a second costs more than waking
    /// once and seeing that the animation still goes on.
    fn schedule_idle(&self, delay: Duration) {
        // Off the main thread there may be no run loop, and the timer would never fire. The spare
        // surfaces then just stay.
        if MainThreadMarker::new().is_none() || std::mem::replace(&mut self.pool().timer, true) {
            return;
        }
        // SAFETY: The selector is declared above and takes one object, `nil` is allowed. The run
        // loop holds `self` until it fires.
        let _: () = unsafe {
            msg_send![
                self,
                performSelector: sel!(hitpadIdle:),
                withObject: None::<&AnyObject>,
                afterDelay: delay.as_secs_f64()
            ]
        };
    }

    fn release_spares(&self) {
        let mut pool = self.pool();
        pool.timer = false;
        let quiet = pool.last_present.map_or(IDLE, |at| at.elapsed());
        if quiet < IDLE {
            drop(pool);
            self.schedule_idle(IDLE - quiet);
            return;
        }
        // If the compositor still holds one, its memory goes when it lets go.
        pool.back.clear();
        if pool.hidden {
            if let Some(front) = &pool.front {
                front.set_volatile();
            }
        }
    }

    /// The window was taken off the screen, brought back, covered or uncovered.
    fn update_occlusion(&self, changed: Option<&AnyObject>) {
        let Some(view) = self.ivars().view.0.load() else {
            return;
        };
        // SAFETY: `-[NSView window]` returns an `NSWindow` or nil.
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
        let Some(window) = window.filter(|window| changed.is_some_and(|c| ptr::eq(&**window, c)))
        else {
            return;
        };
        // SAFETY: `NSWindow` methods with no arguments, return `BOOL`, `BOOL` and `NSUInteger`.
        let (on_screen, minimized, occlusion): (bool, bool, usize) = unsafe {
            (
                msg_send![&*window, isVisible],
                msg_send![&*window, isMiniaturized],
                msg_send![&*window, occlusionState],
            )
        };

        // `orderOut` or a hidden app. A window minimized to the Dock or covered may be shown by
        // the system at any moment (thumbnail, Mission Control), leave their frame alone.
        let hidden = !on_screen && !minimized;
        let mut pool = self.pool();
        pool.hidden = hidden;
        if hidden {
            pool.back.clear();
        }
        let lost = match &pool.front {
            Some(front) if hidden => {
                front.set_volatile();
                false
            }
            Some(front) => !front.set_resident(),
            None => false,
        };
        if lost {
            pool.clear();
        }
        drop(pool);

        // Ask for a frame, winit turns `drawRect:` into `RedrawRequested`. Two reasons:
        //
        // - the system may have taken the frame while the window was hidden;
        // - a Slint 1.19 bug: on `Occluded` it clears the partial redraw cache, and with it the
        //   property subscriptions, but asks for no new frame. Until something else asks, the
        //   window does not notice changes. With `age() == 0`, as in `cg.rs`, the cache is not
        //   used, so this did not show on macOS before.
        if occlusion & OCCLUSION_STATE_VISIBLE != 0 {
            // SAFETY: An `NSView` method. Main thread: window notices only come there.
            let _: () = unsafe { msg_send![&*view, setNeedsDisplay: Bool::YES] };
        }
    }
}

#[derive(Debug)]
pub struct IOSurfaceImpl<D, W> {
    /// Our layer.
    layer: SendCALayer,
    /// The layer that our layer was created from.
    ///
    /// Can also be retrieved from `layer.superlayer()`.
    root_layer: SendCALayer,
    observer: Retained<Observer>,
    layout: Layout,
    window_handle: W,
    _display: PhantomData<D>,
}

impl<D, W> Drop for IOSurfaceImpl<D, W> {
    fn drop(&mut self) {
        // SAFETY: Registered in `new`, must be removed before the observer is deallocated.
        unsafe {
            self.root_layer
                .removeObserver_forKeyPath(&self.observer, ns_string!("contentsScale"));
            self.root_layer
                .removeObserver_forKeyPath(&self.observer, ns_string!("bounds"));
            NSNotificationCenter::defaultCenter().removeObserver(&self.observer);
        }
        // A set timer holds the observer for up to half a second more, give the memory back now.
        self.observer.pool().clear();

        // In 0.4.8 the layer stayed in the window along with the last frame:
        // https://github.com/rust-windowing/softbuffer/issues/333
        self.layer.removeFromSuperlayer();
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for IOSurfaceImpl<D, W> {
    type Context = D;
    type Buffer<'a>
        = BufferImpl<'a, D, W>
    where
        Self: 'a;

    fn new(window_src: W, _display: &D) -> Result<Self, InitError<W>> {
        // `NSView` can only be accessed from the main thread.
        let _mtm = MainThreadMarker::new().ok_or(SoftBufferError::PlatformError(
            Some("can only access Core Graphics handles from the main thread".to_string()),
            None,
        ))?;

        let RawWindowHandle::AppKit(handle) = window_src.window_handle()?.as_raw() else {
            return Err(InitError::Unsupported(window_src));
        };
        // SAFETY: The pointer came from `WindowHandle`, which ensures that the
        // `AppKitWindowHandle` contains a valid pointer to an `NSView`.
        //
        // We use `NSObject` here to avoid importing `objc2-app-kit`.
        let view: &NSObject = unsafe { handle.ns_view.cast().as_ref() };

        // Force the view to become layer backed
        let _: () = unsafe { msg_send![view, setWantsLayer: Bool::YES] };

        // SAFETY: `-[NSView layer]` returns an optional `CALayer`
        let root_layer: Option<Retained<CALayer>> = unsafe { msg_send![view, layer] };
        let root_layer = root_layer.expect("failed making the view layer-backed");

        // Add a sublayer, to avoid interfering with the root layer, since setting the contents of
        // e.g. a view-controlled layer is brittle.
        let layer = CALayer::new();
        root_layer.addSublayer(&layer);

        // Set the anchor point and geometry. Softbuffer's uses a coordinate system with the origin
        // in the top-left corner.
        //
        // NOTE: This doesn't really matter unless we start modifying the `position` of our layer
        // ourselves, but it's nice to have in place.
        layer.setAnchorPoint(CGPoint::new(0.0, 0.0));
        layer.setGeometryFlipped(true);

        // Do not use auto-resizing mask.
        //
        // This is done to work around a bug in macOS 14 and above, where views using auto layout
        // may end up setting fractional values as the bounds, and that in turn doesn't propagate
        // properly through the auto-resizing mask and with contents gravity.
        //
        // Instead, we keep the bounds of the layer in sync with the root layer using an observer,
        // see below.
        //
        // layer.setAutoresizingMask(kCALayerHeightSizable | kCALayerWidthSizable);

        let observer = Observer::new(&layer, view);
        // Observe changes to the root layer's bounds and scale factor, and apply them to our layer.
        //
        // The previous implementation updated the scale factor inside `resize`, but this works
        // poorly with transactions, and is generally inefficient. Instead, we update the scale
        // factor only when needed because the super layer's scale factor changed.
        //
        // Note that inherent in this is an explicit design decision: We control the `bounds` and
        // `contentsScale` of the layer directly, and instead let the `resize` call that the user
        // controls only be the size of the underlying buffer.
        //
        // SAFETY: Observer deregistered in `Drop` before the observer object is deallocated.
        unsafe {
            root_layer.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("contentsScale"),
                NSKeyValueObservingOptions::New | NSKeyValueObservingOptions::Initial,
                ptr::null_mut(),
            );
            root_layer.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("bounds"),
                NSKeyValueObservingOptions::New | NSKeyValueObservingOptions::Initial,
                ptr::null_mut(),
            );
            // No filter by window: the view may not be in a window yet. The handler sorts out
            // other windows.
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(hitpadOcclusionChanged:),
                Some(NSWindowDidChangeOcclusionStateNotification),
                None,
            );
        }

        // Set the content so that it is placed in the top-left corner if it does not have the same
        // size as the surface itself.
        //
        // TODO(madsmtm): Consider changing this to `kCAGravityResize` to stretch the content if
        // resized to something that doesn't fit, see #177.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });

        // Our alpha is always 0xff (see `present`), no need to blend the layer with what is behind.
        layer.setOpaque(true);

        // Grab initial width and height from the layer (whose properties have just been initialized
        // by the observer using `NSKeyValueObservingOptionInitial`).
        let size = layer.bounds().size;
        let scale_factor = layer.contentsScale();
        let width = (size.width * scale_factor) as usize;
        let height = (size.height * scale_factor) as usize;

        Ok(Self {
            layer: SendCALayer(layer),
            root_layer: SendCALayer(root_layer),
            observer,
            layout: Layout::new(width, height),
            _display: PhantomData,
            window_handle: window_src,
        })
    }

    #[inline]
    fn window(&self) -> &W {
        &self.window_handle
    }

    fn resize(&mut self, width: NonZeroU32, height: NonZeroU32) -> Result<(), SoftBufferError> {
        let layout = Layout::new(width.get() as usize, height.get() as usize);
        // Slint calls `resize` on every frame, so the same size must cost nothing.
        if layout != self.layout {
            self.layout = layout;
            self.observer.pool().clear();
        }
        Ok(())
    }

    fn buffer_mut(&mut self) -> Result<BufferImpl<'_, D, W>, SoftBufferError> {
        let layout = self.layout;
        let mut pool = self.observer.pool();
        let mut frame = pool.take_back(&layout)?;
        frame.lock(IOSurfaceLockOptions::empty())?;

        let invalid = std::mem::take(&mut pool.invalid);
        let synced = match &pool.front {
            // While the window is hidden the shown frame may have gone to the system.
            Some(front) if !invalid && front.set_resident() => {
                frame.catch_up(front, &layout).is_ok()
            }
            _ => false,
        };
        drop(pool);

        // SAFETY: The surface is locked for writing, `stride * height` is at least
        // `width * height * 4`, the address is page aligned. The memory is initialized: the
        // kernel hands out a new IOSurface zeroed.
        let pixels = NonNull::slice_from_raw_parts(
            unsafe { NonNull::new_unchecked(frame.base().cast::<u32>()) },
            layout.width * layout.height,
        );
        Ok(BufferImpl {
            pixels: Pixels(pixels),
            frame: Some(frame),
            age: u8::from(synced),
            imp: self,
        })
    }
}

/// The pixels of a locked surface.
#[derive(Debug)]
struct Pixels(NonNull<[u32]>);

// SAFETY: Points into a surface that the same `BufferImpl` owns alone.
unsafe impl Send for Pixels {}
// SAFETY: See above.
unsafe impl Sync for Pixels {}

#[derive(Debug)]
pub struct BufferImpl<'a, D, W> {
    imp: &'a mut IOSurfaceImpl<D, W>,
    /// `None` only after `present`. Locked for writing, rows packed tight.
    frame: Option<Frame>,
    pixels: Pixels,
    age: u8,
}

impl<D, W> Drop for BufferImpl<'_, D, W> {
    fn drop(&mut self) {
        // The buffer was taken and not shown. What was drawn in it is unknown, so next time it
        // is brought up to the whole shown frame.
        if let Some(mut frame) = self.frame.take() {
            frame.unlock(IOSurfaceLockOptions::empty());
            frame.stale = Stale::All;
            self.imp.observer.pool().back.push(frame);
        }
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> BufferImpl<'_, D, W> {
    /// `None` means everything changed.
    fn present_inner(mut self, damage: Option<&[Rect]>) -> Result<(), SoftBufferError> {
        let layout = self.imp.layout;
        // The rectangles are relative to the last frame. A new buffer has no last one.
        let damage = damage.filter(|_| self.age != 0);
        let frame = self.frame.take().expect("buffer is presented only once");

        let full = [(0, 0, layout.width, layout.height)];
        let clamped: Vec<_>;
        let rects = match damage {
            Some(damage) => {
                clamped = damage.iter().filter_map(|r| layout.clamp(r)).collect();
                &clamped[..]
            }
            None => &full[..],
        };

        // By the softbuffer 0.4 contract the high byte of a pixel means nothing, but
        // CoreAnimation sees alpha in it even on an `opaque` layer. `cg.rs` asked it not to read
        // it (`NoneSkipFirst`), IOSurface has no such mode.
        for &(x, y, width, height) in rects {
            for row in y..y + height {
                // SAFETY: `frame` is still locked, the rectangle is clamped to the frame, and no
                // one else holds `self.pixels`: `self` is passed by value.
                let row = unsafe {
                    std::slice::from_raw_parts_mut(
                        frame.base().cast::<u32>().add(row * layout.width + x),
                        width,
                    )
                };
                for pixel in row {
                    *pixel |= 0xff00_0000;
                }
            }
        }

        if !layout.is_tight() {
            // SAFETY: `frame` is locked, its size is `stride * height`.
            unsafe { spread_rows(frame.base(), &layout) };
        }
        frame.unlock(IOSurfaceLockOptions::empty());

        // The CALayer has a default action associated with a change in the layer contents, causing
        // a quarter second fade transition to happen every time a new buffer is applied. This can
        // be avoided by wrapping the operation in a transaction and disabling all actions.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        // SAFETY: An `IOSurface` in `contents` is not documented, but WebKit, Chromium and GTK
        // do it. The layer holds it itself.
        unsafe { self.imp.layer.setContents(Some(frame.surface.as_ref())) };
        CATransaction::commit();

        let mut pool = self.imp.observer.pool();
        pool.present(frame, damage);
        tracing::trace!(
            age = self.age,
            drawn = rects.iter().map(|r| r.2 * r.3).sum::<usize>(),
            total = layout.width * layout.height,
            spares = pool.back.len(),
            "present"
        );
        drop(pool);
        self.imp.observer.schedule_idle(IDLE);
        Ok(())
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> BufferInterface for BufferImpl<'_, D, W> {
    fn width(&self) -> NonZeroU32 {
        NonZeroU32::new(self.imp.layout.width as u32).unwrap()
    }

    fn height(&self) -> NonZeroU32 {
        NonZeroU32::new(self.imp.layout.height as u32).unwrap()
    }

    #[inline]
    fn pixels(&self) -> &[u32] {
        // SAFETY: The surface is locked until `present` or `Drop`, only we write to it.
        unsafe { self.pixels.0.as_ref() }
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: See `pixels`, `&mut self` makes it unique.
        unsafe { self.pixels.0.as_mut() }
    }

    fn age(&self) -> u8 {
        self.age
    }

    fn present(self) -> Result<(), SoftBufferError> {
        self.present_inner(None)
    }

    fn present_with_damage(self, damage: &[Rect]) -> Result<(), SoftBufferError> {
        self.present_inner(Some(damage))
    }
}

/// Spreads tightly packed rows out to the `IOSurface` stride.
///
/// Done in place: otherwise a width that is not a multiple of 4 pixels would need a third copy
/// of the frame. For a 980×660 window on Retina this is about a millisecond per frame.
///
/// # Safety
///
/// `base` points to `layout.stride * layout.height` writable bytes.
unsafe fn spread_rows(base: *mut u8, layout: &Layout) {
    // From the end: a row's new place is no closer than the old, rows not yet moved stay intact.
    for row in (1..layout.height).rev() {
        // SAFETY: Both areas are inside the buffer. They may overlap, hence `copy`.
        unsafe {
            ptr::copy(
                base.add(row * layout.tight),
                base.add(row * layout.stride),
                layout.tight,
            );
        }
    }
}

fn platform_error(message: String) -> SoftBufferError {
    SoftBufferError::PlatformError(Some(message), None)
}

/// The view of the window. A weak reference: the observer may outlive the window for a timer.
#[derive(Debug)]
struct SendView(Weak<NSObject>);

// SAFETY: We touch the view only on the main thread, from AppKit notices, and Objective-C weak
// references are thread safe themselves.
unsafe impl Send for SendView {}
// SAFETY: See above.
unsafe impl Sync for SendView {}

#[derive(Debug)]
struct SendCALayer(Retained<CALayer>);

// SAFETY: CALayer is dubiously thread safe, like most things in Core Animation.
// But since we make sure to do our changes within a CATransaction, it is
// _probably_ fine for us to use CALayer from different threads.
//
// See also:
// https://developer.apple.com/documentation/quartzcore/catransaction/1448267-lock?language=objc
// https://stackoverflow.com/questions/76250226/how-to-render-content-of-calayer-on-a-background-thread
unsafe impl Send for SendCALayer {}
// SAFETY: Same as above.
unsafe impl Sync for SendCALayer {}

impl Deref for SendCALayer {
    type Target = CALayer;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width: NonZeroU32::new(width).unwrap(),
            height: NonZeroU32::new(height).unwrap(),
        }
    }

    /// Draws a frame where every pixel has its own value and checks it after a present.
    fn paint(frame: &Frame, layout: &Layout, seed: u32) {
        for i in 0..layout.width * layout.height {
            // SAFETY: The index is inside the frame, the caller locked the surface.
            unsafe { *frame.base().cast::<u32>().add(i) = seed + i as u32 };
        }
    }

    fn pixel(frame: &Frame, layout: &Layout, x: usize, y: usize) -> u32 {
        // SAFETY: The coordinates are inside the frame, the caller locked the surface.
        unsafe { *frame.base().add(y * layout.stride + x * 4).cast::<u32>() }
    }

    /// Row shifts at any width: the shown frame reads by the IOSurface stride, the next buffer
    /// is solid again.
    #[test]
    fn rows_survive_any_width() {
        let rw = IOSurfaceLockOptions::empty();
        for width in 1..=67 {
            let layout = Layout::new(width, 23);
            let front = Frame::new(&layout).unwrap();
            front.lock(rw).unwrap();
            paint(&front, &layout, 1000);
            if !layout.is_tight() {
                // SAFETY: The surface is locked, the size matches.
                unsafe { spread_rows(front.base(), &layout) };
            }
            for y in 0..layout.height {
                for x in 0..width {
                    let expected = 1000 + (y * width + x) as u32;
                    assert_eq!(pixel(&front, &layout, x, y), expected, "{width}: {x},{y}");
                }
            }
            front.unlock(rw);

            let mut back = Frame::new(&layout).unwrap();
            back.lock(rw).unwrap();
            back.catch_up(&front, &layout).unwrap();
            for i in 0..width * layout.height {
                // SAFETY: The index is inside the frame, the surface is locked.
                let got = unsafe { *back.base().cast::<u32>().add(i) };
                assert_eq!(got, 1000 + i as u32, "{width}: {i}");
            }
            back.unlock(rw);
        }
    }

    /// With an aligned width only the stale parts are copied, at the edge and past it too.
    #[test]
    fn catch_up_copies_only_stale_rects() {
        let rw = IOSurfaceLockOptions::empty();
        let layout = Layout::new(16, 8);
        assert!(layout.is_tight());
        let (front, mut back) = (Frame::new(&layout).unwrap(), Frame::new(&layout).unwrap());
        front.lock(rw).unwrap();
        paint(&front, &layout, 1000);
        front.unlock(rw);

        back.lock(rw).unwrap();
        back.stale = Stale::Rects(vec![
            rect(2, 3, 4, 2),
            rect(14, 7, 100, 100),
            rect(99, 0, 1, 1),
        ]);
        back.catch_up(&front, &layout).unwrap();
        for y in 0..8 {
            for x in 0..16 {
                let copied = ((2..6).contains(&x) && (3..5).contains(&y)) || (x >= 14 && y == 7);
                let expected = if copied {
                    1000 + (y * 16 + x) as u32
                } else {
                    0
                };
                assert_eq!(pixel(&back, &layout, x, y), expected, "{x},{y}");
            }
        }
        back.unlock(rw);
    }

    #[test]
    fn stale_collapses_to_full() {
        let damage = [rect(0, 0, 1, 1); 3];
        let mut stale = Stale::Rects(Vec::new());
        for _ in 0..5 {
            stale.add(Some(&damage));
        }
        assert!(matches!(&stale, Stale::Rects(rects) if rects.len() == 15));
        stale.add(Some(&damage));
        assert!(matches!(stale, Stale::All));

        let mut stale = Stale::Rects(Vec::new());
        stale.add(None);
        assert!(matches!(stale, Stale::All));
    }

    /// Two surfaces take turns, no third is made, and an extra one goes by itself.
    #[test]
    fn pool_keeps_two_surfaces() {
        let layout = Layout::new(16, 8);
        let mut pool = Pool::default();
        for _ in 0..10 {
            let frame = pool.take_back(&layout).unwrap();
            pool.present(frame, None);
        }
        assert_eq!(pool.back.len(), 1);

        pool.back.push(Frame::new(&layout).unwrap());
        for _ in 0..=u32::from(UNUSED_FRAMES) {
            let frame = pool.take_back(&layout).unwrap();
            pool.present(frame, None);
        }
        assert_eq!(pool.back.len(), 1);
    }

    #[test]
    fn volatile_surface_comes_back() {
        let layout = Layout::new(16, 8);
        let frame = Frame::new(&layout).unwrap();
        frame.set_volatile();
        assert!(frame.set_resident());

        let mut old = 0;
        // SAFETY: `old` outlives the call.
        unsafe {
            frame
                .surface
                .set_purgeable(IOSurfacePurgeabilityState::PurgeableEmpty.0, &mut old)
        };
        assert!(!frame.set_resident());
    }

    #[test]
    fn surface_is_send() {
        fn check<T: Send>() {}
        check::<IOSurfaceImpl<(), ()>>();
        check::<BufferImpl<'_, (), ()>>();
    }
}

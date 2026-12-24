//! Бэкенд для macOS поверх `IOSurface`. Добавлен в kvak, в softbuffer 0.4.8 его нет.
//!
//! Зачем: `cg.rs` на каждый кадр выделяет новый `Vec`, а CoreAnimation копирует его к себе. Кадр
//! живёт в памяти процесса в нескольких экземплярах, а `age()` всегда 0, поэтому рендерер каждый
//! раз рисует окно целиком. `IOSurface` композитор читает напрямую, без копии.
//!
//! Как устроено:
//! - `front` показан на экране, писать в него нельзя;
//! - рисуем в свободную поверхность, перед этим догоняя её до `front` копией устаревших
//!   прямоугольников. Поэтому `age()` почти всегда 1, и рендереру не нужно помнить, что
//!   изменилось два кадра назад;
//! - через [`IDLE`] без новых кадров запасные поверхности освобождаются, остаётся одна.
//!
//! Слой, KVO и геометрия взяты из `cg.rs`. Подход с `IOSurface`, цветовое пространство через
//! `IOSurfaceSetValue` и выбор любой свободной поверхности взяты из черновиков
//! <https://github.com/rust-windowing/softbuffer/pull/329> и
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

/// Сколько ждать без новых кадров, прежде чем освободить запасные поверхности.
///
/// Меньше нельзя: пауза между кадрами обычной анимации не должна приводить к пересозданию. Больше
/// незачем: пересоздание с копией кадра Retina-окна 980×660 занимает около 2 мс.
const IDLE: Duration = Duration::from_millis(500);

/// Предел числа поверхностей: показанная, та, что композитор ещё не отпустил, и рабочая.
const MAX_SURFACES: usize = 3;

/// Сколько миллисекунд ждать, пока композитор отпустит вторую поверхность, прежде чем завести третью.
///
/// Обычно она уже свободна. Короткое ожидание изредка избавляет от лишних 10 МБ, длинное было бы
/// заметно как рывок.
const COMPOSITOR_LATE: u32 = 4;

/// Сколько миллисекунд ждать, если заняты все. Чуть больше кадра при 60 Гц.
const GIVE_UP: u32 = 20;

/// Третья поверхность нужна, только пока композитор запаздывает. Не пригодилась столько кадров
/// подряд, значит, пора её отпустить, не дожидаясь конца анимации.
const UNUSED_FRAMES: u8 = 60;

/// Сколько устаревших прямоугольников помнить на поверхность, дальше проще скопировать кадр целиком.
const MAX_STALE_RECTS: usize = 16;

/// `kCVPixelFormatType_32BGRA`. Форматы без альфы (`BGRX` и подобные) CoreAnimation не показывает.
const PIXEL_FORMAT_BGRA: i32 = 0x42475241;

/// `NSWindowOcclusionStateVisible`.
const OCCLUSION_STATE_VISIBLE: usize = 1 << 1;

// winit и так линкует AppKit; отдельная зависимость от objc2-app-kit ради одной константы не нужна.
#[link(name = "AppKit", kind = "framework")]
extern "C" {
    static NSWindowDidChangeOcclusionStateNotification: &'static NSString;
}

/// Раскладка кадра в памяти.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    width: usize,
    height: usize,
    /// Байт в строке у потребителя: softbuffer 0.4 обещает сплошной срез `width * height`.
    tight: usize,
    /// Байт в строке у `IOSurface`.
    stride: usize,
}

impl Layout {
    fn new(width: usize, height: usize) -> Self {
        let tight = width * 4;
        // IOSurface создаётся с любым шагом строки, но показывается не с любым: при
        // невыровненном шаге слой остаётся пустым (проверено на M1, macOS 27). GPU Apple хватает 16
        // байт, это 4 пикселя. Для остальных GPU берём то, что советует система.
        let align = if cfg!(target_arch = "aarch64") {
            16
        } else {
            // SAFETY: Константа фреймворка, живёт всё время работы процесса.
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

    /// Прямоугольник в границах кадра: `(x, y, ширина, высота)`.
    fn clamp(&self, rect: &Rect) -> Option<(usize, usize, usize, usize)> {
        let (x, y) = (rect.x as usize, rect.y as usize);
        let width = (rect.width.get() as usize).min(self.width.checked_sub(x)?);
        let height = (rect.height.get() as usize).min(self.height.checked_sub(y)?);
        (width > 0 && height > 0).then_some((x, y, width, height))
    }
}

/// Чем поверхность отстала от показанного кадра.
#[derive(Debug)]
enum Stale {
    Rects(Vec<Rect>),
    All,
}

impl Stale {
    /// `None` означает, что изменилось всё.
    fn add(&mut self, damage: Option<&[Rect]>) {
        match (&mut *self, damage) {
            (Self::Rects(rects), Some(damage)) if rects.len() + damage.len() <= MAX_STALE_RECTS => {
                rects.extend_from_slice(damage);
            }
            _ => *self = Self::All,
        }
    }
}

/// Одна поверхность.
#[derive(Debug)]
struct Frame {
    surface: CFRetained<IOSurfaceRef>,
    stale: Stale,
    /// Сколько кадров подряд поверхность не брали в работу.
    unused: u8,
}

// SAFETY: IOSurface потокобезопасна (в SDK помечена NS_SWIFT_SENDABLE), а её пиксели мы меняем
// только через `BufferImpl`, который владеет `Frame` единолично.
unsafe impl Send for Frame {}
// SAFETY: См. выше.
unsafe impl Sync for Frame {}

impl Frame {
    fn new(layout: &Layout) -> Result<Self, SoftBufferError> {
        let properties = CFMutableDictionary::<CFString, CFType>::empty();
        // SAFETY: Константы фреймворка, живут всё время работы процесса.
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
        // SAFETY: Ключи и типы значений соответствуют документации `IOSurfaceCreate`.
        let surface = unsafe { IOSurfaceRef::new(properties) }
            .filter(|surface| surface.bytes_per_row() == layout.stride)
            .ok_or_else(|| {
                platform_error(format!(
                    "IOSurfaceCreate failed for {}x{}",
                    layout.width, layout.height
                ))
            })?;

        // Без этого композитор считает, что пиксели уже в пространстве экрана, и на P3-дисплее
        // цвета становятся ядовитыми. Device RGB, потому что его же использует `cg.rs`.
        if let Some(list) = CGColorSpace::new_device_rgb().and_then(|space| space.property_list()) {
            // SAFETY: Для этого ключа ожидается property list цветового пространства.
            unsafe { surface.set_value(kIOSurfaceColorSpace, &list) };
        }

        Ok(Self {
            surface,
            stale: Stale::All,
            unused: 0,
        })
    }

    fn lock(&self, options: IOSurfaceLockOptions) -> Result<(), SoftBufferError> {
        // SAFETY: `seed` можно не передавать.
        match unsafe { self.surface.lock(options, ptr::null_mut()) } {
            0 => Ok(()),
            code => Err(platform_error(format!("IOSurfaceLock failed: {code:#x}"))),
        }
    }

    fn unlock(&self, options: IOSurfaceLockOptions) {
        // SAFETY: `seed` можно не передавать. Каждый вызов парный к `lock` с теми же флагами.
        let code = unsafe { self.surface.unlock(options, ptr::null_mut()) };
        debug_assert_eq!(code, 0, "IOSurfaceUnlock failed");
    }

    /// Адрес первого пикселя. Действителен, пока поверхность заблокирована.
    fn base(&self) -> *mut u8 {
        self.surface.base_address().as_ptr().cast()
    }

    /// Разрешает системе забрать память. До этого момента содержимое цело, но в расход
    /// процесса (`phys_footprint`) уже не входит.
    fn set_volatile(&self) {
        // SAFETY: Прежнее состояние можно не запрашивать.
        let code = unsafe {
            self.surface.set_purgeable(
                IOSurfacePurgeabilityState::PurgeableVolatile.0,
                ptr::null_mut(),
            )
        };
        debug_assert_eq!(code, 0, "IOSurfaceSetPurgeable failed");
    }

    /// Забирает память обратно. `false`, если система успела её отдать и содержимое потеряно.
    fn set_resident(&self) -> bool {
        let mut old = IOSurfacePurgeabilityState::PurgeableEmpty.0;
        // SAFETY: `old` живёт дольше вызова.
        let code = unsafe {
            self.surface
                .set_purgeable(IOSurfacePurgeabilityState::PurgeableNonVolatile.0, &mut old)
        };
        code == 0 && old != IOSurfacePurgeabilityState::PurgeableEmpty.0
    }

    /// Доводит содержимое до состояния `front`. `self` должна быть заблокирована на запись.
    ///
    /// На выходе строки лежат вплотную, как их ждёт потребитель.
    fn catch_up(&mut self, front: &Frame, layout: &Layout) -> Result<(), SoftBufferError> {
        front.lock(IOSurfaceLockOptions::ReadOnly)?;
        let (src, dst) = (front.base(), self.base());
        let copy = |x: usize, y: usize, width: usize, height: usize| {
            for row in y..y + height {
                // SAFETY: `x + width <= layout.width` и `row < layout.height`, оба смещения внутри
                // `stride * height`. Поверхности разные, значит, области не пересекаются. `front`
                // никто не пишет: композитор только читает, а мы пишем лишь в свободные.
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
            // При невыровненной ширине строки этой поверхности раздвинуты прошлым показом, и
            // сплошного кадра в ней нет: берём его целиком из `front`.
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

/// Поверхности окна. Общие для `IOSurfaceImpl` и наблюдателя, который чистит их по таймеру.
#[derive(Debug, Default)]
struct Pool {
    /// Последний показанный кадр.
    front: Option<Frame>,
    /// Остальные. Композитор может ещё держать часть из них.
    back: Vec<Frame>,
    /// Содержимому нельзя верить: сменился масштаб.
    invalid: bool,
    /// Окно убрано с экрана.
    hidden: bool,
    /// Таймер простоя взведён.
    timer: bool,
    last_present: Option<Instant>,
}

impl Pool {
    /// Забывает поверхности. Показанную держит слой, пока не получит новую.
    fn clear(&mut self) {
        self.front = None;
        self.back.clear();
    }

    /// Поверхность для следующего кадра: та из свободных, что отстала меньше всех.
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
        // Композитор не отпускает ничего. Возможный разрыв кадра лучше неограниченного роста
        // памяти, поэтому берём самую давнюю.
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
    // Имя отличается от `cg.rs`: классы Objective-C общие на процесс, и вторая копия softbuffer в
    // программе не должна с ним столкнуться.
    #[name = "KvakSoftbufferObserver"]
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
        #[unsafe(method(kvakIdle:))]
        fn idle(&self, _: Option<&AnyObject>) {
            self.release_spares();
        }

        #[unsafe(method(kvakOcclusionChanged:))]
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
        // SAFETY: Обычный `-[NSObject init]`.
        unsafe { msg_send![super(this), init] }
    }

    /// Под этой блокировкой нельзя звать AppKit и CoreAnimation: они могут позвать нас обратно.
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

            // При том же размере в пикселях и новом масштабе старый кадр нарисован не так, и
            // дорисовывать его частями нельзя.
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

    /// Заводит таймер простоя, если он ещё не заведён.
    ///
    /// Один таймер на серию кадров: перезаводить его 60 раз в секунду дороже, чем один раз
    /// проснуться и увидеть, что анимация ещё идёт.
    fn schedule_idle(&self, delay: Duration) {
        // Вне главного потока цикла событий может не быть, и таймер не сработает никогда. Запасные
        // поверхности тогда просто остаются.
        if MainThreadMarker::new().is_none() || std::mem::replace(&mut self.pool().timer, true) {
            return;
        }
        // SAFETY: Селектор объявлен выше и принимает один объект, `nil` допустим. Цикл событий
        // держит `self` до срабатывания.
        let _: () = unsafe {
            msg_send![
                self,
                performSelector: sel!(kvakIdle:),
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
        // Если композитор какую-то ещё держит, память уйдёт, когда он её отпустит.
        pool.back.clear();
        if pool.hidden {
            if let Some(front) = &pool.front {
                front.set_volatile();
            }
        }
    }

    /// Окно убрали с экрана, вернули, перекрыли или открыли.
    fn update_occlusion(&self, changed: Option<&AnyObject>) {
        let Some(view) = self.ivars().view.0.load() else {
            return;
        };
        // SAFETY: `-[NSView window]` возвращает `NSWindow` или nil.
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
        let Some(window) = window.filter(|window| changed.is_some_and(|c| ptr::eq(&**window, c)))
        else {
            return;
        };
        // SAFETY: Методы `NSWindow` без аргументов, возвращают `BOOL`, `BOOL` и `NSUInteger`.
        let (on_screen, minimized, occlusion): (bool, bool, usize) = unsafe {
            (
                msg_send![&*window, isVisible],
                msg_send![&*window, isMiniaturized],
                msg_send![&*window, occlusionState],
            )
        };

        // `orderOut` или скрытие приложения. Свёрнутое в Dock и перекрытое окно система может
        // показать в любой момент (миниатюра, Mission Control), их кадр не трогаем.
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

        // Просим нарисовать кадр, winit превращает `drawRect:` в `RedrawRequested`. Две причины:
        //
        // - система могла забрать кадр, пока окно было скрыто;
        // - ошибка Slint 1.19: на `Occluded` он очищает кэш частичной перерисовки, а вместе с ним
        //   подписки на свойства, но новый кадр не заказывает. Пока его не вызовет что-то ещё, окно
        //   не замечает изменений. При `age() == 0`, как в `cg.rs`, кэш не используется, поэтому
        //   раньше на macOS этого не было видно.
        if occlusion & OCCLUSION_STATE_VISIBLE != 0 {
            // SAFETY: Метод `NSView`. Мы на главном потоке: уведомления окон приходят только туда.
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
        // Взведённый таймер держит наблюдателя ещё до полусекунды, память возвращаем сразу.
        self.observer.pool().clear();

        // В 0.4.8 слой оставался в окне вместе с последним кадром:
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
            // Без фильтра по окну: представление может ещё не лежать в окне. Чужие окна
            // отсеивает обработчик.
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(kvakOcclusionChanged:),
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

        // Альфа у нас всегда 0xff (см. `present`), смешивать слой с фоном композитору незачем.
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
        // Slint зовёт `resize` на каждом кадре, поэтому прежний размер ничего не должен стоить.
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
            // Пока окно скрыто, показанный кадр мог быть отдан системе.
            Some(front) if !invalid && front.set_resident() => {
                frame.catch_up(front, &layout).is_ok()
            }
            _ => false,
        };
        drop(pool);

        // SAFETY: Поверхность заблокирована на запись, `stride * height` не меньше
        // `width * height * 4`, адрес выровнен по странице. Память инициализирована: новую
        // IOSurface ядро отдаёт обнулённой.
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

/// Пиксели заблокированной поверхности.
#[derive(Debug)]
struct Pixels(NonNull<[u32]>);

// SAFETY: Указывает в поверхность, которой единолично владеет тот же `BufferImpl`.
unsafe impl Send for Pixels {}
// SAFETY: См. выше.
unsafe impl Sync for Pixels {}

#[derive(Debug)]
pub struct BufferImpl<'a, D, W> {
    imp: &'a mut IOSurfaceImpl<D, W>,
    /// `None` только после `present`. Заблокирована на запись, строки лежат вплотную.
    frame: Option<Frame>,
    pixels: Pixels,
    age: u8,
}

impl<D, W> Drop for BufferImpl<'_, D, W> {
    fn drop(&mut self) {
        // Буфер взяли и не показали. Что в нём нарисовано, неизвестно, поэтому при следующем
        // обращении он будет догнан до показанного кадра целиком.
        if let Some(mut frame) = self.frame.take() {
            frame.unlock(IOSurfaceLockOptions::empty());
            frame.stale = Stale::All;
            self.imp.observer.pool().back.push(frame);
        }
    }
}

impl<D: HasDisplayHandle, W: HasWindowHandle> BufferImpl<'_, D, W> {
    /// `None` означает, что изменилось всё.
    fn present_inner(mut self, damage: Option<&[Rect]>) -> Result<(), SoftBufferError> {
        let layout = self.imp.layout;
        // Прямоугольники отсчитываются от прошлого кадра. Если буфер был новым, прошлого нет.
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

        // По договору softbuffer 0.4 старший байт пикселя ничего не значит, а CoreAnimation видит в
        // нём альфу даже у слоя с `opaque`. `cg.rs` просил её не читать (`NoneSkipFirst`), у
        // IOSurface такого режима нет.
        for &(x, y, width, height) in rects {
            for row in y..y + height {
                // SAFETY: `frame` ещё заблокирована, прямоугольник обрезан по границам кадра, а
                // `self.pixels` больше никто не держит: `self` передан по значению.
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
            // SAFETY: `frame` заблокирована, её размер `stride * height`.
            unsafe { spread_rows(frame.base(), &layout) };
        }
        frame.unlock(IOSurfaceLockOptions::empty());

        // The CALayer has a default action associated with a change in the layer contents, causing
        // a quarter second fade transition to happen every time a new buffer is applied. This can
        // be avoided by wrapping the operation in a transaction and disabling all actions.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        // SAFETY: `IOSurface` в `contents` не описана в документации, но так делают WebKit, Chromium
        // и GTK. Слой держит её сам.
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
        // SAFETY: Поверхность заблокирована до `present` или `Drop`, пишем в неё только мы.
        unsafe { self.pixels.0.as_ref() }
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: См. `pixels`, единственность даёт `&mut self`.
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

/// Раздвигает строки, лежащие вплотную, до шага `IOSurface`.
///
/// Делается на месте: иначе при ширине, не кратной 4 пикселям, пришлось бы держать третью копию
/// кадра. Для окна 980×660 на Retina это около миллисекунды на кадр.
///
/// # Safety
///
/// `base` указывает на `layout.stride * layout.height` байт, доступных для записи.
unsafe fn spread_rows(base: *mut u8, layout: &Layout) {
    // С конца: новое место строки не ближе старого, и ещё не перенесённые строки остаются целы.
    for row in (1..layout.height).rev() {
        // SAFETY: Обе области внутри буфера. Они могут пересекаться, поэтому `copy`.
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

/// Представление окна. Слабая ссылка: наблюдатель может пережить окно на время таймера.
#[derive(Debug)]
struct SendView(Weak<NSObject>);

// SAFETY: Обращаемся к представлению только на главном потоке, из уведомлений AppKit, а сами
// слабые ссылки Objective-C потокобезопасны.
unsafe impl Send for SendView {}
// SAFETY: См. выше.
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

    /// Рисует кадр, где у каждого пикселя своё значение, и проверяет его после показа.
    fn paint(frame: &Frame, layout: &Layout, seed: u32) {
        for i in 0..layout.width * layout.height {
            // SAFETY: Индекс внутри кадра, поверхность заблокирована вызывающим.
            unsafe { *frame.base().cast::<u32>().add(i) = seed + i as u32 };
        }
    }

    fn pixel(frame: &Frame, layout: &Layout, x: usize, y: usize) -> u32 {
        // SAFETY: Координаты внутри кадра, поверхность заблокирована вызывающим.
        unsafe { *frame.base().add(y * layout.stride + x * 4).cast::<u32>() }
    }

    /// Сдвиги строк при любой ширине: показанный кадр читается по шагу IOSurface, следующий буфер
    /// снова сплошной.
    #[test]
    fn rows_survive_any_width() {
        let rw = IOSurfaceLockOptions::empty();
        for width in 1..=67 {
            let layout = Layout::new(width, 23);
            let front = Frame::new(&layout).unwrap();
            front.lock(rw).unwrap();
            paint(&front, &layout, 1000);
            if !layout.is_tight() {
                // SAFETY: Поверхность заблокирована, размер совпадает.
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
                // SAFETY: Индекс внутри кадра, поверхность заблокирована.
                let got = unsafe { *back.base().cast::<u32>().add(i) };
                assert_eq!(got, 1000 + i as u32, "{width}: {i}");
            }
            back.unlock(rw);
        }
    }

    /// При выровненной ширине копируется только устаревшее, в том числе у края и за ним.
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

    /// Обе поверхности чередуются, третья не заводится, а лишняя уходит сама.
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
        // SAFETY: `old` живёт дольше вызова.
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

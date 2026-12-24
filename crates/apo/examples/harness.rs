// SPDX-License-Identifier: Apache-2.0
//! Loads the finished DLL the way the audio engine of Windows does and checks what a person
//! would notice. Installs nothing, and runs under Wine as well.
//!
//!     harness hitpad_apo.dll
//!
//! It speaks to the DLL through the declarations of Microsoft from the crate `windows`; the DLL
//! has its own. scripts/build-apo.sh --check runs it.

#[cfg(not(windows))]
fn main() {
    eprintln!("this harness runs on Windows or under Wine");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    let dll = std::env::args().nth(1).expect("harness <hitpad_apo.dll>");
    host::run(std::path::Path::new(&dll));
}

#[cfg(windows)]
mod host {
    use std::ffi::c_void;
    use std::mem::ManuallyDrop;
    use std::path::{Path, PathBuf};
    use std::ptr::null_mut;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
    use std::time::{Duration, Instant};

    use hitpad_dsp::link::{
        Broom, ENDPOINT_EFFECT, Feed, Memory, Mouth, Place, RAW_EFFECT, SIZE, SLOTS, STREAM_EFFECT, Stream,
        blank,
    };
    use windows::Win32::Foundation::*;
    use windows::Win32::Media::Audio::Apo::*;
    use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Memory::*;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, IPropertyStore_Impl};
    use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, Ref, implement, s};

    const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    const DEFAULT: GUID = GUID::from_u128(0xc18e2f7e_933d_4965_b7d1_1eef228d2af3);
    const RAW: GUID = GUID::from_u128(0x9e90ea20_b493_4fd1_a1a8_7e1361a956cf);
    const ENDPOINT: &str = "{1b2c3d4e-0000-4aaa-8bbb-00c0ffee0001}";
    const BLOCK: usize = 480;

    // ---- What the audio engine gives to an APO ----

    #[implement(IPropertyStore)]
    struct Properties(String);

    impl IPropertyStore_Impl for Properties_Impl {
        fn GetCount(&self) -> windows::core::Result<u32> {
            Ok(1)
        }
        fn GetAt(&self, _: u32, _: *mut PROPERTYKEY) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn GetValue(&self, key: *const PROPERTYKEY) -> windows::core::Result<PROPVARIANT> {
            // SAFETY: the DLL gives a whole key.
            let key = unsafe { &*key };
            assert_eq!(key.fmtid, GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e));
            assert_eq!(key.pid, 4);
            if self.0 == "number" {
                return Ok(PROPVARIANT::from(7u32));
            }
            // PROPVARIANT from a string is a BSTR. The registry gives LPWSTR.
            let mut value = PROPVARIANT::default();
            let text: Vec<u16> = self.0.encode_utf16().chain([0]).collect();
            // SAFETY: the text goes into memory of COM, which PropVariantClear frees.
            unsafe {
                let copy = windows::Win32::System::Com::CoTaskMemAlloc(text.len() * 2).cast::<u16>();
                copy.copy_from_nonoverlapping(text.as_ptr(), text.len());
                (&raw mut value).cast::<u16>().write(31);
                (&raw mut value).cast::<*mut u16>().add(1).write(copy);
            }
            Ok(value)
        }
        fn SetValue(&self, _: *const PROPERTYKEY, _: *const PROPVARIANT) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn Commit(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Shape {
        kind: GUID,
        channels: u32,
        bytes: u32,
        bits: u32,
        rate: u32,
    }

    impl Shape {
        const fn float(channels: u32, rate: u32) -> Self {
            Self { kind: FLOAT, channels, bytes: 4, bits: 32, rate }
        }
        const fn pcm(channels: u32, bytes: u32, rate: u32) -> Self {
            Self { kind: PCM, channels, bytes, bits: bytes * 8, rate }
        }
        fn frame(&self) -> usize {
            (self.channels * self.bytes) as usize
        }
    }

    #[implement(IAudioMediaType)]
    struct Media(Shape, WAVEFORMATEXTENSIBLE);

    impl Media {
        fn of(shape: Shape) -> IAudioMediaType {
            Media(shape, WAVEFORMATEXTENSIBLE::default()).into()
        }
    }

    impl IAudioMediaType_Impl for Media_Impl {
        fn IsCompressedFormat(&self) -> windows::core::Result<windows::core::BOOL> {
            Ok(FALSE)
        }
        fn IsEqual(&self, other: Ref<IAudioMediaType>) -> windows::core::Result<u32> {
            let mut format = UNCOMPRESSEDAUDIOFORMAT::default();
            // SAFETY: a living object and a whole structure.
            unsafe { other.ok()?.GetUncompressedAudioFormat(&mut format)? };
            Ok(if format.dwSamplesPerFrame == self.0.channels { 7 } else { 0 })
        }
        fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
            (&raw const self.1).cast_mut().cast()
        }
        fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> windows::core::Result<()> {
            // SAFETY: the DLL gives a whole structure.
            unsafe {
                *out = UNCOMPRESSEDAUDIOFORMAT {
                    guidFormatType: self.0.kind,
                    dwSamplesPerFrame: self.0.channels,
                    dwBytesPerSampleContainer: self.0.bytes,
                    dwValidBitsPerSample: self.0.bits,
                    fFramesPerSecond: self.0.rate as f32,
                    dwChannelMask: 0,
                }
            };
            Ok(())
        }
    }

    /// The object the audio engine wraps around an APO. All references are counted here.
    #[repr(C)]
    struct Outer {
        table: *const IUnknown_Vtbl,
        count: AtomicU32,
        inner: *mut c_void,
        queries: AtomicU32,
    }

    static OUTER: IUnknown_Vtbl =
        IUnknown_Vtbl { QueryInterface: outer_query, AddRef: outer_add_ref, Release: outer_release };

    unsafe extern "system" fn outer_query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        // SAFETY: `this` is an `Outer` whose inner object is alive.
        unsafe {
            let outer = &*this.cast::<Outer>();
            // A wrong inner IUnknown would come back here for ever.
            assert!(
                outer.queries.fetch_add(1, Relaxed) < 1000,
                "the inner object asks the outer one in a loop"
            );
            if *iid == IUnknown::IID {
                *out = this;
                outer.count.fetch_add(1, Relaxed);
                return S_OK;
            }
            let table = *outer.inner.cast::<*const IUnknown_Vtbl>();
            ((*table).QueryInterface)(outer.inner, iid, out)
        }
    }
    unsafe extern "system" fn outer_add_ref(this: *mut c_void) -> u32 {
        // SAFETY: as above.
        unsafe { (*this.cast::<Outer>()).count.fetch_add(1, Relaxed) + 1 }
    }
    unsafe extern "system" fn outer_release(this: *mut c_void) -> u32 {
        // SAFETY: as above.
        unsafe { (*this.cast::<Outer>()).count.fetch_sub(1, Relaxed) - 1 }
    }

    /// The loaded DLL and a folder for its files.
    pub struct Dll {
        get_class: unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT,
        can_unload: unsafe extern "system" fn() -> HRESULT,
        folder: PathBuf,
        imports: Vec<Import>,
    }

    /// One function the DLL takes from the system.
    struct Import {
        name: String,
        place: *mut usize,
        real: usize,
    }

    static CALLS: AtomicU32 = AtomicU32::new(0);

    extern "system" fn trap() -> usize {
        CALLS.fetch_add(1, Relaxed);
        0
    }

    impl Dll {
        fn load(from: &Path) -> Self {
            let folder = std::env::temp_dir().join(format!("hitpad-apo-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let path = folder.join("hitpad_apo.dll");
            std::fs::copy(from, &path).unwrap();
            let wide: Vec<u16> = path.to_str().unwrap().encode_utf16().chain([0]).collect();
            // SAFETY: the signatures are those of the documentation of COM.
            unsafe {
                let module = LoadLibraryW(windows::core::PCWSTR(wide.as_ptr())).unwrap();
                let get_class = GetProcAddress(module, s!("DllGetClassObject")).unwrap();
                let can_unload = GetProcAddress(module, s!("DllCanUnloadNow")).unwrap();
                Self {
                    get_class: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT,
                    >(get_class),
                    can_unload: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn() -> HRESULT,
                    >(can_unload),
                    folder,
                    imports: imports(module.0.cast()),
                }
            }
        }

        fn factory(&self, class: u128) -> IClassFactory {
            let mut out = null_mut();
            // SAFETY: whole values, and the result is an interface with one reference.
            unsafe {
                (self.get_class)(&GUID::from_u128(class), &IClassFactory::IID, &mut out).ok().unwrap();
                IClassFactory::from_raw(out)
            }
        }

        fn link(&self) -> PathBuf {
            self.folder.join(format!("{ENDPOINT}.link"))
        }

        fn write_link(&self, bytes: &[u8]) {
            // A file with a view cannot be made shorter, so it is written over.
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.link())
                .unwrap();
            file.write_all(bytes).unwrap();
            file.set_len(bytes.len() as u64).unwrap();
        }

        /// Runs `work`, in which the DLL must not call the system.
        fn without_system<R>(&self, work: impl FnOnce() -> R) -> R {
            for import in &self.imports {
                // SAFETY: the page was made writable in `imports`.
                unsafe { import.place.write_volatile(trap as *const () as usize) };
            }
            let before = CALLS.load(Relaxed);
            let result = work();
            for import in &self.imports {
                // SAFETY: as above.
                unsafe { import.place.write_volatile(import.real) };
            }
            assert_eq!(CALLS.load(Relaxed), before, "a call to the system in the middle of a block");
            result
        }
    }

    /// Reads the table of imports of a loaded module and makes it writable.
    unsafe fn imports(base: *mut u8) -> Vec<Import> {
        let mut found = Vec::new();
        // SAFETY: the layout of a loaded PE32+ file.
        unsafe {
            let at = |offset: usize| base.add(offset);
            let header = at(at(0x3c).cast::<u32>().read_unaligned() as usize);
            assert_eq!(header.add(24).cast::<u16>().read_unaligned(), 0x20b, "not a 64 bit DLL");
            let directory = header.add(24 + 112 + 8).cast::<u32>().read_unaligned() as usize;
            let mut entry = at(directory).cast::<[u32; 5]>();
            while (*entry)[4] != 0 {
                let [names, _, _, _, places] = *entry;
                let mut index = 0;
                loop {
                    let name = *at(names as usize).cast::<u64>().add(index);
                    let place = at(places as usize).cast::<usize>().add(index);
                    if name == 0 {
                        break;
                    }
                    let name = if name >> 63 == 0 {
                        std::ffi::CStr::from_ptr(at(name as usize + 2).cast()).to_str().unwrap().to_owned()
                    } else {
                        format!("#{}", name as u16)
                    };
                    let mut old = PAGE_PROTECTION_FLAGS(0);
                    VirtualProtect(place.cast(), 8, PAGE_READWRITE, &mut old).unwrap();
                    // The GNU toolchain takes these from msvcrt.dll. They only touch memory.
                    if !["memcpy", "memmove", "memset", "memcmp"].contains(&name.as_str()) {
                        found.push(Import { name, place, real: *place });
                    }
                    index += 1;
                }
                entry = entry.add(1);
            }
        }
        found
    }

    // ---- One stream ----

    #[derive(Clone, Copy, PartialEq)]
    enum Setup {
        V1,
        V2(GUID),
        V3(GUID),
        Discovery,
        Empty,
        Garbage,
    }

    struct Apo {
        object: Option<IAudioProcessingObject>,
        rt: Option<IAudioProcessingObjectRT>,
        configuration: Option<IAudioProcessingObjectConfiguration>,
        inner: Option<IUnknown>,
        outer: Box<Outer>,
        shape: Shape,
    }

    impl Apo {
        fn new(dll: &Dll, class: u128, setup: Setup, endpoint: &str) -> Self {
            let mut outer = Box::new(Outer {
                table: &OUTER,
                count: AtomicU32::new(1),
                inner: null_mut(),
                queries: AtomicU32::new(0),
            });
            let factory = dll.factory(class);
            // SAFETY: the calls the audio engine makes, in its order.
            unsafe {
                let address = (&raw mut *outer).cast::<c_void>();
                let controlling = ManuallyDrop::new(IUnknown::from_raw(address));
                let refused: windows::core::Result<IAudioProcessingObject> =
                    factory.CreateInstance(&*controlling);
                assert!(refused.is_err(), "an aggregated object may only be asked for IUnknown");
                let mut inner = null_mut();
                let table = Interface::vtable(&factory);
                (table.CreateInstance)(factory.as_raw(), address, &IUnknown::IID, &mut inner).ok().unwrap();
                assert_ne!(inner, address);
                assert_eq!(outer.count.load(Relaxed), 1, "the inner IUnknown is counted by itself");
                outer.inner = inner;
                let inner = IUnknown::from_raw(inner);
                let object: IAudioProcessingObject = inner.cast().unwrap();
                assert_eq!(outer.count.load(Relaxed), 2, "an interface is counted by the outer object");
                let same: IUnknown = object.cast().unwrap();
                assert_eq!(same.as_raw(), address, "IUnknown of every interface is the outer one");
                drop(same);
                inner.cast::<IAudioSystemEffects>().unwrap();
                inner.cast::<IAudioSystemEffects2>().unwrap();
                assert!(inner.cast::<IPropertyStore>().is_err());

                let properties: IPropertyStore = Properties(endpoint.into()).into();
                initialize(&object, class, setup, &properties);
                assert_eq!(
                    object.Initialize(&[0u8; 4]).unwrap_err().code(),
                    APOERR_ALREADY_INITIALIZED,
                    "initialized twice"
                );
                Self {
                    rt: Some(object.cast().unwrap()),
                    configuration: Some(object.cast().unwrap()),
                    object: Some(object),
                    inner: Some(inner),
                    outer,
                    shape: Shape::float(2, 48_000),
                }
            }
        }

        fn lock(&mut self, shape: Shape) -> windows::core::Result<()> {
            self.shape = shape;
            let media = Media::of(shape);
            let descriptor = APO_CONNECTION_DESCRIPTOR {
                Type: APO_CONNECTION_BUFFER_TYPE_ALLOCATED,
                pBuffer: 0,
                u32MaxFrameCount: BLOCK as u32,
                pFormat: ManuallyDrop::new(Some(media.clone())),
                u32Signature: 0x4144_4350,
            };
            let list = [&raw const descriptor];
            // SAFETY: whole descriptors that live through the call.
            let result = unsafe { self.configuration.as_ref().unwrap().LockForProcess(&list, &list) };
            drop(ManuallyDrop::into_inner(descriptor.pFormat));
            result
        }

        fn unlock(&self) {
            // SAFETY: a plain call.
            unsafe { self.configuration.as_ref().unwrap().UnlockForProcess() }.unwrap();
        }

        /// One block. Gives back the flags of the output.
        fn process(
            &self,
            dll: &Dll,
            input: &Buffer,
            output: &Buffer,
            frames: usize,
            flags: APO_BUFFER_FLAGS,
        ) -> i32 {
            let from = APO_CONNECTION_PROPERTY {
                pBuffer: input.start as usize,
                u32ValidFrameCount: frames as u32,
                u32BufferFlags: flags,
                u32Signature: 0x4143_5050,
            };
            let mut to = APO_CONNECTION_PROPERTY { pBuffer: output.start as usize, ..Default::default() };
            let list = [&raw const from];
            let mut outs = [&raw mut to];
            // SAFETY: whole properties, and buffers with room for the block.
            dll.without_system(|| unsafe {
                self.rt.as_ref().unwrap().APOProcess(1, list.as_ptr(), 1, outs.as_mut_ptr());
            });
            assert_eq!(to.u32ValidFrameCount, frames as u32);
            to.u32BufferFlags.0
        }
    }

    impl Drop for Apo {
        fn drop(&mut self) {
            (self.rt, self.configuration, self.object) = (None, None, None);
            if !std::thread::panicking() {
                assert_eq!(self.outer.count.load(Relaxed), 1, "references left");
            }
            self.inner = None;
        }
    }

    unsafe fn initialize(object: &IAudioProcessingObject, class: u128, setup: Setup, store: &IPropertyStore) {
        let base = |size| APOInitBaseStruct { cbSize: size, clsid: GUID::from_u128(class) };
        let endpoint = || ManuallyDrop::new(Some(store.clone()));
        /// The reference stays with the engine, so it is given back after the call.
        unsafe fn call<T>(object: &IAudioProcessingObject, data: &T) {
            // SAFETY: the bytes of a whole structure.
            unsafe {
                let bytes = std::slice::from_raw_parts(std::ptr::from_ref(data).cast::<u8>(), size_of::<T>());
                object.Initialize(bytes).expect("Initialize never refuses");
            }
        }
        // SAFETY: as in `call`.
        unsafe {
            match setup {
                Setup::V1 => {
                    let mut data = APOInitSystemEffects { APOInit: base(56), ..Default::default() };
                    data.pAPOEndpointProperties = endpoint();
                    call(object, &data);
                    ManuallyDrop::drop(&mut data.pAPOEndpointProperties);
                }
                Setup::V2(mode) => {
                    let mut data = APOInitSystemEffects2 { APOInit: base(88), ..Default::default() };
                    (data.pAPOEndpointProperties, data.AudioProcessingMode) = (endpoint(), mode);
                    call(object, &data);
                    ManuallyDrop::drop(&mut data.pAPOEndpointProperties);
                }
                Setup::Discovery => {
                    let mut data = APOInitSystemEffects2 { APOInit: base(88), ..Default::default() };
                    (data.pAPOEndpointProperties, data.AudioProcessingMode) = (endpoint(), DEFAULT);
                    data.InitializeForDiscoveryOnly = TRUE;
                    call(object, &data);
                    ManuallyDrop::drop(&mut data.pAPOEndpointProperties);
                }
                Setup::V3(mode) => {
                    let mut data = APOInitSystemEffects3 { APOInit: base(80), ..Default::default() };
                    (data.pAPOEndpointProperties, data.AudioProcessingMode) = (endpoint(), mode);
                    call(object, &data);
                    ManuallyDrop::drop(&mut data.pAPOEndpointProperties);
                }
                Setup::Empty => object.Initialize(&[]).expect("Initialize never refuses"),
                Setup::Garbage => object.Initialize(&[0xff; 61]).expect("Initialize never refuses"),
            }
        }
    }

    // ---- Memory ----

    /// Ends right before a page that cannot be touched.
    struct Buffer {
        base: *mut c_void,
        start: *mut u8,
        len: usize,
    }

    impl Buffer {
        fn new(len: usize) -> Self {
            let pages = len.div_ceil(4096) + 1;
            // SAFETY: a new region, of which the last page is closed.
            unsafe {
                let base = VirtualAlloc(None, pages * 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
                assert!(!base.is_null());
                let end = base.cast::<u8>().add((pages - 1) * 4096);
                let mut old = PAGE_PROTECTION_FLAGS(0);
                VirtualProtect(end.cast(), 4096, PAGE_NOACCESS, &mut old).unwrap();
                Self { base, start: end.sub(len), len }
            }
        }

        #[allow(clippy::mut_from_ref)]
        fn bytes(&self) -> &mut [u8] {
            // SAFETY: the harness has one thread per buffer and never holds two of these.
            unsafe { std::slice::from_raw_parts_mut(self.start, self.len) }
        }

        fn floats(&self) -> Vec<f32> {
            self.bytes().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
        }

        fn fill_floats(&self, f: impl Fn(usize) -> f32) {
            for (i, to) in self.bytes().chunks_exact_mut(4).enumerate() {
                to.copy_from_slice(&f(i).to_le_bytes());
            }
        }
    }

    impl Drop for Buffer {
        fn drop(&mut self) {
            // SAFETY: the region from `new`.
            let _ = unsafe { VirtualFree(self.base, 0, MEM_RELEASE) };
        }
    }

    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn fill(&mut self, bytes: &mut [u8]) {
            bytes.iter_mut().for_each(|b| *b = (self.next() >> 24) as u8);
        }
    }

    /// The side of hitpad: a view of the file, for good.
    fn memory(dll: &Dll) -> &'static Memory {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: the view is never unmapped.
        unsafe {
            Memory::at(
                map(std::fs::File::options()
                    .read(true)
                    .write(true)
                    .open(dll.link())
                    .unwrap()
                    .as_raw_handle()),
                SIZE,
            )
            .unwrap()
        }
    }

    fn map(file: *mut c_void) -> *const u8 {
        // SAFETY: an open handle.
        unsafe {
            let section = CreateFileMappingW(HANDLE(file), None, PAGE_READWRITE, 0, 0, None).unwrap();
            MapViewOfFile(section, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, SIZE).Value.cast()
        }
    }

    // ---- The checks ----

    const SHAPES: [Shape; 12] = [
        Shape::float(1, 48_000),
        Shape::float(2, 48_000),
        Shape::float(4, 16_000),
        Shape::float(8, 192_000),
        Shape::pcm(1, 2, 8_000),
        Shape::pcm(2, 2, 44_100),
        Shape::pcm(2, 3, 48_000),
        Shape::pcm(2, 4, 96_000),
        // These we cannot add to, and they still have to go through.
        Shape { kind: FLOAT, channels: 2, bytes: 8, bits: 64, rate: 48_000 },
        Shape { kind: GUID::from_u128(6), channels: 2, bytes: 1, bits: 8, rate: 8_000 },
        Shape::pcm(2, 1, 48_000),
        Shape::float(2, 768_000),
    ];

    pub fn run(from: &Path) {
        let dll = Dll::load(from);
        let names: Vec<&str> = dll.imports.iter().map(|import| import.name.as_str()).collect();
        println!("imports: {}", names.join(" "));
        type Check = (&'static str, fn(&Dll));
        let checks: [Check; 15] = [
            ("classes", classes),
            ("formats", formats),
            ("nothing installed: bit for bit", |dll| untouched(dll, "no file")),
            ("hitpad is closed: bit for bit", |dll| {
                dll.write_link(&blank());
                untouched(dll, "no hitpad");
            }),
            ("another version, another file: bit for bit", strangers),
            ("odd ways to begin", odd_beginnings),
            ("a sound is added", mixing),
            ("each one works only in its place", placement),
            ("hitpad vanishes in the middle of a sound", vanishing),
            ("silent and invalid blocks", silence),
            ("the ninth stream", crowd),
            ("after eight crashes", crashes),
            ("noise in the memory", noise),
            ("somebody holds the file", oplock),
            ("speed", speed),
        ];
        for (name, check) in checks {
            let _ = std::fs::remove_file(dll.link());
            check(&dll);
            // SAFETY: a plain call.
            assert_eq!(unsafe { (dll.can_unload)() }, S_OK, "{name}: something is still alive");
            println!("ok  {name}");
        }
        println!("all {} checks passed", checks.len());
    }

    fn classes(dll: &Dll) {
        let mut out = std::ptr::dangling_mut::<c_void>();
        // SAFETY: whole values.
        unsafe {
            let result = (dll.get_class)(&GUID::from_u128(42), &IClassFactory::IID, &mut out);
            assert_eq!((result, out), (CLASS_E_CLASSNOTAVAILABLE, null_mut()));
            let result = (dll.get_class)(&GUID::from_u128(STREAM_EFFECT), &IPropertyStore::IID, &mut out);
            assert_eq!((result, out), (E_NOINTERFACE, null_mut()));
            for class in [STREAM_EFFECT, RAW_EFFECT, ENDPOINT_EFFECT] {
                let factory = dll.factory(class);
                assert_eq!((dll.can_unload)(), S_FALSE);
                // Without an outer object, as a tool would make it.
                let object: IAudioProcessingObject = factory.CreateInstance(None).unwrap();
                drop(factory);
                assert_eq!((dll.can_unload)(), S_FALSE);
                assert_eq!(object.GetLatency().unwrap(), 0);
                let properties = object.GetRegistrationProperties().unwrap();
                assert_eq!((*properties).clsid, GUID::from_u128(class));
                assert_eq!((*properties).Flags, APO_FLAG_DEFAULT);
                assert_eq!((*properties).iidAPOInterfaceList[0], IAudioProcessingObject::IID);
                assert_eq!(
                    ((*properties).u32MaxInputConnections, (*properties).u32MaxInstances),
                    (1, u32::MAX)
                );
                CoTaskMemFree(Some(properties.cast()));
                object.Reset().unwrap();
                let (mut list, mut count) = (std::ptr::dangling_mut::<GUID>(), 1);
                let effects: IAudioSystemEffects2 = object.cast().unwrap();
                effects.GetEffectsList(&mut list, &mut count, HANDLE::default()).unwrap();
                assert_eq!((list, count), (null_mut(), 0));
            }
        }
    }

    fn formats(dll: &Dll) {
        let apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        let object = apo.object.as_ref().unwrap();
        for shape in SHAPES {
            let (media, other) = (Media::of(shape), Media::of(Shape { rate: 11_025, ..shape }));
            let ask = |input: bool, opposite: Option<&IAudioMediaType>| {
                let mut out = null_mut();
                let table = Interface::vtable(object);
                let ask = if input { table.IsInputFormatSupported } else { table.IsOutputFormatSupported };
                let opposite = opposite.map_or(null_mut(), Interface::as_raw);
                // SAFETY: living objects, and the answer has a reference of its own.
                unsafe {
                    (ask(object.as_raw(), opposite, media.as_raw(), &mut out), IAudioMediaType::from_raw(out))
                }
            };
            for input in [true, false] {
                let (result, answer) = ask(input, None);
                assert_eq!((result, answer.as_raw()), (S_OK, media.as_raw()), "{shape:?}");
                let (result, answer) = ask(input, Some(&Media::of(shape)));
                assert_eq!((result, answer.as_raw()), (S_OK, media.as_raw()), "{shape:?}");
                let (result, answer) = ask(input, Some(&other));
                assert_eq!((result, answer.as_raw()), (S_FALSE, other.as_raw()), "{shape:?}");
            }
        }
    }

    /// Any bits go through as they are, in place and from one buffer to another.
    fn untouched(dll: &Dll, why: &str) {
        let mut noise = Noise(7);
        for class in [STREAM_EFFECT, RAW_EFFECT, ENDPOINT_EFFECT] {
            for mode in [DEFAULT, RAW] {
                let mut apo = Apo::new(dll, class, Setup::V2(mode), ENDPOINT);
                for shape in SHAPES {
                    apo.lock(shape).unwrap();
                    let (input, output) =
                        (Buffer::new(BLOCK * shape.frame()), Buffer::new(BLOCK * shape.frame()));
                    for frames in [BLOCK, 1, 0, 147, BLOCK] {
                        let bytes = frames * shape.frame();
                        noise.fill(input.bytes());
                        output.bytes().fill(0xcc);
                        let sent = input.bytes().to_vec();
                        assert_eq!(apo.process(dll, &input, &output, frames, BUFFER_VALID), 1);
                        assert_eq!(output.bytes()[..bytes], sent[..bytes], "{why}: {shape:?}");
                        assert!(output.bytes()[bytes..].iter().all(|&b| b == 0xcc), "{why}: too much");
                        assert_eq!(apo.process(dll, &input, &input, frames, BUFFER_VALID), 1);
                        assert_eq!(input.bytes(), sent, "{why}: {shape:?} in place");
                    }
                    apo.unlock();
                }
            }
        }
    }

    fn strangers(dll: &Dll) {
        let mut noise = Noise(3);
        let mut other_version = blank();
        other_version[4] += 1;
        let mut garbage = vec![0; SIZE];
        noise.fill(&mut garbage);
        for (why, bytes) in [
            ("another version", other_version),
            ("garbage", garbage),
            ("short", blank()[..4096].to_vec()),
            ("empty", Vec::new()),
            ("long", [blank(), vec![0; 4096]].concat()),
        ] {
            let _ = std::fs::remove_file(dll.link());
            dll.write_link(&bytes);
            untouched(dll, why);
        }
    }

    fn odd_beginnings(dll: &Dll) {
        dll.write_link(&blank());
        let long = format!("{ENDPOINT}0");
        for (setup, endpoint) in [
            (Setup::Empty, ENDPOINT),
            (Setup::Garbage, ENDPOINT),
            (Setup::Discovery, ENDPOINT),
            (Setup::V2(DEFAULT), "number"),
            (Setup::V2(DEFAULT), ""),
            (Setup::V2(DEFAULT), "{short}"),
            (Setup::V2(DEFAULT), &long),
            (Setup::V2(DEFAULT), r"..\..\..\..\..\..\..\..\..\..\..\..\ab"),
        ] {
            let mut apo = Apo::new(dll, STREAM_EFFECT, setup, endpoint);
            let buffer = Buffer::new(BLOCK * 8);
            for _ in 0..3 {
                apo.lock(Shape::float(2, 48_000)).unwrap();
                assert_eq!(apo.lock(Shape::float(2, 48_000)).unwrap_err().code(), APOERR_APO_LOCKED);
                assert_eq!(Feed::find(memory(dll), |_| false).count(), 0, "{endpoint}");
                buffer.fill_floats(|i| i as f32);
                apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
                assert_eq!(buffer.floats()[959], 959.0);
                apo.unlock();
            }
            // SAFETY: a plain call.
            let twice = unsafe { apo.configuration.as_ref().unwrap().UnlockForProcess() };
            assert_eq!(twice.unwrap_err().code(), APOERR_ALREADY_UNLOCKED);
        }
    }

    fn mixing(dll: &Dll) {
        dll.write_link(&blank());
        let memory = memory(dll);
        let voice = |i: usize| ((i * 37) % 101) as f32 / 200.0 - 0.25;
        for setup in [Setup::V1, Setup::V2(DEFAULT), Setup::V3(DEFAULT)] {
            let mut apo = Apo::new(dll, STREAM_EFFECT, setup, ENDPOINT);
            apo.lock(Shape::float(2, 44_100)).unwrap();
            let mut feed = Feed::find(memory, |_| false).next().expect("the stream took a slot");
            assert_eq!(
                (feed.stream().rate, feed.stream().block, feed.stream().place),
                (44_100, BLOCK as u32, Place::Stream)
            );
            let (input, output) = (Buffer::new(BLOCK * 8), Buffer::new(BLOCK * 8));
            let mut loudness = 0;
            for block in 0..50 {
                let sound: Vec<f32> =
                    (0..BLOCK * 2).map(|i| ((block * BLOCK * 2 + i) % 89) as f32 / 400.0).collect();
                feed.push(&sound);
                input.fill_floats(voice);
                assert_eq!(apo.process(dll, &input, &output, BLOCK, BUFFER_VALID), 1);
                for (i, (out, sound)) in output.floats().iter().zip(&sound).enumerate() {
                    assert_eq!(*out, voice(i) + sound);
                }
                feed.levels(|power| loudness += (power > 1e-4) as u32);
            }
            assert_eq!((feed.gaps(), feed.clock()), (0, 50 * BLOCK as u64));
            // 50 blocks are 544 ms, and a level is 5 ms.
            assert!((100..=110).contains(&loudness), "{loudness}");
            apo.unlock();
            assert!(!feed.is_open());
        }
    }

    /// The one in a stream works for ordinary streams and the one for raw ones in raw streams, so
    /// nobody hears a sound twice.
    fn placement(dll: &Dll) {
        dll.write_link(&blank());
        let memory = memory(dll);
        for (class, setup, works) in [
            (STREAM_EFFECT, Setup::V2(DEFAULT), Some(Place::Stream)),
            (STREAM_EFFECT, Setup::V2(RAW), None),
            (RAW_EFFECT, Setup::V2(DEFAULT), None),
            (RAW_EFFECT, Setup::V2(RAW), Some(Place::Raw)),
            (RAW_EFFECT, Setup::V1, None),
            (ENDPOINT_EFFECT, Setup::V2(DEFAULT), Some(Place::Endpoint)),
            (ENDPOINT_EFFECT, Setup::V1, Some(Place::Endpoint)),
        ] {
            let mut apo = Apo::new(dll, class, setup, ENDPOINT);
            apo.lock(Shape::pcm(1, 2, 16_000)).unwrap();
            assert_eq!(Feed::find(memory, |_| false).next().map(|feed| feed.stream().place), works);
            apo.unlock();
        }
    }

    fn vanishing(dll: &Dll) {
        dll.write_link(&blank());
        let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        apo.lock(Shape::float(2, 48_000)).unwrap();
        let mut feed = Feed::find(memory(dll), |_| false).next().unwrap();
        feed.push(&[0.5; 1500]);
        let buffer = Buffer::new(BLOCK * 8);
        let mut out = Vec::new();
        for _ in 0..4 {
            buffer.fill_floats(|_| 0.25);
            apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
            out.extend(buffer.floats());
        }
        assert_eq!(out[1499], 0.75);
        let jump = out.windows(3).map(|w| (w[2] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.02, "a click of {jump}");
        // And from then on not a bit is changed.
        for _ in 0..200 {
            let mut noise = Noise(11);
            noise.fill(buffer.bytes());
            let sent = buffer.bytes().to_vec();
            apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
            assert_eq!(buffer.bytes(), sent);
        }
        apo.unlock();
    }

    fn silence(dll: &Dll) {
        dll.write_link(&blank());
        let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        apo.lock(Shape::float(2, 48_000)).unwrap();
        let (input, output) = (Buffer::new(BLOCK * 8), Buffer::new(BLOCK * 8));
        // What a silent buffer holds is not to be believed.
        input.fill_floats(|_| 5.0);
        assert_eq!(apo.process(dll, &input, &output, BLOCK, BUFFER_SILENT), 2);
        assert!(output.floats().iter().all(|&x| x == 0.0));
        assert_eq!(apo.process(dll, &input, &input, BLOCK, BUFFER_SILENT), 2);
        output.fill_floats(|_| 5.0);
        assert_eq!(apo.process(dll, &input, &output, BLOCK, BUFFER_INVALID), 0);
        assert_eq!(output.floats()[0], 5.0);
        let mut feed = Feed::find(memory(dll), |_| false).next().unwrap();
        for in_place in [false, true] {
            feed.push(&[0.125; BLOCK * 2]);
            let to = if in_place { &input } else { &output };
            assert_eq!(apo.process(dll, &input, to, BLOCK, BUFFER_SILENT), 1);
            assert!(to.floats().iter().all(|&x| x == 0.125));
        }
        apo.unlock();
    }

    fn crowd(dll: &Dll) {
        dll.write_link(&blank());
        let memory = memory(dll);
        let mut all: Vec<Apo> = (0..SLOTS + 1)
            .map(|_| {
                let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
                apo.lock(Shape::float(1, 48_000)).unwrap();
                apo
            })
            .collect();
        let mut feeds: Vec<Feed> = Feed::find(memory, |_| false).collect();
        assert_eq!(feeds.len(), SLOTS);
        feeds.iter_mut().enumerate().for_each(|(i, feed)| feed.push(&[(i + 1) as f32 / 16.0; BLOCK * 2]));
        let buffer = Buffer::new(BLOCK * 4);
        for (i, apo) in all.iter().enumerate() {
            buffer.fill_floats(|_| 0.0);
            apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
            let expected = if i < SLOTS { (i + 1) as f32 / 16.0 } else { 0.0 };
            assert!(buffer.floats().iter().all(|&x| x == expected), "stream {i}");
        }
        // One leaves, and the ninth gets its sounds from the next block on.
        all.remove(3).unlock();
        let ninth = all.last().unwrap();
        ninth.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
        let mut feed = Feed::find(memory, |index| index != 3).next().unwrap();
        feed.push(&[0.25; BLOCK * 2]);
        buffer.fill_floats(|_| 0.0);
        ninth.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
        assert!(buffer.floats().iter().all(|&x| x == 0.25));
        all.iter().for_each(Apo::unlock);
        assert_eq!(Feed::find(memory, |_| false).count(), 0);
    }

    /// The audio engine crashed so often that nothing is free. A hitpad that plays makes room.
    fn crashes(dll: &Dll) {
        dll.write_link(&blank());
        let memory = memory(dll);
        let stream = Stream { rate: 48_000, block: BLOCK as u32, place: Place::Stream };
        (0..SLOTS).for_each(|_| _ = Mouth::open(memory, stream));
        let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        apo.lock(Shape::float(1, 48_000)).unwrap();
        let buffer = Buffer::new(BLOCK * 4);
        let mut broom = Broom::default();
        let voice = |i: usize| (i % 7) as f32 / 10.0;
        for _ in 0..=20 {
            buffer.fill_floats(voice);
            apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
            assert!(buffer.floats().iter().enumerate().all(|(i, &x)| x == voice(i)));
            broom.sweep(memory, 20);
        }
        apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
        let mut feed = Feed::find(memory, |_| false).next().unwrap();
        feed.push(&[0.25; BLOCK * 2]);
        buffer.fill_floats(|_| 0.0);
        apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
        assert!(buffer.floats().iter().all(|&x| x == 0.25));
        apo.unlock();
    }

    /// Another program writes whatever it likes. The worst it gets is a sound.
    fn noise(dll: &Dll) {
        dll.write_link(&blank());
        let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        apo.lock(Shape::float(2, 48_000)).unwrap();
        let start = std::ptr::from_ref(memory(dll)).cast::<AtomicU32>() as usize;
        let stop = Arc::new(AtomicBool::new(false));
        let writer = std::thread::spawn({
            let stop = stop.clone();
            move || {
                let mut noise = Noise(99);
                while !stop.load(Relaxed) {
                    let x = noise.next();
                    // Mostly the counters at the start of the slots, sometimes anywhere.
                    let slot = 64 + (x >> 8) as usize % SLOTS * ((SIZE - 64) / SLOTS);
                    let at = if !x.is_multiple_of(4) {
                        slot + (x >> 16) as usize % 192
                    } else {
                        (x >> 16) as usize % SIZE
                    };
                    let small = if x.is_multiple_of(3) { (x >> 40) as u32 % 4 } else { (x >> 32) as u32 };
                    // SAFETY: inside the view, on a multiple of four.
                    unsafe { (*((start + at / 4 * 4) as *const AtomicU32)).store(small, Relaxed) };
                }
            }
        });
        let buffer = Buffer::new(BLOCK * 8);
        let until = Instant::now() + Duration::from_secs(3);
        let mut blocks = 0;
        while Instant::now() < until {
            buffer.fill_floats(|i| (i % 7) as f32 / 10.0);
            apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
            assert!(buffer.floats().iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            blocks += 1;
            if blocks % 200 == 0 {
                apo.unlock();
                apo.lock(Shape::float(2, 48_000)).unwrap();
            }
        }
        stop.store(true, Relaxed);
        writer.join().unwrap();
        apo.unlock();
        assert!(blocks > 1000, "{blocks}");
    }

    /// Whoever may read the file may ask Windows for an oplock on it. Then an ordinary open waits
    /// until that program answers, and a microphone must not.
    fn oplock(dll: &Dll) {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::IO::{DeviceIoControl, OVERLAPPED};
        use windows::Win32::System::Ioctl::FSCTL_REQUEST_BATCH_OPLOCK;
        dll.write_link(&blank());
        const OVERLAPPED_FILE: u32 = 0x4000_0000;
        let file =
            std::fs::File::options().read(true).custom_flags(OVERLAPPED_FILE).open(dll.link()).unwrap();
        let mut overlapped = OVERLAPPED::default();
        // SAFETY: the request stays open until `file` is closed, and `overlapped` lives longer.
        let asked = unsafe {
            DeviceIoControl(
                HANDLE(file.as_raw_handle()),
                FSCTL_REQUEST_BATCH_OPLOCK,
                None,
                0,
                None,
                0,
                None,
                Some(&mut overlapped),
            )
        };
        let pending = asked.is_err_and(|e| e.code() == ERROR_IO_PENDING.to_hresult());
        if !pending {
            println!("    (no oplocks here, this one needs Windows)");
        }
        let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        let start = Instant::now();
        apo.lock(Shape::float(2, 48_000)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1), "waited for {:?}", start.elapsed());
        let buffer = Buffer::new(BLOCK * 8);
        buffer.fill_floats(|_| 0.5);
        apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
        assert!(buffer.floats().iter().all(|&x| x == 0.5));
        apo.unlock();
        drop(file);
        // The canceled request still writes its result into `overlapped`.
        std::thread::sleep(Duration::from_millis(100));
        assert!(overlapped.hEvent.is_invalid());
    }

    fn speed(dll: &Dll) {
        dll.write_link(&blank());
        let mut apo = Apo::new(dll, STREAM_EFFECT, Setup::V2(DEFAULT), ENDPOINT);
        apo.lock(Shape::float(2, 48_000)).unwrap();
        let buffer = Buffer::new(BLOCK * 8);
        let time = |mut feed: Option<&mut Feed>| {
            let mut all: Vec<Duration> = (0..4000)
                .map(|_| {
                    if let Some(feed) = &mut feed {
                        feed.push(&[0.1; BLOCK * 2]);
                    }
                    buffer.fill_floats(|i| (i % 7) as f32 / 100.0);
                    let start = Instant::now();
                    apo.process(dll, &buffer, &buffer, BLOCK, BUFFER_VALID);
                    start.elapsed()
                })
                .collect();
            all.sort();
            (all[2000], all[3960])
        };
        let idle = time(None);
        let mut feed = Feed::find(memory(dll), |_| false).next().unwrap();
        let busy = time(Some(&mut feed));
        println!(
            "    a block of 10 ms takes {:?} without hitpad (99%: {:?}), {:?} with a sound (99%: {:?})",
            idle.0, idle.1, busy.0, busy.1
        );
        assert!(busy.0 < Duration::from_micros(500));
        apo.unlock();
    }
}

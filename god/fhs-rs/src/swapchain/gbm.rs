//! `libgbm.so.1` для Chromium: буферы видеокарты без узла DRM.
//!
//! Chromium рисует в эти буферы и отдаёт их композитору без копии. Память даёт то же
//! устройство Vulkan, на котором рисует сам Chromium, поэтому лишней она не становится.
use super::*;
use core::sync::atomic::AtomicU32;

const LINEAR: u64 = 0;
const ANY_LAYOUT: u64 = 0x00ff_ffff_ffff_ffff;
const DRM_VERSION: u32 = 0xc040_6400;
/// Имя файла, который отвечает на вопросы вместо узла DRM.
const NODE: &[u8] = b"/god-render-node";

pub struct Device {
    fd: c_int,
}

pub struct Buffer {
    owner: *mut Device,
    size: [u32; 2],
    fd: c_int,
    row: u32,
    offset: u32,
    modifier: u64,
    /// Номер буфера: по нему программа отличает один от другого.
    id: u32,
    device: Object,
    image: Handle,
    memory: Handle,
    bytes: usize,
}

/// `struct gbm_import_fd_data`.
#[repr(C)]
struct ImportFd {
    fd: c_int,
    size: [u32; 2],
    row: u32,
    format: u32,
}

/// `struct gbm_import_fd_modifier_data`.
#[repr(C)]
struct ImportPlanes {
    size: [u32; 2],
    format: u32,
    count: u32,
    fds: [c_int; 4],
    rows: [c_int; 4],
    offsets: [c_int; 4],
    modifier: u64,
}

/// `struct drm_version`.
#[repr(C)]
struct Version {
    numbers: [c_int; 3],
    name_length: usize,
    name: *mut c_char,
    date_length: usize,
    date: *mut c_char,
    about_length: usize,
    about: *mut c_char,
}

unsafe extern "C" {
    fn dup(fd: c_int) -> c_int;
    fn lseek(fd: c_int, offset: c_long, from: c_int) -> c_long;
    fn mmap(place: *mut c_void, size: usize, access: c_int, flags: c_int, fd: c_int, offset: c_long) -> *mut c_void;
    fn munmap(place: *mut c_void, size: usize) -> c_int;
    fn readlink(path: *const c_char, out: *mut u8, size: usize) -> isize;
    fn snprintf(out: *mut c_char, size: usize, format: *const c_char, ...) -> c_int;
}

/// Устройство, на котором рисует программа.
static MAIN: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static NUMBER: AtomicU32 = AtomicU32::new(1);

pub fn enter(device: Object) {
    MAIN.store(device, Relaxed);
}

pub fn leave(device: Object) {
    let _ = MAIN.compare_exchange(device, ptr::null_mut(), Relaxed, Relaxed);
}

/// Формат Vulkan с тем же порядком байтов, что у формата DRM.
fn vulkan_format(fourcc: u32) -> Option<u32> {
    Some(match &fourcc.to_le_bytes() {
        b"AR24" | b"XR24" => 44,
        b"AB24" | b"XB24" => 37,
        b"R8  " => 9,
        b"GR88" => 16,
        _ => return None,
    })
}

unsafe fn give(buffer: Buffer) -> *mut Buffer {
    // SAFETY: память нужного размера, структура без требований к содержимому до записи.
    unsafe {
        let place = calloc(1, size_of::<Buffer>()).cast::<Buffer>();
        if !place.is_null() {
            place.write(buffer);
        }
        place
    }
}

unsafe fn make(owner: *mut Device, w: u32, h: u32, fourcc: u32) -> *mut Buffer {
    let device = MAIN.load(Relaxed);
    let (Some(format), false) = (vulkan_format(fourcc), device.is_null() || w == 0 || h == 0) else { return ptr::null_mut() };
    let mut made = Buffer {
        owner,
        size: [w, h],
        fd: -1,
        row: 0,
        offset: 0,
        modifier: LINEAR,
        id: NUMBER.fetch_add(1, Relaxed),
        device,
        image: 0,
        memory: 0,
        bytes: 0,
    };
    // SAFETY: структуры соответствуют заголовкам Vulkan, указатели живут до конца вызовов.
    unsafe {
        let external = ExternalInfo { kind: KIND_EXTERNAL_IMAGE, next: ptr::null(), handles: DMA_BUF };
        // Чтение и запись копированием, чтение в шейдере, рисование.
        const USAGE: u32 = 0x1 | 0x2 | 0x4 | 0x10;
        let wanted = ImageInfo {
            kind: KIND_IMAGE,
            next: (&raw const external).cast(),
            flags: 0,
            image_type: 1,
            format,
            size: [w, h, 1],
            mips: 1,
            layers: 1,
            samples: 1,
            tiling: 1,
            usage: USAGE,
            sharing: 0,
            family_count: 0,
            families: ptr::null(),
            layout: 0,
        };
        let mut needs = Requirements::default();
        let mut place = Layout::default();
        let mut result = call!(create_image(device, &wanted, ptr::null(), &mut made.image));
        if result == SUCCESS {
            call!(requirements(device, made.image, &mut needs));
            let export = ExternalInfo { kind: KIND_EXPORT, next: ptr::null(), handles: DMA_BUF };
            let index = needs.types.trailing_zeros();
            let memory = MemoryInfo { kind: KIND_MEMORY, next: (&raw const export).cast(), size: needs.size, index };
            result = call!(allocate(device, &memory, ptr::null(), &mut made.memory));
        }
        if result == SUCCESS {
            result = call!(bind(device, made.image, made.memory, 0));
        }
        if result == SUCCESS {
            call!(layout(device, made.image, &[1, 0, 0], &mut place));
            let wanted = FdInfo { kind: KIND_GET_FD, next: ptr::null(), memory: made.memory, handle: DMA_BUF };
            result = call!(get_fd(device, &wanted, &mut made.fd));
        }
        (made.row, made.offset, made.bytes) = (place.row as u32, place.offset as u32, needs.size as usize);
        if result != SUCCESS {
            clean(&made);
            return ptr::null_mut();
        }
        give(made)
    }
}

unsafe fn clean(buffer: &Buffer) {
    // SAFETY: дескриптор и объекты принадлежат этому буферу, устройство ещё существует.
    unsafe {
        if buffer.fd >= 0 {
            close(buffer.fd);
        }
        if !buffer.device.is_null() && buffer.device == MAIN.load(Relaxed) {
            call!(destroy_image(buffer.device, buffer.image, ptr::null()));
            call!(free_memory(buffer.device, buffer.memory, ptr::null()));
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_create_device(fd: c_int) -> *mut Device {
    // SAFETY: память нужного размера.
    unsafe {
        let device = calloc(1, size_of::<Device>()).cast::<Device>();
        if !device.is_null() {
            (*device).fd = fd;
        }
        device
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_device_destroy(device: *mut Device) {
    // SAFETY: память выдана в `gbm_create_device`.
    unsafe { free(device.cast()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_device_get_fd(device: *const Device) -> c_int {
    // SAFETY: указатель выдан в `gbm_create_device`.
    unsafe { (*device).fd }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_device_is_format_supported(_: *const Device, format: u32, _: u32) -> c_int {
    c_int::from(vulkan_format(format).is_some())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_create(owner: *mut Device, w: u32, h: u32, format: u32, _: u32) -> *mut Buffer {
    // SAFETY: аргументы проверяет `make`.
    unsafe { make(owner, w, h, format) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_create_with_modifiers(owner: *mut Device, w: u32, h: u32, format: u32, modifiers: *const u64, count: u32) -> *mut Buffer {
    // SAFETY: программа передала массив такой длины.
    unsafe {
        if !slice(modifiers, count).iter().any(|&m| m == LINEAR || m == ANY_LAYOUT) {
            return ptr::null_mut();
        }
        make(owner, w, h, format)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_create_with_modifiers2(owner: *mut Device, w: u32, h: u32, format: u32, modifiers: *const u64, count: u32, _: u32) -> *mut Buffer {
    // SAFETY: аргументы передаются без изменений.
    unsafe { gbm_bo_create_with_modifiers(owner, w, h, format, modifiers, count) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_import(owner: *mut Device, kind: u32, data: *const c_void, _: u32) -> *mut Buffer {
    const FD: u32 = 0x5503;
    const PLANES: u32 = 0x5504;
    // SAFETY: вид данных задаёт `kind`, дескриптор остаётся у программы, поэтому берётся копия.
    unsafe {
        let (size, fd, row, offset, modifier) = match kind {
            FD => {
                let given = &*data.cast::<ImportFd>();
                (given.size, given.fd, given.row, 0, ANY_LAYOUT)
            }
            PLANES => {
                let given = &*data.cast::<ImportPlanes>();
                if given.count != 1 {
                    return ptr::null_mut();
                }
                (given.size, given.fds[0], given.rows[0] as u32, given.offsets[0] as u32, given.modifier)
            }
            _ => return ptr::null_mut(),
        };
        const END: c_int = 2;
        let bytes = lseek(fd, 0, END).max(0) as usize;
        let id = NUMBER.fetch_add(1, Relaxed);
        let fd = dup(fd);
        give(Buffer { owner, size, fd, row, offset, modifier, id, device: ptr::null_mut(), image: 0, memory: 0, bytes })
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_destroy(buffer: *mut Buffer) {
    // SAFETY: указатель выдан в `give`.
    unsafe {
        if !buffer.is_null() {
            clean(&*buffer);
            free(buffer.cast());
        }
    }
}

/// Ответы о буфере: одна плоскость, остальных нет.
macro_rules! answers {
    ($($name:ident($buffer:ident $(, $plane:ident)?) -> $kind:ty = $value:expr;)*) => {$(
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name($buffer: *const Buffer $(, $plane: c_int)?) -> $kind {
            // SAFETY: указатель выдан в `give` и ещё не удалён.
            let $buffer = unsafe { &*$buffer };
            $value
        }
    )*};
}

answers! {
    gbm_bo_get_device(buffer) -> *mut Device = buffer.owner;
    gbm_bo_get_width(buffer) -> u32 = buffer.size[0];
    gbm_bo_get_height(buffer) -> u32 = buffer.size[1];
    gbm_bo_get_stride(buffer) -> u32 = buffer.row;
    gbm_bo_get_plane_count(_buffer) -> c_int = 1;
    gbm_bo_get_modifier(buffer) -> u64 = buffer.modifier;
    gbm_bo_get_handle(buffer) -> u64 = buffer.id.into();
    gbm_bo_get_handle_for_plane(buffer, _plane) -> u64 = buffer.id.into();
    gbm_bo_get_stride_for_plane(buffer, _plane) -> u32 = buffer.row;
    gbm_bo_get_offset(buffer, _plane) -> u32 = buffer.offset;
    gbm_bo_get_fd(buffer) -> c_int = unsafe { dup(buffer.fd) };
    gbm_bo_get_fd_for_plane(buffer, plane) -> c_int = if plane == 0 { unsafe { dup(buffer.fd) } } else { -1 };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_map(buffer: *const Buffer, x: u32, y: u32, _w: u32, _h: u32, _flags: u32, row: *mut u32, data: *mut *mut c_void) -> *mut c_void {
    const READ_WRITE: c_int = 3;
    const SHARED: c_int = 1;
    const FAILED: *mut c_void = usize::MAX as *mut c_void;
    // SAFETY: указатель выдан в `give`, размер памяти известен.
    unsafe {
        let buffer = &*buffer;
        let place = mmap(ptr::null_mut(), buffer.bytes, READ_WRITE, SHARED, buffer.fd, 0);
        if place == FAILED {
            return ptr::null_mut();
        }
        (*row, *data) = (buffer.row, place);
        place.byte_add(buffer.offset as usize + y as usize * buffer.row as usize + x as usize * 4)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gbm_bo_unmap(buffer: *const Buffer, data: *mut c_void) {
    // SAFETY: память отдал `gbm_bo_map` этого же буфера.
    unsafe { munmap(data, (*buffer).bytes) };
}

/// Файл с именем `NODE`: Chromium открывает его вместо узла DRM.
unsafe fn is_node(fd: c_int) -> bool {
    let (mut path, mut target) = ([0 as c_char; 40], [0u8; 512]);
    // SAFETY: размеры буферов передаются вместе с ними.
    let length = unsafe {
        snprintf(path.as_mut_ptr(), path.len(), c"/proc/self/fd/%d".as_ptr(), fd);
        readlink(path.as_ptr(), target.as_mut_ptr(), target.len())
    };
    target[..length.max(0) as usize].ends_with(NODE)
}

/// Chromium спрашивает у узла DRM имя драйвера и без ответа не запускается.
#[unsafe(no_mangle)]
unsafe extern "C" fn ioctl(fd: c_int, request: core::ffi::c_ulong, data: *mut c_void) -> c_int {
    static NEXT: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    const NEXT_LIBRARY: *mut c_void = usize::MAX as *mut c_void;
    // SAFETY: для чужих файлов вызов уходит дальше без изменений.
    unsafe {
        if request as u32 == DRM_VERSION && is_node(fd) {
            let version = &mut *data.cast::<Version>();
            version.numbers = [1, 0, 0];
            let put = |text: &[u8], out: *mut c_char, length: &mut usize| {
                if !out.is_null() {
                    ptr::copy_nonoverlapping(text.as_ptr(), out.cast(), text.len().min(*length));
                }
                *length = text.len();
            };
            put(b"god", version.name, &mut version.name_length);
            put(b"0", version.date, &mut version.date_length);
            put(b"God Terminal", version.about, &mut version.about_length);
            return 0;
        }
        if NEXT.load(Relaxed).is_null() {
            NEXT.store(dlsym(NEXT_LIBRARY, c"ioctl".as_ptr()), Relaxed);
        }
        let next: Option<unsafe extern "C" fn(c_int, core::ffi::c_ulong, *mut c_void) -> c_int> = mem::transmute(NEXT.load(Relaxed));
        next.map_or(-1, |next| next(fd, request, data))
    }
}

/// Имя ядра. С версии 6.0 Chromium поручает ожидание кадра ядру через `SYNC_FD`, но драйверы
/// здесь такого сигнала ядру не дают, и в окно попал бы недорисованный кадр. Для версий
/// постарше он дожидается видеокарты сам.
#[unsafe(no_mangle)]
unsafe extern "C" fn uname(out: *mut [u8; 390]) -> c_int {
    static NEXT: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    const NEXT_LIBRARY: *mut c_void = usize::MAX as *mut c_void;
    /// `release` идёт третьей из шести строк по 65 байт.
    const RELEASE: usize = 130;
    // SAFETY: `struct utsname` занимает ровно 390 байт.
    unsafe {
        if NEXT.load(Relaxed).is_null() {
            NEXT.store(dlsym(NEXT_LIBRARY, c"uname".as_ptr()), Relaxed);
        }
        let next: Option<unsafe extern "C" fn(*mut [u8; 390]) -> c_int> = mem::transmute(NEXT.load(Relaxed));
        let result = next.map_or(-1, |next| next(out));
        let out = &mut *out;
        if result == 0 && (out[RELEASE] >= b'6' || out[RELEASE + 1] != b'.') {
            out[RELEASE..RELEASE + 5].copy_from_slice(b"5.15\0");
        }
        result
    }
}

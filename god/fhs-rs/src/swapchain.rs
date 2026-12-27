//! Вывод кадров Vulkan на Wayland через буферы видеокарты (dmabuf).
//!
//! Mesa без узла DRM копирует каждый кадр в обычную память. Здесь программа рисует сразу
//! в буфер, который композитор читает сам. Если композитор такие буферы не принимает или
//! программе нужно что-то необычное, кадры по-прежнему выводит Mesa.
use crate::{dlopen, dlsym, getenv, Function, Lookup};
use core::ffi::{c_char, c_int, c_long, c_void, CStr};
use core::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use core::{cell::UnsafeCell, mem, ptr};

mod bench;

type Handle = u64;
type Object = *mut c_void;
type Status = c_int;

const SUCCESS: Status = 0;
const NOT_READY: Status = 1;
const TIMEOUT: Status = 2;
const INCOMPLETE: Status = 5;
const OUT_OF_MEMORY: Status = -1;
const SURFACE_LOST: Status = -1_000_000_000;

const PLATFORM_WAYLAND: u32 = 1;
const MODE_FIFO: u32 = 2;
const MODE_FIFO_RELAXED: u32 = 3;
const DMA_BUF: u32 = 0x200;
/// `B8G8R8A8_UNORM` и `B8G8R8A8_SRGB`: порядок байтов, который ждёт композитор.
const FORMATS: [u32; 2] = [44, 50];
const ARGB8888: u32 = 0x3432_5241;
const XRGB8888: u32 = 0x3432_5258;
const COMPOSITE_OPAQUE: u32 = 1;
/// `MUTABLE_FORMAT` и `DEFERRED_MEMORY_ALLOCATION` из флагов цепочки кадров.
const FLAG_MUTABLE: u32 = 4;
const FLAGS_KNOWN: u32 = FLAG_MUTABLE | 8;
const MOST_IMAGES: usize = 8;
const FOREVER: u64 = u64::MAX;

#[repr(C)]
struct Head {
    kind: u32,
    next: *const Head,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DeviceInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    queue_count: u32,
    queues: *const c_void,
    layer_count: u32,
    layers: *const *const c_char,
    extension_count: u32,
    extensions: *const *const c_char,
    features: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SwapchainInfo {
    kind: u32,
    next: *const Head,
    flags: u32,
    surface: *const Surface,
    min_images: u32,
    format: u32,
    color_space: u32,
    size: [u32; 2],
    layers: u32,
    usage: u32,
    sharing: u32,
    family_count: u32,
    families: *const u32,
    transform: u32,
    composite: u32,
    mode: u32,
    clipped: u32,
    old: Handle,
}

/// Начало поверхности, общее для загрузчика Vulkan и Mesa.
#[repr(C)]
struct Surface {
    platform: u32,
    display: Object,
    surface: Object,
}

#[repr(C)]
struct FormatList {
    kind: u32,
    next: *const c_void,
    count: u32,
    formats: *const u32,
}

#[repr(C)]
struct ExternalInfo {
    kind: u32,
    next: *const c_void,
    handles: u32,
}

#[repr(C)]
struct ImageInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    image_type: u32,
    format: u32,
    size: [u32; 3],
    mips: u32,
    layers: u32,
    samples: u32,
    tiling: u32,
    usage: u32,
    sharing: u32,
    family_count: u32,
    families: *const u32,
    layout: u32,
}

#[repr(C)]
#[derive(Default)]
struct Requirements {
    size: u64,
    alignment: u64,
    types: u32,
}

#[repr(C)]
struct MemoryInfo {
    kind: u32,
    next: *const c_void,
    size: u64,
    index: u32,
}

#[repr(C)]
struct FdInfo {
    kind: u32,
    next: *const c_void,
    memory: Handle,
    handle: u32,
}

#[repr(C)]
#[derive(Default)]
struct Layout {
    offset: u64,
    size: u64,
    row: u64,
    array: u64,
    depth: u64,
}

#[repr(C)]
struct SubmitInfo {
    kind: u32,
    next: *const c_void,
    wait_count: u32,
    waits: *const Handle,
    stages: *const u32,
    command_count: u32,
    commands: *const c_void,
    signal_count: u32,
    signals: *const Handle,
}

#[repr(C)]
struct PresentInfo {
    kind: u32,
    next: *const Head,
    wait_count: u32,
    waits: *const Handle,
    count: u32,
    chains: *const Handle,
    images: *const u32,
    results: *mut Status,
}

#[repr(C)]
struct PresentFences {
    kind: u32,
    next: *const Head,
    count: u32,
    fences: *const Handle,
}

#[repr(C)]
struct AcquireInfo {
    kind: u32,
    next: *const c_void,
    chain: Handle,
    timeout: u64,
    semaphore: Handle,
    fence: Handle,
    mask: u32,
}

#[repr(C)]
struct FenceInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
}

const DEVICE_QUEUE: u32 = 0;
const KIND_SUBMIT: u32 = 4;
const KIND_MEMORY: u32 = 5;
const KIND_FENCE: u32 = 8;
const KIND_IMAGE: u32 = 14;
const KIND_EXTERNAL_IMAGE: u32 = 1_000_072_001;
const KIND_EXPORT: u32 = 1_000_072_002;
const KIND_GET_FD: u32 = 1_000_074_002;
const KIND_FORMAT_LIST: u32 = 1_000_147_000;
const KIND_PRESENT_FENCES: u32 = 1_000_275_001;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    returned: i16,
}

#[repr(C)]
struct Time {
    seconds: c_long,
    nanoseconds: c_long,
}

unsafe extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(memory: *mut c_void);
    fn close(fd: c_int) -> c_int;
    fn poll(fds: *mut PollFd, count: usize, milliseconds: c_int) -> c_int;
    fn clock_gettime(clock: c_int, out: *mut Time) -> c_int;
    fn pthread_mutex_lock(mutex: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(mutex: *mut c_void) -> c_int;
}

/// `pthread_mutex_t`. Нули — готовый к работе обычный замок.
#[repr(C, align(8))]
struct Mutex(UnsafeCell<[u8; 64]>);

// SAFETY: доступ к содержимому идёт только через функции pthread.
unsafe impl Sync for Mutex {}

impl Mutex {
    const fn new() -> Self {
        Self(UnsafeCell::new([0; 64]))
    }

    fn with<T>(&self, work: impl FnOnce() -> T) -> T {
        // SAFETY: замок создан из нулей и никогда не перемещается.
        unsafe { pthread_mutex_lock(self.0.get().cast()) };
        let result = work();
        // SAFETY: замок закрыт этим же потоком строкой выше.
        unsafe { pthread_mutex_unlock(self.0.get().cast()) };
        result
    }
}

/// Очередь у драйвера одна, а отдавать ей работу можно только по одному.
static QUEUE: Mutex = Mutex::new();
static LIST: Mutex = Mutex::new();
static CHAINS: [AtomicPtr<Chain>; 64] = [const { AtomicPtr::new(ptr::null_mut()) }; 64];

/// Функции драйвера, которые подменяет или вызывает этот файл.
macro_rules! driver_functions {
    ($($name:ident = $vulkan:literal: fn($($arg:ty),*);)*) => {
        #[allow(non_upper_case_globals)]
        mod next {
            use super::*;
            $(pub static $name: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());)*
        }
        $(#[allow(clippy::missing_safety_doc)]
        unsafe fn $name() -> Option<unsafe extern "C" fn($($arg),*) -> Status> {
            // SAFETY: функция драйвера с этим именем имеет такую подпись; `None` — это ноль.
            unsafe { mem::transmute(next::$name.load(Relaxed)) }
        })*
        unsafe fn load(device: Object, find: Lookup) {
            $(
                // SAFETY: имя оканчивается нулём, устройство только что создано.
                let found = unsafe { find(device, concat!($vulkan, "\0").as_ptr().cast()) };
                next::$name.store(found.map_or(ptr::null_mut(), |f| f as *mut c_void), Relaxed);
            )*
            // До Vulkan 1.3 эта функция есть только под именем расширения.
            if next::submit2.load(Relaxed).is_null() {
                // SAFETY: то же, что и выше.
                let found = unsafe { find(device, c"vkQueueSubmit2KHR".as_ptr()) };
                next::submit2.store(found.map_or(ptr::null_mut(), |f| f as *mut c_void), Relaxed);
            }
        }
    };
}

driver_functions! {
    create_swapchain = "vkCreateSwapchainKHR": fn(Object, *const SwapchainInfo, *const c_void, *mut Handle);
    destroy_swapchain = "vkDestroySwapchainKHR": fn(Object, Handle, *const c_void);
    get_images = "vkGetSwapchainImagesKHR": fn(Object, Handle, *mut u32, *mut Handle);
    acquire = "vkAcquireNextImageKHR": fn(Object, Handle, u64, Handle, Handle, *mut u32);
    acquire2 = "vkAcquireNextImage2KHR": fn(Object, *const AcquireInfo, *mut u32);
    present = "vkQueuePresentKHR": fn(Object, *const PresentInfo);
    status = "vkGetSwapchainStatusKHR": fn(Object, Handle);
    wait_present = "vkWaitForPresentKHR": fn(Object, Handle, u64, u64);
    submit = "vkQueueSubmit": fn(Object, u32, *const c_void, Handle);
    submit2 = "vkQueueSubmit2": fn(Object, u32, *const c_void, Handle);
    bind_sparse = "vkQueueBindSparse": fn(Object, u32, *const c_void, Handle);
    queue_idle = "vkQueueWaitIdle": fn(Object);
    device_idle = "vkDeviceWaitIdle": fn(Object);
    get_queue = "vkGetDeviceQueue": fn(Object, u32, u32, *mut Object);
    create_image = "vkCreateImage": fn(Object, *const ImageInfo, *const c_void, *mut Handle);
    destroy_image = "vkDestroyImage": fn(Object, Handle, *const c_void);
    requirements = "vkGetImageMemoryRequirements": fn(Object, Handle, *mut Requirements);
    layout = "vkGetImageSubresourceLayout": fn(Object, Handle, *const [u32; 3], *mut Layout);
    allocate = "vkAllocateMemory": fn(Object, *const MemoryInfo, *const c_void, *mut Handle);
    free_memory = "vkFreeMemory": fn(Object, Handle, *const c_void);
    bind = "vkBindImageMemory": fn(Object, Handle, Handle, u64);
    get_fd = "vkGetMemoryFdKHR": fn(Object, *const FdInfo, *mut c_int);
    create_fence = "vkCreateFence": fn(Object, *const FenceInfo, *const c_void, *mut Handle);
    destroy_fence = "vkDestroyFence": fn(Object, Handle, *const c_void);
    wait_fences = "vkWaitForFences": fn(Object, u32, *const Handle, u32, u64);
    reset_fences = "vkResetFences": fn(Object, u32, *const Handle);
    fence_fd = "vkGetFenceFdKHR": fn(Object, *const fence::FenceFd, *mut c_int);
    import_semaphore = "vkImportSemaphoreFdKHR": fn(Object, *const fence::SemaphoreFd);
    destroy_device = "vkDestroyDevice": fn(Object, *const c_void);
}

/// Вызывает функцию драйвера. Без неё программа получает обычную ошибку Vulkan.
macro_rules! call {
    ($name:ident($($arg:expr),*)) => {
        match $name() {
            Some(function) => function($($arg),*),
            None => OUT_OF_MEMORY,
        }
    };
}

// Ниже макроса, потому что оба файла им пользуются.
pub mod fence;
mod gbm;

#[repr(C)]
struct Interface {
    name: *const c_char,
    version: c_int,
    request_count: c_int,
    requests: *const Message,
    event_count: c_int,
    events: *const Message,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Message {
    name: *const c_char,
    signature: *const c_char,
    types: *const *const Interface,
}

type Marshal = unsafe extern "C" fn(Object, u32, *const Interface, u32, u32, ...) -> Object;

/// Функции libwayland-client. Программа с окном Wayland её уже загрузила.
#[derive(Clone, Copy)]
struct Wayland {
    marshal: Marshal,
    wrap: unsafe extern "C" fn(Object) -> Object,
    unwrap: unsafe extern "C" fn(Object),
    set_queue: unsafe extern "C" fn(Object, Object),
    listen: unsafe extern "C" fn(Object, *const c_void, Object) -> c_int,
    destroy: unsafe extern "C" fn(Object),
    version: unsafe extern "C" fn(Object) -> u32,
    new_queue: unsafe extern "C" fn(Object) -> Object,
    free_queue: unsafe extern "C" fn(Object),
    roundtrip: unsafe extern "C" fn(Object, Object) -> c_int,
    prepare: unsafe extern "C" fn(Object, Object) -> c_int,
    cancel: unsafe extern "C" fn(Object),
    read: unsafe extern "C" fn(Object) -> c_int,
    dispatch: unsafe extern "C" fn(Object, Object) -> c_int,
    flush: unsafe extern "C" fn(Object) -> c_int,
    fd: unsafe extern "C" fn(Object) -> c_int,
    registry: *const Interface,
    buffer: *const Interface,
    callback: *const Interface,
}

impl Wayland {
    fn open() -> Option<Self> {
        const NOW: c_int = 2;
        // SAFETY: имена и подписи взяты из wayland-client-core.h.
        unsafe {
            let library = dlopen(c"libwayland-client.so.0".as_ptr(), NOW);
            if library.is_null() {
                return None;
            }
            macro_rules! find {
                ($name:literal) => {{
                    let found = dlsym(library, $name.as_ptr());
                    if found.is_null() {
                        return None;
                    }
                    mem::transmute(found)
                }};
            }
            Some(Self {
                marshal: find!(c"wl_proxy_marshal_flags"),
                wrap: find!(c"wl_proxy_create_wrapper"),
                unwrap: find!(c"wl_proxy_wrapper_destroy"),
                set_queue: find!(c"wl_proxy_set_queue"),
                listen: find!(c"wl_proxy_add_listener"),
                destroy: find!(c"wl_proxy_destroy"),
                version: find!(c"wl_proxy_get_version"),
                new_queue: find!(c"wl_display_create_queue"),
                free_queue: find!(c"wl_event_queue_destroy"),
                roundtrip: find!(c"wl_display_roundtrip_queue"),
                prepare: find!(c"wl_display_prepare_read_queue"),
                cancel: find!(c"wl_display_cancel_read"),
                read: find!(c"wl_display_read_events"),
                dispatch: find!(c"wl_display_dispatch_queue_pending"),
                flush: find!(c"wl_display_flush"),
                fd: find!(c"wl_display_get_fd"),
                registry: find!(c"wl_registry_interface"),
                buffer: find!(c"wl_buffer_interface"),
                callback: find!(c"wl_callback_interface"),
            })
        }
    }
}

/// Протокол linux-dmabuf версии 3. Лежит рядом с цепочкой, потому что ссылается сам на себя
/// и на описание `wl_buffer` из библиотеки.
struct Protocol {
    dmabuf: Interface,
    params: Interface,
    dmabuf_requests: [Message; 2],
    dmabuf_events: [Message; 2],
    params_requests: [Message; 4],
    params_events: [Message; 2],
    /// Описания аргументов: сначала `params`, потом буфер и пустые места.
    params_type: [*const Interface; 1],
    buffer_type: [*const Interface; 6],
    none: [*const Interface; 6],
}

impl Protocol {
    /// `self` должен больше не перемещаться.
    fn fill(&mut self, buffer: *const Interface) {
        let message = |name: &'static CStr, signature: &'static CStr, types: *const *const Interface| Message {
            name: name.as_ptr(),
            signature: signature.as_ptr(),
            types,
        };
        self.params_type = [&self.params];
        self.buffer_type[0] = buffer;
        let none = self.none.as_ptr();
        self.dmabuf_requests =
            [message(c"destroy", c"", none), message(c"create_params", c"n", self.params_type.as_ptr())];
        self.dmabuf_events = [message(c"format", c"u", none), message(c"modifier", c"3uuu", none)];
        self.params_requests = [
            message(c"destroy", c"", none),
            message(c"add", c"huuuuu", none),
            message(c"create", c"iiuu", none),
            message(c"create_immed", c"2niiuu", self.buffer_type.as_ptr()),
        ];
        self.params_events =
            [message(c"created", c"n", self.buffer_type.as_ptr()), message(c"failed", c"", none)];
        self.dmabuf = Interface {
            name: c"zwp_linux_dmabuf_v1".as_ptr(),
            version: 3,
            request_count: 2,
            requests: self.dmabuf_requests.as_ptr(),
            event_count: 2,
            events: self.dmabuf_events.as_ptr(),
        };
        self.params = Interface {
            name: c"zwp_linux_buffer_params_v1".as_ptr(),
            version: 3,
            request_count: 4,
            requests: self.params_requests.as_ptr(),
            event_count: 2,
            events: self.params_events.as_ptr(),
        };
    }
}

#[derive(Clone, Copy)]
struct Image {
    image: Handle,
    memory: Handle,
    buffer: Object,
    /// Кадр у программы или у композитора.
    busy: bool,
}

struct Chain {
    wl: Wayland,
    protocol: Protocol,
    device: Object,
    display: Object,
    queue: Object,
    surface: Object,
    dmabuf: Object,
    /// Номер объекта в списке композитора.
    global: u32,
    argb: bool,
    xrgb: bool,
    fifo: bool,
    size: [u32; 2],
    fence: Handle,
    count: usize,
    images: [Image; MOST_IMAGES],
    /// Ответ композитора о том, что пора рисовать следующий кадр.
    frame: Object,
    broken: bool,
}

#[repr(C)]
struct RegistryEvents {
    global: unsafe extern "C" fn(*mut Chain, Object, u32, *const c_char, u32),
    remove: unsafe extern "C" fn(*mut Chain, Object, u32),
}
static REGISTRY_EVENTS: RegistryEvents = RegistryEvents { global: on_global, remove: on_remove };

unsafe extern "C" fn on_global(chain: *mut Chain, _: Object, name: u32, interface: *const c_char, version: u32) {
    // SAFETY: libwayland передаёт обратно наш указатель и строку с нулём.
    unsafe {
        if version >= 3 && CStr::from_ptr(interface) == c"zwp_linux_dmabuf_v1" {
            (*chain).global = name;
        }
    }
}
unsafe extern "C" fn on_remove(_: *mut Chain, _: Object, _: u32) {}

#[repr(C)]
struct DmabufEvents {
    format: unsafe extern "C" fn(*mut Chain, Object, u32),
    modifier: unsafe extern "C" fn(*mut Chain, Object, u32, u32, u32),
}
static DMABUF_EVENTS: DmabufEvents = DmabufEvents { format: on_format, modifier: on_modifier };

unsafe extern "C" fn on_format(_: *mut Chain, _: Object, _: u32) {}
unsafe extern "C" fn on_modifier(chain: *mut Chain, _: Object, format: u32, high: u32, low: u32) {
    // Подходит только линейный порядок строк, его номер — ноль.
    if (high, low) != (0, 0) {
        return;
    }
    // SAFETY: libwayland передаёт обратно наш указатель.
    unsafe {
        match format {
            ARGB8888 => (*chain).argb = true,
            XRGB8888 => (*chain).xrgb = true,
            _ => {}
        }
    }
}

static BUFFER_EVENTS: unsafe extern "C" fn(*mut Image, Object) = on_release;
unsafe extern "C" fn on_release(image: *mut Image, _: Object) {
    // SAFETY: картинка живёт дольше своего буфера.
    unsafe { (*image).busy = false };
}

static FRAME_EVENTS: unsafe extern "C" fn(*mut Chain, Object, u32) = on_frame;
unsafe extern "C" fn on_frame(chain: *mut Chain, callback: Object, _: u32) {
    // SAFETY: цепочка удаляет незавершённый ответ раньше себя.
    unsafe {
        ((*chain).wl.destroy)(callback);
        (*chain).frame = ptr::null_mut();
    }
}

fn now() -> u64 {
    let mut time = Time { seconds: 0, nanoseconds: 0 };
    // SAFETY: функция только заполняет структуру. 1 — монотонные часы.
    unsafe { clock_gettime(1, &mut time) };
    time.seconds as u64 * 1_000_000_000 + time.nanoseconds as u64
}

const DESTROY: u32 = 1;

impl Chain {
    /// Подключается к композитору. `false`, если он не берёт буферы видеокарты.
    unsafe fn connect(&mut self, surface: Object) -> bool {
        let this: *mut Self = self;
        let wl = self.wl;
        self.protocol.fill(wl.buffer);
        // SAFETY: номера запросов и подписи взяты из wayland.xml и linux-dmabuf-v1.xml.
        unsafe {
            self.queue = (wl.new_queue)(self.display);
            let display = (wl.wrap)(self.display);
            self.surface = (wl.wrap)(surface);
            if self.queue.is_null() || display.is_null() || self.surface.is_null() {
                return false;
            }
            (wl.set_queue)(display, self.queue);
            (wl.set_queue)(self.surface, self.queue);
            let empty = ptr::null_mut::<c_void>();
            let registry = (wl.marshal)(display, 1, wl.registry, 1, 0, empty);
            (wl.unwrap)(display);
            if registry.is_null() {
                return false;
            }
            (wl.listen)(registry, (&raw const REGISTRY_EVENTS).cast(), this.cast());
            let mut ok = (wl.roundtrip)(self.display, self.queue) >= 0 && self.global != 0;
            if ok {
                let interface = &raw const self.protocol.dmabuf;
                let name = (*interface).name;
                self.dmabuf = (wl.marshal)(registry, 0, interface, 3, 0, self.global, name, 3u32, empty);
                ok = !self.dmabuf.is_null();
                if ok {
                    (wl.listen)(self.dmabuf, (&raw const DMABUF_EVENTS).cast(), this.cast());
                    ok = (wl.roundtrip)(self.display, self.queue) >= 0 && self.argb && self.xrgb;
                }
            }
            (wl.destroy)(registry);
            ok
        }
    }

    unsafe fn add_image(&mut self, info: &SwapchainInfo) -> Status {
        // SAFETY: структуры соответствуют заголовкам Vulkan, указатели живут до конца вызовов.
        unsafe {
            let mut list = FormatList { kind: KIND_FORMAT_LIST, next: ptr::null(), count: 0, formats: ptr::null() };
            let mut next = info.next;
            while let Some(head) = next.as_ref() {
                if head.kind == KIND_FORMAT_LIST {
                    let given = &*next.cast::<FormatList>();
                    (list.count, list.formats) = (given.count, given.formats);
                }
                next = head.next;
            }
            let has_list = list.count > 0;
            let external = ExternalInfo {
                kind: KIND_EXTERNAL_IMAGE,
                next: if has_list { (&raw const list).cast() } else { ptr::null() },
                handles: DMA_BUF,
            };
            // Другой формат тех же точек нужен, например, для перехода между UNORM и SRGB.
            let mutable = if info.flags & FLAG_MUTABLE != 0 { 0x8 | 0x100 } else { 0 };
            let wanted = ImageInfo {
                kind: KIND_IMAGE,
                next: (&raw const external).cast(),
                flags: mutable,
                image_type: 1,
                format: info.format,
                size: [info.size[0], info.size[1], 1],
                mips: 1,
                layers: 1,
                samples: 1,
                tiling: 1,
                usage: info.usage,
                sharing: 0,
                family_count: 0,
                families: ptr::null(),
                layout: 0,
            };
            let index = self.count;
            let mut made = Image { image: 0, memory: 0, buffer: ptr::null_mut(), busy: false };
            let result = call!(create_image(self.device, &wanted, ptr::null(), &mut made.image));
            if result != SUCCESS {
                return result;
            }
            // С этого места недоделанную картинку уберёт `Drop`.
            self.images[index] = made;
            self.count += 1;
            let mut needs = Requirements::default();
            call!(requirements(self.device, made.image, &mut needs));
            let export = ExternalInfo { kind: KIND_EXPORT, next: ptr::null(), handles: DMA_BUF };
            let memory = MemoryInfo {
                kind: KIND_MEMORY,
                next: (&raw const export).cast(),
                size: needs.size,
                index: needs.types.trailing_zeros(),
            };
            let result = call!(allocate(self.device, &memory, ptr::null(), &mut self.images[index].memory));
            if result != SUCCESS {
                return result;
            }
            let memory = self.images[index].memory;
            let result = call!(bind(self.device, made.image, memory, 0));
            if result != SUCCESS {
                return result;
            }
            let mut place = Layout::default();
            // Цветная плоскость, нулевой уровень, нулевой слой.
            call!(layout(self.device, made.image, &[1, 0, 0], &mut place));
            let mut fd = -1;
            let wanted = FdInfo { kind: KIND_GET_FD, next: ptr::null(), memory, handle: DMA_BUF };
            let result = call!(get_fd(self.device, &wanted, &mut fd));
            if result != SUCCESS {
                return result;
            }

            let wl = self.wl;
            let interface = &raw const self.protocol.params;
            let params = (wl.marshal)(self.dmabuf, 1, interface, 3, 0, ptr::null_mut::<c_void>());
            if params.is_null() {
                close(fd);
                return OUT_OF_MEMORY;
            }
            let none = ptr::null::<Interface>();
            (wl.marshal)(params, 1, none, 3, 0, fd, 0u32, place.offset as u32, place.row as u32, 0u32, 0u32);
            let format = if info.composite == COMPOSITE_OPAQUE { XRGB8888 } else { ARGB8888 };
            let [w, h] = info.size;
            let empty = ptr::null_mut::<c_void>();
            let buffer = (wl.marshal)(params, 3, wl.buffer, 3, 0, empty, w as c_int, h as c_int, format, 0u32);
            (wl.marshal)(params, 0, none, 3, DESTROY);
            // libwayland уже сделала свою копию дескриптора.
            close(fd);
            if buffer.is_null() {
                return OUT_OF_MEMORY;
            }
            self.images[index].buffer = buffer;
            (wl.listen)(buffer, (&raw const BUFFER_EVENTS).cast(), (&raw mut self.images[index]).cast());
            SUCCESS
        }
    }

    /// Ждёт событий композитора не дольше `limit` наносекунд.
    unsafe fn pump(&mut self, limit: u64) {
        let (wl, display, queue) = (self.wl, self.display, self.queue);
        // SAFETY: порядок вызовов взят из описания wl_display_prepare_read_queue.
        unsafe {
            if (wl.prepare)(display, queue) != 0 {
                self.broken |= (wl.dispatch)(display, queue) < 0;
                return;
            }
            (wl.flush)(display);
            const READABLE: i16 = 1;
            let mut fd = PollFd { fd: (wl.fd)(display), events: READABLE, returned: 0 };
            let wait = limit.div_ceil(1_000_000).min(1000) as c_int;
            if poll(&mut fd, 1, wait) > 0 {
                self.broken |= (wl.read)(display) < 0;
            } else {
                (wl.cancel)(display);
            }
            self.broken |= (wl.dispatch)(display, queue) < 0;
        }
    }

    unsafe fn acquire(&mut self, timeout: u64, semaphore: Handle, fence: Handle, out: *mut u32) -> Status {
        let start = now();
        // SAFETY: вызывает программа по правилам vkAcquireNextImageKHR.
        unsafe {
            // Забирает уже пришедшие ответы, даже если свободный кадр есть.
            self.pump(0);
            let index = loop {
                if self.broken {
                    return SURFACE_LOST;
                }
                if let Some(index) = self.images[..self.count].iter().position(|i| !i.busy) {
                    break index;
                }
                let spent = now() - start;
                if spent >= timeout {
                    return if timeout == 0 { NOT_READY } else { TIMEOUT };
                }
                self.pump(if timeout == FOREVER { FOREVER } else { timeout - spent });
            };
            // Композитор кадр уже дочитал, поэтому ждать программе нечего.
            let mut queue = ptr::null_mut();
            if let Some(get_queue) = get_queue() {
                get_queue(self.device, DEVICE_QUEUE, 0, &mut queue);
            }
            let result = signal(queue, &[], semaphore, fence);
            if result != SUCCESS {
                return result;
            }
            self.images[index].busy = true;
            *out = index as u32;
            SUCCESS
        }
    }

    unsafe fn show(&mut self, index: usize) -> Status {
        let wl = self.wl;
        // SAFETY: номера запросов wl_surface взяты из wayland.xml.
        unsafe {
            // Не больше секунды: скрытому окну композитор не отвечает вовсе.
            let start = now();
            while self.fifo && !self.frame.is_null() && !self.broken && now() - start < 1_000_000_000 {
                self.pump(100_000_000);
            }
            if self.broken || index >= self.count {
                return SURFACE_LOST;
            }
            let none = ptr::null::<Interface>();
            let version = (wl.version)(self.surface);
            let buffer = self.images[index].buffer;
            (wl.marshal)(self.surface, 1, none, version, 0, buffer, 0 as c_int, 0 as c_int);
            let [w, h] = self.size.map(|v| v as c_int);
            let damage = if version >= 4 { 9 } else { 2 };
            (wl.marshal)(self.surface, damage, none, version, 0, 0 as c_int, 0 as c_int, w, h);
            if self.fifo && self.frame.is_null() {
                self.frame = (wl.marshal)(self.surface, 3, wl.callback, version, 0, ptr::null_mut::<c_void>());
                if !self.frame.is_null() {
                    let this: *mut Self = self;
                    (wl.listen)((*this).frame, (&raw const FRAME_EVENTS).cast(), this.cast());
                }
            }
            (wl.marshal)(self.surface, 6, none, version, 0);
            (wl.flush)(self.display);
            SUCCESS
        }
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        let wl = self.wl;
        // SAFETY: программа обещает, что видеокарта с этими кадрами закончила.
        unsafe {
            for image in &self.images[..self.count] {
                if !image.buffer.is_null() {
                    (wl.marshal)(image.buffer, 0, ptr::null(), 1, DESTROY);
                }
                call!(destroy_image(self.device, image.image, ptr::null()));
                call!(free_memory(self.device, image.memory, ptr::null()));
            }
            if self.fence != 0 {
                call!(destroy_fence(self.device, self.fence, ptr::null()));
            }
            if !self.frame.is_null() {
                (wl.destroy)(self.frame);
            }
            if !self.dmabuf.is_null() {
                (wl.marshal)(self.dmabuf, 0, ptr::null(), 3, DESTROY);
            }
            if !self.surface.is_null() {
                (wl.unwrap)(self.surface);
            }
            if !self.queue.is_null() {
                (wl.flush)(self.display);
                (wl.free_queue)(self.queue);
            }
        }
    }
}

/// Ждёт семафоры программы и сообщает о готовности.
unsafe fn signal(queue: Object, waits: &[Handle], semaphore: Handle, fence: Handle) -> Status {
    const ALL_COMMANDS: u32 = 0x1_0000;
    const PART: usize = 16;
    let stages = [ALL_COMMANDS; PART];
    let mut rest = waits;
    // SAFETY: структуры живут до конца вызова, очередь закрыта замком.
    QUEUE.with(|| unsafe {
        loop {
            let (part, tail) = rest.split_at(rest.len().min(PART));
            rest = tail;
            let last = rest.is_empty();
            let info = SubmitInfo {
                kind: KIND_SUBMIT,
                next: ptr::null(),
                wait_count: part.len() as u32,
                waits: part.as_ptr(),
                stages: stages.as_ptr(),
                command_count: 0,
                commands: ptr::null(),
                signal_count: u32::from(last && semaphore != 0),
                signals: &semaphore,
            };
            let result = call!(submit(queue, 1, (&raw const info).cast(), if last { fence } else { 0 }));
            if last || result != SUCCESS {
                return result;
            }
        }
    })
}

/// Своя цепочка с этим номером. Чужие номера принадлежат Mesa.
unsafe fn ours(handle: Handle) -> Option<&'static mut Chain> {
    let pointer = handle as *mut Chain;
    if pointer.is_null() || !CHAINS.iter().any(|slot| slot.load(Relaxed) == pointer) {
        return None;
    }
    // SAFETY: в списке только живые цепочки, а обращения к одной цепочке упорядочивает программа.
    unsafe { Some(&mut *pointer) }
}

unsafe fn build(device: Object, info: &SwapchainInfo) -> Option<*mut Chain> {
    // SAFETY: поверхность создана загрузчиком или Mesa, начало у обеих одинаковое.
    unsafe {
        let off = getenv(c"GOD_VK_DMABUF".as_ptr());
        if !off.is_null() && CStr::from_ptr(off) == c"0" {
            return None;
        }
        let surface = info.surface.as_ref()?;
        let simple = surface.platform == PLATFORM_WAYLAND
            && FORMATS.contains(&info.format)
            && info.layers == 1
            && info.sharing == 0
            && info.flags & !FLAGS_KNOWN == 0
            && next::get_fd.load(Relaxed) != ptr::null_mut();
        if !simple {
            return None;
        }
        let wl = Wayland::open()?;
        let chain = calloc(1, size_of::<Chain>()).cast::<Chain>();
        if chain.is_null() {
            return None;
        }
        // Остальные поля верны и нулевыми, но `wl` состоит из указателей на функции.
        (&raw mut (*chain).wl).write(wl);
        let this = &mut *chain;
        this.device = device;
        this.display = surface.display;
        this.size = info.size;
        this.fifo = matches!(info.mode, MODE_FIFO | MODE_FIFO_RELAXED);
        let fence = FenceInfo { kind: KIND_FENCE, next: ptr::null(), flags: 0 };
        let count = (info.min_images as usize).max(if this.fifo { 3 } else { 4 });
        let ready = count <= MOST_IMAGES
            && this.connect(surface.surface)
            && call!(create_fence(device, &fence, ptr::null(), &mut this.fence)) == SUCCESS
            && (0..count).all(|_| this.add_image(info) == SUCCESS);
        if !ready || !keep(chain) {
            discard(chain);
            return None;
        }
        Some(chain)
    }
}

fn keep(chain: *mut Chain) -> bool {
    LIST.with(|| match CHAINS.iter().find(|slot| slot.load(Relaxed).is_null()) {
        Some(slot) => {
            slot.store(chain, Relaxed);
            true
        }
        None => false,
    })
}

unsafe fn discard(chain: *mut Chain) {
    // SAFETY: указатель получен от calloc и больше нигде не используется.
    unsafe {
        ptr::drop_in_place(chain);
        free(chain.cast());
    }
}

unsafe extern "C" fn our_create(device: Object, info: *const SwapchainInfo, alloc: *const c_void, out: *mut Handle) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        if let Some(chain) = build(device, &*info) {
            *out = chain as Handle;
            return SUCCESS;
        }
        let mut info = *info;
        if ours(info.old).is_some() {
            info.old = 0;
        }
        call!(create_swapchain(device, &info, alloc, out))
    }
}

unsafe extern "C" fn our_destroy(device: Object, handle: Handle, alloc: *const c_void) {
    // SAFETY: программа удаляет цепочку один раз и больше к ней не обращается.
    unsafe {
        if ours(handle).is_none() {
            call!(destroy_swapchain(device, handle, alloc));
            return;
        }
        let chain = handle as *mut Chain;
        LIST.with(|| {
            for slot in CHAINS.iter().filter(|slot| slot.load(Relaxed) == chain) {
                slot.store(ptr::null_mut(), Relaxed);
            }
        });
        discard(chain);
    }
}

unsafe extern "C" fn our_images(device: Object, handle: Handle, count: *mut u32, out: *mut Handle) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        let Some(chain) = ours(handle) else {
            return call!(get_images(device, handle, count, out));
        };
        if out.is_null() {
            *count = chain.count as u32;
            return SUCCESS;
        }
        let given = (*count as usize).min(chain.count);
        for (i, image) in chain.images[..given].iter().enumerate() {
            *out.add(i) = image.image;
        }
        *count = given as u32;
        if given < chain.count { INCOMPLETE } else { SUCCESS }
    }
}

unsafe extern "C" fn our_acquire(device: Object, handle: Handle, timeout: u64, semaphore: Handle, fence: Handle, out: *mut u32) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        match ours(handle) {
            Some(chain) => chain.acquire(timeout, semaphore, fence, out),
            None => call!(acquire(device, handle, timeout, semaphore, fence, out)),
        }
    }
}

unsafe extern "C" fn our_acquire2(device: Object, info: *const AcquireInfo, out: *mut u32) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        let AcquireInfo { chain, timeout, semaphore, fence, .. } = *info;
        match ours(chain) {
            Some(chain) => chain.acquire(timeout, semaphore, fence, out),
            None => call!(acquire2(device, info, out)),
        }
    }
}

unsafe extern "C" fn our_present(queue: Object, info: *const PresentInfo) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        let given = &*info;
        let chains = slice(given.chains, given.count);
        if !chains.iter().any(|&chain| ours(chain).is_some()) {
            return QUEUE.with(|| call!(present(queue, info)));
        }
        let Some(first) = chains.iter().find_map(|&chain| ours(chain)) else { return SURFACE_LOST };
        // Общей синхронизации с композитором у драйвера нет: кадр уходит полностью готовым.
        let (device, fence) = (first.device, first.fence);
        call!(reset_fences(device, 1, &fence));
        let mut worst = signal(queue, slice(given.waits, given.wait_count), 0, fence);
        if worst == SUCCESS {
            worst = call!(wait_fences(device, 1, &fence, 1, FOREVER));
        }
        for (i, &handle) in chains.iter().enumerate() {
            let result = match ours(handle) {
                _ if worst < 0 => worst,
                Some(chain) => chain.show(*given.images.add(i) as usize),
                // Окна Mesa и свои в одном вызове: семафоры уже дождались.
                None => {
                    let mut one = ptr::read(info);
                    (one.next, one.wait_count, one.count, one.results) = (ptr::null(), 0, 1, ptr::null_mut());
                    (one.chains, one.images) = (&handle, given.images.add(i));
                    QUEUE.with(|| call!(present(queue, &one)))
                }
            };
            if !given.results.is_null() {
                *given.results.add(i) = result;
            }
            if result < 0 {
                worst = result;
            }
        }
        let mut next = given.next;
        while let Some(head) = next.as_ref() {
            if head.kind == KIND_PRESENT_FENCES {
                let fences = &*next.cast::<PresentFences>();
                for &fence in slice(fences.fences, fences.count).iter().filter(|&&fence| fence != 0) {
                    signal(queue, &[], 0, fence);
                }
            }
            next = head.next;
        }
        worst
    }
}

unsafe fn slice<'a, T>(start: *const T, count: u32) -> &'a [T] {
    if start.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: программа передала массив такой длины.
    unsafe { core::slice::from_raw_parts(start, count as usize) }
}

unsafe extern "C" fn our_status(device: Object, handle: Handle) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        match ours(handle) {
            Some(chain) if chain.broken => SURFACE_LOST,
            Some(_) => SUCCESS,
            None => call!(status(device, handle)),
        }
    }
}

unsafe extern "C" fn our_wait_present(device: Object, handle: Handle, id: u64, timeout: u64) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        match ours(handle) {
            // Кадр отдан композитору ещё до возврата из vkQueuePresentKHR.
            Some(_) => SUCCESS,
            None => call!(wait_present(device, handle, id, timeout)),
        }
    }
}

// Очередь у драйвера общая с нашими короткими заданиями, поэтому и программа ходит к ней под замком.
unsafe extern "C" fn our_submit(queue: Object, count: u32, info: *const c_void, fence: Handle) -> Status {
    // SAFETY: аргументы передаются без изменений.
    QUEUE.with(|| unsafe { call!(submit(queue, count, info, fence)) })
}
unsafe extern "C" fn our_submit2(queue: Object, count: u32, info: *const c_void, fence: Handle) -> Status {
    // SAFETY: аргументы передаются без изменений.
    QUEUE.with(|| unsafe { call!(submit2(queue, count, info, fence)) })
}
unsafe extern "C" fn our_bind_sparse(queue: Object, count: u32, info: *const c_void, fence: Handle) -> Status {
    // SAFETY: аргументы передаются без изменений.
    QUEUE.with(|| unsafe { call!(bind_sparse(queue, count, info, fence)) })
}
unsafe extern "C" fn our_queue_idle(queue: Object) -> Status {
    // SAFETY: аргументы передаются без изменений.
    QUEUE.with(|| unsafe { call!(queue_idle(queue)) })
}
unsafe extern "C" fn our_device_idle(device: Object) -> Status {
    // SAFETY: аргументы передаются без изменений.
    QUEUE.with(|| unsafe { call!(device_idle(device)) })
}

unsafe extern "C" fn our_destroy_device(device: Object, alloc: *const c_void) {
    // SAFETY: устройством больше никто не пользуется, это обещает программа.
    unsafe {
        fence::leave(device);
        gbm::leave(device);
        call!(destroy_device(device, alloc));
    }
}

static CREATE_DEVICE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static FIND: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

type CreateDevice = unsafe extern "C" fn(Object, *const DeviceInfo, *const c_void, *mut Object) -> Status;

/// Создаёт устройство и добавляет расширения, без которых память наружу не отдать.
unsafe extern "C" fn create_device(physical: Object, info: *const DeviceInfo, alloc: *const c_void, out: *mut Object) -> Status {
    const ADDED: [&CStr; 2] = [c"VK_KHR_external_memory_fd", c"VK_EXT_external_memory_dma_buf"];
    // SAFETY: функция драйвера сохранена до выдачи этой, остальное задаёт программа.
    unsafe {
        let next: CreateDevice = mem::transmute(CREATE_DEVICE.load(Relaxed));
        let given = slice((*info).extensions, (*info).extension_count);
        let has = |name: &CStr| given.iter().any(|&e| CStr::from_ptr(e) == name);
        let names = calloc(given.len() + ADDED.len(), size_of::<*const c_char>()).cast::<*const c_char>();
        let mut result = OUT_OF_MEMORY;
        // Без окон кадры никуда не выводятся, и устройство остаётся как есть.
        if !names.is_null() && has(c"VK_KHR_swapchain") {
            let mut count = given.len();
            ptr::copy_nonoverlapping(given.as_ptr(), names, count);
            for name in ADDED.iter().filter(|name| !has(name)) {
                *names.add(count) = name.as_ptr();
                count += 1;
            }
            let wider = DeviceInfo { extension_count: count as u32, extensions: names, ..*info };
            result = next(physical, &wider, alloc, out);
        }
        free(names.cast());
        if result != SUCCESS {
            result = next(physical, info, alloc, out);
        }
        if result == SUCCESS {
            let find: Option<Lookup> = mem::transmute(FIND.load(Relaxed));
            if let Some(find) = find {
                load(*out, find);
                gbm::enter(*out);
            }
        }
        result
    }
}

unsafe extern "C" fn device_function(device: Object, name: *const c_char) -> Option<Function> {
    // SAFETY: имя приходит от загрузчика, подмены имеют те же подписи, что и оригиналы.
    unsafe {
        let find: Lookup = mem::transmute(FIND.load(Relaxed));
        let found = find(device, name)?;
        Some(replace(CStr::from_ptr(name)).unwrap_or(found))
    }
}

/// Подмена функции устройства. Только для функций, которые есть у драйвера.
fn replace(name: &CStr) -> Option<Function> {
    let ours = match name.to_bytes() {
        b"vkGetDeviceProcAddr" => device_function as *const c_void,
        b"vkCreateSwapchainKHR" => our_create as *const c_void,
        b"vkDestroySwapchainKHR" => our_destroy as *const c_void,
        b"vkGetSwapchainImagesKHR" => our_images as *const c_void,
        b"vkAcquireNextImageKHR" => our_acquire as *const c_void,
        b"vkAcquireNextImage2KHR" => our_acquire2 as *const c_void,
        b"vkQueuePresentKHR" => our_present as *const c_void,
        b"vkGetSwapchainStatusKHR" => our_status as *const c_void,
        b"vkWaitForPresentKHR" => our_wait_present as *const c_void,
        b"vkQueueSubmit" => our_submit as *const c_void,
        b"vkQueueSubmit2" | b"vkQueueSubmit2KHR" => our_submit2 as *const c_void,
        b"vkQueueBindSparse" => our_bind_sparse as *const c_void,
        b"vkQueueWaitIdle" => our_queue_idle as *const c_void,
        b"vkDeviceWaitIdle" => our_device_idle as *const c_void,
        b"vkDestroyDevice" => our_destroy_device as *const c_void,
        b"vkCreateFence" => fence::our_create_fence as *const c_void,
        b"vkDestroyFence" => fence::our_destroy_fence as *const c_void,
        b"vkGetFenceFdKHR" => fence::our_fence_fd as *const c_void,
        b"vkImportSemaphoreFdKHR" => fence::our_import_semaphore as *const c_void,
        _ => return None,
    };
    // SAFETY: любую функцию Vulkan загрузчик получает под этим общим типом.
    Some(unsafe { mem::transmute::<*const c_void, Function>(ours) })
}

/// Подмена для `vk_icdGetInstanceProcAddr`. `found` — функция драйвера с тем же именем.
pub fn hook(name: &CStr, found: Function) -> Option<Function> {
    let found = found as *mut c_void;
    match name.to_bytes() {
        b"vkCreateDevice" => {
            CREATE_DEVICE.store(found, Relaxed);
            // SAFETY: подпись совпадает с vkCreateDevice.
            Some(unsafe { mem::transmute::<*const c_void, Function>(create_device as *const c_void) })
        }
        b"vkGetDeviceProcAddr" => {
            FIND.store(found, Relaxed);
            replace(name)
        }
        // SAFETY: подпись совпадает с подменяемой функцией.
        other => fence::hook(other, found).map(|ours| unsafe { mem::transmute::<*const c_void, Function>(ours) }).or_else(|| replace(name)),
    }
}

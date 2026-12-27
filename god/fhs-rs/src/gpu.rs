//! Прокладка между загрузчиком Vulkan и драйвером видеокарты: PanVK для Mali, Turnip для Adreno.
//!
//! EGL из Mesa на Wayland выводит кадр через Vulkan, только если считает рендер программным:
//! узла DRM у Android нет. Тогда Zink ищет видеокарту с типом «процессор», поэтому для него,
//! и только для него, видеокарта называется так. Остальные программы видят настоящий тип.
#![no_std]

mod probe;
mod swapchain;

use core::ffi::{c_char, c_int, c_void, CStr};
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering::Relaxed};
use core::{mem, ptr};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: завершает процесс.
    unsafe { abort() }
}

type Function = unsafe extern "C" fn();
type Lookup = unsafe extern "C" fn(*mut c_void, *const c_char) -> Option<Function>;
type CreateInstance = unsafe extern "C" fn(*const InstanceInfo, *const c_void, *mut *mut c_void) -> c_int;
type Properties = unsafe extern "C" fn(*mut c_void, *mut u32);

const TYPE_CPU: u32 = 4;
/// `deviceType` идёт пятым числом `VkPhysicalDeviceProperties`.
const TYPE: usize = 4;
/// В `VkPhysicalDeviceProperties2` перед ними `sType` и `pNext`.
const HEADER: usize = 4;

#[repr(C)]
struct InstanceInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    app: *const AppInfo,
}

#[repr(C)]
struct AppInfo {
    kind: u32,
    next: *const c_void,
    name: *const c_char,
    version: u32,
    engine: *const c_char,
}

unsafe extern "C" {
    fn abort() -> !;
    fn getenv(name: *const c_char) -> *const c_char;
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

static DRIVER: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static CREATE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static PROPERTIES: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static PROPERTIES2: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ZINK: AtomicBool = AtomicBool::new(false);

fn driver() -> Option<Lookup> {
    let mut found = DRIVER.load(Relaxed);
    if found.is_null() {
        const NOW: c_int = 2;
        // SAFETY: обе строки оканчиваются нулём, библиотека остаётся загруженной.
        found = unsafe {
            let path = getenv(c"GOD_VK_DRIVER".as_ptr());
            if path.is_null() {
                return None;
            }
            let library = dlopen(path, NOW);
            if library.is_null() {
                return None;
            }
            dlsym(library, c"vk_icdGetInstanceProcAddr".as_ptr())
        };
        DRIVER.store(found, Relaxed);
    }
    // SAFETY: у этой функции драйвера такая подпись, а `None` соответствует нулю.
    unsafe { mem::transmute(found) }
}

unsafe extern "C" fn create_instance(info: *const InstanceInfo, alloc: *const c_void, out: *mut *mut c_void) -> c_int {
    // SAFETY: указатели проверены, их содержимое задаёт Vulkan.
    unsafe {
        let engine = (*info).app.as_ref().map_or(ptr::null(), |app| app.engine);
        if !engine.is_null() {
            let engine = CStr::from_ptr(engine).to_bytes();
            if engine.ends_with(b"zink") {
                ZINK.store(true, Relaxed);
            }
            swapchain::fence::ANGLE.fetch_or(engine == b"ANGLE", Relaxed);
        }
        let next: CreateInstance = mem::transmute(CREATE.load(Relaxed));
        next(info, alloc, out)
    }
}

unsafe fn properties_from(next: &AtomicPtr<c_void>, header: usize, device: *mut c_void, out: *mut u32) {
    // SAFETY: функция драйвера сохранена до выдачи этой, `out` указывает на полную структуру.
    unsafe {
        let next: Properties = mem::transmute(next.load(Relaxed));
        next(device, out);
        if ZINK.load(Relaxed) {
            *out.add(header + TYPE) = TYPE_CPU;
        }
    }
}

unsafe extern "C" fn properties(device: *mut c_void, out: *mut u32) {
    // SAFETY: аргументы передаются без изменений.
    unsafe { properties_from(&PROPERTIES, 0, device, out) }
}

unsafe extern "C" fn properties2(device: *mut c_void, out: *mut u32) {
    // SAFETY: аргументы передаются без изменений.
    unsafe { properties_from(&PROPERTIES2, HEADER, device, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vk_icdNegotiateLoaderICDInterfaceVersion(version: *mut u32) -> c_int {
    // SAFETY: загрузчик передаёт указатель на своё число.
    unsafe { *version = (*version).min(5) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vk_icdGetInstanceProcAddr(instance: *mut c_void, name: *const c_char) -> Option<Function> {
    // SAFETY: имя приходит от загрузчика, подмены имеют те же подписи, что и оригиналы.
    unsafe {
        let found = driver()?(instance, name)?;
        let (slot, ours) = match CStr::from_ptr(name).to_bytes() {
            b"vkCreateInstance" => (&CREATE, create_instance as *const c_void),
            b"vkGetPhysicalDeviceProperties" => (&PROPERTIES, properties as *const c_void),
            b"vkGetPhysicalDeviceProperties2" | b"vkGetPhysicalDeviceProperties2KHR" => (&PROPERTIES2, properties2 as *const c_void),
            _ => return Some(swapchain::hook(CStr::from_ptr(name), found).unwrap_or(found)),
        };
        slot.store(found as *mut c_void, Relaxed);
        Some(mem::transmute::<*const c_void, Function>(ours))
    }
}

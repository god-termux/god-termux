//! Команда `god_gpu` для Bash из Arch: печатает имя видеокарты, как её видит драйвер.
//!
//! `garch gpu on` загружает её через `enable -f` и по ответу решает, включать ли драйвер.
//! Так проверке не нужна отдельная программа в APK.
use crate::{driver, AppInfo, CreateInstance, InstanceInfo};
use core::ffi::{c_char, c_int, c_void, CStr};
use core::{mem, ptr};

unsafe extern "C" {
    pub fn write(fd: c_int, data: *const c_void, size: usize) -> isize;
}

/// `struct builtin` из `builtins.h` Bash.
#[repr(C)]
pub struct Builtin {
    name: *const c_char,
    run: unsafe extern "C" fn(*const c_void) -> c_int,
    flags: c_int,
    long_doc: *const [*const c_char; 2],
    short_doc: *const c_char,
    handle: *const c_char,
}
impl Builtin {
    pub const fn new(name: &'static CStr, run: unsafe extern "C" fn(*const c_void) -> c_int, doc: &'static Doc) -> Self {
        const ENABLED: c_int = 1;
        Self { name: name.as_ptr(), run, flags: ENABLED, long_doc: &doc.0, short_doc: name.as_ptr(), handle: ptr::null() }
    }
}

/// `VkApplicationInfo` целиком: в [`AppInfo`] нет двух последних чисел.
#[repr(C)]
pub struct Application {
    pub app: AppInfo,
    /// Версии движка и Vulkan.
    pub versions: [u32; 2],
}

/// `VkInstanceCreateInfo` целиком: после `app` идут пустые списки слоёв и расширений.
#[repr(C)]
pub struct Instance {
    pub info: InstanceInfo,
    pub lists: [usize; 4],
}

pub struct Doc(pub [*const c_char; 2]);
// SAFETY: указатели ведут на неизменные строки.
unsafe impl Sync for Doc {}

static DOC: Doc = Doc([c"Print the GPU name reported by the Vulkan driver.".as_ptr(), ptr::null()]);

/// Изменяемая, потому что Bash пишет в неё свои пометки при загрузке.
#[unsafe(no_mangle)]
static mut god_gpu_struct: Builtin = Builtin::new(c"god_gpu", run, &DOC);

/// `VkPhysicalDeviceProperties` занимает 824 байта, имя идёт после пяти чисел.
const PROPERTIES: usize = 1024;
const NAME: usize = 20;

unsafe extern "C" fn run(_: *const c_void) -> c_int {
    // SAFETY: драйвер отвечает по правилам Vulkan.
    c_int::from(unsafe { print() }.is_none())
}

unsafe fn print() -> Option<()> {
    type Enumerate = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> c_int;
    type Properties = unsafe extern "C" fn(*mut c_void, *mut u64);
    // SAFETY: подписи взяты из vulkan.h, все буферы достаточного размера.
    unsafe {
        let find = driver()?;
        let create: CreateInstance = mem::transmute(find(ptr::null_mut(), c"vkCreateInstance".as_ptr())?);
        const VULKAN_1_1: u32 = 1 << 22 | 1 << 12;
        let app = Application {
            app: AppInfo { kind: 0, next: ptr::null(), name: ptr::null(), version: 0, engine: ptr::null() },
            versions: [0, VULKAN_1_1],
        };
        let info = Instance { info: InstanceInfo { kind: 1, next: ptr::null(), flags: 0, app: &app.app }, lists: [0; 4] };
        let mut instance = ptr::null_mut();
        if create(&info.info, ptr::null(), &mut instance) != 0 {
            return None;
        }
        let enumerate: Enumerate = mem::transmute(find(instance, c"vkEnumeratePhysicalDevices".as_ptr())?);
        let properties: Properties = mem::transmute(find(instance, c"vkGetPhysicalDeviceProperties".as_ptr())?);
        let (mut device, mut count) = (ptr::null_mut(), 1);
        // Отрицательный ответ — ошибка, а «показаны не все» не мешает.
        if enumerate(instance, &mut count, &mut device) < 0 || count == 0 || device.is_null() {
            return None;
        }
        let mut about = [0u64; PROPERTIES / 8];
        properties(device, about.as_mut_ptr());
        let name = CStr::from_ptr(about.as_ptr().cast::<c_char>().add(NAME)).to_bytes();
        write(1, name.as_ptr().cast(), name.len());
        write(1, c"\n".as_ptr().cast(), 1);
        Some(())
    }
}

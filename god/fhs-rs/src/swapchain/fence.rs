//! Сигнал «видеокарта закончила» в виде дескриптора (`SYNC_FD`) для драйверов, которые его не дают.
//!
//! Без такого сигнала Chromium не отдаёт кадры окну напрямую. Здесь дескриптор — это труба:
//! отдельный поток ждёт видеокарту и пишет в неё байт, а читатель узнаёт об этом через `poll`.
//! Включается только для ANGLE, остальные программы видят настоящие возможности драйвера.
use super::*;
use core::sync::atomic::AtomicBool;

const SYNC_FD: u32 = 8;
/// У семафоров свой список номеров.
const SEMAPHORE_SYNC_FD: u32 = 0x10;
const EXPORTABLE: u32 = 1;
const IMPORTABLE: u32 = 2;
const KIND_EXPORT_FENCE: u32 = 1_000_113_000;

/// `VkFenceGetFdInfoKHR`.
#[repr(C)]
pub(super) struct FenceFd {
    kind: u32,
    next: *const c_void,
    fence: Handle,
    handle: u32,
}

/// `VkImportSemaphoreFdInfoKHR`.
#[repr(C)]
pub(super) struct SemaphoreFd {
    kind: u32,
    next: *const c_void,
    semaphore: Handle,
    flags: u32,
    handle: u32,
    fd: c_int,
}

/// `VkPhysicalDeviceExternalFenceInfo` и такая же структура для семафора.
#[repr(C)]
struct Question {
    kind: u32,
    next: *const c_void,
    handle: u32,
}

/// `VkExternalFenceProperties` и такая же структура для семафора.
#[repr(C)]
struct Answer {
    kind: u32,
    next: *mut c_void,
    from_imported: u32,
    compatible: u32,
    features: u32,
}

/// Начало `struct stat`: устройство и номер файла.
#[repr(C, align(8))]
struct Stat {
    device: u64,
    inode: u64,
    rest: [u64; 30],
}

#[repr(C, align(8))]
struct Condition(UnsafeCell<[u8; 48]>);

// SAFETY: доступ к содержимому идёт только через функции pthread.
unsafe impl Sync for Condition {}

unsafe extern "C" {
    fn pipe2(fds: *mut [c_int; 2], flags: c_int) -> c_int;
    fn write(fd: c_int, bytes: *const c_void, count: usize) -> isize;
    fn fstat(fd: c_int, out: *mut Stat) -> c_int;
    fn pthread_create(out: *mut usize, attributes: *const c_void, run: extern "C" fn(*mut c_void) -> *mut c_void, data: *mut c_void) -> c_int;
    fn pthread_detach(thread: usize) -> c_int;
    fn pthread_cond_wait(condition: *mut c_void, mutex: *mut c_void) -> c_int;
    fn pthread_cond_broadcast(condition: *mut c_void) -> c_int;
}

type Ask = unsafe extern "C" fn(Object, *const Question, *mut Answer);

/// Программа — ANGLE.
pub static ANGLE: AtomicBool = AtomicBool::new(false);
static MISSING: AtomicBool = AtomicBool::new(false);
static ASK_FENCE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ASK_SEMAPHORE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

#[derive(Clone, Copy)]
struct Wait {
    device: Object,
    fence: Handle,
    pipe: c_int,
    /// Программа забор уже удалила, но видеокарта с ним ещё не закончила.
    unwanted: bool,
}

const MOST: usize = 64;
const NOTHING: Wait = Wait { device: ptr::null_mut(), fence: 0, pipe: -1, unwanted: false };

/// Кого ждёт поток, по порядку, и какие трубы он недавно раздал.
struct Waits {
    list: [Wait; MOST],
    first: usize,
    count: usize,
    running: bool,
    given: [(Object, u64); MOST],
    turn: usize,
}

struct Shared(UnsafeCell<Waits>);

// SAFETY: содержимое читают и меняют только под замком `LOCK`.
unsafe impl Sync for Shared {}

static LOCK: Mutex = Mutex::new();
static CHANGED: Condition = Condition(UnsafeCell::new([0; 48]));
static WAITS: Shared = Shared(UnsafeCell::new(Waits {
    list: [NOTHING; MOST],
    first: 0,
    count: 0,
    running: false,
    given: [(ptr::null_mut(), 0); MOST],
    turn: 0,
}));

fn missing() -> bool {
    MISSING.load(Relaxed)
}

unsafe fn sleep() {
    // SAFETY: вызывается только под `LOCK`.
    unsafe { pthread_cond_wait(CHANGED.0.get().cast(), LOCK.0.get().cast()) };
}

fn wake() {
    // SAFETY: условие создано из нулей и никогда не перемещается.
    unsafe { pthread_cond_broadcast(CHANGED.0.get().cast()) };
}

/// Ждёт видеокарту и сообщает об этом в трубу.
unsafe fn finish(wait: Wait) {
    // SAFETY: забор жив: пока он в списке, `our_destroy_fence` его не удаляет.
    unsafe {
        call!(wait_fences(wait.device, 1, &wait.fence, 1, FOREVER));
        write(wait.pipe, b"!".as_ptr().cast(), 1);
        close(wait.pipe);
    }
}

extern "C" fn run(_: *mut c_void) -> *mut c_void {
    let waits = WAITS.0.get();
    loop {
        // SAFETY: список трогается только под замком.
        let next = LOCK.with(|| unsafe {
            while (*waits).count == 0 {
                sleep();
            }
            (*waits).list[(*waits).first]
        });
        // SAFETY: первый в списке остаётся на месте, пока поток с ним не закончит.
        unsafe { finish(next) };
        LOCK.with(|| unsafe {
            let first = (*waits).first;
            if (*waits).list[first].unwanted {
                call!(destroy_fence(next.device, next.fence, ptr::null()));
            }
            (*waits).list[first] = NOTHING;
            (*waits).first = (first + 1) % MOST;
            (*waits).count -= 1;
            wake();
        });
    }
}

unsafe fn ask(slot: &AtomicPtr<c_void>, sync: u32, features: u32, device: Object, question: *const Question, out: *mut Answer) {
    // SAFETY: функция драйвера сохранена до выдачи этой, указатели задаёт программа.
    unsafe {
        let next: Ask = mem::transmute(slot.load(Relaxed));
        next(device, question, out);
        if (*question).handle == sync && (*out).features & features != features && ANGLE.load(Relaxed) {
            MISSING.store(true, Relaxed);
            ((*out).from_imported, (*out).compatible, (*out).features) = (sync, sync, features);
        }
    }
}

unsafe extern "C" fn ask_fence(device: Object, question: *const Question, out: *mut Answer) {
    // SAFETY: аргументы передаются без изменений.
    unsafe { ask(&ASK_FENCE, SYNC_FD, EXPORTABLE | IMPORTABLE, device, question, out) }
}

unsafe extern "C" fn ask_semaphore(device: Object, question: *const Question, out: *mut Answer) {
    // SAFETY: аргументы передаются без изменений.
    unsafe { ask(&ASK_SEMAPHORE, SEMAPHORE_SYNC_FD, IMPORTABLE, device, question, out) }
}

/// Драйвер про `SYNC_FD` не знает, поэтому просьбу о нём убираем.
pub(super) unsafe extern "C" fn our_create_fence(device: Object, info: *const FenceInfo, alloc: *const c_void, out: *mut Handle) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        let next = (*info).next.cast::<ExternalInfo>();
        if missing() && !next.is_null() && (*next).kind == KIND_EXPORT_FENCE && (*next).handles == SYNC_FD {
            let plain = FenceInfo { kind: (*info).kind, next: (*next).next.cast(), flags: (*info).flags };
            return call!(create_fence(device, &plain, alloc, out));
        }
        call!(create_fence(device, info, alloc, out))
    }
}

pub(super) unsafe extern "C" fn our_destroy_fence(device: Object, fence: Handle, alloc: *const c_void) {
    let waits = WAITS.0.get();
    // SAFETY: список трогается только под замком.
    let later = missing() && LOCK.with(|| unsafe {
        let mine = (*waits).list.iter_mut().find(|w| w.fence == fence && fence != 0 && w.device == device);
        mine.map(|wait| wait.unwanted = true).is_some()
    });
    if !later {
        // SAFETY: аргументы передаются без изменений.
        unsafe { call!(destroy_fence(device, fence, alloc)) };
    }
}

pub(super) unsafe extern "C" fn our_fence_fd(device: Object, info: *const FenceFd, out: *mut c_int) -> Status {
    const CLOSE_ON_EXEC: c_int = 0o2_000_000;
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        if !missing() || (*info).handle != SYNC_FD {
            return call!(fence_fd(device, info, out));
        }
        let mut ends = [-1; 2];
        if pipe2(&mut ends, CLOSE_ON_EXEC) != 0 {
            return OUT_OF_MEMORY;
        }
        let wait = Wait { device, fence: (*info).fence, pipe: ends[1], unwanted: false };
        let waits = WAITS.0.get();
        let inode = inode(ends[0]);
        LOCK.with(|| {
            if !(*waits).running {
                let mut thread = 0;
                (*waits).running = pthread_create(&mut thread, ptr::null(), run, ptr::null_mut()) == 0;
                if (*waits).running {
                    pthread_detach(thread);
                }
            }
            let turn = (*waits).turn;
            (*waits).given[turn] = (device, inode);
            (*waits).turn = (turn + 1) % MOST;
            if !(*waits).running {
                return finish(wait);
            }
            while (*waits).count == MOST {
                sleep();
            }
            let last = ((*waits).first + (*waits).count) % MOST;
            (*waits).list[last] = wait;
            (*waits).count += 1;
            wake();
        });
        *out = ends[0];
        SUCCESS
    }
}

fn inode(fd: c_int) -> u64 {
    let mut stat = Stat { device: 0, inode: 0, rest: [0; 30] };
    // SAFETY: структура больше, чем `struct stat` на всех поддерживаемых процессорах.
    if unsafe { fstat(fd, &mut stat) } == 0 { stat.inode } else { 0 }
}

pub(super) unsafe extern "C" fn our_import_semaphore(device: Object, info: *const SemaphoreFd) -> Status {
    // SAFETY: аргументы пришли от программы по правилам Vulkan.
    unsafe {
        let given = &*info;
        if !missing() || given.handle != SEMAPHORE_SYNC_FD {
            return call!(import_semaphore(device, info));
        }
        if given.fd >= 0 {
            let waits = WAITS.0.get();
            let inode = inode(given.fd);
            // Работа из своей трубы уже стоит в этой же очереди раньше, её порядок соблюдёт видеокарта.
            if !LOCK.with(|| (*waits).given.contains(&(device, inode))) {
                const READABLE: i16 = 1;
                poll(&mut PollFd { fd: given.fd, events: READABLE, returned: 0 }, 1, -1);
            }
        }
        let mut queue = ptr::null_mut();
        if let Some(get_queue) = get_queue() {
            get_queue(device, DEVICE_QUEUE, 0, &mut queue);
        }
        let result = signal(queue, &[], given.semaphore, 0);
        if result == SUCCESS && given.fd >= 0 {
            close(given.fd);
        }
        result
    }
}

/// Дожидается, пока поток закончит с этим устройством.
pub unsafe fn leave(device: Object) {
    let waits = WAITS.0.get();
    // SAFETY: список трогается только под замком.
    LOCK.with(|| unsafe {
        while (*waits).list.iter().any(|wait| wait.device == device) {
            sleep();
        }
        for given in (*waits).given.iter_mut().filter(|given| given.0 == device) {
            *given = (ptr::null_mut(), 0);
        }
    });
}

/// Подмена вопросов о возможностях драйвера.
pub fn hook(name: &[u8], found: *mut c_void) -> Option<*const c_void> {
    let (slot, ours) = match name {
        b"vkGetPhysicalDeviceExternalFenceProperties" | b"vkGetPhysicalDeviceExternalFencePropertiesKHR" => (&ASK_FENCE, ask_fence as *const c_void),
        b"vkGetPhysicalDeviceExternalSemaphoreProperties" | b"vkGetPhysicalDeviceExternalSemaphorePropertiesKHR" => {
            (&ASK_SEMAPHORE, ask_semaphore as *const c_void)
        }
        _ => return None,
    };
    slot.store(found, Relaxed);
    Some(ours)
}

//! Общая память SysV (`shmget` и другие) поверх файлов. Android убивает программу за сами вызовы.
//!
//! Сегмент — файл `/tmp/.sysv-НОМЕР` в Arch, список сегментов — `/tmp/.sysv-index`. Кто подключён,
//! видно по блокировке файла: ядро снимает её, когда процесс умирает.

use crate::fhsmap::fhs_arch_mode;
use crate::glibc_io::load_sym;
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_uint, c_void};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

type Str = *const c_char;

macro_rules! real {
    ($name:ident: $($t:tt)+) => {{
        static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
        let f: unsafe extern "C" fn $($t)+ =
            unsafe { core::mem::transmute(load_sym(&R, concat!(stringify!($name), "\0").as_ptr() as Str)) };
        f
    }};
}

const SLOTS: usize = 256;
const FREE: u32 = 0;
const USED: u32 = 1;
/// Удалён, но ещё подключён: исчезнет вместе с последним подключением.
const DOOMED: u32 = 2;

const LOCK_SH: c_long = 1;
const LOCK_EX: c_long = 2;
const LOCK_NB: c_long = 4;
const PAGE: usize = 4096;

#[repr(C)]
#[derive(Clone, Copy)]
struct Segment {
    state: u32,
    key: c_int,
    size: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    turn: u32,
    creator: c_int,
    last: c_int,
    attached: i64,
    detached: i64,
    changed: i64,
}

const INDEX: usize = SLOTS * size_of::<Segment>();

/// Подключения этого процесса.
#[derive(Clone, Copy)]
struct Attached {
    at: usize,
    len: usize,
    fd: c_int,
    id: c_int,
}

const NONE: Attached = Attached { at: 0, len: 0, fd: -1, id: -1 };
static mut HERE: [Attached; 128] = [NONE; 128];
static BUSY: AtomicBool = AtomicBool::new(false);

unsafe fn close(fd: c_int) {
    let error = get_errno();
    unsafe { syscall1(SYS_close, fd.into()) };
    set_errno(error);
}

fn now() -> i64 {
    let mut time = [0 as c_long; 2];
    unsafe { syscall2(SYS_clock_gettime, 0, time.as_mut_ptr() as c_long) };
    time[0].into()
}

fn pid() -> c_int {
    unsafe { syscall1(SYS_getpid, 0) as c_int }
}

unsafe fn open_segment(id: c_int, flags: c_int) -> c_int {
    let mut path = [0u8; 40];
    let head = b"/tmp/.sysv-";
    path[..head.len()].copy_from_slice(head);
    fmt_u32(id as u32, &mut path[head.len()..]);
    if flags < 0 {
        return unsafe { crate::glibc_io::unlink(path.as_ptr() as Str) };
    }
    unsafe { crate::glibc_io::open(path.as_ptr() as Str, flags | O_NOFOLLOW | O_CLOEXEC, 0o600 as c_uint) }
}

/// Подключён ли к сегменту хоть кто-то.
unsafe fn in_use(id: c_int) -> bool {
    let fd = unsafe { open_segment(id, O_RDONLY) };
    if fd < 0 {
        return false;
    }
    let free = unsafe { syscall2(SYS_flock, fd.into(), LOCK_EX | LOCK_NB) } == 0;
    unsafe { close(fd) };
    !free
}

/// Список сегментов под блокировкой, одной на все процессы.
struct Index {
    fd: c_int,
    list: *mut Segment,
}

impl Index {
    unsafe fn open() -> Option<Index> {
        let fd = unsafe { crate::glibc_io::open(c"/tmp/.sysv-index".as_ptr(), O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0o600 as c_uint) };
        if fd < 0 {
            return None;
        }
        unsafe {
            while syscall2(SYS_flock, fd.into(), LOCK_EX) != 0 {
                if get_errno() != EINTR {
                    close(fd);
                    return None;
                }
            }
            let list = if ftruncate(fd.into(), INDEX as u64) == 0 { syscall6(SYS_mmap, 0, INDEX as c_long, 3, 1, fd.into(), 0) } else { -1 };
            if list == -1 {
                close(fd);
                return None;
            }
            let index = Index { fd, list: list as *mut Segment };
            for slot in 0..SLOTS {
                let segment = index.list.add(slot);
                if (*segment).state == DOOMED && !in_use(Self::id(slot, &*segment)) {
                    index.drop_file(slot);
                }
            }
            Some(index)
        }
    }

    fn id(slot: usize, segment: &Segment) -> c_int {
        (slot + SLOTS * (segment.turn as usize & 0x3f_ffff)) as c_int
    }

    unsafe fn drop_file(&self, slot: usize) {
        unsafe {
            let segment = &mut *self.list.add(slot);
            open_segment(Self::id(slot, segment), -1);
            segment.state = FREE;
        }
    }

    unsafe fn find(&self, id: c_int) -> Option<(usize, &mut Segment)> {
        let slot = id as usize % SLOTS;
        let segment = unsafe { &mut *self.list.add(slot) };
        if id < 0 || segment.state == FREE || Self::id(slot, segment) != id {
            set_errno(EINVAL);
            return None;
        }
        Some((slot, segment))
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        let error = get_errno();
        unsafe {
            syscall2(SYS_munmap, self.list as c_long, INDEX as c_long);
            close(self.fd);
        }
        set_errno(error);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shmget(key: c_int, size: usize, flags: c_int) -> c_int {
    const IPC_CREAT: c_int = 0o1000;
    const IPC_EXCL: c_int = 0o2000;
    if !fhs_arch_mode() {
        let real = real!(shmget: (c_int, usize, c_int) -> c_int);
        return unsafe { real(key, size, flags) };
    }
    let Some(index) = (unsafe { Index::open() }) else { return -1 };
    let segments = unsafe { core::slice::from_raw_parts_mut(index.list, SLOTS) };
    if key != 0 {
        if let Some((slot, segment)) = segments.iter().enumerate().find(|(_, s)| s.state == USED && s.key == key) {
            let error = if flags & IPC_CREAT != 0 && flags & IPC_EXCL != 0 {
                EEXIST
            } else if size as u64 > segment.size {
                EINVAL
            } else {
                return Index::id(slot, segment);
            };
            set_errno(error);
            return -1;
        }
        if flags & IPC_CREAT == 0 {
            set_errno(ENOENT);
            return -1;
        }
    }
    if size == 0 || size > isize::MAX as usize / 2 {
        set_errno(EINVAL);
        return -1;
    }
    let Some(slot) = segments.iter().position(|s| s.state == FREE) else {
        const ENOSPC: c_int = 28;
        set_errno(ENOSPC);
        return -1;
    };
    let turn = segments[slot].turn.wrapping_add(1);
    let (uid, gid) = unsafe { (syscall1(SYS_getuid, 0) as u32, syscall1(SYS_getgid, 0) as u32) };
    let made = Segment {
        state: USED, key, size: size as u64, mode: flags as u32 & 0o777, uid, gid, turn, creator: pid(), last: 0, attached: 0, detached: 0, changed: now(),
    };
    let id = Index::id(slot, &made);
    let fd = unsafe { open_segment(id, O_RDWR | O_CREAT | O_TRUNC) };
    if fd < 0 {
        return -1;
    }
    let grown = unsafe { ftruncate(fd.into(), size.next_multiple_of(PAGE) as u64) };
    unsafe { close(fd) };
    if grown != 0 {
        unsafe { open_segment(id, -1) };
        return -1;
    }
    segments[slot] = made;
    id
}

/// Меняет список подключений этого процесса.
fn here<T>(f: impl FnOnce(&mut [Attached; 128]) -> T) -> T {
    while BUSY.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    let answer = f(unsafe { &mut *(&raw mut HERE) });
    BUSY.store(false, Ordering::Release);
    answer
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shmat(id: c_int, at: *const c_void, flags: c_int) -> *mut c_void {
    const SHM_RDONLY: c_int = 0o10000;
    const SHM_RND: c_int = 0o20000;
    const SHM_REMAP: c_int = 0o40000;
    const MAP_FIXED: c_long = 0x10;
    const MAP_FIXED_NOREPLACE: c_long = 0x100000;
    const F_DUPFD_CLOEXEC: c_long = 1030;
    if !fhs_arch_mode() {
        let real = real!(shmat: (c_int, *const c_void, c_int) -> *mut c_void);
        return unsafe { real(id, at, flags) };
    }
    let failed = MAP_FAILED;
    let Some(index) = (unsafe { Index::open() }) else { return failed };
    let Some((_, segment)) = (unsafe { index.find(id) }) else { return failed };
    let mut place = at as usize;
    if flags & SHM_RND != 0 {
        place &= !(PAGE - 1);
    }
    if place % PAGE != 0 || (place == 0 && flags & SHM_REMAP != 0) {
        set_errno(EINVAL);
        return failed;
    }
    let read_only = flags & SHM_RDONLY != 0;
    let mut fd = unsafe { open_segment(id, if read_only { O_RDONLY } else { O_RDWR }) };
    if fd < 0 {
        return failed;
    }
    // Малые номера программы закрывают подряд, а вместе с файлом пропала бы блокировка.
    let high = unsafe { syscall3(SYS_fcntl, fd.into(), F_DUPFD_CLOEXEC, 512) };
    if high >= 0 {
        unsafe { close(fd) };
        fd = high as c_int;
    }
    let len = (segment.size as usize).next_multiple_of(PAGE);
    let how = 1 | if place == 0 { 0 } else if flags & SHM_REMAP != 0 { MAP_FIXED } else { MAP_FIXED_NOREPLACE };
    let got = unsafe {
        if syscall2(SYS_flock, fd.into(), LOCK_SH | LOCK_NB) == 0 {
            syscall6(SYS_mmap, place as c_long, len as c_long, if read_only { 1 } else { 3 }, how, fd.into(), 0)
        } else {
            -1
        }
    };
    if got == -1 {
        if get_errno() == EEXIST {
            set_errno(EINVAL);
        }
        unsafe { close(fd) };
        return failed;
    }
    let kept = here(|list| {
        // Подключение на место прежнего (SHM_REMAP) заменяет его.
        for old in list.iter_mut().filter(|a| a.fd >= 0 && a.at == got as usize) {
            unsafe { close(old.fd) };
            *old = NONE;
        }
        list.iter_mut().find(|a| a.fd < 0).map(|a| *a = Attached { at: got as usize, len, fd, id }).is_some()
    });
    if !kept {
        const EMFILE: c_int = 24;
        unsafe {
            syscall2(SYS_munmap, got, len as c_long);
            close(fd);
        }
        set_errno(EMFILE);
        return failed;
    }
    (segment.attached, segment.last) = (now(), pid());
    got as *mut c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shmdt(at: *const c_void) -> c_int {
    if !fhs_arch_mode() {
        let real = real!(shmdt: (*const c_void) -> c_int);
        return unsafe { real(at) };
    }
    let found = here(|list| list.iter_mut().find(|a| a.fd >= 0 && a.at == at as usize).map(|a| core::mem::replace(a, NONE)));
    let Some(old) = found else {
        set_errno(EINVAL);
        return -1;
    };
    let saved = get_errno();
    unsafe {
        syscall2(SYS_munmap, old.at as c_long, old.len as c_long);
        close(old.fd);
        // Заодно исчезнет удалённый сегмент без подключений.
        if let Some(index) = Index::open()
            && let Some((_, segment)) = index.find(old.id)
        {
            (segment.detached, segment.last) = (now(), pid());
        }
    }
    set_errno(saved);
    0
}

/// `struct shmid_ds` в glibc.
#[cfg(target_pointer_width = "64")]
#[repr(C)]
#[derive(Default)]
pub struct ShmidDs {
    key: c_int,
    uid: u32,
    gid: u32,
    creator_uid: u32,
    creator_gid: u32,
    mode: u32,
    turn: u16,
    pad: [u16; 3],
    spare: [u64; 2],
    size: u64,
    attached: i64,
    detached: i64,
    changed: i64,
    creator: c_int,
    last: c_int,
    users: u64,
    more: [u64; 2],
}

#[cfg(target_pointer_width = "32")]
#[repr(C)]
#[derive(Default)]
pub struct ShmidDs {
    key: c_int,
    uid: u32,
    gid: u32,
    creator_uid: u32,
    creator_gid: u32,
    mode: u32,
    turn: u16,
    pad: u16,
    spare: [u32; 2],
    size: usize,
    attached: c_long,
    attached_high: c_long,
    detached: c_long,
    detached_high: c_long,
    changed: c_long,
    changed_high: c_long,
    creator: c_int,
    last: c_int,
    users: core::ffi::c_ulong,
    more: [u32; 2],
}

const _: () = assert!(size_of::<ShmidDs>() == if cfg!(target_pointer_width = "64") { 112 } else { 84 });

/// Время из 64-битных чисел стоит на тех же местах: в `ShmidDs` это пары половин.
#[cfg(target_pointer_width = "32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __shmctl64(id: c_int, command: c_int, out: *mut ShmidDs) -> c_int {
    unsafe { shmctl(id, command, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shmctl(id: c_int, command: c_int, out: *mut ShmidDs) -> c_int {
    const IPC_RMID: c_int = 0;
    const IPC_SET: c_int = 1;
    const IPC_STAT: c_int = 2;
    const SHM_LOCK: c_int = 11;
    const SHM_UNLOCK: c_int = 12;
    const SHM_DEST: u32 = 0o1000;
    if !fhs_arch_mode() {
        let real = real!(shmctl: (c_int, c_int, *mut ShmidDs) -> c_int);
        return unsafe { real(id, command, out) };
    }
    if !matches!(command, IPC_RMID | IPC_SET | IPC_STAT | SHM_LOCK | SHM_UNLOCK) {
        set_errno(EINVAL);
        return -1;
    }
    let Some(index) = (unsafe { Index::open() }) else { return -1 };
    let Some((slot, segment)) = (unsafe { index.find(id) }) else { return -1 };
    match command {
        IPC_RMID if unsafe { in_use(id) } => (segment.state, segment.key) = (DOOMED, 0),
        IPC_RMID => unsafe { index.drop_file(slot) },
        IPC_SET | IPC_STAT if out.is_null() => {
            set_errno(EFAULT);
            return -1;
        }
        IPC_SET => (segment.mode, segment.changed) = (unsafe { (*out).mode } & 0o777, now()),
        IPC_STAT => {
            // Точного числа блокировка не говорит: ноль или «кто-то есть».
            let own = here(|list| list.iter().filter(|a| a.fd >= 0 && a.id == id).count() as u64);
            let users = if own > 0 { own } else { unsafe { in_use(id) }.into() };
            let s = *segment;
            let mode = s.mode | if s.state == DOOMED { SHM_DEST } else { 0 };
            unsafe {
                *out = ShmidDs {
                    key: s.key, uid: s.uid, gid: s.gid, creator_uid: s.uid, creator_gid: s.gid, mode, turn: s.turn as u16,
                    size: s.size as _, attached: s.attached as _, detached: s.detached as _, changed: s.changed as _, creator: s.creator, last: s.last, users: users as _,
                    ..ShmidDs::default()
                };
            }
        }
        _ => {}
    }
    0
}

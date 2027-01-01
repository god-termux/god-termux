//! glibc filesystem, PTY/termios, `popen`/`pclose`, and `SIGSYS -> ENOSYS` hooks (`libfhs-glibc.so`).

use crate::exec::posix_spawn;
#[cfg(target_pointer_width = "64")]
use crate::fast::fhs_sys5;
use crate::fast::{fhs_fast_active, fhs_tagged};
use crate::fhsmap::{fhs_arch_mode, fmap};
use crate::proc;
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use core::ptr;
use core::sync::atomic::{AtomicI32, AtomicPtr, AtomicUsize, Ordering};

unsafe extern "C" {
    fn posix_spawn_file_actions_init(fa: *mut c_void) -> c_int;
    fn posix_spawn_file_actions_adddup2(fa: *mut c_void, fd: c_int, newfd: c_int) -> c_int;
    fn posix_spawn_file_actions_destroy(fa: *mut c_void) -> c_int;
    fn fdopen(fd: c_int, mode: *const c_char) -> *mut c_void;
    fn fclose(stream: *mut c_void) -> c_int;
    fn fdopendir(fd: c_int) -> *mut c_void;
    fn dlvsym(from: *mut c_void, name: *const c_char, version: *const c_char) -> *mut c_void;
}

#[inline(always)]
pub unsafe fn load_sym(slot: &AtomicPtr<c_void>, sym: *const c_char) -> *mut c_void {
    let mut p = slot.load(Ordering::Relaxed);
    if p.is_null() {
        p = unsafe { dlsym(RTLD_NEXT, sym) };
        slot.store(p, Ordering::Relaxed);
    }
    p
}

// ------------------------------------------------------------------ PTY / legacy termios fallback
// Android allows legacy TCGETS/TCSETS on app PTYs while blocking glibc's newer TCGETS2/TCSETS2.
// glibc's `struct termios` is 60 bytes on every supported CPU:
//   0..4: c_iflag, 4..8: c_oflag, 8..12: c_cflag, 12..16: c_lflag,
//   16: c_line, 17..49: c_cc[32], 52..56: c_ispeed, 56..60: c_ospeed.
const TCGETS: c_ulong = 0x5401;
const TCSETS: c_ulong = 0x5402;
const TCSETSW: c_ulong = 0x5403;
const TCSETSF: c_ulong = 0x5404;
const TCSANOW: c_int = 0;
const TCSADRAIN: c_int = 1;
const TCSAFLUSH: c_int = 2;
const CBAUD: u32 = 0x100f;
const CIBAUD: u32 = 0x100f_0000;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct GlibcTermios {
    pub c_iflag: u32,
    pub c_oflag: u32,
    pub c_cflag: u32,
    pub c_lflag: u32,
    pub c_line: u8,
    pub c_cc: [u8; 32],
    pub __pad: [u8; 3],
    pub c_ispeed: u32,
    pub c_ospeed: u32,
}

const _: () = assert!(core::mem::size_of::<GlibcTermios>() == 60);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn isatty(fd: c_int) -> c_int {
    let mut t: GlibcTermios = unsafe { core::mem::zeroed() };
    if unsafe { syscall3(SYS_ioctl, fd as c_long, TCGETS as c_long, (&mut t as *mut _) as c_long) } == 0 {
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcgetattr(fd: c_int, t: *mut GlibcTermios) -> c_int {
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let f: unsafe extern "C" fn(c_int, *mut GlibcTermios) -> c_int =
        unsafe { core::mem::transmute(load_sym(&REAL, c"tcgetattr".as_ptr())) };
    let saved = get_errno();
    let rc = unsafe { f(fd, t) };
    let err = get_errno();
    if rc == 0 || (err != EACCES && err != EPERM) {
        return rc;
    }
    let mut tmp: GlibcTermios = unsafe { core::mem::zeroed() };
    if unsafe { syscall3(SYS_ioctl, fd as c_long, TCGETS as c_long, (&mut tmp as *mut _) as c_long) } < 0 {
        return -1;
    }
    let (out, inp) = (tmp.c_cflag & CBAUD, (tmp.c_cflag & CIBAUD) >> 16);
    let inp = if inp == 0 { out } else { inp };
    (tmp.c_ospeed, tmp.c_ispeed) = if speed_in_bauds() { (baud(out), baud(inp)) } else { (out, inp) };
    unsafe { *t = tmp };
    set_errno(saved);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcsetattr(
    fd: c_int,
    action: c_int,
    t: *const GlibcTermios,
) -> c_int {
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let f: unsafe extern "C" fn(c_int, c_int, *const GlibcTermios) -> c_int =
        unsafe { core::mem::transmute(load_sym(&REAL, c"tcsetattr".as_ptr())) };
    let saved = get_errno();
    let rc = unsafe { f(fd, action, t) };
    let err = get_errno();
    if rc == 0 || (err != EACCES && err != EPERM) {
        return rc;
    }
    let req = match action {
        TCSANOW => TCSETS,
        TCSADRAIN => TCSETSW,
        TCSAFLUSH => TCSETSF,
        _ => {
            set_errno(EINVAL);
            return -1;
        }
    };
    let mut raw = unsafe { *t };
    if speed_in_bauds()
        && let (Some(out), Some(inp)) = (baud_code(raw.c_ospeed), baud_code(raw.c_ispeed))
    {
        raw.c_cflag = raw.c_cflag & !(CBAUD | CIBAUD) | out | if inp == out { 0 } else { inp << 16 };
    }
    if unsafe { syscall3(SYS_ioctl, fd as c_long, req as c_long, (&raw const raw) as c_long) } < 0 {
        return -1;
    }
    set_errno(saved);
    0
}

/// С версии 2.42 glibc хранит в `struct termios` саму скорость, а раньше хранила её код.
fn speed_in_bauds() -> bool {
    static KNOWN: AtomicI32 = AtomicI32::new(-1);
    let known = KNOWN.load(Ordering::Relaxed);
    if known >= 0 {
        return known == 1;
    }
    let new = !unsafe { dlvsym(RTLD_NEXT, c"cfgetospeed".as_ptr(), c"GLIBC_2.42".as_ptr()) }.is_null();
    KNOWN.store(new.into(), Ordering::Relaxed);
    new
}

/// Скорости с кодами 0–15 и 0x1001–0x100f.
const BAUDS: [u32; 31] = [
    0, 50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800,
    500000, 576000, 921600, 1000000, 1152000, 1500000, 2000000, 2500000, 3000000, 3500000, 4000000,
];

fn baud(code: u32) -> u32 {
    let at = if code & 0x1000 == 0 { code } else { (code & 15) + 15 };
    BAUDS.get(at as usize).copied().unwrap_or(38400)
}

fn baud_code(speed: u32) -> Option<u32> {
    let at = BAUDS.iter().position(|&b| b == speed)? as u32;
    Some(if at < 16 { at } else { 0x1000 | (at - 15) })
}

// `ttyname` и `tcdrain` внутри glibc зовут закрытые в Android TCGETS2 и TCSBRK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ttyname_r(fd: c_int, out: *mut c_char, size: usize) -> c_int {
    let saved = get_errno();
    if unsafe { isatty(fd) } == 0 {
        return get_errno();
    }
    let mut link = *b"/proc/self/fd/\0\0\0\0\0\0\0\0\0\0\0\0";
    fmt_u32(fd as u32, &mut link[14..]);
    let mut name = [0u8; 64];
    let len = unsafe {
        syscall4(SYS_readlinkat, AT_FDCWD as c_long, link.as_ptr() as c_long, name.as_mut_ptr() as c_long, name.len() as c_long)
    };
    set_errno(saved);
    if len <= 0 || len as usize == name.len() || !name.starts_with(b"/dev/") {
        return ENODEV;
    }
    if out.is_null() || size <= len as usize {
        return if out.is_null() { EINVAL } else { ERANGE };
    }
    unsafe { ptr::copy_nonoverlapping(name.as_ptr(), out as *mut u8, len as usize + 1) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __ttyname_r_chk(fd: c_int, out: *mut c_char, size: usize, _room: usize) -> c_int {
    unsafe { ttyname_r(fd, out, size) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ttyname(fd: c_int) -> *mut c_char {
    static mut NAME: [c_char; 64] = [0; 64];
    let r = unsafe { ttyname_r(fd, (&raw mut NAME).cast(), 64) };
    if r != 0 {
        set_errno(r);
        return ptr::null_mut();
    }
    (&raw mut NAME).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcdrain(fd: c_int) -> c_int {
    let mut t: GlibcTermios = unsafe { core::mem::zeroed() };
    let at = (&raw mut t) as c_long;
    // Запись тех же настроек с TCSETSW тоже ждёт конца вывода.
    if unsafe { syscall3(SYS_ioctl, fd as c_long, TCGETS as c_long, at) } < 0 {
        return -1;
    }
    unsafe { syscall3(SYS_ioctl, fd as c_long, TCSETSW as c_long, at) as c_int }
}

// ------------------------------------------------------------------ Filesystem hooks
#[inline(always)]
fn omode(fl: c_int, m: mode_t) -> mode_t {
    if (fl & O_CREAT) != 0 || (fl & O_TMPFILE) == O_TMPFILE {
        m
    } else {
        0
    }
}

#[inline(always)]
unsafe fn va_mode(fl: c_int, ap: &core::ffi::VaList) -> mode_t {
    if (fl & O_CREAT) != 0 || (fl & O_TMPFILE) == O_TMPFILE {
        unsafe { ap.clone().next_arg::<mode_t>() }
    } else {
        0
    }
}

/// Безымянный файл получает имя только жёсткой ссылкой, а их Android запрещает. Ответ «не поддерживается»
/// программы знают (systemd) и берут обычный временный файл. С `O_EXCL` имени не будет и так.
#[inline(always)]
fn nameless(fl: c_int) -> bool {
    if fl & (O_TMPFILE | O_EXCL) != O_TMPFILE || !fhs_arch_mode() {
        return false;
    }
    set_errno(EOPNOTSUPP);
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn open(mut p: *const c_char, fl: c_int, ap: ...) -> c_int {
    if nameless(fl) {
        return -1;
    }
    let m = unsafe { va_mode(fl, &ap) };
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"open".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(
                SYS_openat,
                AT_FDCWD as c_long,
                p as c_long,
                fl as c_long,
                omode(fl, m) as c_long,
                0,
            ) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(p, fl, m) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn open64(mut p: *const c_char, fl: c_int, ap: ...) -> c_int {
    if nameless(fl) {
        return -1;
    }
    let m = unsafe { va_mode(fl, &ap) };
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"open64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(
                SYS_openat,
                AT_FDCWD as c_long,
                p as c_long,
                fl as c_long,
                omode(fl, m) as c_long,
                0,
            ) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(p, fl, m) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn openat(d: c_int, mut p: *const c_char, fl: c_int, ap: ...) -> c_int {
    if nameless(fl) {
        return -1;
    }
    let m = unsafe { va_mode(fl, &ap) };
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"openat".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(
                SYS_openat,
                d as c_long,
                p as c_long,
                fl as c_long,
                omode(fl, m) as c_long,
                0,
            ) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(d, p, fl, m) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn openat64(d: c_int, mut p: *const c_char, fl: c_int, ap: ...) -> c_int {
    if nameless(fl) {
        return -1;
    }
    let m = unsafe { va_mode(fl, &ap) };
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"openat64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(
                SYS_openat,
                d as c_long,
                p as c_long,
                fl as c_long,
                omode(fl, m) as c_long,
                0,
            ) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(d, p, fl, m) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen(mut p: *const c_char, m: *const c_char) -> *mut c_void {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void =
        unsafe { core::mem::transmute(load_sym(&R, c"fopen".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    let stream = unsafe { r(p, m) };
    if !stream.is_null() || unsafe { *m } != b'r' as c_char {
        return stream;
    }
    match unsafe { proc::open(p, O_RDONLY) } {
        -1 => stream,
        fd => unsafe { fdopen(fd, c"r".as_ptr()) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen64(mut p: *const c_char, m: *const c_char) -> *mut c_void {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void =
        unsafe { core::mem::transmute(load_sym(&R, c"fopen64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    let stream = unsafe { r(p, m) };
    if !stream.is_null() || unsafe { *m } != b'r' as c_char {
        return stream;
    }
    match unsafe { proc::open(p, O_RDONLY) } {
        -1 => stream,
        fd => unsafe { fdopen(fd, c"r".as_ptr()) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat(mut p: *const c_char, s: *mut Stat) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"stat".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(SYS_newfstatat, AT_FDCWD as c_long, p as c_long, s as c_long, 0, 0) as c_int
        };
    }
    unsafe { r(p, s) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat(mut p: *const c_char, s: *mut Stat) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"lstat".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                p as c_long,
                s as c_long,
                AT_SYMLINK_NOFOLLOW as c_long,
                0,
            ) as c_int
        };
    }
    unsafe { r(p, s) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat64(mut p: *const c_char, s: *mut Stat) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"stat64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(SYS_newfstatat, AT_FDCWD as c_long, p as c_long, s as c_long, 0, 0) as c_int
        };
    }
    unsafe { r(p, s) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat64(mut p: *const c_char, s: *mut Stat) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"lstat64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                p as c_long,
                s as c_long,
                AT_SYMLINK_NOFOLLOW as c_long,
                0,
            ) as c_int
        };
    }
    unsafe { r(p, s) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fstatat(d: c_int, mut p: *const c_char, s: *mut Stat, f: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, *mut Stat, c_int) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"fstatat".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                d as c_long,
                p as c_long,
                s as c_long,
                f as c_long,
                0,
            ) as c_int
        };
    }
    unsafe { r(d, p, s, f) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fstatat64(
    d: c_int,
    mut p: *const c_char,
    s: *mut Stat,
    f: c_int,
) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, *mut Stat, c_int) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"fstatat64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                d as c_long,
                p as c_long,
                s as c_long,
                f as c_long,
                0,
            ) as c_int
        };
    }
    unsafe { r(d, p, s, f) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn statx(
    d: c_int,
    mut p: *const c_char,
    f: c_int,
    m: c_uint,
    s: *mut c_void,
) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, c_int, c_uint, *mut c_void) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"statx".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(
                SYS_statx,
                d as c_long,
                p as c_long,
                f as c_long,
                m as c_long,
                s as c_long,
            ) as c_int
        };
    }
    unsafe { r(d, p, f, m, s) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn access(mut p: *const c_char, m: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, c_int) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"access".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let rc = unsafe {
            fhs_tagged(SYS_faccessat, AT_FDCWD as c_long, p as c_long, m as c_long, 0, 0) as c_int
        };
        return if rc != 0 && unsafe { proc::readable(p, m) } { 0 } else { rc };
    }
    let rc = unsafe { r(p, m) };
    if rc != 0 && unsafe { proc::readable(p, m) } { 0 } else { rc }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn faccessat(d: c_int, mut p: *const c_char, m: c_int, f: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, c_int, c_int) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"faccessat".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() && f == 0 {
        let rc = unsafe {
            fhs_tagged(SYS_faccessat, d as c_long, p as c_long, m as c_long, 0, 0) as c_int
        };
        return if rc != 0 && unsafe { proc::readable(p, m) } { 0 } else { rc };
    }
    let rc = unsafe { r(d, p, m, f) };
    if rc != 0 && unsafe { proc::readable(p, m) } { 0 } else { rc }
}

unsafe fn fhs_selfexe(p: *const c_char, b: *mut c_char, n: usize) -> isize {
    if p.is_null() || !unsafe { c_eq(p, b"/proc/self/exe") } {
        return -2;
    }
    let fe = unsafe { getenv(c"FHS_EXE".as_ptr()) };
    if fe.is_null() || unsafe { *fe == 0 } {
        return -2;
    }
    let s = unsafe { c_slice(fe) };
    let l = s.len().min(n);
    unsafe {
        ptr::copy_nonoverlapping(s.as_ptr(), b as *mut u8, l);
    }
    l as isize
}

/// Shows an absolute link target inside the Arch root as the guest sees it. `/proc` links stay as is.
unsafe fn guest_link(link: *const c_char, b: *mut c_char, n: usize, read: impl Fn(*mut c_char, usize) -> isize) -> isize {
    if !crate::fhsmap::fhs_arch_mode() || (!link.is_null() && unsafe { crate::fhsmap::pre_ptr(link as *const u8, b"/proc") }) {
        return read(b, n);
    }
    let mut full = [0 as c_char; PATH_MAX];
    let len = read(full.as_mut_ptr(), if n == 0 { 0 } else { PATH_MAX });
    if len <= 0 {
        return len;
    }
    let bytes = unsafe { core::slice::from_raw_parts(full.as_ptr() as *const u8, len as usize) };
    let shown = crate::glibc_fs::guest_tail(bytes).unwrap_or(bytes);
    let count = shown.len().min(n);
    unsafe { ptr::copy_nonoverlapping(shown.as_ptr(), b as *mut u8, count) };
    count as isize
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlink(mut p: *const c_char, b: *mut c_char, n: usize) -> isize {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> isize =
        unsafe { core::mem::transmute(load_sym(&R, c"readlink".as_ptr())) };
    let x = unsafe { fhs_selfexe(p, b, n) };
    if x != -2 {
        return x;
    }
    let mut buf = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, buf.as_mut_ptr()) };
    let read = |b: *mut c_char, n: usize| {
        if fhs_fast_active() {
            return unsafe {
                fhs_tagged(
                    SYS_readlinkat,
                    AT_FDCWD as c_long,
                    p as c_long,
                    b as c_long,
                    n as c_long,
                    0,
                ) as isize
            };
        }
        unsafe { r(p, b, n) }
    };
    unsafe { guest_link(p, b, n, read) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlinkat(
    d: c_int,
    mut p: *const c_char,
    b: *mut c_char,
    n: usize,
) -> isize {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, *mut c_char, usize) -> isize =
        unsafe { core::mem::transmute(load_sym(&R, c"readlinkat".as_ptr())) };
    let x = unsafe { fhs_selfexe(p, b, n) };
    if x != -2 {
        return x;
    }
    let mut buf = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, buf.as_mut_ptr()) };
    let read = |b: *mut c_char, n: usize| {
        if fhs_fast_active() {
            return unsafe {
                fhs_tagged(
                    SYS_readlinkat,
                    d as c_long,
                    p as c_long,
                    b as c_long,
                    n as c_long,
                    0,
                ) as isize
            };
        }
        unsafe { r(d, p, b, n) }
    };
    unsafe { guest_link(p, b, n, read) }
}

// ------------------------------------------------------------------ popen / pclose
struct PopSlot {
    f: AtomicUsize,
    pid: AtomicI32,
}

const POP_ZERO: PopSlot = PopSlot {
    f: AtomicUsize::new(0),
    pid: AtomicI32::new(0),
};
static POPS: [PopSlot; 256] = [POP_ZERO; 256];

#[unsafe(no_mangle)]
pub unsafe extern "C" fn popen(cmd: *const c_char, mode: *const c_char) -> *mut c_void {
    if cmd.is_null() || mode.is_null() {
        set_errno(EINVAL);
        return ptr::null_mut();
    }
    let rd = unsafe { *(mode as *const u8) == b'r' };
    let mut p = [0 as c_int; 2];
    if unsafe { syscall2(SYS_pipe2, p.as_mut_ptr() as c_long, O_CLOEXEC as c_long) } != 0 {
        return ptr::null_mut();
    }
    // glibc's posix_spawn_file_actions_t is 80 bytes (8-byte aligned).
    #[repr(C, align(8))]
    struct SpawnActions([u8; 128]);
    let mut fa = SpawnActions([0u8; 128]);
    let fa_ptr = fa.0.as_mut_ptr() as *mut c_void;
    let _ = unsafe { posix_spawn_file_actions_init(fa_ptr) };
    if rd {
        let _ = unsafe { posix_spawn_file_actions_adddup2(fa_ptr, p[1], 1) };
    } else {
        let _ = unsafe { posix_spawn_file_actions_adddup2(fa_ptr, p[0], 0) };
    }
    let av: [*mut c_char; 4] = [
        c"sh".as_ptr() as *mut c_char,
        c"-c".as_ptr() as *mut c_char,
        cmd as *mut c_char,
        ptr::null_mut(),
    ];
    let mut pid: pid_t = 0;
    let r = unsafe {
        posix_spawn(
            &mut pid,
            c"/bin/sh".as_ptr(),
            fa_ptr,
            ptr::null(),
            av.as_ptr(),
            environ,
        )
    };
    let _ = unsafe { posix_spawn_file_actions_destroy(fa_ptr) };
    if r != 0 {
        let _ = unsafe { syscall1(SYS_close, p[0] as c_long) };
        let _ = unsafe { syscall1(SYS_close, p[1] as c_long) };
        set_errno(r);
        return ptr::null_mut();
    }
    let mine = if rd { p[0] } else { p[1] };
    let theirs = if rd { p[1] } else { p[0] };
    let _ = unsafe { syscall1(SYS_close, theirs as c_long) };
    let f = unsafe { fdopen(mine, if rd { c"r".as_ptr() } else { c"w".as_ptr() }) };
    if f.is_null() {
        let _ = unsafe { syscall1(SYS_close, mine as c_long) };
        return ptr::null_mut();
    }
    for slot in &POPS {
        if slot
            .f
            .compare_exchange(0, f as usize, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            slot.pid.store(pid, Ordering::Release);
            break;
        }
    }
    f
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pclose(f: *mut c_void) -> c_int {
    let mut pid: pid_t = -1;
    let target = f as usize;
    if target != 0 {
        for slot in &POPS {
            if slot.f.load(Ordering::Acquire) == target
                && slot
                    .f
                    .compare_exchange(target, 0, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
            {
                pid = slot.pid.load(Ordering::Acquire);
                break;
            }
        }
    }
    let _ = unsafe { fclose(f) };
    if pid < 0 {
        return -1;
    }
    let mut st: c_int = 0;
    while unsafe {
        syscall4(
            SYS_wait4,
            pid as c_long,
            (&mut st as *mut c_int) as c_long,
            0,
            0,
        )
    } < 0
        && get_errno() == EINTR
    {}
    st
}

// ------------------------------------------------------------------ Legacy & _FORTIFY wrappers
/// На 32 битах `struct stat` в glibc не такая, как в ядре, поэтому её заполняет сама glibc.
#[cfg(target_pointer_width = "32")]
macro_rules! old_stat {
    ($($old:ident => $new:ident($($a:ident: $t:ty),*);)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $old(_v: c_int, $($a: $t),*) -> c_int {
            unsafe { $new($($a),*) }
        }
    )+};
}

#[cfg(target_pointer_width = "32")]
old_stat! {
    __xstat => stat(p: *const c_char, s: *mut Stat);
    __xstat64 => stat64(p: *const c_char, s: *mut Stat);
    __lxstat => lstat(p: *const c_char, s: *mut Stat);
    __lxstat64 => lstat64(p: *const c_char, s: *mut Stat);
    __fxstatat => fstatat(d: c_int, p: *const c_char, s: *mut Stat, f: c_int);
    __fxstatat64 => fstatat64(d: c_int, p: *const c_char, s: *mut Stat, f: c_int);
}

#[cfg(target_pointer_width = "64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __xstat(_v: c_int, mut p: *const c_char, s: *mut Stat) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe { fhs_sys5(SYS_newfstatat, AT_FDCWD as c_long, p as c_long, s as c_long, 0, 0) as c_int }
}

#[cfg(target_pointer_width = "64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __xstat64(_v: c_int, mut p: *const c_char, s: *mut Stat) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe { fhs_sys5(SYS_newfstatat, AT_FDCWD as c_long, p as c_long, s as c_long, 0, 0) as c_int }
}

#[cfg(target_pointer_width = "64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __lxstat(_v: c_int, mut p: *const c_char, s: *mut Stat) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe {
        fhs_sys5(
            SYS_newfstatat,
            AT_FDCWD as c_long,
            p as c_long,
            s as c_long,
            AT_SYMLINK_NOFOLLOW as c_long,
            0,
        ) as c_int
    }
}

#[cfg(target_pointer_width = "64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __lxstat64(_v: c_int, mut p: *const c_char, s: *mut Stat) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe {
        fhs_sys5(
            SYS_newfstatat,
            AT_FDCWD as c_long,
            p as c_long,
            s as c_long,
            AT_SYMLINK_NOFOLLOW as c_long,
            0,
        ) as c_int
    }
}

#[cfg(target_pointer_width = "64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __fxstatat(
    _v: c_int,
    d: c_int,
    mut p: *const c_char,
    s: *mut Stat,
    fl: c_int,
) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe {
        fhs_sys5(
            SYS_newfstatat,
            d as c_long,
            p as c_long,
            s as c_long,
            fl as c_long,
            0,
        ) as c_int
    }
}

#[cfg(target_pointer_width = "64")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __fxstatat64(
    _v: c_int,
    d: c_int,
    mut p: *const c_char,
    s: *mut Stat,
    fl: c_int,
) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe {
        fhs_sys5(
            SYS_newfstatat,
            d as c_long,
            p as c_long,
            s as c_long,
            fl as c_long,
            0,
        ) as c_int
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __open_2(mut p: *const c_char, fl: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"open".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(SYS_openat, AT_FDCWD as c_long, p as c_long, fl as c_long, 0, 0) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(p, fl, 0) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __open64_2(mut p: *const c_char, fl: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"open64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(SYS_openat, AT_FDCWD as c_long, p as c_long, fl as c_long, 0, 0) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(p, fl, 0) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __openat_2(d: c_int, mut p: *const c_char, fl: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"openat".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(SYS_openat, d as c_long, p as c_long, fl as c_long, 0, 0) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(d, p, fl, 0) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __openat64_2(d: c_int, mut p: *const c_char, fl: c_int) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"openat64".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        let fd = unsafe {
            fhs_tagged(SYS_openat, d as c_long, p as c_long, fl as c_long, 0, 0) as c_int
        };
        return if fd < 0 { unsafe { proc::open(p, fl) } } else { fd };
    }
    let fd = unsafe { r(d, p, fl, 0) };
    if fd < 0 { unsafe { proc::open(p, fl) } } else { fd }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __readlink_chk(
    p: *const c_char,
    b: *mut c_char,
    n: usize,
    _bl: usize,
) -> isize {
    unsafe { readlink(p, b, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __readlinkat_chk(
    d: c_int,
    p: *const c_char,
    b: *mut c_char,
    n: usize,
    _bl: usize,
) -> isize {
    unsafe { readlinkat(d, p, b, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn opendir(mut p: *const c_char) -> *mut c_void {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char) -> *mut c_void =
        unsafe { core::mem::transmute(load_sym(&R, c"opendir".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    let dir = unsafe { r(p) };
    if !dir.is_null() {
        return dir;
    }
    // glibc открывает папку мимо перехвата `open`.
    let fd = unsafe { proc::open(p, O_RDONLY | O_DIRECTORY | O_CLOEXEC) };
    if fd < 0 { ptr::null_mut() } else { unsafe { fdopendir(fd) } }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chdir(mut p: *const c_char) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"chdir".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe { r(p) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkdir(mut p: *const c_char, m: mode_t) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, mode_t) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"mkdir".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(SYS_mkdirat, AT_FDCWD as c_long, p as c_long, m as c_long, 0, 0) as c_int
        };
    }
    unsafe { r(p, m) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unlink(mut p: *const c_char) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"unlink".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe { fhs_tagged(SYS_unlinkat, AT_FDCWD as c_long, p as c_long, 0, 0, 0) as c_int };
    }
    unsafe { r(p) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rmdir(mut p: *const c_char) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char) -> c_int =
        unsafe { core::mem::transmute(load_sym(&R, c"rmdir".as_ptr())) };
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    if fhs_fast_active() {
        return unsafe {
            fhs_tagged(
                SYS_unlinkat,
                AT_FDCWD as c_long,
                p as c_long,
                AT_REMOVEDIR as c_long,
                0,
                0,
            ) as c_int
        };
    }
    unsafe { r(p) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dlopen(mut p: *const c_char, fl: c_int) -> *mut c_void {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let r: unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void =
        unsafe { core::mem::transmute(load_sym(&R, c"dlopen".as_ptr())) };
    if p.is_null() {
        return unsafe { r(p, fl) };
    }
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe { r(p, fl) }
}

// ------------------------------------------------------------------ SIGSYS -> ENOSYS
// `siginfo_t`: si_code @ 8. The registers of `ucontext_t` are described in `arch/`.
const SIGSYS: c_int = 31;
const SA_SIGINFO: c_int = 4;
const SA_NODEFER: c_int = 0x4000_0000;
const SYS_SECCOMP_SI_CODE: c_int = 1;

/// `sigset_t`: 128 bytes of machine words, the signals are in the first ones.
type SigSet = [c_ulong; 128 / size_of::<c_ulong>()];

fn without_sigsys(mut set: SigSet) -> SigSet {
    set[0] &= !(1 << (SIGSYS - 1));
    set
}

#[repr(C)]
struct GlibcSigaction {
    sa_handler: usize,
    sa_mask: SigSet,
    sa_flags: c_int,
    sa_restorer: usize,
}

const _: () = assert!(size_of::<GlibcSigaction>() == if cfg!(target_pointer_width = "64") { 152 } else { 140 });

static FHS_SIGSYS_ON: AtomicI32 = AtomicI32::new(0);
static FHS_SIGSYS_LOG: AtomicI32 = AtomicI32::new(0);
static REAL_SIGACTION: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

unsafe extern "C" fn fhs_sigsys_handler(_sig: c_int, si: *mut u8, uc: *mut u8) {
    if si.is_null() || uc.is_null() {
        return;
    }
    let si_code = unsafe { *(si.add(8) as *const i32) };
    if si_code != SYS_SECCOMP_SI_CODE {
        return;
    }
    let (number, args) = unsafe { blocked_call(si, uc) };
    let answer = unsafe { old_call(number, args) };
    if answer.is_none() && FHS_SIGSYS_LOG.load(Ordering::Relaxed) != 0 {
        let nr = number as u32;
        let mut msg = [0u8; 64];
        let head = b"fhs: SIGSYS syscall ";
        msg[..head.len()].copy_from_slice(head);
        let mut n = head.len();
        let mut digits = [0u8; 12];
        let mut k = 0usize;
        let mut v = nr;
        loop {
            digits[k] = b'0' + (v % 10) as u8;
            k += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while k > 0 {
            k -= 1;
            msg[n] = digits[k];
            n += 1;
        }
        let tail = b" -> ENOSYS\n";
        msg[n..n + tail.len()].copy_from_slice(tail);
        n += tail.len();
        unsafe { write_stderr(&msg[..n]) };
    }
    unsafe { set_result(uc, answer.unwrap_or(-(ENOSYS as c_long))) };
}

pub unsafe fn fhs_sigsys_init() {
    let off = unsafe { getenv(c"FHS_SIGSYS".as_ptr()) };
    if !off.is_null() && unsafe { c_eq(off, b"0") } {
        return;
    }
    let log = if unsafe { getenv(c"FHS_SIGSYS_LOG".as_ptr()) }.is_null() {
        0
    } else {
        1
    };
    FHS_SIGSYS_LOG.store(log, Ordering::Relaxed);

    let real = unsafe { load_sym(&REAL_SIGACTION, c"sigaction".as_ptr()) };
    if real.is_null() {
        return;
    }
    let f: unsafe extern "C" fn(c_int, *const GlibcSigaction, *mut GlibcSigaction) -> c_int =
        unsafe { core::mem::transmute(real) };
    let sa = GlibcSigaction {
        sa_handler: fhs_sigsys_handler as *const () as usize,
        sa_mask: [0; _],
        sa_flags: SA_SIGINFO | SA_NODEFER,
        sa_restorer: 0,
    };
    if unsafe { f(SIGSYS, &sa, ptr::null_mut()) } == 0 {
        FHS_SIGSYS_ON.store(1, Ordering::Release);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigaction(
    sig: c_int,
    act: *const c_void,
    old: *mut c_void,
) -> c_int {
    let real = unsafe { load_sym(&REAL_SIGACTION, c"sigaction".as_ptr()) };
    let f: unsafe extern "C" fn(c_int, *const c_void, *mut c_void) -> c_int =
        unsafe { core::mem::transmute(real) };
    if sig == SIGSYS && FHS_SIGSYS_ON.load(Ordering::Acquire) != 0 && !act.is_null() {
        if !old.is_null() {
            let _ = unsafe { f(sig, ptr::null(), old) };
        }
        return 0;
    }
    if act.is_null() || FHS_SIGSYS_ON.load(Ordering::Acquire) == 0 {
        return unsafe { f(sig, act, old) };
    }
    // Обработчик с SIGSYS в маске погиб бы на первом закрытом вызове.
    let mut mine = unsafe { ptr::read(act as *const GlibcSigaction) };
    mine.sa_mask = without_sigsys(mine.sa_mask);
    unsafe { f(sig, (&raw const mine).cast(), old) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn signal(sig: c_int, h: usize) -> usize {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    let f: unsafe extern "C" fn(c_int, usize) -> usize =
        unsafe { core::mem::transmute(load_sym(&R, c"signal".as_ptr())) };
    if sig == SIGSYS && FHS_SIGSYS_ON.load(Ordering::Acquire) != 0 {
        return 0; // SIG_DFL
    }
    unsafe { f(sig, h) }
}

/// Пока SIGSYS заблокирован, ядро не зовёт обработчик, а убивает программу. libuv и Python блокируют
/// все сигналы на время запуска дочернего процесса, поэтому SIGSYS из маски убирается.
unsafe fn mask_without_sigsys(real: *mut c_void, how: c_int, set: *const SigSet, old: *mut SigSet) -> c_int {
    const SIG_UNBLOCK: c_int = 1;
    let f: unsafe extern "C" fn(c_int, *const SigSet, *mut SigSet) -> c_int = unsafe { core::mem::transmute(real) };
    if set.is_null() || how == SIG_UNBLOCK || FHS_SIGSYS_ON.load(Ordering::Acquire) == 0 {
        return unsafe { f(how, set, old) };
    }
    // Ядро и glibc читают только сами сигналы, программа могла передать и короткий набор.
    let mut mine: SigSet = [0; _];
    const SIGNALS: usize = 8 / size_of::<c_ulong>();
    unsafe { ptr::copy_nonoverlapping(set as *const c_ulong, mine.as_mut_ptr(), SIGNALS) };
    let mine = without_sigsys(mine);
    unsafe { f(how, &mine, old) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigprocmask(how: c_int, set: *const SigSet, old: *mut SigSet) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    unsafe { mask_without_sigsys(load_sym(&R, c"sigprocmask".as_ptr()), how, set, old) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_sigmask(how: c_int, set: *const SigSet, old: *mut SigSet) -> c_int {
    static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    unsafe { mask_without_sigsys(load_sym(&R, c"pthread_sigmask".as_ptr()), how, set, old) }
}

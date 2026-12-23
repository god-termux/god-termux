//! Bionic filesystem adapters (`libfhs-bionic.so`).
//!
//! Outside `fhs-run` (when `fhs_fast_active()` is false), every adapter immediately tail-calls
//! Bionic's `RTLD_NEXT` symbol without translating paths (except `chdir` in Arch mode).
//! Under `fhs-run` (ABI 2 fast path), translates FHS paths and executes via the fixed trampoline.

use crate::fast::{fhs_fast_active, fhs_tagged};
use crate::fhsmap::{fhs_acct_open, fhs_arch_mode, fmap};
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_uint, c_void};
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

macro_rules! decl_real {
    ($($static_name:ident : $sym:literal),* $(,)?) => {
        $(static $static_name: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());)*
        pub unsafe fn bionic_io_init() {
            $(
                if $static_name.load(Ordering::Relaxed).is_null() {
                    let p = unsafe { dlsym(RTLD_NEXT, concat!($sym, "\0").as_ptr() as *const c_char) };
                    $static_name.store(p, Ordering::Relaxed);
                }
            )*
        }
    };
}

decl_real! {
    REAL_OPEN: "open",
    REAL_OPEN64: "open64",
    REAL_OPENAT: "openat",
    REAL_OPENAT64: "openat64",
    REAL_STAT: "stat",
    REAL_LSTAT: "lstat",
    REAL_FSTATAT: "fstatat",
    REAL_STAT64: "stat64",
    REAL_LSTAT64: "lstat64",
    REAL_FSTATAT64: "fstatat64",
    REAL_STATX: "statx",
    REAL_FACCESSAT: "faccessat",
    REAL_READLINKAT: "readlinkat",
    REAL_MKDIRAT: "mkdirat",
    REAL_UNLINKAT: "unlinkat",
    REAL_RENAME: "rename",
    REAL_RENAMEAT: "renameat",
    REAL_RENAMEAT2: "renameat2",
    REAL_SYMLINK: "symlink",
    REAL_SYMLINKAT: "symlinkat",
    REAL_CHMOD: "chmod",
    REAL_FCHMODAT: "fchmodat",
    REAL_CHOWN: "chown",
    REAL_LCHOWN: "lchown",
    REAL_FCHOWNAT: "fchownat",
    REAL_UTIMENSAT: "utimensat",
    REAL_UTIMES: "utimes",
    REAL_LINK: "link",
    REAL_LINKAT: "linkat",
    REAL_CHDIR: "chdir",
}

#[inline(always)]
unsafe fn get_real(slot: &AtomicPtr<c_void>, sym: *const c_char) -> *mut c_void {
    let mut p = slot.load(Ordering::Relaxed);
    if p.is_null() {
        p = unsafe { dlsym(RTLD_NEXT, sym) };
        slot.store(p, Ordering::Relaxed);
    }
    p
}

#[inline]
unsafe fn fast_open(d: c_int, mut p: *const c_char, flags: c_int, mode: mode_t) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    let skip_acct = !p.is_null() && unsafe { *(p as *const u8) == b'/' && fhs_acct_open(p, flags) };
    if !skip_acct {
        p = unsafe { fmap(p, b.as_mut_ptr()) };
    }
    unsafe {
        fhs_tagged(
            SYS_openat,
            d as c_long,
            p as c_long,
            flags as c_long,
            mode as c_long,
            0,
        ) as c_int
    }
}

#[inline(always)]
unsafe fn extract_open_mode(flags: c_int, ap: &core::ffi::VaList) -> mode_t {
    if (flags & O_CREAT) != 0 || (flags & O_TMPFILE) == O_TMPFILE {
        let mut va = unsafe { Aarch64VaList::from_valist(ap) };
        (unsafe { va.next_usize() }) as mode_t
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn open(p: *const c_char, flags: c_int, ap: ...) -> c_int {
    let mode = unsafe { extract_open_mode(flags, &ap) };
    if fhs_fast_active() {
        return unsafe { fast_open(AT_FDCWD, p, flags, mode) };
    }
    let f: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_OPEN, c"open".as_ptr())) };
    unsafe { f(p, flags, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn open64(p: *const c_char, flags: c_int, ap: ...) -> c_int {
    let mode = unsafe { extract_open_mode(flags, &ap) };
    if fhs_fast_active() {
        return unsafe { fast_open(AT_FDCWD, p, flags, mode) };
    }
    let f: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_OPEN64, c"open64".as_ptr())) };
    unsafe { f(p, flags, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn openat(d: c_int, p: *const c_char, flags: c_int, ap: ...) -> c_int {
    let mode = unsafe { extract_open_mode(flags, &ap) };
    if fhs_fast_active() {
        return unsafe { fast_open(d, p, flags, mode) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_OPENAT, c"openat".as_ptr())) };
    unsafe { f(d, p, flags, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn openat64(d: c_int, p: *const c_char, flags: c_int, ap: ...) -> c_int {
    let mode = unsafe { extract_open_mode(flags, &ap) };
    if fhs_fast_active() {
        return unsafe { fast_open(d, p, flags, mode) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_OPENAT64, c"openat64".as_ptr())) };
    unsafe { f(d, p, flags, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __open_2(p: *const c_char, flags: c_int) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_open(AT_FDCWD, p, flags, 0) };
    }
    let f: unsafe extern "C" fn(*const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_OPEN, c"open".as_ptr())) };
    unsafe { f(p, flags, 0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __openat_2(d: c_int, p: *const c_char, flags: c_int) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_open(d, p, flags, 0) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_OPENAT, c"openat".as_ptr())) };
    unsafe { f(d, p, flags, 0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat(mut p: *const c_char, st: *mut Stat) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                p as c_long,
                st as c_long,
                0,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_STAT, c"stat".as_ptr())) };
    unsafe { f(p, st) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat(mut p: *const c_char, st: *mut Stat) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                p as c_long,
                st as c_long,
                AT_SYMLINK_NOFOLLOW as c_long,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_LSTAT, c"lstat".as_ptr())) };
    unsafe { f(p, st) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fstatat(d: c_int, mut p: *const c_char, st: *mut Stat, flags: c_int) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                d as c_long,
                p as c_long,
                st as c_long,
                flags as c_long,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, *mut Stat, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_FSTATAT, c"fstatat".as_ptr())) };
    unsafe { f(d, p, st, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat64(mut p: *const c_char, st: *mut Stat) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                p as c_long,
                st as c_long,
                0,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_STAT64, c"stat64".as_ptr())) };
    unsafe { f(p, st) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat64(mut p: *const c_char, st: *mut Stat) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                p as c_long,
                st as c_long,
                AT_SYMLINK_NOFOLLOW as c_long,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_LSTAT64, c"lstat64".as_ptr())) };
    unsafe { f(p, st) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fstatat64(
    d: c_int,
    mut p: *const c_char,
    st: *mut Stat,
    flags: c_int,
) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_newfstatat,
                d as c_long,
                p as c_long,
                st as c_long,
                flags as c_long,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, *mut Stat, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_FSTATAT64, c"fstatat64".as_ptr())) };
    unsafe { f(d, p, st, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn statx(
    d: c_int,
    mut p: *const c_char,
    flags: c_int,
    mask: c_uint,
    st: *mut c_void,
) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_statx,
                d as c_long,
                p as c_long,
                flags as c_long,
                mask as c_long,
                st as c_long,
            ) as c_int
        };
    }
    let real = unsafe { get_real(&REAL_STATX, c"statx".as_ptr()) };
    if real.is_null() {
        set_errno(ENOSYS);
        return -1;
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, c_uint, *mut c_void) -> c_int =
        unsafe { core::mem::transmute(real) };
    unsafe { f(d, p, flags, mask, st) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn faccessat(
    d: c_int,
    mut p: *const c_char,
    mode: c_int,
    flags: c_int,
) -> c_int {
    if fhs_fast_active() && flags == 0 {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(SYS_faccessat, d as c_long, p as c_long, mode as c_long, 0, 0) as c_int
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_FACCESSAT, c"faccessat".as_ptr())) };
    unsafe { f(d, p, mode, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn access(p: *const c_char, mode: c_int) -> c_int {
    unsafe { faccessat(AT_FDCWD, p, mode, 0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlinkat(
    d: c_int,
    mut p: *const c_char,
    out: *mut c_char,
    size: usize,
) -> isize {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_readlinkat,
                d as c_long,
                p as c_long,
                out as c_long,
                size as c_long,
                0,
            ) as isize
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, *mut c_char, usize) -> isize =
        unsafe { core::mem::transmute(get_real(&REAL_READLINKAT, c"readlinkat".as_ptr())) };
    unsafe { f(d, p, out, size) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlink(p: *const c_char, out: *mut c_char, size: usize) -> isize {
    unsafe { readlinkat(AT_FDCWD, p, out, size) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __readlink_chk(
    p: *const c_char,
    out: *mut c_char,
    size: usize,
    _buflen: usize,
) -> isize {
    unsafe { readlink(p, out, size) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkdirat(d: c_int, mut p: *const c_char, mode: mode_t) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(SYS_mkdirat, d as c_long, p as c_long, mode as c_long, 0, 0) as c_int
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_MKDIRAT, c"mkdirat".as_ptr())) };
    unsafe { f(d, p, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkdir(p: *const c_char, mode: mode_t) -> c_int {
    unsafe { mkdirat(AT_FDCWD, p, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unlinkat(d: c_int, mut p: *const c_char, flags: c_int) -> c_int {
    if fhs_fast_active() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(SYS_unlinkat, d as c_long, p as c_long, flags as c_long, 0, 0) as c_int
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_UNLINKAT, c"unlinkat".as_ptr())) };
    unsafe { f(d, p, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unlink(p: *const c_char) -> c_int {
    unsafe { unlinkat(AT_FDCWD, p, 0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rmdir(p: *const c_char) -> c_int {
    unsafe { unlinkat(AT_FDCWD, p, AT_REMOVEDIR) }
}

#[inline]
unsafe fn fast_rename(
    od: c_int,
    mut o: *const c_char,
    nd: c_int,
    mut n: *const c_char,
    flags: c_uint,
) -> c_int {
    let mut b1 = [0 as c_char; PATH_MAX];
    let mut b2 = [0 as c_char; PATH_MAX];
    o = unsafe { fmap(o, b1.as_mut_ptr()) };
    n = unsafe { fmap(n, b2.as_mut_ptr()) };
    unsafe {
        fhs_tagged(
            SYS_renameat2,
            od as c_long,
            o as c_long,
            nd as c_long,
            n as c_long,
            flags as c_long,
        ) as c_int
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rename(o: *const c_char, n: *const c_char) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_rename(AT_FDCWD, o, AT_FDCWD, n, 0) };
    }
    let f: unsafe extern "C" fn(*const c_char, *const c_char) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_RENAME, c"rename".as_ptr())) };
    unsafe { f(o, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn renameat(od: c_int, o: *const c_char, nd: c_int, n: *const c_char) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_rename(od, o, nd, n, 0) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, *const c_char) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_RENAMEAT, c"renameat".as_ptr())) };
    unsafe { f(od, o, nd, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn renameat2(
    od: c_int,
    o: *const c_char,
    nd: c_int,
    n: *const c_char,
    flags: c_uint,
) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_rename(od, o, nd, n, flags) };
    }
    let real = unsafe { get_real(&REAL_RENAMEAT2, c"renameat2".as_ptr()) };
    if real.is_null() {
        set_errno(ENOSYS);
        return -1;
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, *const c_char, c_uint) -> c_int =
        unsafe { core::mem::transmute(real) };
    unsafe { f(od, o, nd, n, flags) }
}

#[inline]
unsafe fn fast_symlink(target: *const c_char, nd: c_int, mut n: *const c_char) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    n = unsafe { fmap(n, b.as_mut_ptr()) };
    unsafe {
        fhs_tagged(SYS_symlinkat, target as c_long, nd as c_long, n as c_long, 0, 0) as c_int
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlink(target: *const c_char, n: *const c_char) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_symlink(target, AT_FDCWD, n) };
    }
    let f: unsafe extern "C" fn(*const c_char, *const c_char) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_SYMLINK, c"symlink".as_ptr())) };
    unsafe { f(target, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlinkat(target: *const c_char, nd: c_int, n: *const c_char) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_symlink(target, nd, n) };
    }
    let f: unsafe extern "C" fn(*const c_char, c_int, *const c_char) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_SYMLINKAT, c"symlinkat".as_ptr())) };
    unsafe { f(target, nd, n) }
}

#[inline]
unsafe fn fast_link(
    od: c_int,
    mut o: *const c_char,
    nd: c_int,
    mut n: *const c_char,
    flags: c_int,
) -> c_int {
    let mut b1 = [0 as c_char; PATH_MAX];
    let mut b2 = [0 as c_char; PATH_MAX];
    o = unsafe { fmap(o, b1.as_mut_ptr()) };
    n = unsafe { fmap(n, b2.as_mut_ptr()) };
    unsafe {
        fhs_tagged(
            SYS_linkat,
            od as c_long,
            o as c_long,
            nd as c_long,
            n as c_long,
            flags as c_long,
        ) as c_int
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn link(o: *const c_char, n: *const c_char) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_link(AT_FDCWD, o, AT_FDCWD, n, 0) };
    }
    let f: unsafe extern "C" fn(*const c_char, *const c_char) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_LINK, c"link".as_ptr())) };
    unsafe { f(o, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linkat(
    od: c_int,
    o: *const c_char,
    nd: c_int,
    n: *const c_char,
    flags: c_int,
) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_link(od, o, nd, n, flags) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, *const c_char, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_LINKAT, c"linkat".as_ptr())) };
    unsafe { f(od, o, nd, n, flags) }
}

#[inline]
unsafe fn fast_chmod(d: c_int, mut p: *const c_char, mode: mode_t) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe { fhs_tagged(SYS_fchmodat, d as c_long, p as c_long, mode as c_long, 0, 0) as c_int }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chmod(p: *const c_char, mode: mode_t) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_chmod(AT_FDCWD, p, mode) };
    }
    let f: unsafe extern "C" fn(*const c_char, mode_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_CHMOD, c"chmod".as_ptr())) };
    unsafe { f(p, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fchmodat(d: c_int, p: *const c_char, mode: mode_t, flags: c_int) -> c_int {
    if fhs_fast_active() && flags == 0 {
        return unsafe { fast_chmod(d, p, mode) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, mode_t, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_FCHMODAT, c"fchmodat".as_ptr())) };
    unsafe { f(d, p, mode, flags) }
}

#[inline]
unsafe fn fast_chown(
    d: c_int,
    mut p: *const c_char,
    u: uid_t,
    g: gid_t,
    flags: c_int,
) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    p = unsafe { fmap(p, b.as_mut_ptr()) };
    unsafe {
        fhs_tagged(
            SYS_fchownat,
            d as c_long,
            p as c_long,
            u as c_long,
            g as c_long,
            flags as c_long,
        ) as c_int
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chown(p: *const c_char, u: uid_t, g: gid_t) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_chown(AT_FDCWD, p, u, g, 0) };
    }
    let f: unsafe extern "C" fn(*const c_char, uid_t, gid_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_CHOWN, c"chown".as_ptr())) };
    unsafe { f(p, u, g) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lchown(p: *const c_char, u: uid_t, g: gid_t) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_chown(AT_FDCWD, p, u, g, AT_SYMLINK_NOFOLLOW) };
    }
    let f: unsafe extern "C" fn(*const c_char, uid_t, gid_t) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_LCHOWN, c"lchown".as_ptr())) };
    unsafe { f(p, u, g) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fchownat(
    d: c_int,
    p: *const c_char,
    u: uid_t,
    g: gid_t,
    flags: c_int,
) -> c_int {
    if fhs_fast_active() {
        return unsafe { fast_chown(d, p, u, g, flags) };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, uid_t, gid_t, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_FCHOWNAT, c"fchownat".as_ptr())) };
    unsafe { f(d, p, u, g, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn utimensat(
    d: c_int,
    mut p: *const c_char,
    ts: *const timespec,
    flags: c_int,
) -> c_int {
    if fhs_fast_active() && !p.is_null() {
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe {
            fhs_tagged(
                SYS_utimensat,
                d as c_long,
                p as c_long,
                ts as c_long,
                flags as c_long,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, *const timespec, c_int) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_UTIMENSAT, c"utimensat".as_ptr())) };
    unsafe { f(d, p, ts, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn utimes(mut p: *const c_char, tv: *const timeval) -> c_int {
    if fhs_fast_active() && !p.is_null() {
        let mut ts = [
            timespec { tv_sec: 0, tv_nsec: 0 },
            timespec { tv_sec: 0, tv_nsec: 0 },
        ];
        if !tv.is_null() {
            for i in 0..2 {
                let item = unsafe { *tv.add(i) };
                if item.tv_usec < 0 || item.tv_usec >= 1_000_000 {
                    set_errno(EINVAL);
                    return -1;
                }
                ts[i].tv_sec = item.tv_sec;
                ts[i].tv_nsec = item.tv_usec * 1000;
            }
        }
        let mut b = [0 as c_char; PATH_MAX];
        p = unsafe { fmap(p, b.as_mut_ptr()) };
        let ts_ptr = if tv.is_null() { ptr::null() } else { ts.as_ptr() };
        return unsafe {
            fhs_tagged(
                SYS_utimensat,
                AT_FDCWD as c_long,
                p as c_long,
                ts_ptr as c_long,
                0,
                0,
            ) as c_int
        };
    }
    let f: unsafe extern "C" fn(*const c_char, *const timeval) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_UTIMES, c"utimes".as_ptr())) };
    unsafe { f(p, tv) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chdir(p: *const c_char) -> c_int {
    let f: unsafe extern "C" fn(*const c_char) -> c_int =
        unsafe { core::mem::transmute(get_real(&REAL_CHDIR, c"chdir".as_ptr())) };
    if !p.is_null() && unsafe { *(p as *const u8) == b'/' } && fhs_arch_mode() {
        let mut b = [0 as c_char; PATH_MAX];
        let m = unsafe { fmap(p, b.as_mut_ptr()) };
        return unsafe { f(m) };
    }
    unsafe { f(p) }
}

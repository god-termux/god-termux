//! `libfhs-nolink.so` — LD_PRELOAD helper for pacman/dpkg on Android:
//! intercepts `link` / `linkat` and falls back to copying file contents on `EACCES` / `EPERM`.
#![no_std]

#[path = "sys.rs"]
mod sys;

use core::ffi::{c_char, c_int, c_long, c_void};
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};
use sys::*;

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    unsafe {
        raw_syscall6(SYS_exit_group, 127, 0, 0, 0, 0, 0);
    }
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() {}

static REAL_LINKAT: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

unsafe fn copy_file(dirfd_old: c_int, o: *const c_char, dirfd_new: c_int, n: *const c_char) -> c_int {
    let infd = unsafe {
        syscall4(
            SYS_openat,
            dirfd_old as c_long,
            o as c_long,
            O_RDONLY as c_long,
            0,
        )
    };
    if infd < 0 {
        return -1;
    }
    let mut st: Stat = unsafe { core::mem::zeroed() };
    if unsafe { syscall2(SYS_fstat, infd, (&mut st as *mut Stat) as c_long) } < 0 {
        let saved = get_errno();
        let _ = unsafe { syscall1(SYS_close, infd) };
        set_errno(saved);
        return -1;
    }
    let outfd = unsafe {
        syscall4(
            SYS_openat,
            dirfd_new as c_long,
            n as c_long,
            (O_WRONLY | O_CREAT | O_EXCL) as c_long,
            (st.st_mode & 0o777) as c_long,
        )
    };
    if outfd < 0 {
        let saved = get_errno();
        let _ = unsafe { syscall1(SYS_close, infd) };
        set_errno(saved);
        return -1;
    }

    let buf = unsafe { malloc(65536) as *mut u8 };
    if buf.is_null() {
        let _ = unsafe { syscall1(SYS_close, infd) };
        let _ = unsafe { syscall1(SYS_close, outfd) };
        let _ = unsafe { syscall3(SYS_unlinkat, dirfd_new as c_long, n as c_long, 0) };
        set_errno(ENOMEM);
        return -1;
    }

    let mut failed = false;
    loop {
        let r = unsafe { syscall3(SYS_read, infd, buf as c_long, 65536) };
        if r == 0 {
            break;
        }
        if r < 0 {
            failed = true;
            break;
        }
        let mut w = 0isize;
        while w < (r as isize) {
            let k = unsafe {
                syscall3(
                    SYS_write,
                    outfd,
                    buf.add(w as usize) as c_long,
                    r - w as c_long,
                )
            };
            if k <= 0 {
                if k == 0 {
                    set_errno(EIO);
                }
                failed = true;
                break;
            }
            w += k as isize;
        }
        if failed {
            break;
        }
    }

    let saved_loop_err = get_errno();
    unsafe { free(buf as *mut c_void) };

    if !failed {
        let _ = unsafe { syscall1(SYS_close, infd) };
        if unsafe { syscall1(SYS_close, outfd) } == 0 {
            return 0;
        }
        let saved = get_errno();
        let _ = unsafe { syscall3(SYS_unlinkat, dirfd_new as c_long, n as c_long, 0) };
        set_errno(saved);
        return -1;
    }

    let _ = unsafe { syscall1(SYS_close, infd) };
    let _ = unsafe { syscall1(SYS_close, outfd) };
    let _ = unsafe { syscall3(SYS_unlinkat, dirfd_new as c_long, n as c_long, 0) };
    set_errno(saved_loop_err);
    -1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linkat(
    od: c_int,
    o: *const c_char,
    nd: c_int,
    n: *const c_char,
    flags: c_int,
) -> c_int {
    let mut real = REAL_LINKAT.load(Ordering::Relaxed);
    if real.is_null() {
        real = unsafe { dlsym(RTLD_NEXT, c"linkat".as_ptr()) };
        REAL_LINKAT.store(real, Ordering::Relaxed);
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, c_int, *const c_char, c_int) -> c_int =
        unsafe { core::mem::transmute(real) };
    let rc = unsafe { f(od, o, nd, n, flags) };
    let err = get_errno();
    if rc == 0 || (err != EACCES && err != EPERM) {
        return rc;
    }
    unsafe { copy_file(od, o, nd, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn link(o: *const c_char, n: *const c_char) -> c_int {
    unsafe { linkat(AT_FDCWD, o, AT_FDCWD, n, 0) }
}

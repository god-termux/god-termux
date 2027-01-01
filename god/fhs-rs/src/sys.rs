//! Low-level Linux/AArch64 syscalls, libc externs, and ABI types for both Bionic and glibc.
#![allow(dead_code, non_camel_case_types, non_upper_case_globals)]

use core::arch::asm;
use core::ffi::{c_char, c_int, c_long, c_ulong, c_void};

pub const PATH_MAX: usize = 4096;
pub const AT_FDCWD: c_int = -100;
pub const AT_SYMLINK_NOFOLLOW: c_int = 0x100;
pub const AT_REMOVEDIR: c_int = 0x200;

pub const F_OK: c_int = 0;
pub const X_OK: c_int = 1;

pub const O_RDONLY: c_int = 0;
pub const O_WRONLY: c_int = 1;
pub const O_RDWR: c_int = 2;
pub const O_ACCMODE: c_int = 3;
pub const O_CREAT: c_int = 0x40;
pub const O_EXCL: c_int = 0x80;
pub const O_TRUNC: c_int = 0x200;
pub const O_NONBLOCK: c_int = 0x800;
pub const O_DIRECTORY: c_int = 0x4000;
pub const O_NOFOLLOW: c_int = 0x8000;
pub const O_CLOEXEC: c_int = 0x80000;
pub const O_PATH: c_int = 0x200000;
pub const O_TMPFILE: c_int = 0x404000;

pub const PROT_READ: c_int = 1;
pub const PROT_WRITE: c_int = 2;
pub const PROT_EXEC: c_int = 4;
pub const MAP_SHARED: c_int = 0x01;
pub const MAP_PRIVATE: c_int = 0x02;
pub const MAP_ANONYMOUS: c_int = 0x20;
pub const MAP_FIXED_NOREPLACE: c_int = 0x100000;
pub const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

pub const S_IFMT: u32 = 0o170000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFDIR: u32 = 0o040000;

pub const ENODEV: c_int = 19;
pub const ERANGE: c_int = 34;
pub const EXDEV: c_int = 18;
pub const EPROTONOSUPPORT: c_int = 93;
pub const EOPNOTSUPP: c_int = 95;
pub const AT_EMPTY_PATH: c_int = 0x1000;
pub const SYS_flock: c_long = 32;
pub const SYS_fcntl: c_long = 25;
pub const SYS_getpid: c_long = 172;
pub const SYS_getuid: c_long = 174;
pub const SYS_getgid: c_long = 176;
pub const SYS_clock_gettime: c_long = 113;
pub const SYS_memfd_create: c_long = 279;
pub const RTLD_NEXT: *mut c_void = (-1isize) as *mut c_void;

// Errno constants (Linux AArch64)
pub const EPERM: c_int = 1;
pub const ENOENT: c_int = 2;
pub const EINTR: c_int = 4;
pub const EIO: c_int = 5;
pub const ENOEXEC: c_int = 8;
pub const EBADF: c_int = 9;
pub const EAGAIN: c_int = 11;
pub const ENOMEM: c_int = 12;
pub const EACCES: c_int = 13;
pub const EFAULT: c_int = 14;
pub const ENAMETOOLONG: c_int = 36;
pub const EEXIST: c_int = 17;
pub const ENOTDIR: c_int = 20;
pub const EINVAL: c_int = 22;
pub const ENOSYS: c_int = 38;
pub const ELOOP: c_int = 40;

// Linux AArch64 syscall numbers
pub const SYS_ioctl: c_long = 29;
pub const SYS_mkdirat: c_long = 34;
pub const SYS_unlinkat: c_long = 35;
pub const SYS_symlinkat: c_long = 36;
pub const SYS_linkat: c_long = 37;
pub const SYS_renameat: c_long = 38;
pub const SYS_ftruncate: c_long = 46;
pub const SYS_faccessat: c_long = 48;
pub const SYS_chdir: c_long = 49;
pub const SYS_fchmod: c_long = 52;
pub const SYS_fchmodat: c_long = 53;
pub const SYS_fchownat: c_long = 54;
pub const SYS_openat: c_long = 56;
pub const SYS_close: c_long = 57;
pub const SYS_pipe2: c_long = 59;
pub const SYS_read: c_long = 63;
pub const SYS_getdents64: c_long = 61;
pub const SYS_lseek: c_long = 62;
pub const SYS_nanosleep: c_long = 101;
pub const SYS_uname: c_long = 160;
pub const SYS_write: c_long = 64;
pub const SYS_pread64: c_long = 67;
pub const SYS_pwrite64: c_long = 68;
pub const SYS_ppoll: c_long = 73;
pub const SYS_readlinkat: c_long = 78;
pub const SYS_newfstatat: c_long = 79;
pub const SYS_fstat: c_long = 80;
pub const SYS_fsync: c_long = 82;
pub const SYS_utimensat: c_long = 88;
pub const SYS_exit: c_long = 93;
pub const SYS_exit_group: c_long = 94;
pub const SYS_setsid: c_long = 157;
pub const SYS_prctl: c_long = 167;
pub const SYS_socketpair: c_long = 199;
pub const SYS_bind: c_long = 200;
pub const SYS_connect: c_long = 203;
pub const SYS_sendmsg: c_long = 211;
pub const SYS_recvmsg: c_long = 212;
pub const SYS_munmap: c_long = 215;
pub const SYS_clone: c_long = 220;
pub const SYS_execve: c_long = 221;
pub const SYS_mmap: c_long = 222;
pub const SYS_mprotect: c_long = 226;
pub const SYS_wait4: c_long = 260;
pub const SYS_process_vm_readv: c_long = 270;
pub const SYS_process_vm_writev: c_long = 271;
pub const SYS_renameat2: c_long = 276;
pub const SYS_seccomp: c_long = 277;
pub const SYS_statx: c_long = 291;
pub const SYS_pidfd_open: c_long = 434;
pub const SYS_pidfd_getfd: c_long = 438;
pub const SYS_faccessat2: c_long = 439;

pub type mode_t = u32;
pub type uid_t = u32;
pub type gid_t = u32;
pub type pid_t = i32;
pub type off_t = i64;
pub type socklen_t = u32;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct timeval {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

// Identical 128-byte layout on AArch64 Linux for both Bionic and glibc.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct Stat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_mode: u32,
    pub st_nlink: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub st_rdev: u64,
    pub __pad1: u64,
    pub st_size: i64,
    pub st_blksize: i32,
    pub __pad2: i32,
    pub st_blocks: i64,
    pub st_atim: timespec,
    pub st_mtim: timespec,
    pub st_ctim: timespec,
    pub __glibc_reserved: [i32; 2],
}

#[repr(C)]
pub struct Aarch64VaList {
    pub stack: *const usize,
    pub gr_top: *const usize,
    pub vr_top: *const usize,
    pub gr_offs: i32,
    pub vr_offs: i32,
}

impl Aarch64VaList {
    #[inline]
    pub unsafe fn from_valist(ap: &core::ffi::VaList) -> Self {
        const {
            assert!(
                core::mem::size_of::<core::ffi::VaList>() == core::mem::size_of::<Aarch64VaList>()
            );
        }
        unsafe { core::mem::transmute_copy(ap) }
    }

    #[inline]
    pub unsafe fn next_usize(&mut self) -> usize {
        if self.gr_offs < 0 {
            let ptr = unsafe {
                (self.gr_top as *const u8).offset(self.gr_offs as isize) as *const usize
            };
            self.gr_offs += 8;
            unsafe { *ptr }
        } else {
            let ptr = self.stack;
            self.stack = unsafe { self.stack.add(1) };
            unsafe { *ptr }
        }
    }
}

unsafe extern "C" {
    pub static mut environ: *mut *mut c_char;

    pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    pub fn getenv(name: *const c_char) -> *mut c_char;
    pub fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    pub fn unsetenv(name: *const c_char) -> c_int;
    pub fn malloc(size: usize) -> *mut c_void;
    pub fn free(ptr: *mut c_void);
    pub fn mkstemp(template: *mut c_char) -> c_int;
    pub fn fork() -> pid_t;
    pub fn dup2(oldfd: c_int, newfd: c_int) -> c_int;
}

#[cfg(not(feature = "glibc"))]
unsafe extern "C" {
    fn __errno() -> *mut c_int;
}

#[cfg(feature = "glibc")]
unsafe extern "C" {
    fn __errno_location() -> *mut c_int;
}

#[inline(always)]
pub fn errno_ptr() -> *mut c_int {
    #[cfg(not(feature = "glibc"))]
    unsafe {
        __errno()
    }
    #[cfg(feature = "glibc")]
    unsafe {
        __errno_location()
    }
}

#[inline(always)]
pub fn get_errno() -> c_int {
    unsafe { *errno_ptr() }
}

#[inline(always)]
pub fn set_errno(e: c_int) {
    unsafe {
        *errno_ptr() = e;
    }
}

#[inline(always)]
pub unsafe fn raw_syscall6(
    nr: c_long,
    a0: c_long,
    a1: c_long,
    a2: c_long,
    a3: c_long,
    a4: c_long,
    a5: c_long,
) -> c_long {
    let ret: c_long;
    unsafe {
        asm!(
            "svc #0",
            in("x8") nr,
            inout("x0") a0 => ret,
            in("x1") a1,
            in("x2") a2,
            in("x3") a3,
            in("x4") a4,
            in("x5") a5,
            options(nostack)
        );
    }
    ret
}

#[inline(always)]
pub unsafe fn sys_ret(r: c_long) -> c_long {
    if (r as c_ulong) > (-4096isize as c_ulong) {
        set_errno((-r) as c_int);
        -1
    } else {
        r
    }
}

#[inline(always)]
pub unsafe fn syscall6(
    nr: c_long,
    a0: c_long,
    a1: c_long,
    a2: c_long,
    a3: c_long,
    a4: c_long,
    a5: c_long,
) -> c_long {
    unsafe { sys_ret(raw_syscall6(nr, a0, a1, a2, a3, a4, a5)) }
}

#[inline(always)]
pub unsafe fn syscall5(
    nr: c_long,
    a0: c_long,
    a1: c_long,
    a2: c_long,
    a3: c_long,
    a4: c_long,
) -> c_long {
    unsafe { syscall6(nr, a0, a1, a2, a3, a4, 0) }
}

#[inline(always)]
pub unsafe fn syscall4(nr: c_long, a0: c_long, a1: c_long, a2: c_long, a3: c_long) -> c_long {
    unsafe { syscall6(nr, a0, a1, a2, a3, 0, 0) }
}

#[inline(always)]
pub unsafe fn syscall3(nr: c_long, a0: c_long, a1: c_long, a2: c_long) -> c_long {
    unsafe { syscall6(nr, a0, a1, a2, 0, 0, 0) }
}

#[inline(always)]
pub unsafe fn syscall2(nr: c_long, a0: c_long, a1: c_long) -> c_long {
    unsafe { syscall6(nr, a0, a1, 0, 0, 0, 0) }
}

#[inline(always)]
pub unsafe fn syscall1(nr: c_long, a0: c_long) -> c_long {
    unsafe { syscall6(nr, a0, 0, 0, 0, 0, 0) }
}

#[inline(always)]
pub unsafe fn c_strlen(mut s: *const c_char) -> usize {
    let start = s;
    unsafe {
        while *s != 0 {
            s = s.add(1);
        }
        s.offset_from(start) as usize
    }
}

#[inline(always)]
pub unsafe fn c_slice<'a>(s: *const c_char) -> &'a [u8] {
    unsafe { core::slice::from_raw_parts(s as *const u8, c_strlen(s)) }
}

#[inline(always)]
pub unsafe fn c_eq(a: *const c_char, b: &[u8]) -> bool {
    if a.is_null() {
        return false;
    }
    unsafe { c_slice(a) == b }
}

#[inline(always)]
pub unsafe fn c_starts_with(a: *const c_char, prefix: &[u8]) -> bool {
    if a.is_null() {
        return false;
    }
    unsafe {
        for (i, &ch) in prefix.iter().enumerate() {
            if *(a as *const u8).add(i) != ch {
                return false;
            }
        }
    }
    true
}

#[inline(always)]
pub unsafe fn write_stderr(buf: &[u8]) {
    let saved = get_errno();
    let _ = unsafe { raw_syscall6(SYS_write, 2, buf.as_ptr() as c_long, buf.len() as c_long, 0, 0, 0) };
    set_errno(saved);
}

pub fn fmt_u32(mut v: u32, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 16];
    let mut k = 0usize;
    loop {
        tmp[k] = b'0' + (v % 10) as u8;
        k += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let len = k;
    for i in 0..len {
        out[i] = tmp[k - 1 - i];
    }
    len
}

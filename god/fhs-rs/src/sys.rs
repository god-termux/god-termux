//! Low-level Linux syscalls, libc externs, and ABI types for both Bionic and glibc.
//! Everything that depends on the CPU is in `arch/`.
#![allow(dead_code, non_camel_case_types, non_upper_case_globals)]

use core::ffi::{c_char, c_int, c_long, c_ulong, c_void};

#[cfg(target_arch = "aarch64")]
#[path = "arch/aarch64.rs"]
mod arch;
#[cfg(target_arch = "arm")]
#[path = "arch/arm.rs"]
mod arch;
#[cfg(target_arch = "x86_64")]
#[path = "arch/x86_64.rs"]
mod arch;
pub use arch::*;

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
pub const O_CLOEXEC: c_int = 0x80000;
pub const O_PATH: c_int = 0x200000;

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
/// В 32-битном Android `-1` значит «искать везде», и перехват нашёл бы сам себя.
pub const RTLD_NEXT: *mut c_void = if cfg!(all(target_pointer_width = "32", not(feature = "glibc"))) { -2isize } else { -1 } as *mut c_void;

// Errno constants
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


pub type mode_t = u32;
pub type uid_t = u32;
pub type gid_t = u32;
pub type pid_t = i32;
pub type off_t = i64;
pub type socklen_t = u32;

/// Kernel time in the calls of this library: two machine words on every supported CPU.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct timespec {
    pub tv_sec: c_long,
    pub tv_nsec: c_long,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct timeval {
    pub tv_sec: c_long,
    pub tv_usec: c_long,
}

// ELF of the CPU this library is built for.
pub const ELF_CLASS: u8 = if cfg!(target_pointer_width = "64") { 2 } else { 1 };

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ElfEhdr {
    pub e_ident: [u8; 16],
    pub e_type: u16,
    pub e_machine: u16,
    pub e_version: u32,
    pub e_entry: usize,
    pub e_phoff: usize,
    pub e_shoff: usize,
    pub e_flags: u32,
    pub e_ehsize: u16,
    pub e_phentsize: u16,
    pub e_phnum: u16,
    pub e_shentsize: u16,
    pub e_shnum: u16,
    pub e_shstrndx: u16,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ElfPhdr {
    pub p_type: u32,
    #[cfg(target_pointer_width = "64")]
    pub p_flags: u32,
    pub p_offset: usize,
    pub p_vaddr: usize,
    pub p_paddr: usize,
    pub p_filesz: usize,
    pub p_memsz: usize,
    #[cfg(target_pointer_width = "32")]
    pub p_flags: u32,
    pub p_align: usize,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ElfDyn {
    pub d_tag: isize,
    pub d_val: usize,
}

/// Reads at a 64-bit place of a file, however the CPU passes it.
#[inline(always)]
pub unsafe fn pread(fd: c_long, buf: *mut u8, size: usize, at: u64) -> c_long {
    let [a, b, c] = offset_args(at);
    unsafe { syscall6(SYS_pread64, fd, buf as c_long, size as c_long, a, b, c) }
}

#[inline(always)]
pub unsafe fn pwrite(fd: c_long, buf: *const u8, size: usize, at: u64) -> c_long {
    let [a, b, c] = offset_args(at);
    unsafe { syscall6(SYS_pwrite64, fd, buf as c_long, size as c_long, a, b, c) }
}

/// `lseek` с 64-битным смещением.
#[cfg(target_pointer_width = "64")]
pub unsafe fn seek(fd: c_long, offset: i64, whence: c_long) -> i64 {
    unsafe { syscall3(SYS_lseek, fd, offset, whence) }
}

#[cfg(target_pointer_width = "32")]
pub unsafe fn seek(fd: c_long, offset: i64, whence: c_long) -> i64 {
    let mut at = 0i64;
    let r = unsafe { syscall6(SYS__llseek, fd, (offset >> 32) as c_long, offset as c_long, (&raw mut at) as c_long, whence, 0) };
    if r < 0 { -1 } else { at }
}

#[inline(always)]
pub unsafe fn ftruncate(fd: c_long, size: u64) -> c_long {
    let [a, b, c] = offset_args(size);
    unsafe { syscall4(SYS_ftruncate, fd, a, b, c) }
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

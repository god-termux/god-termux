//! arm64.
#![allow(dead_code)]
use super::*;
use core::arch::asm;

/// Имя загрузчика glibc.
pub const LOADER: &str = "ld-linux-aarch64.so.1";
pub const ELF_MACHINE: u16 = 183;
pub const AUDIT_ARCH: u32 = 0xc000_00b7;

pub const O_DIRECTORY: c_int = 0x4000;
pub const O_NOFOLLOW: c_int = 0x8000;
pub const O_TMPFILE: c_int = 0x400000 | O_DIRECTORY;

pub const SYS_bind: c_long = 200;
pub const SYS_chdir: c_long = 49;
pub const SYS_clock_gettime: c_long = 113;
pub const SYS_clone: c_long = 220;
pub const SYS_close: c_long = 57;
pub const SYS_connect: c_long = 203;
pub const SYS_execve: c_long = 221;
pub const SYS_exit: c_long = 93;
pub const SYS_exit_group: c_long = 94;
pub const SYS_faccessat: c_long = 48;
pub const SYS_faccessat2: c_long = 439;
pub const SYS_fchmod: c_long = 52;
pub const SYS_fchmodat: c_long = 53;
pub const SYS_fchownat: c_long = 54;
pub const SYS_fcntl: c_long = 25;
pub const SYS_flock: c_long = 32;
pub const SYS_fstat: c_long = 80;
pub const SYS_fsync: c_long = 82;
pub const SYS_ftruncate: c_long = 46;
pub const SYS_getdents64: c_long = 61;
pub const SYS_getgid: c_long = 176;
pub const SYS_getpid: c_long = 172;
pub const SYS_getuid: c_long = 174;
pub const SYS_ioctl: c_long = 29;
pub const SYS_linkat: c_long = 37;
pub const SYS_lseek: c_long = 62;
pub const SYS_sysinfo: c_long = 179;
pub const SYS_memfd_create: c_long = 279;
pub const SYS_mkdirat: c_long = 34;
pub const SYS_mmap: c_long = 222;
pub const SYS_mprotect: c_long = 226;
pub const SYS_munmap: c_long = 215;
pub const SYS_nanosleep: c_long = 101;
pub const SYS_newfstatat: c_long = 79;
pub const SYS_openat: c_long = 56;
pub const SYS_pidfd_getfd: c_long = 438;
pub const SYS_pidfd_open: c_long = 434;
pub const SYS_pipe2: c_long = 59;
pub const SYS_ppoll: c_long = 73;
pub const SYS_prctl: c_long = 167;
pub const SYS_pread64: c_long = 67;
pub const SYS_process_vm_readv: c_long = 270;
pub const SYS_process_vm_writev: c_long = 271;
pub const SYS_pwrite64: c_long = 68;
pub const SYS_read: c_long = 63;
pub const SYS_readlinkat: c_long = 78;
pub const SYS_recvmsg: c_long = 212;
pub const SYS_renameat: c_long = 38;
pub const SYS_renameat2: c_long = 276;
pub const SYS_seccomp: c_long = 277;
pub const SYS_sendmsg: c_long = 211;
pub const SYS_setsid: c_long = 157;
pub const SYS_socketpair: c_long = 199;
pub const SYS_statx: c_long = 291;
pub const SYS_symlinkat: c_long = 36;
pub const SYS_uname: c_long = 160;
pub const SYS_unlinkat: c_long = 35;
pub const SYS_utimensat: c_long = 88;
pub const SYS_wait4: c_long = 260;
pub const SYS_write: c_long = 64;

// The same 128 bytes in the kernel, Bionic and glibc.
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
pub fn offset_args(at: u64) -> [c_long; 3] {
    [at as c_long, 0, 0]
}

/// Старых вызовов здесь нет.
pub const OLD_PATH_CALLS: &[u32] = &[];

pub const SYS_utimensat_time64: c_long = SYS_utimensat;

pub fn modern(_nr: c_long, _a: [c_long; 6]) -> Option<(c_long, [c_long; 6])> {
    None
}

pub unsafe fn old_call(_nr: c_long, _a: [c_long; 6]) -> Option<c_long> {
    None
}

/// `uc_mcontext.regs` в `ucontext_t`.
const REGS: usize = 184;

/// Номер и аргументы вызова, на котором пришёл SIGSYS.
pub unsafe fn blocked_call(_si: *const u8, uc: *const u8) -> (c_long, [c_long; 6]) {
    let regs = unsafe { uc.add(REGS) } as *const c_long;
    unsafe { (*regs.add(8), core::array::from_fn(|i| *regs.add(i))) }
}

pub unsafe fn set_result(uc: *mut u8, value: c_long) {
    unsafe { *(uc.add(REGS) as *mut c_long) = value };
}

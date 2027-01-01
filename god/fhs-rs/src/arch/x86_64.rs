//! x86_64.
#![allow(dead_code)]
use super::*;
use core::arch::asm;

/// Имя загрузчика glibc.
pub const LOADER: &str = "ld-linux-x86-64.so.2";
pub const ELF_MACHINE: u16 = 62;
pub const AUDIT_ARCH: u32 = 0xc000_003e;

pub const O_DIRECTORY: c_int = 0x10000;
pub const O_NOFOLLOW: c_int = 0x20000;
pub const O_TMPFILE: c_int = 0x400000 | O_DIRECTORY;

pub const SYS_bind: c_long = 49;
pub const SYS_chdir: c_long = 80;
pub const SYS_clock_gettime: c_long = 228;
pub const SYS_clone: c_long = 56;
pub const SYS_close: c_long = 3;
pub const SYS_connect: c_long = 42;
pub const SYS_execve: c_long = 59;
pub const SYS_exit: c_long = 60;
pub const SYS_exit_group: c_long = 231;
pub const SYS_faccessat: c_long = 269;
pub const SYS_faccessat2: c_long = 439;
pub const SYS_fchmod: c_long = 91;
pub const SYS_fchmodat: c_long = 268;
pub const SYS_fchownat: c_long = 260;
pub const SYS_fcntl: c_long = 72;
pub const SYS_flock: c_long = 73;
pub const SYS_fstat: c_long = 5;
pub const SYS_fsync: c_long = 74;
pub const SYS_ftruncate: c_long = 77;
pub const SYS_getdents64: c_long = 217;
pub const SYS_getgid: c_long = 104;
pub const SYS_getpid: c_long = 39;
pub const SYS_getuid: c_long = 102;
pub const SYS_ioctl: c_long = 16;
pub const SYS_linkat: c_long = 265;
pub const SYS_lseek: c_long = 8;
pub const SYS_sysinfo: c_long = 99;
pub const SYS_memfd_create: c_long = 319;
pub const SYS_mkdirat: c_long = 258;
pub const SYS_mmap: c_long = 9;
pub const SYS_mprotect: c_long = 10;
pub const SYS_munmap: c_long = 11;
pub const SYS_nanosleep: c_long = 35;
pub const SYS_newfstatat: c_long = 262;
pub const SYS_openat: c_long = 257;
pub const SYS_pidfd_getfd: c_long = 438;
pub const SYS_pidfd_open: c_long = 434;
pub const SYS_pipe2: c_long = 293;
pub const SYS_ppoll: c_long = 271;
pub const SYS_prctl: c_long = 157;
pub const SYS_pread64: c_long = 17;
pub const SYS_process_vm_readv: c_long = 310;
pub const SYS_process_vm_writev: c_long = 311;
pub const SYS_pwrite64: c_long = 18;
pub const SYS_read: c_long = 0;
pub const SYS_readlinkat: c_long = 267;
pub const SYS_recvmsg: c_long = 47;
pub const SYS_renameat: c_long = 264;
pub const SYS_renameat2: c_long = 316;
pub const SYS_seccomp: c_long = 317;
pub const SYS_sendmsg: c_long = 46;
pub const SYS_setsid: c_long = 112;
pub const SYS_socketpair: c_long = 53;
pub const SYS_statx: c_long = 332;
pub const SYS_symlinkat: c_long = 266;
pub const SYS_uname: c_long = 63;
pub const SYS_unlinkat: c_long = 263;
pub const SYS_utimensat: c_long = 280;
pub const SYS_wait4: c_long = 61;
pub const SYS_write: c_long = 1;

// The same 144 bytes in the kernel, Bionic and glibc.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct Stat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_nlink: u64,
    pub st_mode: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub __pad0: u32,
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    pub st_blocks: i64,
    pub st_atim: timespec,
    pub st_mtim: timespec,
    pub st_ctim: timespec,
    pub __reserved: [i64; 3],
}

const _: () = assert!(core::mem::size_of::<Stat>() == 144);

#[inline(always)]
pub unsafe fn raw_syscall6(nr: c_long, a0: c_long, a1: c_long, a2: c_long, a3: c_long, a4: c_long, a5: c_long) -> c_long {
    let ret: c_long;
    unsafe {
        asm!("syscall", inlateout("rax") nr => ret, in("rdi") a0, in("rsi") a1, in("rdx") a2, in("r10") a3, in("r8") a4, in("r9") a5,
            out("rcx") _, out("r11") _, options(nostack));
    }
    ret
}

#[inline(always)]
pub fn offset_args(at: u64) -> [c_long; 3] {
    [at as c_long, 0, 0]
}

/// Старые вызовы с путями. У каждого есть замена с папкой, её понимает и `fhs-run`.
pub const OLD_PATH_CALLS: &[u32] = &[2, 4, 6, 21, 82, 83, 84, 85, 86, 87, 88, 89, 90, 92, 94];

pub const SYS_utimensat_time64: c_long = SYS_utimensat;

pub fn modern(nr: c_long, a: [c_long; 6]) -> Option<(c_long, [c_long; 6])> {
    const CWD: c_long = AT_FDCWD as c_long;
    Some(match nr {
        2 => (SYS_openat, [CWD, a[0], a[1], a[2], 0, 0]),
        4 => (SYS_newfstatat, [CWD, a[0], a[1], 0, 0, 0]),
        6 => (SYS_newfstatat, [CWD, a[0], a[1], AT_SYMLINK_NOFOLLOW as c_long, 0, 0]),
        21 => (SYS_faccessat, [CWD, a[0], a[1], 0, 0, 0]),
        82 => (SYS_renameat, [CWD, a[0], CWD, a[1], 0, 0]),
        83 => (SYS_mkdirat, [CWD, a[0], a[1], 0, 0, 0]),
        84 => (SYS_unlinkat, [CWD, a[0], AT_REMOVEDIR as c_long, 0, 0, 0]),
        85 => (SYS_openat, [CWD, a[0], (O_CREAT | O_WRONLY | O_TRUNC) as c_long, a[1], 0, 0]),
        86 => (SYS_linkat, [CWD, a[0], CWD, a[1], 0, 0]),
        87 => (SYS_unlinkat, [CWD, a[0], 0, 0, 0, 0]),
        88 => (SYS_symlinkat, [a[0], CWD, a[1], 0, 0, 0]),
        89 => (SYS_readlinkat, [CWD, a[0], a[1], a[2], 0, 0]),
        90 => (SYS_fchmodat, [CWD, a[0], a[1], 0, 0, 0]),
        92 => (SYS_fchownat, [CWD, a[0], a[1], a[2], 0, 0]),
        94 => (SYS_fchownat, [CWD, a[0], a[1], a[2], AT_SYMLINK_NOFOLLOW as c_long, 0]),
        _ => return None,
    })
}

/// Старые вызовы, которые Android закрыл, а glibc и программы ещё зовут: тот же ответ даёт новый вызов.
pub unsafe fn old_call(nr: c_long, a: [c_long; 6]) -> Option<c_long> {
    let call = |nr, a: [c_long; 6]| Some(unsafe { raw_syscall6(nr, a[0], a[1], a[2], a[3], a[4], a[5]) });
    if let Some((nr, a)) = modern(nr, a) {
        return call(nr, a);
    }
    match nr {
        22 => call(SYS_pipe2, [a[0], 0, 0, 0, 0, 0]),
        33 => dup2_raw(a[0], a[1]),
        111 => call(121, [0; 6]), // getpgrp, getpgid
        7 => unsafe { old_poll(a[0], a[1], a[2]) },
        232 => call(281, [a[0], a[1], a[2], a[3], 0, 8]), // epoll_wait, epoll_pwait
        213 => call(291, [0; 6]), // epoll_create, epoll_create1
        253 => call(294, [0; 6]), // inotify_init, inotify_init1
        284 => call(290, [a[0], 0, 0, 0, 0, 0]), // eventfd, eventfd2
        282 => call(289, [a[0], a[1], a[2], 0, 0, 0]), // signalfd, signalfd4
        _ => None,
    }
}

const SYS_dup3: c_long = 292;

/// `uc_mcontext.gregs` в `ucontext_t`.
const REGS: usize = 40;

/// Номер и аргументы вызова, на котором пришёл SIGSYS.
pub unsafe fn blocked_call(si: *const u8, uc: *const u8) -> (c_long, [c_long; 6]) {
    let regs = unsafe { uc.add(REGS) } as *const c_long;
    // rdi, rsi, rdx, r10, r8, r9
    unsafe { (*(si.add(24) as *const c_int) as c_long, [8, 9, 12, 2, 0, 1].map(|i| *regs.add(i))) }
}

pub unsafe fn set_result(uc: *mut u8, value: c_long) {
    const RAX: usize = 13;
    unsafe { *(uc.add(REGS) as *mut c_long).add(RAX) = value };
}

fn dup2_raw(from: c_long, to: c_long) -> Option<c_long> {
    // На одинаковые номера dup3 отвечает ошибкой, а dup2 только проверяет, открыт ли файл.
    const F_GETFD: c_long = 1;
    Some(unsafe {
        if from != to {
            raw_syscall6(SYS_dup3, from, to, 0, 0, 0, 0)
        } else {
            let r = raw_syscall6(SYS_fcntl, from, F_GETFD, 0, 0, 0, 0);
            if r < 0 { r } else { to }
        }
    })
}

unsafe fn old_poll(list: c_long, count: c_long, ms: c_long) -> Option<c_long> {
    let ms = ms as c_int as c_long;
    let time = timespec { tv_sec: ms / 1000, tv_nsec: ms % 1000 * 1_000_000 };
    let at = if ms < 0 { 0 } else { (&raw const time) as c_long };
    Some(unsafe { raw_syscall6(SYS_ppoll, list, count, at, 0, 0, 0) })
}

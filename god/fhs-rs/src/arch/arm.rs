//! 32-битный ARM (armv7, EABI).
#![allow(dead_code)]
use super::*;
use core::arch::asm;

/// Имя загрузчика glibc.
pub const LOADER: &str = "ld-linux-armhf.so.3";
pub const ELF_MACHINE: u16 = 40;
pub const AUDIT_ARCH: u32 = 0x4000_0028;

pub const O_DIRECTORY: c_int = 0x4000;
pub const O_NOFOLLOW: c_int = 0x8000;
pub const O_TMPFILE: c_int = 0x400000 | O_DIRECTORY;

pub const SYS_bind: c_long = 282;
pub const SYS_chdir: c_long = 12;
pub const SYS_clock_gettime: c_long = 263;
pub const SYS_clone: c_long = 120;
pub const SYS_close: c_long = 6;
pub const SYS_connect: c_long = 283;
pub const SYS_execve: c_long = 11;
pub const SYS_exit: c_long = 1;
pub const SYS_exit_group: c_long = 248;
pub const SYS_faccessat: c_long = 334;
pub const SYS_faccessat2: c_long = 439;
pub const SYS_fchmod: c_long = 94;
pub const SYS_fchmodat: c_long = 333;
pub const SYS_fchownat: c_long = 325;
pub const SYS_fcntl: c_long = 221;
pub const SYS_flock: c_long = 143;
pub const SYS_fstat: c_long = 197;
pub const SYS_fsync: c_long = 118;
/// `ftruncate64`: простой `ftruncate` Android в 32 битах запрещает.
pub const SYS_ftruncate: c_long = 194;
pub const SYS_getdents64: c_long = 217;
pub const SYS_getgid: c_long = 200;
pub const SYS_getpid: c_long = 20;
pub const SYS_getuid: c_long = 199;
pub const SYS_ioctl: c_long = 54;
pub const SYS_linkat: c_long = 330;
pub const SYS_lseek: c_long = 19;
pub const SYS__llseek: c_long = 140;
pub const SYS_sysinfo: c_long = 116;
pub const SYS_memfd_create: c_long = 385;
pub const SYS_mkdirat: c_long = 323;
pub const SYS_mmap: c_long = 192;
pub const SYS_mprotect: c_long = 125;
pub const SYS_munmap: c_long = 91;
pub const SYS_nanosleep: c_long = 162;
pub const SYS_newfstatat: c_long = 327;
pub const SYS_openat: c_long = 322;
pub const SYS_pidfd_getfd: c_long = 438;
pub const SYS_pidfd_open: c_long = 434;
pub const SYS_pipe2: c_long = 359;
pub const SYS_ppoll: c_long = 336;
pub const SYS_prctl: c_long = 172;
pub const SYS_pread64: c_long = 180;
pub const SYS_process_vm_readv: c_long = 376;
pub const SYS_process_vm_writev: c_long = 377;
pub const SYS_pwrite64: c_long = 181;
pub const SYS_read: c_long = 3;
pub const SYS_readlinkat: c_long = 332;
pub const SYS_recvmsg: c_long = 297;
pub const SYS_renameat: c_long = 329;
pub const SYS_renameat2: c_long = 382;
pub const SYS_seccomp: c_long = 383;
pub const SYS_sendmsg: c_long = 296;
pub const SYS_setsid: c_long = 66;
pub const SYS_socketpair: c_long = 288;
pub const SYS_statx: c_long = 397;
pub const SYS_symlinkat: c_long = 331;
pub const SYS_uname: c_long = 122;
pub const SYS_unlinkat: c_long = 328;
pub const SYS_utimensat: c_long = 348;
pub const SYS_wait4: c_long = 114;
pub const SYS_write: c_long = 4;

/// `struct stat64` ядра: её заполняют `fstatat64` и `fstat64`. У `struct stat` в glibc поля стоят иначе,
/// поэтому программам её отдаёт сама glibc.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct Stat {
    pub st_dev: u64,
    pub __pad0: [u8; 4],
    pub __st_ino: u32,
    pub st_mode: u32,
    pub st_nlink: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub st_rdev: u64,
    pub __pad3: [u8; 4],
    pub st_size: i64,
    pub st_blksize: u32,
    pub st_blocks: u64,
    pub st_atim: timespec,
    pub st_mtim: timespec,
    pub st_ctim: timespec,
    pub st_ino: u64,
}

const _: () = assert!(core::mem::size_of::<Stat>() == 104);

#[inline(always)]
pub unsafe fn raw_syscall6(nr: c_long, a0: c_long, a1: c_long, a2: c_long, a3: c_long, a4: c_long, a5: c_long) -> c_long {
    let ret: c_long;
    unsafe {
        // r7 держит номер вызова, а компилятору он нужен под кадр стека.
        asm!("mov {keep}, r7", "mov r7, {nr}", "svc #0", "mov r7, {keep}", keep = out(reg) _, nr = in(reg) nr,
            inlateout("r0") a0 => ret, in("r1") a1, in("r2") a2, in("r3") a3, in("r4") a4, in("r5") a5, options(nostack));
    }
    ret
}

/// 64-битный аргумент занимает пару регистров с чётного номера.
#[inline(always)]
pub fn offset_args(at: u64) -> [c_long; 3] {
    [0, at as c_long, (at >> 32) as c_long]
}

/// Старые вызовы с путями. У каждого есть замена с папкой, её понимает и `fhs-run`.
/// Плюс `utimensat_time64`, у него время из 64-битных чисел.
pub const OLD_PATH_CALLS: &[u32] = &[412, 5, 8, 9, 10, 15, 33, 38, 39, 40, 83, 85, 195, 196, 198, 212];

pub const SYS_utimensat_time64: c_long = 412;

pub fn modern(nr: c_long, a: [c_long; 6]) -> Option<(c_long, [c_long; 6])> {
    const CWD: c_long = AT_FDCWD as c_long;
    Some(match nr {
        5 => (SYS_openat, [CWD, a[0], a[1], a[2], 0, 0]),
        8 => (SYS_openat, [CWD, a[0], (O_CREAT | O_WRONLY | O_TRUNC) as c_long, a[1], 0, 0]),
        9 => (SYS_linkat, [CWD, a[0], CWD, a[1], 0, 0]),
        10 => (SYS_unlinkat, [CWD, a[0], 0, 0, 0, 0]),
        15 => (SYS_fchmodat, [CWD, a[0], a[1], 0, 0, 0]),
        33 => (SYS_faccessat, [CWD, a[0], a[1], 0, 0, 0]),
        38 => (SYS_renameat, [CWD, a[0], CWD, a[1], 0, 0]),
        39 => (SYS_mkdirat, [CWD, a[0], a[1], 0, 0, 0]),
        40 => (SYS_unlinkat, [CWD, a[0], AT_REMOVEDIR as c_long, 0, 0, 0]),
        83 => (SYS_symlinkat, [a[0], CWD, a[1], 0, 0, 0]),
        85 => (SYS_readlinkat, [CWD, a[0], a[1], a[2], 0, 0]),
        195 => (SYS_newfstatat, [CWD, a[0], a[1], 0, 0, 0]),
        196 => (SYS_newfstatat, [CWD, a[0], a[1], AT_SYMLINK_NOFOLLOW as c_long, 0, 0]),
        198 => (SYS_fchownat, [CWD, a[0], a[1], a[2], AT_SYMLINK_NOFOLLOW as c_long, 0]),
        212 => (SYS_fchownat, [CWD, a[0], a[1], a[2], 0, 0]),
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
        42 => call(SYS_pipe2, [a[0], 0, 0, 0, 0, 0]),
        63 => dup2_raw(a[0], a[1]),
        93 => call(SYS_ftruncate, [a[0], 0, a[1], a[1] >> 31, 0, 0]),
        65 => call(132, [0; 6]), // getpgrp, getpgid
        168 => unsafe { old_poll(a[0], a[1], a[2]) },
        250 => call(357, [0; 6]), // epoll_create, epoll_create1
        252 => call(346, [a[0], a[1], a[2], a[3], 0, 8]), // epoll_wait, epoll_pwait
        285 => call(366, [a[0], a[1], a[2], 0, 0, 0]), // accept, accept4
        289 => call(290, [a[0], a[1], a[2], a[3], 0, 0]), // send, sendto
        291 => call(292, [a[0], a[1], a[2], a[3], 0, 0]), // recv, recvfrom
        316 => call(360, [0; 6]), // inotify_init, inotify_init1
        349 => call(355, [a[0], a[1], a[2], 0, 0, 0]), // signalfd, signalfd4
        351 => call(356, [a[0], 0, 0, 0, 0, 0]), // eventfd, eventfd2
        _ => None,
    }
}

const SYS_dup3: c_long = 358;

/// `uc_mcontext.arm_r0` в `ucontext_t`.
const REGS: usize = 32;

/// Номер и аргументы вызова, на котором пришёл SIGSYS.
pub unsafe fn blocked_call(_si: *const u8, uc: *const u8) -> (c_long, [c_long; 6]) {
    let regs = unsafe { uc.add(REGS) } as *const c_long;
    unsafe { (*regs.add(7), core::array::from_fn(|i| *regs.add(i))) }
}

pub unsafe fn set_result(uc: *mut u8, value: c_long) {
    unsafe { *(uc.add(REGS) as *mut c_long) = value };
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

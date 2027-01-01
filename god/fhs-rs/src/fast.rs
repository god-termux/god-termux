//! Fast-path trampoline past the fhs-run seccomp supervisor (ABI 2).
//!
//! Under fhs-run the shim translates a path itself and makes the syscall from a fixed
//! 3-instruction trampoline mapped at `FHS_FAST_TRAMP` (0x46480000). The seccomp filter
//! lets through every call whose instruction pointer equals `FHS_FAST_IP` (`FHS_FAST_TRAMP + 8`).
//!
//! Only arm64 has it: on other CPUs programs under fhs-run go through the supervisor, which is slower.

#![allow(dead_code)]
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long};
use core::sync::atomic::{AtomicI32, Ordering};

pub const FHS_FAST_ABI_VALUE: &[u8] = b"2";
pub const FHS_FAST_ABI_CSTR: *const c_char = c"2".as_ptr();
pub const FHS_FAST_TRAMP: u64 = 0x4648_0000;
pub const FHS_FAST_IP: u64 = FHS_FAST_TRAMP + 8;

// -1: undecided (constructor hasn't run yet), 0: off, 1: active
static FHS_FAST_STATE: AtomicI32 = AtomicI32::new(-1);

#[inline(always)]
pub fn fhs_fast_active() -> bool {
    FHS_FAST_STATE.load(Ordering::Relaxed) > 0
}

pub unsafe fn fhs_fast_init() {
    if FHS_FAST_STATE.load(Ordering::Relaxed) >= 0 {
        return;
    }
    FHS_FAST_STATE.store(0, Ordering::Relaxed);
    #[cfg(target_arch = "aarch64")]
    unsafe {
        make_trampoline();
    }
}

#[cfg(target_arch = "aarch64")]
unsafe fn make_trampoline() {
    let abi = unsafe { getenv(c"FHS_FAST_ABI".as_ptr()) };
    if abi.is_null() || !unsafe { c_eq(abi, FHS_FAST_ABI_VALUE) } {
        return;
    }
    if unsafe { getenv(c"FHS_SUP".as_ptr()) }.is_null() {
        return;
    }
    if !unsafe { getenv(c"FHS_FAST_OFF".as_ptr()) }.is_null() {
        return;
    }

    let page_len: usize = 4096; // AArch64 standard page; mmap rounds up on 16K kernels too, let's query or use 16384 safely
    let map_len: usize = page_size();
    let addr = unsafe {
        raw_syscall6(
            SYS_mmap,
            FHS_FAST_TRAMP as c_long,
            map_len as c_long,
            (PROT_READ | PROT_WRITE) as c_long,
            (MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE) as c_long,
            -1,
            0,
        )
    };
    let _ = page_len;
    if (addr as usize) > (-4096isize as usize) {
        return;
    }
    if (addr as u64) != FHS_FAST_TRAMP {
        let _ = unsafe { raw_syscall6(SYS_munmap, addr, map_len as c_long, 0, 0, 0, 0) };
        return;
    }

    let t = addr as *mut u32;
    unsafe {
        *t.add(0) = 0xaa05_03e8; // mov x8, x5
        *t.add(1) = 0xd400_0001; // svc #0
        *t.add(2) = 0xd65f_03c0; // ret
    }

    let mp = unsafe {
        raw_syscall6(
            SYS_mprotect,
            addr,
            map_len as c_long,
            (PROT_READ | PROT_EXEC) as c_long,
            0,
            0,
            0,
        )
    };
    if mp != 0 {
        let _ = unsafe { raw_syscall6(SYS_munmap, addr, map_len as c_long, 0, 0, 0, 0) };
        return;
    }

    unsafe {
        clear_icache(t as usize, (t as usize) + 12);
    }
    FHS_FAST_STATE.store(1, Ordering::Release);
}

#[inline]
fn page_size() -> usize {
    unsafe extern "C" {
        fn getpagesize() -> c_int;
    }
    let p = unsafe { getpagesize() };
    if p > 0 { p as usize } else { 4096 }
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn clear_icache(start: usize, end: usize) {
    use core::arch::asm;
    let mut p = start & !63usize;
    while p < end {
        unsafe {
            asm!("dc cvau, {x}", x = in(reg) p, options(nostack, preserves_flags));
        }
        p += 64;
    }
    unsafe {
        asm!("dsb ish", options(nostack, preserves_flags));
    }
    let mut p = start & !63usize;
    while p < end {
        unsafe {
            asm!("ic ivau, {x}", x = in(reg) p, options(nostack, preserves_flags));
        }
        p += 64;
    }
    unsafe {
        asm!("dsb ish", "isb", options(nostack, preserves_flags));
    }
}

/// Execute a syscall with up to 5 arguments through the fixed trampoline.
#[inline(always)]
pub unsafe fn fhs_tagged(
    nr: c_long,
    a0: c_long,
    a1: c_long,
    a2: c_long,
    a3: c_long,
    a4: c_long,
) -> c_long {
    let tramp: unsafe extern "C" fn(c_long, c_long, c_long, c_long, c_long, c_long) -> c_long =
        unsafe { core::mem::transmute(FHS_FAST_TRAMP as usize) };
    let r = unsafe { tramp(a0, a1, a2, a3, a4, nr) };
    unsafe { sys_ret(r) }
}

/// Execute a syscall through the fast-path trampoline if active, otherwise via direct `svc #0`.
#[inline(always)]
pub unsafe fn fhs_sys5(
    nr: c_long,
    a0: c_long,
    a1: c_long,
    a2: c_long,
    a3: c_long,
    a4: c_long,
) -> c_long {
    if fhs_fast_active() {
        unsafe { fhs_tagged(nr, a0, a1, a2, a3, a4) }
    } else {
        unsafe { syscall5(nr, a0, a1, a2, a3, a4) }
    }
}

//! Shared mmap'd ELF classification cache (`$PFX/tmp/fhs-elf.v1.cache`).
//!
//! Uses a lock-free seqlock (`seq` odd = writer active, even = consistent) over 4096 slots
//! with 4-way linear probing, matching `god/fhs/fhs.c`.

#![allow(dead_code)]
use crate::fhsmap::cache_path_cstr;
use crate::sys::*;
use core::ffi::c_long;
use core::sync::atomic::{AtomicI32, AtomicPtr, AtomicU32, Ordering, fence};

pub const K_NONE: i32 = 0;
pub const K_STD: i32 = 2;
pub const K_CUSTOM: i32 = 3;
pub const K_BIONIC: i32 = 4;
pub const K_STATIC: i32 = 5;

const FSLOTS: usize = 4096;

#[repr(C)]
pub struct FSlot {
    pub seq: AtomicU32,
    pub kind: u32,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub ms: i64,
    pub mns: u32,
    pub pad: u32,
}

static FC_STATE: AtomicI32 = AtomicI32::new(0); // 0 = uninit, 1 = ready, -1 = disabled
static FCACHE: AtomicPtr<FSlot> = AtomicPtr::new(core::ptr::null_mut());

unsafe fn fc_init() {
    FC_STATE.store(-1, Ordering::Relaxed);
    if !unsafe { getenv(c"FHS_NOCACHE".as_ptr()) }.is_null() {
        return;
    }
    let fd = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            cache_path_cstr() as c_long,
            (O_RDWR | O_CREAT | O_CLOEXEC) as c_long,
            0o600,
        )
    };
    if fd < 0 {
        return;
    }
    let total = (FSLOTS * core::mem::size_of::<FSlot>()) as c_long;
    if unsafe { ftruncate(fd, total as u64) } != 0 {
        let _ = unsafe { syscall1(SYS_close, fd) };
        return;
    }
    let m = unsafe {
        raw_syscall6(
            SYS_mmap,
            0,
            total,
            (PROT_READ | PROT_WRITE) as c_long,
            MAP_SHARED as c_long,
            fd,
            0,
        )
    };
    let _ = unsafe { syscall1(SYS_close, fd) };
    if (m as usize) > (-4096isize as usize) {
        return;
    }
    FCACHE.store(m as *mut FSlot, Ordering::Release);
    FC_STATE.store(1, Ordering::Release);
}

#[inline]
fn fc_idx(st: &Stat) -> usize {
    let h = st
        .st_ino
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ st.st_dev.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    ((h >> 40) as usize) % FSLOTS
}

pub unsafe fn fc_get(st: &Stat) -> i32 {
    if FC_STATE.load(Ordering::Acquire) == 0 {
        unsafe { fc_init() };
    }
    if FC_STATE.load(Ordering::Relaxed) < 0 {
        return 0;
    }
    let base = FCACHE.load(Ordering::Relaxed);
    if base.is_null() {
        return 0;
    }
    let idx = fc_idx(st);
    for p in 0..4 {
        let s = unsafe { &*base.add((idx + p) % FSLOTS) };
        let a = s.seq.load(Ordering::Acquire);
        if (a & 1) != 0 {
            continue;
        }
        let kind = unsafe { core::ptr::read_volatile(&s.kind) };
        let dev = unsafe { core::ptr::read_volatile(&s.dev) };
        let ino = unsafe { core::ptr::read_volatile(&s.ino) };
        let size = unsafe { core::ptr::read_volatile(&s.size) };
        let ms = unsafe { core::ptr::read_volatile(&s.ms) };
        let mns = unsafe { core::ptr::read_volatile(&s.mns) };
        fence(Ordering::Acquire);
        if a != s.seq.load(Ordering::Relaxed) {
            continue;
        }
        if kind != 0
            && dev == st.st_dev
            && ino == st.st_ino
            && size == (st.st_size as u64)
            && ms == i64::from(st.st_mtim.tv_sec)
            && mns == (st.st_mtim.tv_nsec as u32)
        {
            return kind as i32;
        }
    }
    0
}

pub unsafe fn fc_put(st: &Stat, kind: i32) {
    if FC_STATE.load(Ordering::Relaxed) <= 0 {
        return;
    }
    let base = FCACHE.load(Ordering::Relaxed);
    if base.is_null() {
        return;
    }
    let idx = fc_idx(st);
    let mut target: *mut FSlot = core::ptr::null_mut();
    for p in 0..4 {
        let s = unsafe { base.add((idx + p) % FSLOTS) };
        let skind = unsafe { core::ptr::read_volatile(&(*s).kind) };
        let sino = unsafe { core::ptr::read_volatile(&(*s).ino) };
        let sdev = unsafe { core::ptr::read_volatile(&(*s).dev) };
        if skind == 0 || (sino == st.st_ino && sdev == st.st_dev) {
            target = s;
            break;
        }
    }
    if target.is_null() {
        target = unsafe { base.add(idx) };
    }
    let t = unsafe { &mut *target };
    let a = t.seq.load(Ordering::Relaxed);
    if (a & 1) != 0 {
        return;
    }
    if t.seq
        .compare_exchange(a, a.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    unsafe {
        core::ptr::write_volatile(&mut t.kind, kind as u32);
        core::ptr::write_volatile(&mut t.dev, st.st_dev);
        core::ptr::write_volatile(&mut t.ino, st.st_ino);
        core::ptr::write_volatile(&mut t.size, st.st_size as u64);
        core::ptr::write_volatile(&mut t.ms, st.st_mtim.tv_sec.into());
        core::ptr::write_volatile(&mut t.mns, st.st_mtim.tv_nsec as u32);
    }
    t.seq.store(a.wrapping_add(2), Ordering::Release);
}

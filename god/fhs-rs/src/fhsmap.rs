//! Pure, zero-probe FHS path mapping for Termux and Arch Linux ARM namespaces.
//!
//! Matches `god/fhs/fhsmap.h` byte-for-byte:
//! - Configurable compile-time prefix via `option_env!("FHS_PFX")` (defaults to `/data/data/com.termux/files/usr`).
//! - `FHS_ARCH=1` selects the Arch root (`$PFX/arch`) once at startup (constructor).
//! - Zero filesystem probes, zero `snprintf`, deterministic single-pass `memcpy`.

#![allow(dead_code)]
use crate::fast::{fhs_fast_active, fhs_tagged};
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long};
use core::ptr;
use core::sync::atomic::{AtomicI32, Ordering};

pub const PFX_STR: &str = match option_env!("FHS_PFX") {
    Some(s) => s,
    None => "/data/data/com.termux/files/usr",
};
pub const PFX: &[u8] = PFX_STR.as_bytes();

// Build derived compile-time byte buffers (NUL-terminated for C interop where needed).
const fn make_cstr<const N: usize>(parts: &[&[u8]]) -> ([u8; N], usize) {
    let mut buf = [0u8; N];
    let mut pos = 0;
    let mut i = 0;
    while i < parts.len() {
        let p = parts[i];
        let mut j = 0;
        while j < p.len() {
            buf[pos] = p[j];
            pos += 1;
            j += 1;
        }
        i += 1;
    }
    buf[pos] = 0;
    (buf, pos)
}

const ARCH_ROOT_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/arch"]);
const FHS_DIR_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/libexec/god-fhs"]);
const ARCH_RUNTIME_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/var/lib/garch/runtime"]);
const ARCH_LDSO_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/var/lib/garch/runtime/ld-linux-aarch64.so.1"]);
const SHIM_G_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/libexec/god-fhs/libfhs-glibc.so"]);
const SHIM_B_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/libexec/god-fhs/libfhs-bionic.so"]);
const FHS_RUN_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/libexec/god-fhs/fhs-run"]);
const TRE_LIB_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/lib/libtermux-exec-ld-preload.so"]);
const TRE_LEGACY_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/lib/libtermux-exec.so"]);
const CACHE_PATH_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/tmp/fhs-elf.v1.cache"]);
const PFX_BIN_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/bin"]);
const PFX_LIB_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/lib"]);
const ARCH_BASE_LIBPATH_BUF: ([u8; 1024], usize) = make_cstr(&[
    PFX,
    b"/var/lib/garch/runtime:",
    PFX,
    b"/arch/usr/lib",
]);
/// `libgbm.so.1` для Chromium, пока включена видеокарта (см. `gbm.rs`).
const GBM_LIB_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/var/lib/garch/gpu/gbm/libgbm.so.1"]);
const ARCH_LIB_DIR_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/arch/usr/lib"]);
const ARCH_LIB_DIRS_BUF: ([u8; 512], usize) = make_cstr(&[PFX, b"/var/lib/garch/runtime/libdirs"]);
const ARCH_SRC_LIBC_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/arch/usr/lib/libc.so.6"]);
const ARCH_DST_LIBC_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/var/lib/garch/runtime/libc.so.6"]);
const ARCH_SRC_LDSO_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/arch/usr/lib/ld-linux-aarch64.so.1"]);
const ARCH_TMP_TMPL_BUF: ([u8; 512], usize) =
    make_cstr(&[PFX, b"/var/lib/garch/runtime/.tmp.XXXXXX"]);

#[inline(always)]
pub fn arch_root_bytes() -> &'static [u8] {
    &ARCH_ROOT_BUF.0[..ARCH_ROOT_BUF.1]
}
#[inline(always)]
pub fn fhs_dir_bytes() -> &'static [u8] {
    &FHS_DIR_BUF.0[..FHS_DIR_BUF.1]
}
#[inline(always)]
pub fn arch_runtime_cstr() -> *const c_char {
    ARCH_RUNTIME_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_ldso_cstr() -> *const c_char {
    ARCH_LDSO_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_ldso_bytes() -> &'static [u8] {
    &ARCH_LDSO_BUF.0[..ARCH_LDSO_BUF.1]
}
#[inline(always)]
pub fn shim_g_bytes() -> &'static [u8] {
    &SHIM_G_BUF.0[..SHIM_G_BUF.1]
}
#[inline(always)]
pub fn shim_b_bytes() -> &'static [u8] {
    &SHIM_B_BUF.0[..SHIM_B_BUF.1]
}
#[inline(always)]
pub fn fhs_run_cstr() -> *const c_char {
    FHS_RUN_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn tre_lib_cstr() -> *const c_char {
    TRE_LIB_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn tre_lib_bytes() -> &'static [u8] {
    &TRE_LIB_BUF.0[..TRE_LIB_BUF.1]
}
#[inline(always)]
pub fn tre_legacy_cstr() -> *const c_char {
    TRE_LEGACY_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn tre_legacy_bytes() -> &'static [u8] {
    &TRE_LEGACY_BUF.0[..TRE_LEGACY_BUF.1]
}
#[inline(always)]
pub fn cache_path_cstr() -> *const c_char {
    CACHE_PATH_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_base_libpath_cstr() -> *const c_char {
    ARCH_BASE_LIBPATH_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_base_libpath_bytes() -> &'static [u8] {
    &ARCH_BASE_LIBPATH_BUF.0[..ARCH_BASE_LIBPATH_BUF.1]
}
#[inline(always)]
pub fn arch_lib_dir_cstr() -> *const c_char {
    ARCH_LIB_DIR_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn gbm_lib_cstr() -> *const c_char {
    GBM_LIB_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn gbm_dir_bytes() -> &'static [u8] {
    &GBM_LIB_BUF.0[..GBM_LIB_BUF.1 - b"/libgbm.so.1".len()]
}
/// Список папок, которые названы только в RUNPATH библиотек Arch.
#[inline(always)]
pub fn arch_lib_dirs_cstr() -> *const c_char {
    ARCH_LIB_DIRS_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_src_libc_cstr() -> *const c_char {
    ARCH_SRC_LIBC_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_dst_libc_cstr() -> *const c_char {
    ARCH_DST_LIBC_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_src_ldso_cstr() -> *const c_char {
    ARCH_SRC_LDSO_BUF.0.as_ptr() as *const c_char
}
#[inline(always)]
pub fn arch_tmp_tmpl_bytes() -> &'static [u8] {
    &ARCH_TMP_TMPL_BUF.0[..=ARCH_TMP_TMPL_BUF.1]
}

static FHS_ARCH: AtomicI32 = AtomicI32::new(0);
static FHS_TRACE: AtomicI32 = AtomicI32::new(-1);

pub unsafe fn fhs_arch_init() {
    let mode = unsafe { getenv(c"FHS_ARCH".as_ptr()) };
    let on = if !mode.is_null() {
        unsafe { *(mode as *const u8) == b'1' && *(mode as *const u8).add(1) == 0 }
    } else {
        false
    };
    FHS_ARCH.store(if on { 1 } else { 0 }, Ordering::Relaxed);
}

#[inline(always)]
pub fn fhs_arch_mode() -> bool {
    FHS_ARCH.load(Ordering::Relaxed) != 0
}

#[inline]
pub unsafe fn rexists(p: *const c_char) -> bool {
    if fhs_fast_active() {
        unsafe { fhs_tagged(SYS_faccessat, AT_FDCWD as c_long, p as c_long, F_OK as c_long, 0, 0) == 0 }
    } else {
        unsafe { syscall4(SYS_faccessat, AT_FDCWD as c_long, p as c_long, F_OK as c_long, 0) == 0 }
    }
}

#[inline(always)]
pub unsafe fn pre_ptr(p: *const u8, pf: &[u8]) -> bool {
    let n = pf.len();
    for i in 0..n {
        if unsafe { *p.add(i) } != pf[i] {
            return false;
        }
    }
    let next = unsafe { *p.add(n) };
    next == b'/' || next == 0
}

#[inline(always)]
pub unsafe fn fhs_scope(p: *const u8) -> bool {
    unsafe {
        match *p.add(1) {
            b'u' => pre_ptr(p, b"/usr"),
            b'b' => pre_ptr(p, b"/bin"),
            b's' => pre_ptr(p, b"/sbin"),
            b'l' => pre_ptr(p, b"/lib") || pre_ptr(p, b"/lib64"),
            b'e' => pre_ptr(p, b"/etc"),
            b't' => pre_ptr(p, b"/tmp"),
            b'v' => pre_ptr(p, b"/var"),
            b'o' => pre_ptr(p, b"/opt"),
            _ => false,
        }
    }
}

/// Папка общей памяти, которой в Android нет. Её заводит `garch` в корне Arch.
#[inline(always)]
unsafe fn dev_shm(p: *const u8) -> bool {
    unsafe { *p.add(1) == b'd' && pre_ptr(p, b"/dev/shm") }
}

/// Шина PCI: Android показывает эти папки, но не даёт их читать, и `libpci` на отказ завершает
/// всю программу. В корне Arch их нет, поэтому программа видит компьютер без PCI.
#[inline(always)]
unsafe fn pci_bus(p: *const u8) -> bool {
    unsafe {
        match *p.add(1) {
            b'p' => pre_ptr(p, b"/proc/bus/pci"),
            b's' => pre_ptr(p, b"/sys/bus/pci") || pre_ptr(p, b"/sys/bus/pci_express"),
            _ => false,
        }
    }
}

/// Bionic's getpwnam/getgrnam/getpwuid open `/etc/passwd` and `/etc/group` with `O_NOFOLLOW` (read-only).
/// Avoid translating them unless `FHS_SUP_ACCT` is set.
#[inline]
pub unsafe fn fhs_acct_open(path: *const c_char, flags: c_int) -> bool {
    if (flags & (O_NOFOLLOW | O_ACCMODE | O_CREAT)) != O_NOFOLLOW {
        return false;
    }
    if path.is_null() {
        return false;
    }
    let is_acct = unsafe { c_eq(path, b"/etc/passwd") || c_eq(path, b"/etc/group") };
    if !is_acct {
        return false;
    }
    unsafe { getenv(c"FHS_SUP_ACCT".as_ptr()).is_null() }
}

unsafe fn fhs_tr(a: *const c_char, b: *const c_char) {
    let mut buf = [0u8; 2 * PATH_MAX + 32];
    let mut pos = 0usize;
    let head = b"fhs: ";
    buf[pos..pos + head.len()].copy_from_slice(head);
    pos += head.len();

    let sa = unsafe { c_slice(a) };
    let na = sa.len().min(PATH_MAX);
    buf[pos..pos + na].copy_from_slice(&sa[..na]);
    pos += na;

    let mid = b" -> ";
    buf[pos..pos + mid.len()].copy_from_slice(mid);
    pos += mid.len();

    if b.is_null() {
        let u = b"(unchanged)";
        buf[pos..pos + u.len()].copy_from_slice(u);
        pos += u.len();
    } else {
        let sb = unsafe { c_slice(b) };
        let nb = sb.len().min(PATH_MAX);
        buf[pos..pos + nb].copy_from_slice(&sb[..nb]);
        pos += nb;
    }
    buf[pos] = b'\n';
    pos += 1;
    unsafe { write_stderr(&buf[..pos]) };
}

#[inline]
pub unsafe fn fmap(inp: *const c_char, out: *mut c_char) -> *const c_char {
    let r = unsafe { fmap_i(inp, out) };
    let mut tr = FHS_TRACE.load(Ordering::Relaxed);
    if tr < 0 {
        tr = if unsafe { getenv(c"FHS_TRACE".as_ptr()) }.is_null() {
            0
        } else {
            1
        };
        FHS_TRACE.store(tr, Ordering::Relaxed);
    }
    if tr != 0 && !inp.is_null() && unsafe { *(inp as *const u8) == b'/' } {
        unsafe {
            fhs_tr(inp, if ptr::eq(r, inp) { ptr::null() } else { r });
        }
    }
    r
}

/// Пути, которые программа Arch видит внутри своего корня.
#[inline(always)]
pub unsafe fn arch_scope(p: *const u8) -> bool {
    unsafe { fhs_scope(p) || *p.add(1) == 0 || pre_ptr(p, b"/run") || pre_ptr(p, b"/srv") || pci_bus(p) || dev_shm(p) }
}

/// Программа запущена через загрузчик, поэтому `/proc/self/exe` у ядра указывает на него.
#[cfg(feature = "glibc")]
#[inline(always)]
unsafe fn self_exe(p: *const u8, out: *mut c_char) -> bool {
    unsafe {
        if *p.add(1) != b'p' || !c_eq(p as *const c_char, b"/proc/self/exe") {
            return false;
        }
        let exe = getenv(c"FHS_EXE".as_ptr());
        if exe.is_null() || *exe == 0 {
            return false;
        }
        let len = c_strlen(exe);
        if len >= PATH_MAX {
            return false;
        }
        ptr::copy_nonoverlapping(exe, out, len + 1);
        true
    }
}

#[inline]
pub unsafe fn fmap_i(inp: *const c_char, out: *mut c_char) -> *const c_char {
    if inp.is_null() {
        return inp;
    }
    let mut p = inp as *const u8;
    if unsafe { *p } != b'/' {
        return inp;
    }
    while unsafe { *p.add(1) } == b'/' {
        p = unsafe { p.add(1) };
    }
    #[cfg(feature = "glibc")]
    if unsafe { self_exe(p, out) } {
        return out;
    }

    let mut root: &[u8] = PFX;
    let mut tail = p;

    if fhs_arch_mode() {
        if !unsafe { arch_scope(p) } {
            return inp;
        }
        root = arch_root_bytes();
    } else {
        if !unsafe { fhs_scope(p) } {
            return inp;
        }
        if unsafe { *p.add(1) } == b'u' {
            tail = unsafe { tail.add(4) }; // strip `/usr`
        }
        if unsafe { pre_ptr(tail, b"/sbin") || pre_ptr(tail, b"/lib64") } {
            let is_bin = unsafe { *tail.add(1) == b's' };
            root = if is_bin {
                &PFX_BIN_BUF.0[..PFX_BIN_BUF.1]
            } else {
                &PFX_LIB_BUF.0[..PFX_LIB_BUF.1]
            };
            tail = unsafe { tail.add(if is_bin { 5 } else { 6 }) };
        }
    }

    let prefix_len = root.len();
    let len = unsafe { c_strlen(tail as *const c_char) };
    if len >= PATH_MAX - prefix_len {
        // Пустая строка вместе с AT_EMPTY_PATH означала бы чужой файл.
        return inp;
    }

    let dst = out as *mut u8;
    unsafe {
        ptr::copy_nonoverlapping(root.as_ptr(), dst, prefix_len);
        ptr::copy_nonoverlapping(tail, dst.add(prefix_len), len + 1);
    }
    out
}

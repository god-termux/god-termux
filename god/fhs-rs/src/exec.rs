//! Execution interception (`execve`, `execv`, `execvp`, `execvpe`, `execl`, `execle`, `execlp`,
//! `posix_spawn`, `posix_spawnp`, `system`):
//! - Shebang expansion (up to depth 4) with `X_OK` verification.
//! - ELF64 classification (`PT_INTERP`, `DT_RUNPATH`/`DT_RPATH` extraction for Arch).
//! - Clean `LD_PRELOAD` and `FHS_TERMUX_EXEC=1` transitions across Bionic <-> glibc boundaries.
//! - `FHS_EXE` + `FHS_ARCH=1` setup for glibc processes launched via `ld.so`.

use crate::arch_loader::{read_runpath, Elf64Ehdr, Elf64Phdr, LIB_DIRS_MAX, PT_INTERP};
use crate::cache::{K_BIONIC, K_CUSTOM, K_STATIC, K_STD, fc_get, fc_put};
use crate::fast::fhs_sys5;
use crate::fhsmap::*;
use crate::sys::*;
use core::ffi::{VaList, c_char, c_int, c_long, c_void};
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

const MAX_OWNED: usize = 24;
const TRE_MARKER: &[u8] = b"FHS_TERMUX_EXEC=";
const TRE_MARKER_KV: *const c_char = c"FHS_TERMUX_EXEC=1".as_ptr();
const FHS_ARCH_KV: *const c_char = c"FHS_ARCH=1".as_ptr();

pub struct PrepMem {
    owned: [*mut c_void; MAX_OWNED],
    count: usize,
    pub chain: bool,
    pub path: [c_char; PATH_MAX],
}

impl PrepMem {
    #[inline]
    pub fn new() -> Self {
        Self {
            owned: [ptr::null_mut(); MAX_OWNED],
            count: 0,
            chain: false,
            path: [0; PATH_MAX],
        }
    }

    pub unsafe fn alloc(&mut self, size: usize) -> *mut u8 {
        if self.count == MAX_OWNED {
            set_errno(ENOMEM);
            return ptr::null_mut();
        }
        let p = unsafe { malloc(size) };
        if !p.is_null() {
            self.owned[self.count] = p;
            self.count += 1;
        } else {
            set_errno(ENOMEM);
        }
        p as *mut u8
    }

    pub unsafe fn dup_bytes(&mut self, s: &[u8]) -> *mut c_char {
        let p = unsafe { self.alloc(s.len() + 1) };
        if !p.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
                *p.add(s.len()) = 0;
            }
        }
        p as *mut c_char
    }

    pub unsafe fn dup_cstr(&mut self, s: *const c_char) -> *mut c_char {
        unsafe { self.dup_bytes(c_slice(s)) }
    }

    pub unsafe fn free_all(&mut self) {
        let saved = get_errno();
        while self.count > 0 {
            self.count -= 1;
            unsafe { free(self.owned[self.count]) };
        }
        set_errno(saved);
    }
}

static NEXT_EXECVE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static REAL_SPAWN: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

pub unsafe fn exec_init() {
    #[cfg(not(feature = "glibc"))]
    {
        let p = unsafe { dlsym(RTLD_NEXT, c"execve".as_ptr()) };
        NEXT_EXECVE.store(p, Ordering::Relaxed);
    }
}

#[inline]
fn preload_is(token: &[u8], name: &[u8]) -> bool {
    let n = token.len();
    let len = name.len();
    n >= len && (n == len || token[n - len - 1] == b'/') && &token[n - len..] == name
}

#[inline]
unsafe fn envexact(e: *const *mut c_char, kv: &[u8]) -> bool {
    if e.is_null() {
        return false;
    }
    let mut cur = e;
    unsafe {
        while !(*cur).is_null() {
            if c_slice(*cur) == kv {
                return true;
            }
            cur = cur.add(1);
        }
    }
    false
}

#[inline]
unsafe fn envhas(e: *const *mut c_char, prefix: &[u8]) -> bool {
    if e.is_null() {
        return false;
    }
    let mut cur = e;
    unsafe {
        while !(*cur).is_null() {
            let s = c_slice(*cur);
            if s.len() >= prefix.len() && &s[..prefix.len()] == prefix {
                return true;
            }
            cur = cur.add(1);
        }
    }
    false
}

pub unsafe fn envcopy(
    m: &mut PrepMem,
    envp: *const *mut c_char,
    shim: &[u8],
    drop_ldlp: bool,
    keep_others: bool,
) -> *mut *mut c_char {
    let mut n = 0usize;
    let mut oldpre: Option<&[u8]> = None;
    let mut restore = false;
    let to_glibc = shim == shim_g_bytes();

    if !envp.is_null() {
        unsafe {
            while !(*envp.add(n)).is_null() {
                let s = c_slice(*envp.add(n));
                if s.starts_with(b"LD_PRELOAD=") {
                    oldpre = Some(&s[11..]);
                } else if s == b"FHS_TERMUX_EXEC=1" {
                    restore = true;
                }
                n += 1;
            }
        }
    }

    let mut tre_path: Option<&[u8]> = None;
    if restore && keep_others && oldpre.map_or(true, |p| !p.is_empty()) {
        if unsafe { rexists(tre_lib_cstr()) } {
            tre_path = Some(tre_lib_bytes());
        } else if unsafe { rexists(tre_legacy_cstr()) } {
            tre_path = Some(tre_legacy_bytes());
        }
    }

    let extra = 12
        + shim.len()
        + if keep_others {
            oldpre.map_or(0, |p| p.len() + 1)
        } else {
            0
        }
        + tre_path.map_or(0, |p| p.len() + 1);

    let ptrs_bytes = core::mem::size_of::<*mut c_char>() * (n + 3);
    let raw = unsafe { m.alloc(ptrs_bytes + extra) };
    if raw.is_null() {
        return ptr::null_mut();
    }
    let r = raw as *mut *mut c_char;
    let mut k = 0usize;

    if !envp.is_null() {
        for i in 0..n {
            let entry = unsafe { *envp.add(i) };
            let s = unsafe { c_slice(entry) };
            if s.starts_with(b"LD_PRELOAD=")
                || s.starts_with(b"FHS_EXE=")
                || s.starts_with(TRE_MARKER)
            {
                continue;
            }
            if drop_ldlp && s.starts_with(b"LD_LIBRARY_PATH=") {
                continue;
            }
            unsafe {
                *r.add(k) = entry;
            }
            k += 1;
        }
    }

    let v = unsafe { raw.add(ptrs_bytes) };
    let mut w = 0usize;
    let head = b"LD_PRELOAD=";
    unsafe {
        ptr::copy_nonoverlapping(head.as_ptr(), v, head.len());
    }
    w += head.len();
    let start = w;

    if !shim.is_empty() {
        unsafe {
            ptr::copy_nonoverlapping(shim.as_ptr(), v.add(w), shim.len());
        }
        w += shim.len();
    }

    let mut have_tre = false;
    if (keep_others || to_glibc)
        && let Some(pre) = oldpre
    {
        let mut idx = 0usize;
        while idx < pre.len() {
            while idx < pre.len() && (pre[idx] == b':' || pre[idx] == b' ') {
                idx += 1;
            }
            let tok_start = idx;
            while idx < pre.len() && pre[idx] != b':' && pre[idx] != b' ' {
                idx += 1;
            }
            let tok = &pre[tok_start..idx];
            if tok.is_empty() {
                continue;
            }
            let is_fhs =
                preload_is(tok, b"libfhs-bionic.so") || preload_is(tok, b"libfhs-glibc.so");
            let is_tre = preload_is(tok, b"libtermux-exec-ld-preload.so")
                || preload_is(tok, b"libtermux-exec-direct-ld-preload.so")
                || preload_is(tok, b"libtermux-exec-linker-ld-preload.so")
                || preload_is(tok, b"libtermux-exec.so");
            if keep_others && !is_fhs && !(is_tre && have_tre) {
                if w != start {
                    unsafe { *v.add(w) = b':' };
                    w += 1;
                }
                unsafe {
                    ptr::copy_nonoverlapping(tok.as_ptr(), v.add(w), tok.len());
                }
                w += tok.len();
            }
            if is_tre {
                have_tre = true;
            }
        }
    }

    if to_glibc && (have_tre || restore) {
        unsafe {
            *r.add(k) = TRE_MARKER_KV as *mut c_char;
        }
        k += 1;
    }

    if let Some(tp) = tre_path
        && !have_tre
    {
        if w != start {
            unsafe { *v.add(w) = b':' };
            w += 1;
        }
        unsafe {
            ptr::copy_nonoverlapping(tp.as_ptr(), v.add(w), tp.len());
        }
        w += tp.len();
    }

    if w != start {
        unsafe {
            *v.add(w) = 0;
            *r.add(k) = v as *mut c_char;
        }
        k += 1;
    }
    unsafe {
        *r.add(k) = ptr::null_mut();
    }
    r
}

pub unsafe fn envexe(
    m: &mut PrepMem,
    e: *mut *mut c_char,
    real: *const c_char,
) -> *mut *mut c_char {
    if e.is_null() {
        return ptr::null_mut();
    }
    let mut n = 0usize;
    unsafe {
        while !(*e.add(n)).is_null() {
            n += 1;
        }
    }
    let real_slice = if !real.is_null() {
        Some(unsafe { c_slice(real) })
    } else {
        None
    };
    let ptrs_bytes = core::mem::size_of::<*mut c_char>() * (n + 3);
    let extra = real_slice.map_or(0, |s| s.len() + 9);
    let raw = unsafe { m.alloc(ptrs_bytes + extra) };
    if raw.is_null() {
        return ptr::null_mut();
    }
    let r = raw as *mut *mut c_char;
    let mut k = 0usize;
    for i in 0..n {
        let entry = unsafe { *e.add(i) };
        let s = unsafe { c_slice(entry) };
        if !s.starts_with(b"FHS_EXE=") && !s.starts_with(b"FHS_ARCH=") {
            unsafe { *r.add(k) = entry };
            k += 1;
        }
    }
    if let Some(rs) = real_slice {
        let v = unsafe { raw.add(ptrs_bytes) };
        unsafe {
            ptr::copy_nonoverlapping(b"FHS_EXE=".as_ptr(), v, 8);
            ptr::copy_nonoverlapping(rs.as_ptr(), v.add(8), rs.len());
            *v.add(8 + rs.len()) = 0;
            *r.add(k) = v as *mut c_char;
        }
        k += 1;
    }
    unsafe {
        *r.add(k) = FHS_ARCH_KV as *mut c_char;
        k += 1;
        *r.add(k) = ptr::null_mut();
    }
    r
}

/// Chromium и программы на нём узнаются по файлу данных рядом с программой.
unsafe fn is_chromium(file: *const c_char) -> bool {
    const DATA: &[u8] = b"icudtl.dat\0";
    let file = unsafe { c_slice(file) };
    let mut path = [0u8; 512];
    let Some(dir) = file.iter().rposition(|&b| b == b'/').map(|at| &file[..at + 1]) else { return false };
    if dir.len() + DATA.len() > path.len() {
        return false;
    }
    path[..dir.len()].copy_from_slice(dir);
    path[dir.len()..][..DATA.len()].copy_from_slice(DATA);
    unsafe { rexists(path.as_ptr().cast()) }
}

/// Папки для `--library-path`: общая, из RUNPATH самой программы и из RUNPATH системных библиотек.
/// Загрузчик открывает папки из RUNPATH прямым системным вызовом, и путь `/usr` для него чужой.
unsafe fn arch_libpath(mem: &mut PrepMem, file: *const c_char) -> *mut c_char {
    let default_out = arch_base_libpath_cstr() as *mut c_char;
    let open = |path: *const c_char| unsafe {
        fhs_sys5(SYS_openat, AT_FDCWD as c_long, path as c_long, (O_RDONLY | O_CLOEXEC) as c_long, 0, 0)
    };
    let mut own = [0u8; 512];
    let mut own_len = 0;
    let fd = open(file);
    if fd >= 0 {
        own_len = unsafe { read_runpath(fd, &mut own) };
        let _ = unsafe { syscall1(SYS_close, fd) };
    }
    let mut shared = [0u8; LIB_DIRS_MAX];
    let mut shared_len = 0;
    let fd = open(arch_lib_dirs_cstr());
    if fd >= 0 {
        let n = unsafe { syscall4(SYS_pread64, fd, shared.as_mut_ptr() as c_long, shared.len() as c_long, 0) };
        shared_len = n.max(0) as usize;
        let _ = unsafe { syscall1(SYS_close, fd) };
    }
    let gbm = unsafe { rexists(gbm_lib_cstr()) && is_chromium(file) };
    if own_len == 0 && shared_len == 0 && !gbm {
        return default_out;
    }

    let own = &own[..own_len];
    let parts = 1 + own.iter().filter(|&&b| b == b':').count();
    let base = arch_base_libpath_bytes();
    let aroot = arch_root_bytes();
    let size = gbm_dir_bytes().len() + 1 + base.len() + 1 + own.len() + parts * (aroot.len() + 1) + shared_len;
    let joined = unsafe { mem.alloc(size) };
    if joined.is_null() {
        return default_out;
    }
    let mut pos = 0usize;
    let mut push = |bytes: &[u8]| {
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), joined.add(pos), bytes.len()) };
        pos += bytes.len();
    };
    if gbm {
        push(gbm_dir_bytes());
        push(b":");
    }
    push(base);
    for dir in own.split(|&b| b == b':') {
        if dir.starts_with(b"/usr/") || dir.starts_with(b"/lib/") {
            push(b":");
            push(aroot);
            push(dir);
        }
    }
    push(&shared[..shared_len]);
    push(&[0]);
    joined as *mut c_char
}

#[inline]
fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

pub unsafe fn prepare(
    mem: &mut PrepMem,
    mut path: *const c_char,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
    op: &mut *const c_char,
    oa: &mut *mut *mut c_char,
    oe: &mut *mut *mut c_char,
) -> c_int {
    mem.chain = false;

    if unsafe { envexact(envp, b"FHS_OFF=1") } {
        *op = path;
        *oa = argv as *mut *mut c_char;
        let system = !path.is_null()
            && unsafe {
                pre_ptr(path as *const u8, b"/system")
                    || pre_ptr(path as *const u8, b"/apex")
                    || pre_ptr(path as *const u8, b"/vendor")
            };
        mem.chain = !system;
        *oe = unsafe { envcopy(mem, envp, b"", system, !system) };
        return if (*oe).is_null() { -1 } else { 0 };
    }

    // Bionic posix_spawn may call our execve again with the prepared loader.
    if !path.is_null() && unsafe { c_eq(path, arch_ldso_bytes()) } {
        let mut expected = [0u8; 540];
        let head = b"LD_PRELOAD=";
        let sg = shim_g_bytes();
        expected[..head.len()].copy_from_slice(head);
        expected[head.len()..head.len() + sg.len()].copy_from_slice(sg);
        if unsafe { envexact(envp, &expected[..head.len() + sg.len()]) } {
            *op = path;
            *oa = argv as *mut *mut c_char;
            *oe = envp as *mut *mut c_char;
            return 0;
        }
    }

    let mut av = argv as *mut *mut c_char;
    let mut depth = 0usize;

    if !path.is_null() && unsafe { c_eq(path, b"/proc/self/exe") } {
        let fe = unsafe { getenv(c"FHS_EXE".as_ptr()) };
        if !fe.is_null() && unsafe { *fe != 0 } {
            path = fe;
        }
    }

    // These are static launchers for programs without the shim. With it, go straight to the real ones.
    if !path.is_null() {
        for (launcher, program) in [
            (&b"/libexec/god-arch-bin/bash"[..], c"/usr/bin/bash"),
            (&b"/libexec/god-arch-bin/sh"[..], c"/usr/bin/sh"),
            (&b"/libexec/god-arch-bin/git"[..], c"/usr/bin/git"),
        ] {
            if unsafe { c_slice(path) }.ends_with(launcher) {
                path = program.as_ptr();
                break;
            }
        }
    }

    loop {
        let real = unsafe { fmap(path, mem.path.as_mut_ptr()) };
        let mut st: Stat = unsafe { core::mem::zeroed() };
        let have_st = unsafe {
            fhs_sys5(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                real as c_long,
                (&mut st as *mut Stat) as c_long,
                0,
                0,
            ) == 0
        };
        if have_st && (st.st_mode & S_IFMT) != S_IFREG {
            set_errno(EACCES);
            return -1;
        }

        let mut kind = if have_st { unsafe { fc_get(&st) } } else { 0 };
        if kind == 0 {
            let fd = unsafe {
                fhs_sys5(
                    SYS_openat,
                    AT_FDCWD as c_long,
                    real as c_long,
                    (O_RDONLY | O_CLOEXEC) as c_long,
                    0,
                    0,
                )
            };
            let mut h = [0u8; 4096];
            let mut n: c_long = 0;
            if fd >= 0 {
                n = unsafe { syscall3(SYS_read, fd, h.as_mut_ptr() as c_long, h.len() as c_long) };
                let _ = unsafe { syscall1(SYS_close, fd) };
            }
            if fd < 0 || n < 4 {
                *op = real;
                *oa = av;
                *oe = envp as *mut *mut c_char;
                return 0;
            }
            let n = n as usize;

            // Shebang (#!)
            if h[0] == b'#' && h[1] == b'!' {
                if depth >= 4 {
                    set_errno(ELOOP);
                    return -1;
                }
                depth += 1;
                if unsafe {
                    fhs_sys5(
                        SYS_faccessat,
                        AT_FDCWD as c_long,
                        real as c_long,
                        X_OK as c_long,
                        0,
                        0,
                    )
                } != 0
                {
                    return -1;
                }
                let max_line = n.min(511);
                let mut end = h[..max_line]
                    .iter()
                    .position(|&b| b == b'\n' || b == 0)
                    .unwrap_or(max_line);
                while end > 2 && matches!(h[end - 1], b' ' | b'\t' | b'\r') {
                    end -= 1;
                }
                if end <= 2 {
                    set_errno(ENOEXEC);
                    return -1;
                }
                let mut idx = 2usize;
                while idx < end && matches!(h[idx], b' ' | b'\t') {
                    idx += 1;
                }
                let ip_start = idx;
                while idx < end && !matches!(h[idx], b' ' | b'\t') {
                    idx += 1;
                }
                let ip = &h[ip_start..idx];
                while idx < end && matches!(h[idx], b' ' | b'\t') {
                    idx += 1;
                }
                let arg = if idx < end { Some(&h[idx..end]) } else { None };

                let mut ac = 0usize;
                if !av.is_null() {
                    unsafe {
                        while !(*av.add(ac)).is_null() {
                            ac += 1;
                        }
                    }
                }
                let nv = unsafe {
                    mem.alloc(core::mem::size_of::<*mut c_char>() * (ac + 4)) as *mut *mut c_char
                };
                if nv.is_null() {
                    return -1;
                }
                let mut k = 0usize;
                let ip_dup = unsafe { mem.dup_bytes(ip) };
                if ip_dup.is_null() {
                    return -1;
                }
                unsafe { *nv.add(k) = ip_dup };
                k += 1;

                if let Some(a) = arg {
                    let arg_dup = unsafe { mem.dup_bytes(a) };
                    if arg_dup.is_null() {
                        return -1;
                    }
                    unsafe { *nv.add(k) = arg_dup };
                    k += 1;
                }

                let real_dup = unsafe { mem.dup_cstr(real) };
                if real_dup.is_null() {
                    return -1;
                }
                unsafe { *nv.add(k) = real_dup };
                k += 1;

                for i in 1..ac {
                    unsafe { *nv.add(k) = *av.add(i) };
                    k += 1;
                }
                unsafe { *nv.add(k) = ptr::null_mut() };
                av = nv;
                path = unsafe { *nv };
                continue;
            }

            // ELF64
            if n > 64 && h[..4] == [0x7f, b'E', b'L', b'F'] && h[4] == 2 {
                let eh = unsafe { &*(h.as_ptr() as *const Elf64Ehdr) };
                let mut ibuf = [0u8; 256];
                let mut interp_slice: Option<&[u8]> = None;

                for i in 0..(eh.e_phnum as usize) {
                    // Header values are untrusted: a wrapped sum would pass the bounds check.
                    let off = (eh.e_phoff as usize)
                        .saturating_add(i * (eh.e_phentsize as usize));
                    if off > n - core::mem::size_of::<Elf64Phdr>() {
                        break;
                    }
                    let ph = unsafe { &*(h.as_ptr().add(off) as *const Elf64Phdr) };
                    if ph.p_type == PT_INTERP {
                        let poff = ph.p_offset as usize;
                        let pfilesz = ph.p_filesz as usize;
                        if let Some(raw_i) =
                            poff.checked_add(pfilesz).and_then(|end| h[..n].get(poff..end))
                        {
                            let len = raw_i.iter().position(|&b| b == 0).unwrap_or(raw_i.len());
                            interp_slice = Some(&raw_i[..len]);
                        } else {
                            let f2 = unsafe {
                                fhs_sys5(
                                    SYS_openat,
                                    AT_FDCWD as c_long,
                                    real as c_long,
                                    (O_RDONLY | O_CLOEXEC) as c_long,
                                    0,
                                    0,
                                )
                            };
                            if f2 >= 0 {
                                let k = unsafe {
                                    syscall4(
                                        SYS_pread64,
                                        f2,
                                        ibuf.as_mut_ptr() as c_long,
                                        (ibuf.len() - 1) as c_long,
                                        ph.p_offset as c_long,
                                    )
                                };
                                let _ = unsafe { syscall1(SYS_close, f2) };
                                if k > 0 {
                                    let raw_i = &ibuf[..(k as usize)];
                                    let len =
                                        raw_i.iter().position(|&b| b == 0).unwrap_or(raw_i.len());
                                    interp_slice = Some(&ibuf[..len]);
                                }
                            }
                        }
                        break;
                    }
                }

                kind = match interp_slice {
                    None => K_STATIC,
                    Some(interp) => {
                        if contains_subslice(interp, b"ld-linux") {
                            if interp.starts_with(b"/lib/") || interp.starts_with(b"/lib64/") {
                                K_STD
                            } else {
                                K_CUSTOM
                            }
                        } else {
                            K_BIONIC
                        }
                    }
                };
                if have_st {
                    unsafe { fc_put(&st, kind) };
                }
            } else {
                *op = real;
                *oa = av;
                *oe = envp as *mut *mut c_char;
                return 0;
            }
        }

        // Act on classified binary
        let mut ac = 0usize;
        if !av.is_null() {
            unsafe {
                while !(*av.add(ac)).is_null() {
                    ac += 1;
                }
            }
        }

        if kind == K_STD || kind == K_CUSTOM {
            if unsafe {
                fhs_sys5(
                    SYS_faccessat,
                    AT_FDCWD as c_long,
                    real as c_long,
                    X_OK as c_long,
                    0,
                    0,
                )
            } != 0
            {
                return -1;
            }
            let nv = unsafe {
                mem.alloc(core::mem::size_of::<*mut c_char>() * (ac + 8)) as *mut *mut c_char
            };
            if nv.is_null() {
                return -1;
            }
            let ldso = arch_ldso_cstr() as *mut c_char;
            let libpath = unsafe { arch_libpath(mem, real) };
            let mut k = 0usize;
            unsafe {
                *nv.add(k) = ldso;
                k += 1;
                *nv.add(k) = c"--inhibit-cache".as_ptr() as *mut c_char;
                k += 1;
                *nv.add(k) = c"--library-path".as_ptr() as *mut c_char;
                k += 1;
                *nv.add(k) = libpath;
                k += 1;
                *nv.add(k) = c"--argv0".as_ptr() as *mut c_char;
                k += 1;
                *nv.add(k) = if ac > 0 { *av } else { real as *mut c_char };
                k += 1;
                *nv.add(k) = real as *mut c_char;
                k += 1;
                for i in 1..ac {
                    *nv.add(k) = *av.add(i);
                    k += 1;
                }
                *nv.add(k) = ptr::null_mut();
            }
            *op = arch_ldso_cstr();
            *oa = nv;
            let drop_ldlp = !unsafe { envexact(envp, b"FHS_KEEP_LDLP=1") };
            let copied = unsafe { envcopy(mem, envp, shim_g_bytes(), drop_ldlp, false) };
            *oe = unsafe { envexe(mem, copied, real) };
            return if (*oe).is_null() { -1 } else { 0 };
        }

        if kind == K_STATIC
            && !unsafe { envhas(envp, b"FHS_SUP=") }
            && !unsafe { envhas(envp, b"FHS_STATIC=0") }
            && unsafe { rexists(fhs_run_cstr()) }
        {
            let nv = unsafe {
                mem.alloc(core::mem::size_of::<*mut c_char>() * (ac + 3)) as *mut *mut c_char
            };
            if nv.is_null() {
                return -1;
            }
            let runner = fhs_run_cstr() as *mut c_char;
            let mut k = 0usize;
            unsafe {
                *nv.add(k) = runner;
                k += 1;
                *nv.add(k) = real as *mut c_char;
                k += 1;
                for i in 1..ac {
                    *nv.add(k) = *av.add(i);
                    k += 1;
                }
                *nv.add(k) = ptr::null_mut();
            }
            *op = fhs_run_cstr();
            *oa = nv;
            // `fhs-run` собран для Android и с библиотекой для glibc не запустится.
            let shim = if unsafe { envexact(envp, b"LD_PRELOAD=") } { b"" } else { shim_b_bytes() };
            *oe = unsafe { envcopy(mem, envp, shim, false, false) };
            return if (*oe).is_null() { -1 } else { 0 };
        }

        // Bionic or unsupervised static target: never inject libfhs into Android system binaries.
        if unsafe {
            c_starts_with(real, b"/system/")
                || c_starts_with(real, b"/apex/")
                || c_starts_with(real, b"/vendor/")
        } {
            *op = real;
            *oa = av;
            *oe = unsafe { envcopy(mem, envp, b"", true, false) };
            return if (*oe).is_null() { -1 } else { 0 };
        }

        mem.chain = kind == K_BIONIC;
        let shim = if unsafe { envexact(envp, b"LD_PRELOAD=") } {
            b""
        } else {
            shim_b_bytes()
        };
        *op = real;
        *oa = av;
        *oe = unsafe { envcopy(mem, envp, shim, false, true) };
        return if (*oe).is_null() { -1 } else { 0 };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execve(
    path: *const c_char,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    let mut mem = PrepMem::new();
    let mut p: *const c_char = ptr::null();
    let mut a: *mut *mut c_char = ptr::null_mut();
    let mut e: *mut *mut c_char = ptr::null_mut();
    let mut r = unsafe { prepare(&mut mem, path, argv, envp, &mut p, &mut a, &mut e) };
    if r == 0 {
        let next = NEXT_EXECVE.load(Ordering::Relaxed);
        if mem.chain && !next.is_null() {
            let f: unsafe extern "C" fn(
                *const c_char,
                *const *mut c_char,
                *const *mut c_char,
            ) -> c_int = unsafe { core::mem::transmute(next) };
            r = unsafe { f(p, a, e) };
        } else {
            r = unsafe { syscall3(SYS_execve, p as c_long, a as c_long, e as c_long) as c_int };
        }
    }
    unsafe { mem.free_all() };
    r
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execv(path: *const c_char, argv: *const *mut c_char) -> c_int {
    unsafe { execve(path, argv, environ) }
}

unsafe fn search_path(
    pid: *mut pid_t,
    file: *const c_char,
    fa: *const c_void,
    at: *const c_void,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
    is_spawn: bool,
) -> c_int {
    if file.is_null() {
        if is_spawn {
            return ENOENT;
        }
        set_errno(ENOENT);
        return -1;
    }
    let file_slice = unsafe { c_slice(file) };
    if file_slice.contains(&b'/') {
        return if is_spawn {
            unsafe { posix_spawn(pid, file, fa, at, argv, envp) }
        } else {
            unsafe { execve(file, argv, envp) }
        };
    }

    let path_ptr = unsafe { getenv(c"PATH".as_ptr()) };
    let path_bytes: &[u8] = if path_ptr.is_null() {
        b"/usr/bin:/bin"
    } else {
        unsafe { c_slice(path_ptr) }
    };

    let mut error = ENOENT;
    if !file_slice.is_empty() {
        let mut idx = 0usize;
        loop {
            let start = idx;
            while idx < path_bytes.len() && path_bytes[idx] != b':' {
                idx += 1;
            }
            let dir = &path_bytes[start..idx];
            if dir.len() + 1 + file_slice.len() < PATH_MAX {
                let mut candidate = [0u8; PATH_MAX];
                let mut pos = 0usize;
                if !dir.is_empty() {
                    candidate[..dir.len()].copy_from_slice(dir);
                    candidate[dir.len()] = b'/';
                    pos = dir.len() + 1;
                }
                candidate[pos..pos + file_slice.len()].copy_from_slice(file_slice);
                candidate[pos + file_slice.len()] = 0;
                let cand_ptr = candidate.as_ptr() as *const c_char;

                let rc: c_int;
                if is_spawn {
                    let mut mapped = [0 as c_char; PATH_MAX];
                    let target = if unsafe { envexact(envp, b"FHS_OFF=1") } {
                        cand_ptr
                    } else {
                        unsafe { fmap(cand_ptr, mapped.as_mut_ptr()) }
                    };
                    if unsafe {
                        fhs_sys5(
                            SYS_faccessat,
                            AT_FDCWD as c_long,
                            target as c_long,
                            X_OK as c_long,
                            0,
                            0,
                        )
                    } != 0
                    {
                        rc = get_errno();
                    } else {
                        rc = unsafe { posix_spawn(pid, cand_ptr, fa, at, argv, envp) };
                    }
                    if rc == 0 {
                        return 0;
                    }
                } else {
                    let _ = unsafe { execve(cand_ptr, argv, envp) };
                    rc = get_errno();
                }

                if rc == EACCES {
                    error = rc;
                } else if rc != ENOENT && rc != ENOTDIR {
                    error = rc;
                    break;
                }
            }
            if idx >= path_bytes.len() {
                break;
            }
            idx += 1;
        }
    }

    if is_spawn {
        error
    } else {
        set_errno(error);
        -1
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execvpe(
    file: *const c_char,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    unsafe { search_path(ptr::null_mut(), file, ptr::null(), ptr::null(), argv, envp, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execvp(file: *const c_char, argv: *const *mut c_char) -> c_int {
    unsafe { execvpe(file, argv, environ) }
}

unsafe fn exec_args(
    path: *const c_char,
    arg: *const c_char,
    ap: VaList,
    search: bool,
    with_env: bool,
) -> c_int {
    let mut va_count = unsafe { Aarch64VaList::from_valist(&ap) };
    let mut n = 0usize;
    if !arg.is_null() {
        n = 1;
        while unsafe { va_count.next_usize() } != 0 {
            n += 1;
        }
    }

    let av = unsafe { malloc((n + 1) * core::mem::size_of::<*mut c_char>()) as *mut *mut c_char };
    if av.is_null() {
        set_errno(ENOMEM);
        return -1;
    }

    let mut va = unsafe { Aarch64VaList::from_valist(&ap) };
    if !arg.is_null() {
        unsafe { *av = arg as *mut c_char };
        for i in 1..=n {
            unsafe { *av.add(i) = va.next_usize() as *mut c_char };
        }
    } else {
        unsafe { *av = ptr::null_mut() };
    }

    let env = if with_env {
        unsafe { va.next_usize() as *const *mut c_char }
    } else {
        unsafe { environ as *const *mut c_char }
    };

    let rc = if search {
        unsafe { execvpe(path, av, env) }
    } else {
        unsafe { execve(path, av, env) }
    };
    let saved = get_errno();
    unsafe { free(av as *mut c_void) };
    set_errno(saved);
    rc
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execl(path: *const c_char, arg: *const c_char, ap: ...) -> c_int {
    unsafe { exec_args(path, arg, ap, false, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execle(path: *const c_char, arg: *const c_char, ap: ...) -> c_int {
    unsafe { exec_args(path, arg, ap, false, true) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execlp(path: *const c_char, arg: *const c_char, ap: ...) -> c_int {
    unsafe { exec_args(path, arg, ap, true, false) }
}

/// `posix_spawn_file_actions_t` и её записи в glibc для arm64.
#[cfg(feature = "glibc")]
#[repr(C)]
struct SpawnActions {
    allocated: c_int,
    used: c_int,
    list: *const SpawnAction,
}

#[cfg(feature = "glibc")]
#[repr(C)]
struct SpawnAction {
    tag: c_int,
    value: *const c_char,
    rest: [u64; 2],
}

/// Относительный путь программы считается от папки, в которую дочерний процесс перейдёт перед запуском.
#[cfg(feature = "glibc")]
unsafe fn after_chdir(path: *const c_char, fa: *const c_void, out: &mut [c_char; PATH_MAX]) -> *const c_char {
    const CHDIR: c_int = 3;
    if path.is_null() || fa.is_null() || unsafe { *path } as u8 == b'/' {
        return path;
    }
    let actions = unsafe { &*(fa as *const SpawnActions) };
    if actions.used <= 0 || actions.list.is_null() {
        return path;
    }
    let list = unsafe { core::slice::from_raw_parts(actions.list, actions.used as usize) };
    let Some(last) = list.iter().rev().find(|a| a.tag == CHDIR) else { return path };
    let (dir, name) = unsafe { (c_slice(last.value), c_slice(path)) };
    if dir.first() != Some(&b'/') || dir.len() + name.len() + 2 > PATH_MAX {
        return path;
    }
    let to = out.as_mut_ptr() as *mut u8;
    unsafe {
        ptr::copy_nonoverlapping(dir.as_ptr(), to, dir.len());
        *to.add(dir.len()) = b'/';
        ptr::copy_nonoverlapping(name.as_ptr(), to.add(dir.len() + 1), name.len() + 1);
    }
    out.as_ptr()
}

/// У приложения Android настоящий и действующий пользователь всегда совпадают, а за сам вызов
/// с заблокированными сигналами система убивает дочерний процесс.
#[cfg(feature = "glibc")]
unsafe fn without_reset_ids(at: *const c_void, copy: &mut [u64; 42]) -> *const c_void {
    const RESET_IDS: u16 = 1;
    if at.is_null() || unsafe { *(at as *const u16) } & RESET_IDS == 0 {
        return at;
    }
    unsafe {
        ptr::copy_nonoverlapping(at as *const u64, copy.as_mut_ptr(), copy.len());
        *(copy.as_mut_ptr() as *mut u16) &= !RESET_IDS;
    }
    copy.as_ptr() as *const c_void
}

/// Ядро само загрузчик Arch не найдёт, поэтому открытый файл запускается по его пути.
#[cfg(feature = "glibc")]
unsafe fn exec_fd(fd: c_int, argv: *const *mut c_char, envp: *const *mut c_char) -> Option<c_int> {
    let mut link = *b"/proc/self/fd/\0\0\0\0\0\0\0\0\0\0\0\0";
    if fd < 0 {
        return None;
    }
    fmt_u32(fd as u32, &mut link[14..]);
    let mut path = [0 as c_char; PATH_MAX];
    let len = unsafe {
        syscall4(SYS_readlinkat, AT_FDCWD as c_long, link.as_ptr() as c_long, path.as_mut_ptr() as c_long, (PATH_MAX - 1) as c_long)
    };
    // У memfd и удалённых файлов пути нет.
    if len <= 0 || path[0] as u8 != b'/' || !unsafe { rexists(path.as_ptr()) } {
        return None;
    }
    Some(unsafe { execve(path.as_ptr(), argv, envp) })
}

#[cfg(feature = "glibc")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fexecve(fd: c_int, argv: *const *mut c_char, envp: *const *mut c_char) -> c_int {
    if let Some(r) = unsafe { exec_fd(fd, argv, envp) } {
        return r;
    }
    let f: unsafe extern "C" fn(c_int, *const *mut c_char, *const *mut c_char) -> c_int =
        unsafe { core::mem::transmute(dlsym(RTLD_NEXT, c"fexecve".as_ptr())) };
    unsafe { f(fd, argv, envp) }
}

#[cfg(feature = "glibc")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn execveat(
    dir: c_int,
    path: *const c_char,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
    flags: c_int,
) -> c_int {
    if !path.is_null() {
        let first = unsafe { *path } as u8;
        if flags == 0 && (first == b'/' || (dir == AT_FDCWD && first != 0)) {
            return unsafe { execve(path, argv, envp) };
        }
        if first == 0
            && flags == AT_EMPTY_PATH
            && let Some(r) = unsafe { exec_fd(dir, argv, envp) }
        {
            return r;
        }
    }
    let f: unsafe extern "C" fn(c_int, *const c_char, *const *mut c_char, *const *mut c_char, c_int) -> c_int =
        unsafe { core::mem::transmute(dlsym(RTLD_NEXT, c"execveat".as_ptr())) };
    unsafe { f(dir, path, argv, envp, flags) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_spawn(
    pid: *mut pid_t,
    path: *const c_char,
    fa: *const c_void,
    at: *const c_void,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    let mut sp = REAL_SPAWN.load(Ordering::Relaxed);
    if sp.is_null() {
        sp = unsafe { dlsym(RTLD_NEXT, c"posix_spawn".as_ptr()) };
        REAL_SPAWN.store(sp, Ordering::Relaxed);
    }
    #[cfg(feature = "glibc")]
    let (mut moved, mut plain) = ([0 as c_char; PATH_MAX], [0u64; 42]);
    #[cfg(feature = "glibc")]
    let (path, at) = unsafe { (after_chdir(path, fa, &mut moved), without_reset_ids(at, &mut plain)) };
    let mut mem = PrepMem::new();
    let mut p: *const c_char = ptr::null();
    let mut a: *mut *mut c_char = ptr::null_mut();
    let mut e: *mut *mut c_char = ptr::null_mut();
    let prep = unsafe { prepare(&mut mem, path, argv, envp, &mut p, &mut a, &mut e) };
    let r = if prep != 0 {
        get_errno()
    } else {
        let f: unsafe extern "C" fn(
            *mut pid_t,
            *const c_char,
            *const c_void,
            *const c_void,
            *const *mut c_char,
            *const *mut c_char,
        ) -> c_int = unsafe { core::mem::transmute(sp) };
        unsafe { f(pid, p, fa, at, a, e) }
    };
    unsafe { mem.free_all() };
    r
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_spawnp(
    pid: *mut pid_t,
    file: *const c_char,
    fa: *const c_void,
    at: *const c_void,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    unsafe { search_path(pid, file, fa, at, argv, envp, true) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn system(cmd: *const c_char) -> c_int {
    if cmd.is_null() {
        return 1;
    }
    let mut pid: pid_t = 0;
    let av: [*mut c_char; 4] = [
        c"sh".as_ptr() as *mut c_char,
        c"-c".as_ptr() as *mut c_char,
        cmd as *mut c_char,
        ptr::null_mut(),
    ];
    let r = unsafe {
        posix_spawn(
            &mut pid,
            c"/bin/sh".as_ptr(),
            ptr::null(),
            ptr::null(),
            av.as_ptr(),
            environ,
        )
    };
    if r != 0 {
        set_errno(r);
        return -1;
    }
    let mut st: c_int = 0;
    loop {
        let w = unsafe {
            syscall4(
                SYS_wait4,
                pid as c_long,
                (&mut st as *mut c_int) as c_long,
                0,
                0,
            )
        };
        if w >= 0 {
            return st;
        }
        if get_errno() != EINTR {
            return -1;
        }
    }
}

/// Статическая программа запускает `/bin/ls` прямым вызовом, и в Android это другой, настоящий файл.
/// Он загружает эту библиотеку, и здесь его место занимает программа Arch.
#[cfg(not(feature = "glibc"))]
pub unsafe fn prefer_arch(argv: *const *mut c_char, envp: *const *mut c_char) {
    const AT_EXECFN: core::ffi::c_ulong = 31;
    unsafe extern "C" {
        fn getauxval(kind: core::ffi::c_ulong) -> core::ffi::c_ulong;
    }
    let name = unsafe { getauxval(AT_EXECFN) } as *const c_char;
    if !fhs_arch_mode() || name.is_null() || !unsafe { c_slice(name) }.starts_with(b"/bin/") {
        return;
    }
    let mut buf = [0 as c_char; PATH_MAX];
    let real = unsafe { fmap(name, buf.as_mut_ptr()) };
    if !ptr::eq(real, name) && unsafe { syscall4(SYS_faccessat, AT_FDCWD as c_long, real as c_long, X_OK as c_long, 0) } == 0 {
        unsafe { execve(name, argv, envp) };
    }
}

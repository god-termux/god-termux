//! The rest of the path-taking glibc functions (`libfhs-glibc.so`): `rename`, `symlink`, `mkstemp`,
//! `realpath`, `eaccess`, UNIX sockets and others. glibc calls its own internals directly, so each
//! public name needs a hook; without one the guest path reaches the real Android `/usr` or `/etc`.

use crate::fhsmap::{arch_root_bytes, fhs_arch_mode, fmap};
use crate::glibc_io::load_sym;
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_uint, c_void};
use core::ptr;
use core::sync::atomic::AtomicPtr;

type Path = *const c_char;
type Any = *mut c_void;

/// The next definition of a function after this library.
macro_rules! real {
    ($name:ident: $($t:tt)+) => {{
        static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
        let f: unsafe extern "C" fn $($t)+ = unsafe {
            core::mem::transmute(load_sym(&R, concat!(stringify!($name), "\0").as_ptr() as Path))
        };
        f
    }};
}

/// Hooks that only map the arguments marked `@`.
macro_rules! hooks {
    ($($name:ident($($a:tt)*) -> $r:ty;)+) => {$( hooks!{@one $name $r [] [] [] $($a)*} )+};
    (@one $name:ident $r:ty [$($p:tt)*] [$($t:ty,)*] [$($m:ident)*] @$a:ident, $($rest:tt)*) => {
        hooks!{@one $name $r [$($p)* $a: Path,] [$($t,)* Path,] [$($m)* $a] $($rest)*}
    };
    (@one $name:ident $r:ty [$($p:tt)*] [$($t:ty,)*] [$($m:ident)*] $a:ident: $ty:ty, $($rest:tt)*) => {
        hooks!{@one $name $r [$($p)* $a: $ty,] [$($t,)* $ty,] [$($m)*] $($rest)*}
    };
    (@one $name:ident $r:ty [$($a:ident: $ty:ty,)*] [$($t:ty,)*] [$($m:ident)*]) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name($($a: $ty),*) -> $r {
            let real = real!($name: ($($t),*) -> $r);
            $(
                let mut buf = [0 as c_char; PATH_MAX];
                let $m = unsafe { fmap($m, buf.as_mut_ptr()) };
            )*
            unsafe { real($($a),*) }
        }
    };
}

hooks! {
    rename(@old, @new,) -> c_int;
    renameat(od: c_int, @old, nd: c_int, @new,) -> c_int;
    renameat2(od: c_int, @old, nd: c_int, @new, flags: c_uint,) -> c_int;
    link(@old, @new,) -> c_int;
    linkat(od: c_int, @old, nd: c_int, @new, flags: c_int,) -> c_int;
    remove(@path,) -> c_int;
    unlinkat(d: c_int, @path, flags: c_int,) -> c_int;
    mkdirat(d: c_int, @path, mode: mode_t,) -> c_int;
    mkfifo(@path, mode: mode_t,) -> c_int;
    mkfifoat(d: c_int, @path, mode: mode_t,) -> c_int;
    mknod(@path, mode: mode_t, dev: u64,) -> c_int;
    mknodat(d: c_int, @path, mode: mode_t, dev: u64,) -> c_int;
    creat(@path, mode: mode_t,) -> c_int;
    creat64(@path, mode: mode_t,) -> c_int;
    truncate(@path, len: i64,) -> c_int;
    truncate64(@path, len: i64,) -> c_int;
    chmod(@path, mode: mode_t,) -> c_int;
    lchmod(@path, mode: mode_t,) -> c_int;
    fchmodat(d: c_int, @path, mode: mode_t, flags: c_int,) -> c_int;
    chown(@path, uid: c_uint, gid: c_uint,) -> c_int;
    lchown(@path, uid: c_uint, gid: c_uint,) -> c_int;
    fchownat(d: c_int, @path, uid: c_uint, gid: c_uint, flags: c_int,) -> c_int;
    utime(@path, times: Any,) -> c_int;
    utimes(@path, times: Any,) -> c_int;
    lutimes(@path, times: Any,) -> c_int;
    futimesat(d: c_int, @path, times: Any,) -> c_int;
    utimensat(d: c_int, @path, times: Any, flags: c_int,) -> c_int;
    eaccess(@path, mode: c_int,) -> c_int;
    euidaccess(@path, mode: c_int,) -> c_int;
    pathconf(@path, name: c_int,) -> c_long;
    statfs(@path, buf: Any,) -> c_int;
    statfs64(@path, buf: Any,) -> c_int;
    statvfs(@path, buf: Any,) -> c_int;
    statvfs64(@path, buf: Any,) -> c_int;
    getxattr(@path, name: Path, value: Any, size: usize,) -> isize;
    lgetxattr(@path, name: Path, value: Any, size: usize,) -> isize;
    setxattr(@path, name: Path, value: Any, size: usize, flags: c_int,) -> c_int;
    lsetxattr(@path, name: Path, value: Any, size: usize, flags: c_int,) -> c_int;
    listxattr(@path, list: Any, size: usize,) -> isize;
    llistxattr(@path, list: Any, size: usize,) -> isize;
    removexattr(@path, name: Path,) -> c_int;
    lremovexattr(@path, name: Path,) -> c_int;
    inotify_add_watch(fd: c_int, @path, mask: u32,) -> c_int;
    freopen(@path, mode: Path, file: Any,) -> Any;
    freopen64(@path, mode: Path, file: Any,) -> Any;
    scandir(@path, list: Any, filter: Any, compare: Any,) -> c_int;
    scandir64(@path, list: Any, filter: Any, compare: Any,) -> c_int;
    scandirat(d: c_int, @path, list: Any, filter: Any, compare: Any,) -> c_int;
    scandirat64(d: c_int, @path, list: Any, filter: Any, compare: Any,) -> c_int;
    ftw(@path, visit: Any, fds: c_int,) -> c_int;
    ftw64(@path, visit: Any, fds: c_int,) -> c_int;
    nftw(@path, visit: Any, fds: c_int, flags: c_int,) -> c_int;
    nftw64(@path, visit: Any, fds: c_int, flags: c_int,) -> c_int;
    bindtextdomain(domain: Path, @dir,) -> *mut c_char;
    posix_spawn_file_actions_addopen(fa: Any, fd: c_int, @path, flags: c_int, mode: mode_t,) -> c_int;
    posix_spawn_file_actions_addchdir_np(fa: Any, @path,) -> c_int;
    posix_spawn_file_actions_addchdir(fa: Any, @path,) -> c_int;
}

// ------------------------------------------------------------------ guest view of host paths

/// Length of the Arch root when `path` lies inside it, else 0. Repeated slashes count as one:
/// the APK pads the built-in prefix with them, while the kernel returns clean paths.
pub fn guest_offset(path: &[u8]) -> usize {
    if !fhs_arch_mode() {
        return 0;
    }
    let root = arch_root_bytes();
    let run = |s: &[u8], mut at: usize| {
        while at < s.len() && s[at] == b'/' {
            at += 1;
        }
        at
    };
    let (mut r, mut p) = (0, 0);
    while r < root.len() {
        if p == path.len() || path[p] != root[r] {
            return 0;
        }
        (r, p) = if root[r] == b'/' { (run(root, r), run(path, p)) } else { (r + 1, p + 1) };
    }
    if p < path.len() && path[p] == b'/' { p } else { 0 }
}

/// Turns `$PREFIX/arch/usr/x` into `/usr/x` in place.
unsafe fn strip_root(path: *mut c_char) {
    let s = unsafe { c_slice(path) };
    let (cut, len) = (guest_offset(s), s.len());
    if cut > 0 {
        unsafe { ptr::copy(path.add(cut), path, len - cut + 1) };
    }
}

// The kernel follows a link without this library, so its target has to be a host path.
// `readlink` shows it as the guest wrote it.
unsafe fn link_target(target: Path, buf: *mut c_char) -> Path {
    if fhs_arch_mode() { unsafe { fmap(target, buf) } } else { target }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlink(target: Path, path: Path) -> c_int {
    let real = real!(symlink: (Path, Path) -> c_int);
    let (mut a, mut b) = ([0 as c_char; PATH_MAX], [0 as c_char; PATH_MAX]);
    unsafe { real(link_target(target, a.as_mut_ptr()), fmap(path, b.as_mut_ptr())) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlinkat(target: Path, d: c_int, path: Path) -> c_int {
    let real = real!(symlinkat: (Path, c_int, Path) -> c_int);
    let (mut a, mut b) = ([0 as c_char; PATH_MAX], [0 as c_char; PATH_MAX]);
    unsafe { real(link_target(target, a.as_mut_ptr()), d, fmap(path, b.as_mut_ptr())) }
}

/// A guest path in gives a guest path out; anything else is left as glibc returned it.
unsafe fn resolved(from: Path, mapped: Path, out: *mut c_char) -> *mut c_char {
    if !out.is_null() && !ptr::eq(from, mapped) {
        unsafe { strip_root(out) };
    }
    out
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn realpath(path: Path, out: *mut c_char) -> *mut c_char {
    let real = real!(realpath: (Path, *mut c_char) -> *mut c_char);
    let mut b = [0 as c_char; PATH_MAX];
    let p = unsafe { fmap(path, b.as_mut_ptr()) };
    unsafe { resolved(path, p, real(p, out)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __realpath_chk(path: Path, out: *mut c_char, len: usize) -> *mut c_char {
    let real = real!(__realpath_chk: (Path, *mut c_char, usize) -> *mut c_char);
    let mut b = [0 as c_char; PATH_MAX];
    let p = unsafe { fmap(path, b.as_mut_ptr()) };
    unsafe { resolved(path, p, real(p, out, len)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn canonicalize_file_name(path: Path) -> *mut c_char {
    unsafe { realpath(path, ptr::null_mut()) }
}

#[repr(C)]
struct Glob {
    count: usize,
    paths: *mut *mut c_char,
    offset: usize,
}

const GLOB_DOOFFS: c_int = 1 << 3;
const GLOB_APPEND: c_int = 1 << 5;

unsafe fn guest_glob(real: unsafe extern "C" fn(Path, c_int, Any, *mut Glob) -> c_int, pattern: Path, flags: c_int, error: Any, out: *mut Glob) -> c_int {
    let mut b = [0 as c_char; PATH_MAX];
    let p = unsafe { fmap(pattern, b.as_mut_ptr()) };
    let old = if flags & GLOB_APPEND != 0 { unsafe { (*out).count } } else { 0 };
    let r = unsafe { real(p, flags, error, out) };
    if r == 0 && !ptr::eq(p, pattern) {
        let g = unsafe { &*out };
        let skip = if flags & GLOB_DOOFFS != 0 { g.offset } else { 0 };
        for i in old..g.count {
            unsafe { strip_root(*g.paths.add(skip + i)) };
        }
    }
    r
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glob(pattern: Path, flags: c_int, error: Any, out: *mut Glob) -> c_int {
    let real = real!(glob: (Path, c_int, Any, *mut Glob) -> c_int);
    unsafe { guest_glob(real, pattern, flags, error, out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn glob64(pattern: Path, flags: c_int, error: Any, out: *mut Glob) -> c_int {
    let real = real!(glob64: (Path, c_int, Any, *mut Glob) -> c_int);
    unsafe { guest_glob(real, pattern, flags, error, out) }
}

// ------------------------------------------------------------------ temporary files

/// Calls `f` with the mapped template and copies the generated last component back.
unsafe fn with_template<T>(template: *mut c_char, f: impl FnOnce(*mut c_char) -> T) -> T {
    let mut b = [0 as c_char; PATH_MAX];
    if ptr::eq(unsafe { fmap(template, b.as_mut_ptr()) }, template) {
        return f(template);
    }
    let r = f(b.as_mut_ptr());
    let name = |s: &[u8]| s.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    let (from, to) = unsafe { (c_slice(b.as_ptr()), c_slice(template)) };
    let (a, z) = (name(from), name(to));
    if from.len() - a == to.len() - z {
        let n = to.len() - z;
        unsafe { ptr::copy_nonoverlapping(b.as_ptr().add(a), template.add(z), n) };
    } else if from.is_empty() {
        // `mktemp` reports failure by an empty template.
        unsafe { *template = 0 };
    }
    r
}

macro_rules! templates {
    ($($name:ident($($a:ident),*);)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(template: *mut c_char $(, $a: c_int)*) -> c_int {
            let real = real!($name: (*mut c_char $(, templates!(@int $a))*) -> c_int);
            unsafe { with_template(template, |t| real(t $(, $a)*)) }
        }
    )+};
    (@int $a:ident) => { c_int };
}

templates! {
    mkstemp();
    mkstemp64();
    mkostemp(flags);
    mkostemp64(flags);
    mkstemps(suffix);
    mkstemps64(suffix);
    mkostemps(suffix, flags);
    mkostemps64(suffix, flags);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkdtemp(template: *mut c_char) -> *mut c_char {
    let real = real!(mkdtemp: (*mut c_char) -> *mut c_char);
    let ok = unsafe { with_template(template, |t| !real(t).is_null()) };
    if ok { template } else { ptr::null_mut() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mktemp(template: *mut c_char) -> *mut c_char {
    let real = real!(mktemp: (*mut c_char) -> *mut c_char);
    unsafe { with_template(template, |t| real(t)) };
    template
}

unsafe extern "C" {
    fn fdopen(fd: c_int, mode: Path) -> Any;
}

/// glibc opens `/tmp` itself, and Android has none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tmpfile() -> Any {
    let mut name = *b"/tmp/tmpf.XXXXXX\0";
    let fd = unsafe { mkostemp(name.as_mut_ptr() as *mut c_char, O_CLOEXEC) };
    if fd < 0 {
        return ptr::null_mut();
    }
    unsafe {
        crate::glibc_io::unlink(name.as_ptr() as Path);
        let file = fdopen(fd, c"w+".as_ptr());
        if file.is_null() {
            syscall1(SYS_close, fd as c_long);
        }
        file
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tmpfile64() -> Any {
    unsafe { tmpfile() }
}

// ------------------------------------------------------------------ POSIX shared memory

/// Android has no `/dev/shm`: objects live in the guest `/tmp` as `.shm-NAME`.
unsafe fn shm_path(name: Path, out: &mut [u8; 280]) -> bool {
    let name = if name.is_null() { &[][..] } else { unsafe { c_slice(name) } };
    let name = &name[name.iter().take_while(|&&c| c == b'/').count()..];
    let head = b"/tmp/.shm-";
    if name.is_empty() || name.contains(&b'/') {
        set_errno(EINVAL);
        return false;
    }
    if name.len() > 240 {
        set_errno(ENAMETOOLONG);
        return false;
    }
    out[..head.len()].copy_from_slice(head);
    out[head.len()..head.len() + name.len()].copy_from_slice(name);
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shm_open(name: Path, flags: c_int, mode: mode_t) -> c_int {
    if !fhs_arch_mode() {
        let real = real!(shm_open: (Path, c_int, mode_t) -> c_int);
        return unsafe { real(name, flags, mode) };
    }
    let mut path = [0u8; 280];
    if !unsafe { shm_path(name, &mut path) } {
        return -1;
    }
    unsafe { crate::glibc_io::open(path.as_ptr() as Path, flags | O_NOFOLLOW | O_CLOEXEC, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shm_unlink(name: Path) -> c_int {
    if !fhs_arch_mode() {
        let real = real!(shm_unlink: (Path) -> c_int);
        return unsafe { real(name) };
    }
    let mut path = [0u8; 280];
    if !unsafe { shm_path(name, &mut path) } {
        return -1;
    }
    unsafe { crate::glibc_io::unlink(path.as_ptr() as Path) }
}

// ------------------------------------------------------------------ UNIX sockets
const AF_UNIX: u16 = 1;
const SUN_PATH: usize = 108;

#[repr(C)]
struct SockaddrUn {
    family: u16,
    path: [u8; SUN_PATH],
}

type SockCall = unsafe extern "C" fn(c_int, *const c_void, c_uint) -> c_int;

unsafe fn unix_socket(real: SockCall, fd: c_int, addr: *const c_void, len: c_uint) -> c_int {
    let n = (len as usize).saturating_sub(2).min(SUN_PATH);
    let bytes = addr as *const u8;
    if addr.is_null()
        || n == 0
        || unsafe { ptr::read_unaligned(addr as *const u16) } != AF_UNIX
        || unsafe { *bytes.add(2) } != b'/'
    {
        return unsafe { real(fd, addr, len) };
    }
    // The path may fill the whole field without a terminator.
    let mut path = [0u8; SUN_PATH + 1];
    unsafe { ptr::copy_nonoverlapping(bytes.add(2), path.as_mut_ptr(), n) };
    let mut buf = [0 as c_char; PATH_MAX];
    let mapped = unsafe { fmap(path.as_ptr() as Path, buf.as_mut_ptr()) };
    if ptr::eq(mapped, path.as_ptr() as Path) {
        return unsafe { real(fd, addr, len) };
    }
    let mapped = unsafe { c_slice(mapped) };
    let mut to = SockaddrUn { family: AF_UNIX, path: [0; SUN_PATH] };
    let mut dir = -1;
    let used = if mapped.len() < SUN_PATH {
        to.path[..mapped.len()].copy_from_slice(mapped);
        mapped.len()
    } else {
        // The host path does not fit: reach the directory through a descriptor.
        let slash = mapped.iter().rposition(|&c| c == b'/').unwrap_or(0);
        let mut parent = [0u8; PATH_MAX];
        parent[..slash].copy_from_slice(&mapped[..slash]);
        let flags = O_PATH | O_DIRECTORY | O_CLOEXEC;
        dir = unsafe { syscall4(SYS_openat, AT_FDCWD as c_long, parent.as_ptr() as c_long, flags as c_long, 0) } as c_int;
        if dir < 0 {
            return -1;
        }
        let used = short_path(&mut to.path, dir as u32, &mapped[slash..]);
        if used == 0 {
            unsafe { syscall1(SYS_close, dir as c_long) };
            set_errno(ENAMETOOLONG);
            return -1;
        }
        used
    };
    let r = unsafe { real(fd, (&raw const to) as *const c_void, (2 + used + 1) as c_uint) };
    if dir >= 0 {
        let e = get_errno();
        unsafe { syscall1(SYS_close, dir as c_long) };
        set_errno(e);
    }
    r
}

/// `/proc/self/fd/N/name`; 0 when it does not fit.
fn short_path(out: &mut [u8; SUN_PATH], fd: u32, name: &[u8]) -> usize {
    let head = b"/proc/self/fd/";
    let mut digits = [0u8; 10];
    let (mut at, mut left) = (digits.len(), fd);
    loop {
        at -= 1;
        digits[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    let mut used = 0;
    for part in [&head[..], &digits[at..], name] {
        if used + part.len() >= SUN_PATH {
            return 0;
        }
        out[used..used + part.len()].copy_from_slice(part);
        used += part.len();
    }
    used
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect(fd: c_int, addr: *const c_void, len: c_uint) -> c_int {
    let real = real!(connect: (c_int, *const c_void, c_uint) -> c_int);
    unsafe { unix_socket(real, fd, addr, len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn bind(fd: c_int, addr: *const c_void, len: c_uint) -> c_int {
    let real = real!(bind: (c_int, *const c_void, c_uint) -> c_int);
    unsafe { unix_socket(real, fd, addr, len) }
}

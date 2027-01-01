//! The rest of the path-taking glibc functions (`libfhs-glibc.so`): `rename`, `symlink`, `mkstemp`,
//! `realpath`, `eaccess`, UNIX sockets and others. glibc calls its own internals directly, so each
//! public name needs a hook; without one the guest path reaches the real Android `/usr` or `/etc`.

use crate::fhsmap::{arch_root_bytes, arch_scope, fhs_arch_mode, fmap};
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
    remove(@path,) -> c_int;
    unlinkat(d: c_int, @path, flags: c_int,) -> c_int;
    mkdirat(d: c_int, @path, mode: mode_t,) -> c_int;
    mkfifo(@path, mode: mode_t,) -> c_int;
    mkfifoat(d: c_int, @path, mode: mode_t,) -> c_int;
    mknod(@path, mode: mode_t, dev: u64,) -> c_int;
    mknodat(d: c_int, @path, mode: mode_t, dev: u64,) -> c_int;
    creat(@path, mode: mode_t,) -> c_int;
    creat64(@path, mode: mode_t,) -> c_int;
    truncate(@path, len: c_long,) -> c_int;
    truncate64(@path, len: i64,) -> c_int;
    chmod(@path, mode: mode_t,) -> c_int;
    lchmod(@path, mode: mode_t,) -> c_int;
    fchmodat(d: c_int, @path, mode: mode_t, flags: c_int,) -> c_int;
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

// Программы для 32 бит, собранные со временем после 2038 года, зовут эти имена.
#[cfg(target_pointer_width = "32")]
hooks! {
    __stat64_time64(@path, buf: Any,) -> c_int;
    __lstat64_time64(@path, buf: Any,) -> c_int;
    __fstatat64_time64(d: c_int, @path, buf: Any, flags: c_int,) -> c_int;
    __utime64(@path, times: Any,) -> c_int;
    __utimes64(@path, times: Any,) -> c_int;
    __lutimes64(@path, times: Any,) -> c_int;
    __futimesat64(d: c_int, @path, times: Any,) -> c_int;
    __utimensat64(d: c_int, @path, times: Any, flags: c_int,) -> c_int;
    __ftw64_time64(@path, visit: Any, fds: c_int,) -> c_int;
    __nftw64_time64(@path, visit: Any, fds: c_int, flags: c_int,) -> c_int;
}

// ------------------------------------------------------------------ guest view of host paths

/// The part of `path` after the Arch root, if it lies inside. Repeated slashes count as one:
/// the APK pads the built-in prefix with them, while the kernel returns clean paths.
pub fn guest_tail(path: &[u8]) -> Option<&[u8]> {
    if !fhs_arch_mode() {
        return None;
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
            return None;
        }
        (r, p) = if root[r] == b'/' { (run(root, r), run(path, p)) } else { (r + 1, p + 1) };
    }
    if p == path.len() {
        return Some(b"/");
    }
    (path[p] == b'/').then(|| &path[p..])
}

/// Turns `$PREFIX/arch/usr/x` into `/usr/x` in place.
unsafe fn strip_root(path: *mut c_char) {
    if let Some(tail) = guest_tail(unsafe { c_slice(path) }) {
        let len = tail.len();
        unsafe {
            ptr::copy(tail.as_ptr(), path as *mut u8, len);
            *path.add(len) = 0;
        }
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

/// A guest or relative path in gives a guest path out; anything else is left as glibc returned it.
unsafe fn resolved(from: Path, mapped: Path, out: *mut c_char) -> *mut c_char {
    if !out.is_null() && (!ptr::eq(from, mapped) || (unsafe { *from as u8 != b'/' && reachable(out) })) {
        unsafe { strip_root(out) };
    }
    out
}

/// Без корня Arch путь снова приведёт к тому же файлу: `/home`, например, осталась бы папкой Android.
unsafe fn reachable(path: Path) -> bool {
    let mut b = [0u8; PATH_MAX];
    let Some(tail) = guest_tail(unsafe { c_slice(path) }) else { return false };
    if tail.len() >= PATH_MAX {
        return false;
    }
    b[..tail.len()].copy_from_slice(tail);
    unsafe { arch_scope(b.as_ptr()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getcwd(out: *mut c_char, size: usize) -> *mut c_char {
    let real = real!(getcwd: (*mut c_char, usize) -> *mut c_char);
    let mut full = [0 as c_char; PATH_MAX];
    let host = full.as_mut_ptr();
    unsafe {
        if real(host, PATH_MAX).is_null() || !reachable(host) {
            return real(out, size);
        }
        strip_root(host);
        let need = c_strlen(host) + 1;
        if size < need && (size != 0 || !out.is_null()) {
            set_errno(if size == 0 { EINVAL } else { ERANGE });
            return ptr::null_mut();
        }
        let to = if out.is_null() { malloc(size.max(need)) as *mut c_char } else { out };
        if !to.is_null() {
            ptr::copy_nonoverlapping(host, to, need);
        }
        to
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __getcwd_chk(out: *mut c_char, size: usize, _room: usize) -> *mut c_char {
    unsafe { getcwd(out, size) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn get_current_dir_name() -> *mut c_char {
    unsafe { getcwd(ptr::null_mut(), 0) }
}

// Все файлы принадлежат приложению, другого владельца без root не бывает. Скрипты пакетов
// (`FHS_HOOK` ставит pacman) останавливались бы на каждом файле, поэтому им отвечаем «готово».
unsafe fn owned(r: c_int) -> c_int {
    if r == 0 || get_errno() != EPERM || !fhs_arch_mode() || unsafe { getenv(c"FHS_HOOK".as_ptr()) }.is_null() {
        return r;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chown(path: Path, uid: c_uint, gid: c_uint) -> c_int {
    let real = real!(chown: (Path, c_uint, c_uint) -> c_int);
    let mut b = [0 as c_char; PATH_MAX];
    unsafe { owned(real(fmap(path, b.as_mut_ptr()), uid, gid)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lchown(path: Path, uid: c_uint, gid: c_uint) -> c_int {
    let real = real!(lchown: (Path, c_uint, c_uint) -> c_int);
    let mut b = [0 as c_char; PATH_MAX];
    unsafe { owned(real(fmap(path, b.as_mut_ptr()), uid, gid)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fchown(fd: c_int, uid: c_uint, gid: c_uint) -> c_int {
    let real = real!(fchown: (c_int, c_uint, c_uint) -> c_int);
    unsafe { owned(real(fd, uid, gid)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fchownat(d: c_int, path: Path, uid: c_uint, gid: c_uint, flags: c_int) -> c_int {
    let real = real!(fchownat: (c_int, Path, c_uint, c_uint, c_int) -> c_int);
    let mut b = [0 as c_char; PATH_MAX];
    unsafe { owned(real(d, fmap(path, b.as_mut_ptr()), uid, gid, flags)) }
}

fn folder(path: &[u8]) -> &[u8] {
    &path[..path.iter().rposition(|&c| c == b'/').map_or(0, |at| at.max(1))]
}

// Android запрещает жёсткие ссылки и отвечает «нет прав». На «другой диск» программы копируют файл сами.
// Внутри одной папки ссылкой ставят замок (fontconfig), и там нужен ответ «ссылок здесь не бывает».
unsafe fn no_links(r: c_int, old: Path, new: Path) -> c_int {
    if r == 0 || get_errno() != EACCES {
        return r;
    }
    let (from, to) = unsafe { (folder(c_slice(old)), folder(c_slice(new))) };
    let mut dir = [0u8; PATH_MAX];
    let dir = if to.is_empty() {
        c".".as_ptr()
    } else {
        dir[..to.len()].copy_from_slice(to);
        dir.as_ptr() as Path
    };
    const WRITE_AND_ENTER: c_long = 3;
    let open = unsafe { syscall4(SYS_faccessat, AT_FDCWD as c_long, dir as c_long, WRITE_AND_ENTER, 0) } == 0;
    set_errno(if !open { EACCES } else if from == to { EPERM } else { EXDEV });
    r
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn link(old: Path, new: Path) -> c_int {
    let real = real!(link: (Path, Path) -> c_int);
    let (mut a, mut b) = ([0 as c_char; PATH_MAX], [0 as c_char; PATH_MAX]);
    unsafe {
        let (old, new) = (fmap(old, a.as_mut_ptr()), fmap(new, b.as_mut_ptr()));
        no_links(real(old, new), old, new)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linkat(od: c_int, old: Path, nd: c_int, new: Path, flags: c_int) -> c_int {
    let real = real!(linkat: (c_int, Path, c_int, Path, c_int) -> c_int);
    let (mut a, mut b) = ([0 as c_char; PATH_MAX], [0 as c_char; PATH_MAX]);
    unsafe {
        let (old, new) = (fmap(old, a.as_mut_ptr()), fmap(new, b.as_mut_ptr()));
        let r = real(od, old, nd, new, flags);
        if nd == AT_FDCWD || (!new.is_null() && *new as u8 == b'/') { no_links(r, old, new) } else { r }
    }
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

#[cfg(target_pointer_width = "32")]
#[unsafe(no_mangle)]
unsafe extern "C" fn __glob64_time64(pattern: Path, flags: c_int, error: Any, out: *mut Glob) -> c_int {
    let real = real!(__glob64_time64: (Path, c_int, Any, *mut Glob) -> c_int);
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

const SHM: &[u8] = b"/tmp/.shm-";
const SEM: &[u8] = b"/tmp/.sem-";

/// Android has no `/dev/shm`: objects live in the guest `/tmp` as `.shm-NAME`.
unsafe fn shm_path(head: &[u8], name: Path, out: &mut [u8; 280]) -> bool {
    let name = if name.is_null() { &[][..] } else { unsafe { c_slice(name) } };
    let name = &name[name.iter().take_while(|&&c| c == b'/').count()..];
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
    if !unsafe { shm_path(SHM, name, &mut path) } {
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
    if !unsafe { shm_path(SHM, name, &mut path) } {
        return -1;
    }
    unsafe { crate::glibc_io::unlink(path.as_ptr() as Path) }
}

/// `sem_t` в glibc.
const SEM_SIZE: usize = if cfg!(target_pointer_width = "64") { 32 } else { 16 };

/// Именованные семафоры glibc тоже держит в `/dev/shm` и открывает их мимо этой библиотеки.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sem_open(name: Path, flags: c_int, mode: mode_t, value: c_uint) -> *mut c_void {
    if !fhs_arch_mode() {
        let real = real!(sem_open: (Path, c_int, mode_t, c_uint) -> *mut c_void);
        return unsafe { real(name, flags, mode, value) };
    }
    let init = real!(sem_init: (*mut u64, c_int, c_uint) -> c_int);
    let mut path = [0u8; 280];
    if !unsafe { shm_path(SEM, name, &mut path) } {
        return ptr::null_mut();
    }
    let path = path.as_ptr() as Path;
    let flags = flags & (O_CREAT | O_EXCL);
    let mut made = [0u64; SEM_SIZE / 8];
    if flags & O_CREAT != 0 && unsafe { init(made.as_mut_ptr(), 1, value) } != 0 {
        return ptr::null_mut();
    }
    loop {
        // Создаёт только один, остальные открывают готовый.
        if flags & O_CREAT != 0 {
            let fd = unsafe { crate::glibc_io::open(path, O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, mode) };
            if fd >= 0 {
                let wrote = unsafe { syscall3(SYS_write, fd as c_long, made.as_ptr() as c_long, SEM_SIZE as c_long) };
                return unsafe { sem_map(fd, wrote == SEM_SIZE as c_long) };
            }
            if get_errno() != EEXIST || flags & O_EXCL != 0 {
                return ptr::null_mut();
            }
        }
        let fd = unsafe { crate::glibc_io::open(path, O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0) };
        if fd >= 0 {
            // Создатель мог ещё не успеть записать начальное значение.
            for _ in 0..200 {
                if unsafe { syscall3(SYS_lseek, fd as c_long, 0, 2) } >= SEM_SIZE as c_long {
                    return unsafe { sem_map(fd, true) };
                }
                let pause = timespec { tv_sec: 0, tv_nsec: 1_000_000 };
                unsafe { syscall4(SYS_nanosleep, (&raw const pause) as c_long, 0, 0, 0) };
            }
            unsafe { syscall1(SYS_close, fd as c_long) };
            set_errno(EINVAL);
            return ptr::null_mut();
        }
        // Удалили между двумя попытками: создаём заново.
        if get_errno() != ENOENT || flags & O_CREAT == 0 {
            return ptr::null_mut();
        }
    }
}

unsafe fn sem_map(fd: c_int, good: bool) -> *mut c_void {
    const READ_WRITE: c_long = 3;
    const SHARED: c_long = 1;
    let at = if good {
        unsafe { syscall6(SYS_mmap, 0, SEM_SIZE as c_long, READ_WRITE, SHARED, fd as c_long, 0) }
    } else {
        -1
    };
    let error = get_errno();
    unsafe { syscall1(SYS_close, fd as c_long) };
    if at == -1 {
        set_errno(error);
        return ptr::null_mut();
    }
    at as *mut c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sem_close(sem: *mut c_void) -> c_int {
    if !fhs_arch_mode() {
        let real = real!(sem_close: (*mut c_void) -> c_int);
        return unsafe { real(sem) };
    }
    unsafe { syscall3(SYS_munmap, sem as c_long, SEM_SIZE as c_long, 0) as c_int }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sem_unlink(name: Path) -> c_int {
    if !fhs_arch_mode() {
        let real = real!(sem_unlink: (Path) -> c_int);
        return unsafe { real(name) };
    }
    let mut path = [0u8; 280];
    if !unsafe { shm_path(SEM, name, &mut path) } {
        return -1;
    }
    unsafe { crate::glibc_io::unlink(path.as_ptr() as Path) }
}

/// Журнал аудита Android закрывает ответом «нет прав», и программы жалуются. На «такого протокола нет» молчат.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int {
    const AF_NETLINK: c_int = 16;
    const NETLINK_AUDIT: c_int = 9;
    let real = real!(socket: (c_int, c_int, c_int) -> c_int);
    let fd = unsafe { real(family, kind, protocol) };
    if fd < 0 && family == AF_NETLINK && protocol == NETLINK_AUDIT && fhs_arch_mode() {
        set_errno(EPROTONOSUPPORT);
    }
    fd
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

// ------------------------------------------------------------------ fts

/// Запись обхода, `FTSENT` в glibc.
#[repr(C)]
pub struct FtsEntry {
    cycle: *mut FtsEntry,
    parent: *mut FtsEntry,
    link: *mut FtsEntry,
    number: c_long,
    pointer: Any,
    access: *mut c_char,
    path: *mut c_char,
    error: c_int,
    symfd: c_int,
    path_len: u16,
    name_len: u16,
}

/// Начало `FTS`.
#[repr(C)]
pub struct Fts {
    current: *mut FtsEntry,
    child: *mut FtsEntry,
    array: Any,
    device: u64,
    path: *mut c_char,
}

/// Показывает программе пути Arch (`show`) или возвращает glibc её собственные.
unsafe fn fts_paths(fts: *mut Fts, show: bool) {
    if fts.is_null() || unsafe { (*fts).path.is_null() } {
        return;
    }
    let whole = unsafe { (*fts).path };
    let path = unsafe { c_slice(whole) };
    let Some(tail) = guest_tail(path) else { return };
    // У самого корня остаётся "/", которого в строке может не быть.
    let Some(skip) = (tail.as_ptr() as usize).checked_sub(path.as_ptr() as usize).filter(|&skip| skip < path.len()) else { return };
    let (from, to) = if show { (whole, unsafe { whole.add(skip) }) } else { (unsafe { whole.add(skip) }, whole) };
    let fix = |entry: *mut FtsEntry| unsafe {
        if (*entry).path == from {
            (*entry).path = to;
            (*entry).path_len = if show { (*entry).path_len.wrapping_sub(skip as u16) } else { (*entry).path_len.wrapping_add(skip as u16) };
        }
    };
    unsafe {
        if !(*fts).current.is_null() {
            fix((*fts).current);
        }
        let mut entry = (*fts).child;
        while !entry.is_null() {
            fix(entry);
            entry = (*entry).link;
        }
    }
}

macro_rules! fts {
    ($($open:ident $read:ident $children:ident $close:ident;)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $open(paths: *const *mut c_char, options: c_int, compare: Any) -> *mut Fts {
            let real = real!($open: (*const *mut c_char, c_int, Any) -> *mut Fts);
            if !fhs_arch_mode() || paths.is_null() {
                return unsafe { real(paths, options, compare) };
            }
            unsafe {
                let mut n = 0;
                while !(*paths.add(n)).is_null() {
                    n += 1;
                }
                let list = malloc((n + 1) * size_of::<Path>() + n * PATH_MAX) as *mut Path;
                if list.is_null() {
                    return ptr::null_mut();
                }
                let texts = list.add(n + 1) as *mut c_char;
                for i in 0..n {
                    *list.add(i) = fmap(*paths.add(i), texts.add(i * PATH_MAX));
                }
                *list.add(n) = ptr::null();
                let fts = real(list as *const *mut c_char, options, compare);
                free(list as Any);
                fts
            }
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $read(fts: *mut Fts) -> *mut FtsEntry {
            let real = real!($read: (*mut Fts) -> *mut FtsEntry);
            unsafe {
                fts_paths(fts, false);
                let entry = real(fts);
                if !entry.is_null() {
                    fts_paths(fts, true);
                }
                entry
            }
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $children(fts: *mut Fts, options: c_int) -> *mut FtsEntry {
            let real = real!($children: (*mut Fts, c_int) -> *mut FtsEntry);
            unsafe {
                fts_paths(fts, false);
                let entry = real(fts, options);
                fts_paths(fts, true);
                entry
            }
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $close(fts: *mut Fts) -> c_int {
            let real = real!($close: (*mut Fts) -> c_int);
            unsafe {
                fts_paths(fts, false);
                real(fts)
            }
        }
    )+};
}

fts! {
    fts_open fts_read fts_children fts_close;
    fts64_open fts64_read fts64_children fts64_close;
}

#[cfg(target_pointer_width = "32")]
fts! {
    __fts64_open_time64 __fts64_read_time64 __fts64_children_time64 __fts64_close_time64;
}

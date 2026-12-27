//! Пользователь, его запись в `/etc/passwd` и сетевые интерфейсы: то, что Android запрещает приложению,
//! а glibc делает прямыми системными вызовами мимо остальных перехватов.

use crate::fhsmap::fhs_arch_mode;
use crate::glibc_io::load_sym;
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_uint, c_void};
use core::ptr;
use core::sync::atomic::AtomicPtr;

type Str = *const c_char;

macro_rules! real {
    ($name:ident: $($t:tt)+) => {{
        static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
        let f: unsafe extern "C" fn $($t)+ =
            unsafe { core::mem::transmute(load_sym(&R, concat!(stringify!($name), "\0").as_ptr() as Str)) };
        f
    }};
}

unsafe extern "C" {
    fn getuid() -> c_uint;
    fn getgid() -> c_uint;
    fn fclose(file: *mut c_void) -> c_int;
    fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn fgetpwent_r(file: *mut c_void, out: *mut Passwd, buf: *mut c_char, size: usize, found: *mut *mut Passwd) -> c_int;
    fn fgetgrent_r(file: *mut c_void, out: *mut Group, buf: *mut c_char, size: usize, found: *mut *mut Group) -> c_int;
}

// ------------------------------------------------------------------ смена пользователя

// Android убивает программу за сам вызов. Обычный Linux разрешает процессу без прав «сменить»
// пользователя только на себя, так же отвечают и эти функции. Под fakeroot решает он.
macro_rules! own_id {
    ($($name:ident($($id:ident),+) $own:ident;)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name($($id: c_uint),+) -> c_int {
            if !fhs_arch_mode() || !unsafe { getenv(c"FAKEROOTKEY".as_ptr()) }.is_null() {
                let real = real!($name: ($(own_id!(@int $id)),+) -> c_int);
                return unsafe { real($($id),+) };
            }
            let own = unsafe { $own() };
            if [$($id),+].iter().all(|&id| id == own || id == c_uint::MAX) {
                return 0;
            }
            set_errno(EPERM);
            -1
        }
    )+};
    (@int $id:ident) => { c_uint };
}

own_id! {
    setuid(id) getuid;
    seteuid(id) getuid;
    setreuid(r, e) getuid;
    setresuid(r, e, s) getuid;
    setgid(id) getgid;
    setegid(id) getgid;
    setregid(r, e) getgid;
    setresgid(r, e, s) getgid;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn setgroups(count: usize, list: *const c_uint) -> c_int {
    if !fhs_arch_mode() || !unsafe { getenv(c"FAKEROOTKEY".as_ptr()) }.is_null() {
        let real = real!(setgroups: (usize, *const c_uint) -> c_int);
        return unsafe { real(count, list) };
    }
    set_errno(EPERM);
    -1
}

// ------------------------------------------------------------------ /etc/passwd и /etc/group

#[repr(C)]
pub struct Passwd {
    name: *mut c_char,
    password: *mut c_char,
    uid: c_uint,
    gid: c_uint,
    about: *mut c_char,
    home: *mut c_char,
    shell: *mut c_char,
}

#[repr(C)]
pub struct Group {
    name: *mut c_char,
    password: *mut c_char,
    gid: c_uint,
    members: *mut *mut c_char,
}

type Next<T> = unsafe extern "C" fn(*mut c_void, *mut T, *mut c_char, usize, *mut *mut T) -> c_int;

/// Ищет запись в файле из корня Arch: сама glibc открывает файл Android.
unsafe fn from_file<T>(file: Str, next: Next<T>, out: *mut T, buf: *mut c_char, size: usize, fits: impl Fn(&T) -> bool) -> Result<bool, c_int> {
    let file = unsafe { crate::glibc_io::fopen(file, c"re".as_ptr()) };
    if file.is_null() {
        return Ok(false);
    }
    let mut found = ptr::null_mut();
    let answer = loop {
        match unsafe { next(file, out, buf, size, &mut found) } {
            0 if found.is_null() => break Ok(false),
            0 if fits(unsafe { &*out }) => break Ok(true),
            0 => {}
            ERANGE => break Err(ERANGE),
            _ => break Ok(false),
        }
    };
    unsafe { fclose(file) };
    answer
}

/// Складывает строки в буфер вызывающего.
struct Room {
    at: *mut c_char,
    left: usize,
}

impl Room {
    unsafe fn put(&mut self, text: Str) -> Option<*mut c_char> {
        let len = unsafe { c_strlen(text) } + 1;
        if len > self.left {
            return None;
        }
        let to = self.at;
        unsafe {
            ptr::copy_nonoverlapping(text, to, len);
            self.at = to.add(len);
        }
        self.left -= len;
        Some(to)
    }
}

unsafe fn env_or(name: Str, other: Str) -> Str {
    let value = unsafe { getenv(name) };
    if value.is_null() || unsafe { *value } == 0 { other } else { value }
}

unsafe fn own_name() -> Str {
    unsafe { env_or(c"USER".as_ptr(), c"user".as_ptr()) }
}

/// Запись о себе: пользователей приложений Android в `/etc/passwd` из Arch нет.
unsafe fn own_passwd(out: *mut Passwd, buf: *mut c_char, size: usize) -> Option<()> {
    let mut room = Room { at: buf, left: size };
    unsafe {
        *out = Passwd {
            name: room.put(own_name())?,
            password: room.put(c"x".as_ptr())?,
            uid: getuid(),
            gid: getgid(),
            about: room.put(c"".as_ptr())?,
            home: room.put(env_or(c"HOME".as_ptr(), c"/".as_ptr()))?,
            shell: room.put(c"/usr/bin/bash".as_ptr())?,
        };
    }
    Some(())
}

unsafe fn own_group(out: *mut Group, buf: *mut c_char, size: usize) -> Option<()> {
    // Пустой список участников стоит в начале буфера по границе указателя.
    let skip = buf.align_offset(8);
    if size < skip + 8 {
        return None;
    }
    let members = unsafe { buf.add(skip) } as *mut *mut c_char;
    let mut room = Room { at: unsafe { buf.add(skip + 8) }, left: size - skip - 8 };
    unsafe {
        *members = ptr::null_mut();
        *out = Group { name: room.put(own_name())?, password: room.put(c"x".as_ptr())?, gid: getgid(), members };
    }
    Some(())
}

macro_rules! accounts {
    ($($by_r:ident $by:ident($key:ident: $kt:ty) -> $t:ident, $file:literal, $next:ident, |$e:ident| $fits:expr, $mine:expr, $own:ident;)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $by_r($key: $kt, out: *mut $t, buf: *mut c_char, size: usize, found: *mut *mut $t) -> c_int {
            let real = real!($by_r: ($kt, *mut $t, *mut c_char, usize, *mut *mut $t) -> c_int);
            let saved = get_errno();
            let r = unsafe { real($key, out, buf, size, found) };
            if !fhs_arch_mode() || unsafe { !(*found).is_null() } || r == ERANGE {
                return r;
            }
            let r = match unsafe { from_file($file.as_ptr(), $next, out, buf, size, |$e| $fits) } {
                Err(error) => error,
                Ok(true) => {
                    unsafe { *found = out };
                    0
                }
                Ok(false) if !unsafe { $mine } => 0,
                Ok(false) => match unsafe { $own(out, buf, size) } {
                    Some(()) => {
                        unsafe { *found = out };
                        0
                    }
                    None => ERANGE,
                },
            };
            set_errno(if r == 0 { saved } else { r });
            r
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $by($key: $kt) -> *mut $t {
            static mut ENTRY: core::mem::MaybeUninit<$t> = core::mem::MaybeUninit::uninit();
            static mut TEXT: [u64; 512] = [0; 512];
            let mut found = ptr::null_mut();
            let text = (&raw mut TEXT) as *mut c_char;
            unsafe { $by_r($key, (&raw mut ENTRY).cast(), text, 4096, &mut found) };
            found
        }
    )+};
}

accounts! {
    getpwuid_r getpwuid(uid: c_uint) -> Passwd, c"/etc/passwd", fgetpwent_r, |e| e.uid == uid, uid == getuid(), own_passwd;
    getpwnam_r getpwnam(name: Str) -> Passwd, c"/etc/passwd", fgetpwent_r, |e| c_slice(e.name) == c_slice(name), c_slice(name) == c_slice(own_name()), own_passwd;
    getgrgid_r getgrgid(gid: c_uint) -> Group, c"/etc/group", fgetgrent_r, |e| e.gid == gid, gid == getgid(), own_group;
    getgrnam_r getgrnam(name: Str) -> Group, c"/etc/group", fgetgrent_r, |e| c_slice(e.name) == c_slice(name), c_slice(name) == c_slice(own_name()), own_group;
}

// ------------------------------------------------------------------ сетевые интерфейсы

const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const AF_NETLINK: c_int = 16;
const SOCK_DGRAM: c_int = 2;
const SOCK_RAW: c_int = 3;
const SOCK_CLOEXEC: c_int = 0o2000000;
const SIOCGIFNAME: c_long = 0x8910;
const SIOCGIFFLAGS: c_long = 0x8913;
const SIOCGIFINDEX: c_long = 0x8933;
const NAME: usize = 16;

#[repr(C, align(8))]
struct IfReq {
    name: [u8; NAME],
    value: [u8; 24],
}

/// Спрашивает ядро об интерфейсе через обычный сокет.
unsafe fn ask(request: c_long, req: &mut IfReq) -> bool {
    let fd = unsafe { socket(AF_INET.into(), SOCK_DGRAM | SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return false;
    }
    let r = unsafe { syscall3(SYS_ioctl, fd.into(), request, (req as *mut IfReq) as c_long) };
    let error = get_errno();
    unsafe { syscall1(SYS_close, fd.into()) };
    set_errno(error);
    r == 0
}

unsafe fn interface_name(index: c_uint) -> Option<[u8; NAME]> {
    let mut req = IfReq { name: [0; NAME], value: [0; 24] };
    req.value[..4].copy_from_slice(&index.to_ne_bytes());
    unsafe { ask(SIOCGIFNAME, &mut req) }.then_some(req.name)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn if_nametoindex(name: Str) -> c_uint {
    let name = unsafe { c_slice(name) };
    let mut req = IfReq { name: [0; NAME], value: [0; 24] };
    if name.len() >= NAME {
        set_errno(ENODEV);
        return 0;
    }
    req.name[..name.len()].copy_from_slice(name);
    if unsafe { ask(SIOCGIFINDEX, &mut req) } { c_uint::from_ne_bytes([req.value[0], req.value[1], req.value[2], req.value[3]]) } else { 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn if_indextoname(index: c_uint, out: *mut c_char) -> *mut c_char {
    const ENXIO: c_int = 6;
    let Some(name) = (unsafe { interface_name(index) }) else {
        set_errno(ENXIO);
        return ptr::null_mut();
    };
    unsafe { ptr::copy_nonoverlapping(name.as_ptr(), out as *mut u8, NAME) };
    out
}

/// Адрес одного интерфейса из ответа ядра.
#[derive(Clone, Copy)]
struct Address {
    index: u32,
    family: u8,
    prefix: u8,
    ip: [u8; 16],
    /// Широковещательный адрес или другой конец соединения.
    other: Option<[u8; 16]>,
}

/// Зовёт `f` для каждого адреса. Android запрещает `bind` и список интерфейсов, но адреса отдаёт.
unsafe fn addresses(mut f: impl FnMut(Address)) -> bool {
    const RTM_GETADDR: u16 = 22;
    const RTM_NEWADDR: u16 = 20;
    const DONE: u16 = 3;
    const ERROR: u16 = 2;
    const REQUEST_DUMP: u16 = 0x301;
    let fd = unsafe { socket(AF_NETLINK, SOCK_RAW | SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return false;
    }
    let mut ask = [0u8; 24];
    ask[0] = 24;
    ask[4..6].copy_from_slice(&RTM_GETADDR.to_ne_bytes());
    ask[6..8].copy_from_slice(&REQUEST_DUMP.to_ne_bytes());
    let mut ok = unsafe { syscall3(SYS_write, fd.into(), ask.as_ptr() as c_long, 24) } == 24;
    let mut place = [0u64; 2048];
    'read: while ok {
        let len = unsafe { syscall3(SYS_read, fd.into(), place.as_mut_ptr() as c_long, 16384) };
        if len <= 0 {
            ok = len < 0 && get_errno() == EINTR;
            continue;
        }
        let bytes = unsafe { core::slice::from_raw_parts(place.as_ptr() as *const u8, len as usize) };
        let u32_at = |s: &[u8], i: usize| u32::from_ne_bytes([s[i], s[i + 1], s[i + 2], s[i + 3]]) as usize;
        let u16_at = |s: &[u8], i: usize| u16::from_ne_bytes([s[i], s[i + 1]]);
        let mut at = 0;
        while at + 16 <= bytes.len() {
            let size = u32_at(bytes, at);
            if size < 16 || at + size > bytes.len() {
                break;
            }
            let message = &bytes[at..at + size];
            at += (size + 3) & !3;
            match u16_at(message, 4) {
                DONE => break 'read,
                ERROR => ok = false,
                RTM_NEWADDR if size >= 24 => {
                    let (family, prefix) = (message[16], message[17]);
                    let width = if family == AF_INET { 4 } else { 16 };
                    let mut parts = [None::<[u8; 16]>; 5];
                    let mut a = 24;
                    while a + 4 <= size {
                        let (len, kind) = (u16_at(message, a) as usize, u16_at(message, a + 2) as usize);
                        if len < 4 || a + len > size {
                            break;
                        }
                        if kind < parts.len() && len == 4 + width {
                            let mut ip = [0; 16];
                            ip[..width].copy_from_slice(&message[a + 4..a + len]);
                            parts[kind] = Some(ip);
                        }
                        a += (len + 3) & !3;
                    }
                    let [_, address, local, _, broadcast] = parts;
                    // У соединений «точка-точка» свой адрес лежит в `local`, а в `address` — чужой.
                    if let Some(ip) = local.or(address)
                        && matches!(family, AF_INET | AF_INET6)
                    {
                        let peer = address.filter(|a| *a != ip);
                        f(Address { index: u32_at(message, 20) as u32, family, prefix, ip, other: broadcast.or(peer) });
                    }
                }
                _ => {}
            }
        }
    }
    let error = get_errno();
    unsafe { syscall1(SYS_close, fd.into()) };
    set_errno(error);
    ok
}

#[repr(C)]
pub struct IfAddrs {
    next: *mut IfAddrs,
    name: *mut c_char,
    flags: c_uint,
    address: *mut c_void,
    mask: *mut c_void,
    other: *mut c_void,
    data: *mut c_void,
}

/// Одна запись списка вместе со всем, на что она указывает.
#[repr(C)]
struct Entry {
    head: IfAddrs,
    name: [u8; NAME],
    /// `sockaddr_in6`: адрес, маска, второй адрес.
    places: [[u32; 7]; 3],
}

fn sockaddr(a: &Address, ip: &[u8; 16], scope: bool) -> [u32; 7] {
    let word = |i: usize| u32::from_ne_bytes([ip[i], ip[i + 1], ip[i + 2], ip[i + 3]]);
    if a.family == AF_INET {
        return [AF_INET.into(), word(0), 0, 0, 0, 0, 0];
    }
    // Номер интерфейса нужен только адресам, действующим внутри одной сети.
    let link = scope && ip[0] == 0xfe && ip[1] & 0xc0 == 0x80;
    [AF_INET6.into(), 0, word(0), word(4), word(8), word(12), if link { a.index } else { 0 }]
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getifaddrs(out: *mut *mut IfAddrs) -> c_int {
    let real = real!(getifaddrs: (*mut *mut IfAddrs) -> c_int);
    let saved = get_errno();
    let r = unsafe { real(out) };
    if r == 0 || (get_errno() != EACCES && get_errno() != EPERM) {
        return r;
    }
    const MOST: usize = 128;
    let mut list = [None::<Address>; MOST];
    let mut n = 0;
    let ok = unsafe {
        addresses(|a| {
            if n < MOST {
                list[n] = Some(a);
                n += 1;
            }
        })
    };
    if !ok {
        return -1;
    }
    unsafe { *out = ptr::null_mut() };
    set_errno(saved);
    if n == 0 {
        return 0;
    }
    // `freeifaddrs` освобождает список одним блоком, как его выделяет и glibc.
    let entries = unsafe { malloc(n * size_of::<Entry>()) } as *mut Entry;
    if entries.is_null() {
        return -1;
    }
    let mut used = 0;
    for a in list[..n].iter().flatten() {
        let Some(name) = (unsafe { interface_name(a.index) }) else { continue };
        let mut req = IfReq { name, value: [0; 24] };
        let known = unsafe { ask(SIOCGIFFLAGS, &mut req) };
        let flags = if known { u16::from_ne_bytes([req.value[0], req.value[1]]) } else { 0 };
        let mut mask = [0u8; 16];
        for bit in 0..usize::from(a.prefix).min(128) {
            mask[bit / 8] |= 0x80 >> (bit % 8);
        }
        unsafe {
            let e = entries.add(used);
            (*e).name = name;
            (*e).places = [sockaddr(a, &a.ip, true), sockaddr(a, &mask, false), sockaddr(a, &a.other.unwrap_or_default(), false)];
            let places = (&raw mut (*e).places) as *mut [u32; 7];
            let place = |i: usize| places.add(i) as *mut c_void;
            (*e).head = IfAddrs {
                next: ptr::null_mut(),
                name: (&raw mut (*e).name) as *mut c_char,
                flags: flags.into(),
                address: place(0),
                mask: place(1),
                other: if a.other.is_some() { place(2) } else { ptr::null_mut() },
                data: ptr::null_mut(),
            };
            if used > 0 {
                (*entries.add(used - 1)).head.next = e as *mut IfAddrs;
            }
        }
        used += 1;
    }
    if used == 0 {
        unsafe { free(entries as *mut c_void) };
    } else {
        unsafe { *out = entries as *mut IfAddrs };
    }
    set_errno(saved);
    0
}

#[repr(C)]
pub struct NameIndex {
    index: c_uint,
    name: *mut c_char,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn if_nameindex() -> *mut NameIndex {
    let real = real!(if_nameindex: () -> *mut NameIndex);
    let saved = get_errno();
    let r = unsafe { real() };
    if !r.is_null() || (get_errno() != EACCES && get_errno() != EPERM) {
        return r;
    }
    let mut seen = [0u32; 64];
    let mut n = 0;
    let ok = unsafe {
        addresses(|a| {
            if n < seen.len() && !seen[..n].contains(&a.index) {
                seen[n] = a.index;
                n += 1;
            }
        })
    };
    if !ok {
        return ptr::null_mut();
    }
    let list = unsafe { malloc((n + 1) * size_of::<NameIndex>()) } as *mut NameIndex;
    if list.is_null() {
        return list;
    }
    let mut used = 0;
    for &index in &seen[..n] {
        let Some(name) = (unsafe { interface_name(index) }) else { continue };
        // `if_freenameindex` освобождает каждое имя отдельно.
        let copy = unsafe { malloc(NAME) } as *mut u8;
        if copy.is_null() {
            break;
        }
        unsafe {
            ptr::copy_nonoverlapping(name.as_ptr(), copy, NAME);
            *list.add(used) = NameIndex { index, name: copy as *mut c_char };
        }
        used += 1;
    }
    unsafe { *list.add(used) = NameIndex { index: 0, name: ptr::null_mut() } };
    set_errno(saved);
    list
}

//! `/etc/resolv.conf` и `/etc/hosts` из Arch для поиска адресов. glibc открывает их сама, мимо
//! перехватов, а в Android первого файла нет: запросы уходили на 127.0.0.1, где обычно никто не отвечает.

use crate::fhsmap::fhs_arch_mode;
use crate::glibc_io::load_sym;
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_ulong, c_void};
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

type Str = *const c_char;

macro_rules! real {
    ($name:ident: $($t:tt)+) => {{
        static R: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
        let f: unsafe extern "C" fn $($t)+ =
            unsafe { core::mem::transmute(load_sym(&R, concat!(stringify!($name), "\0").as_ptr() as Str)) };
        f
    }};
}

const AF_INET: c_int = 2;
const AF_INET6: c_int = 10;

/// Зовёт `f` для слов каждой строки файла Arch, пока `f` не вернёт `false`.
unsafe fn each_line(file: Str, mut f: impl FnMut(&mut dyn Iterator<Item = &[u8]>) -> bool) {
    let saved = get_errno();
    let fd = unsafe { crate::glibc_io::open(file, O_RDONLY | O_CLOEXEC) };
    if fd >= 0 {
        let (mut buf, mut have, mut end) = ([0u8; 4096], 0, false);
        'file: while !end {
            let n = unsafe { syscall3(SYS_read, fd.into(), buf.as_mut_ptr().add(have) as c_long, (buf.len() - have) as c_long) };
            end = n <= 0;
            have += n.max(0) as usize;
            let mut at = 0;
            loop {
                let rest = &buf[at..have];
                let line = match rest.iter().position(|&b| b == b'\n') {
                    Some(len) => &rest[..len],
                    // Последняя строка без перевода и строка длиннее буфера.
                    None if end || (at == 0 && have == buf.len()) => rest,
                    None => break,
                };
                at = (at + line.len() + 1).min(have);
                let line = line.split(|&b| b == b'#').next().unwrap_or(line);
                if !f(&mut line.split(|b| b.is_ascii_whitespace()).filter(|word| !word.is_empty())) {
                    break 'file;
                }
                if at >= have {
                    break;
                }
            }
            buf.copy_within(at..have, 0);
            have -= at;
        }
        unsafe { syscall1(SYS_close, fd.into()) };
    }
    set_errno(saved);
}

fn ipv4(word: &[u8]) -> Option<u32> {
    let mut parts = word.split(|&b| b == b'.');
    let mut ip = [0u8; 4];
    for byte in &mut ip {
        *byte = core::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    }
    parts.next().is_none().then_some(u32::from_ne_bytes(ip))
}

// ------------------------------------------------------------------ /etc/resolv.conf

/// Начало `struct __res_state`.
#[repr(C)]
pub struct ResState {
    retrans: c_int,
    retry: c_int,
    options: c_ulong,
    count: c_int,
    servers: [SockAddrIn; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockAddrIn {
    family: u16,
    port: u16,
    ip: u32,
    zero: [u8; 8],
}

const LOCAL: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
static SERVERS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
/// Число серверов плюс один, ноль — файл ещё не читали.
static KNOWN: AtomicU32 = AtomicU32::new(0);

/// Ставит серверы из Arch, если glibc осталась со своим запасным 127.0.0.1.
unsafe fn use_servers(state: *mut ResState) {
    if state.is_null() || unsafe { (*state).count != 1 || (*state).servers[0].ip != LOCAL } {
        return;
    }
    if KNOWN.load(Ordering::Acquire) == 0 {
        let mut n = 0;
        unsafe {
            each_line(c"/etc/resolv.conf".as_ptr(), |words| {
                if words.next() == Some(b"nameserver")
                    && let Some(ip) = words.next().and_then(ipv4)
                {
                    SERVERS[n].store(ip, Ordering::Relaxed);
                    n += 1;
                }
                n < SERVERS.len()
            });
        }
        KNOWN.store(n as u32 + 1, Ordering::Release);
    }
    let count = KNOWN.load(Ordering::Acquire) as usize - 1;
    for (i, server) in SERVERS[..count].iter().enumerate() {
        let place = SockAddrIn { family: AF_INET as u16, port: 53u16.to_be(), ip: server.load(Ordering::Relaxed), zero: [0; 8] };
        unsafe { (*state).servers[i] = place };
    }
    if count > 0 {
        unsafe { (*state).count = count as c_int };
    }
}

/// Готовит настройки текущего потока. glibc не перечитывает их, когда они изменены программой.
unsafe fn prepare() {
    if !fhs_arch_mode() {
        return;
    }
    let state = {
        let real = real!(__res_state: () -> *mut ResState);
        unsafe { real() }
    };
    if state.is_null() {
        return;
    }
    const RES_INIT: c_ulong = 1;
    if unsafe { (*state).options } & RES_INIT == 0 {
        {
        let real = real!(__res_init: () -> c_int);
        unsafe { real() }
    };
    }
    unsafe { use_servers(state) };
}

macro_rules! resolver {
    ($($name:ident($($a:ident: $t:ty),*) -> $r:ty;)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name($($a: $t),*) -> $r {
            let real = real!($name: ($($t),*) -> $r);
            unsafe {
                prepare();
                real($($a),*)
            }
        }
    )+};
}

resolver! {
    res_query(name: Str, class: c_int, kind: c_int, out: *mut u8, len: c_int) -> c_int;
    res_search(name: Str, class: c_int, kind: c_int, out: *mut u8, len: c_int) -> c_int;
    __res_query(name: Str, class: c_int, kind: c_int, out: *mut u8, len: c_int) -> c_int;
    __res_search(name: Str, class: c_int, kind: c_int, out: *mut u8, len: c_int) -> c_int;
    gethostbyaddr(address: *const c_void, len: u32, family: c_int) -> *mut HostEnt;
    gethostbyaddr_r(address: *const c_void, len: u32, family: c_int, out: *mut HostEnt, buf: *mut c_char, size: usize, found: *mut *mut HostEnt, error: *mut c_int) -> c_int;
    getnameinfo(address: *const c_void, len: u32, host: *mut c_char, host_len: u32, service: *mut c_char, service_len: u32, flags: c_int) -> c_int;
}

macro_rules! resolver_init {
    ($($name:ident)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(state: *mut ResState) -> c_int {
            let real = real!($name: (*mut ResState) -> c_int);
            let r = unsafe { real(state) };
            if r == 0 && fhs_arch_mode() {
                unsafe { use_servers(state) };
            }
            r
        }
    )+};
}

resolver_init! { res_ninit __res_ninit }

macro_rules! own_init {
    ($($name:ident)+) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name() -> c_int {
            let r = {
        let real = real!(__res_init: () -> c_int);
        unsafe { real() }
    };
            unsafe { prepare() };
            r
        }
    )+};
}

own_init! { res_init __res_init }

// ------------------------------------------------------------------ /etc/hosts

const MOST: usize = 8;

/// Адреса имени из `/etc/hosts` в Arch: строки C и главное имя из файла.
struct Hosts {
    ips: [[u8; 48]; MOST],
    count: usize,
    name: [u8; 256],
}

unsafe fn hosts(name: Str, family: c_int) -> Option<Hosts> {
    if !fhs_arch_mode() || name.is_null() {
        return None;
    }
    let wanted = unsafe { c_slice(name) };
    // Готовый адрес искать не нужно.
    if wanted.is_empty() || wanted.contains(&b':') || ipv4(wanted).is_some() {
        return None;
    }
    let mut found = Hosts { ips: [[0; 48]; MOST], count: 0, name: [0; 256] };
    unsafe {
        each_line(c"/etc/hosts".as_ptr(), |words| {
            let Some(ip) = words.next() else { return true };
            let kind = if ip.contains(&b':') { AF_INET6 } else { AF_INET };
            if ip.len() < 48 && (family == 0 || family == kind) {
                let mut first: Option<&[u8]> = None;
                while let Some(word) = words.next() {
                    let main = *first.get_or_insert(word);
                    if word.eq_ignore_ascii_case(wanted) {
                        if found.count == 0 && main.len() < found.name.len() {
                            found.name[..main.len()].copy_from_slice(main);
                        }
                        found.ips[found.count][..ip.len()].copy_from_slice(ip);
                        found.count += 1;
                        break;
                    }
                }
            }
            found.count < MOST
        });
    }
    (found.count > 0).then_some(found)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AddrInfo {
    flags: c_int,
    family: c_int,
    kind: c_int,
    protocol: c_int,
    len: u32,
    address: *mut c_void,
    name: *mut c_char,
    next: *mut AddrInfo,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getaddrinfo(node: Str, service: Str, hints: *const AddrInfo, out: *mut *mut AddrInfo) -> c_int {
    const AI_CANONNAME: c_int = 2;
    const AI_NUMERICHOST: c_int = 4;
    let real = real!(getaddrinfo: (Str, Str, *const AddrInfo, *mut *mut AddrInfo) -> c_int);
    let mut asked = if hints.is_null() {
        // Так glibc понимает отсутствие `hints`: AI_V4MAPPED | AI_ADDRCONFIG.
        AddrInfo { flags: 0x28, family: 0, kind: 0, protocol: 0, len: 0, address: ptr::null_mut(), name: ptr::null_mut(), next: ptr::null_mut() }
    } else {
        unsafe { *hints }
    };
    if node.is_null() || asked.flags & AI_NUMERICHOST != 0 {
        return unsafe { real(node, service, hints, out) };
    }
    let Some(list) = (unsafe { hosts(node, asked.family) }) else {
        unsafe { prepare() };
        return unsafe { real(node, service, hints, out) };
    };
    let named = asked.flags & AI_CANONNAME != 0;
    asked.flags = asked.flags & !AI_CANONNAME | AI_NUMERICHOST;
    let mut head: *mut AddrInfo = ptr::null_mut();
    let mut last: *mut *mut AddrInfo = &mut head;
    let mut error = 0;
    for ip in &list.ips[..list.count] {
        let mut part = ptr::null_mut();
        let r = unsafe { real(ip.as_ptr() as Str, service, &asked, &mut part) };
        if r != 0 {
            error = r;
            continue;
        }
        unsafe {
            *last = part;
            while !(*last).is_null() {
                last = &raw mut (**last).next;
            }
        }
    }
    if head.is_null() {
        return error;
    }
    if named {
        // `freeaddrinfo` освобождает имя вместе со списком.
        let len = unsafe { c_strlen(list.name.as_ptr() as Str) } + 1;
        let name = unsafe { malloc(len) } as *mut u8;
        if !name.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(list.name.as_ptr(), name, len);
                (*head).name = name as *mut c_char;
            }
        }
    }
    unsafe { *out = head };
    0
}

#[repr(C)]
pub struct HostEnt {
    name: *mut c_char,
    aliases: *mut *mut c_char,
    family: c_int,
    len: c_int,
    list: *mut *mut c_char,
}

unsafe fn by_name(name: Str, family: c_int, ask: impl Fn(Str) -> *mut HostEnt) -> *mut HostEnt {
    static mut NAME: [u8; 256] = [0; 256];
    let Some(found) = (unsafe { hosts(name, family) }) else {
        unsafe { prepare() };
        return ask(name);
    };
    let entry = ask(found.ips[0].as_ptr() as Str);
    if !entry.is_null() {
        unsafe {
            (&raw mut NAME).write(found.name);
            (*entry).name = (&raw mut NAME) as *mut c_char;
        }
    }
    entry
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gethostbyname(name: Str) -> *mut HostEnt {
    let real = real!(gethostbyname: (Str) -> *mut HostEnt);
    unsafe { by_name(name, AF_INET, |name| real(name)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gethostbyname2(name: Str, family: c_int) -> *mut HostEnt {
    let real = real!(gethostbyname2: (Str, c_int) -> *mut HostEnt);
    unsafe { by_name(name, family, |name| real(name, family)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gethostbyname2_r(name: Str, family: c_int, out: *mut HostEnt, buf: *mut c_char, size: usize, found: *mut *mut HostEnt, error: *mut c_int) -> c_int {
    let real = real!(gethostbyname2_r: (Str, c_int, *mut HostEnt, *mut c_char, usize, *mut *mut HostEnt, *mut c_int) -> c_int);
    let Some(list) = (unsafe { hosts(name, family) }) else {
        unsafe { prepare() };
        return unsafe { real(name, family, out, buf, size, found, error) };
    };
    // Имя ложится в конец буфера, остальное место получает glibc.
    let len = unsafe { c_strlen(list.name.as_ptr() as Str) } + 1;
    if size <= len {
        unsafe { *found = ptr::null_mut() };
        return ERANGE;
    }
    let r = unsafe { real(list.ips[0].as_ptr() as Str, family, out, buf, size - len, found, error) };
    if r == 0 && unsafe { !(*found).is_null() } {
        unsafe {
            let place = buf.add(size - len);
            ptr::copy_nonoverlapping(list.name.as_ptr(), place as *mut u8, len);
            (*out).name = place;
        }
    }
    r
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gethostbyname_r(name: Str, out: *mut HostEnt, buf: *mut c_char, size: usize, found: *mut *mut HostEnt, error: *mut c_int) -> c_int {
    unsafe { gethostbyname2_r(name, AF_INET, out, buf, size, found, error) }
}

// ------------------------------------------------------------------ короткие вызовы сокетов

/// Android запрещает 32-битным программам `send`, `recv` и `accept`, а длинные варианты разрешает.
/// Их обработал бы и SIGSYS, но сигнал на каждый пакет слишком дорог.
#[cfg(target_arch = "arm")]
mod short {
    use super::*;

    unsafe extern "C" {
        fn sendto(fd: c_int, buf: *const c_void, len: usize, flags: c_int, to: *const c_void, size: u32) -> isize;
        fn recvfrom(fd: c_int, buf: *mut c_void, len: usize, flags: c_int, from: *mut c_void, size: *mut u32) -> isize;
        fn accept4(fd: c_int, from: *mut c_void, size: *mut u32, flags: c_int) -> c_int;
        fn __recvfrom_chk(fd: c_int, buf: *mut c_void, len: usize, room: usize, flags: c_int, from: *mut c_void, size: *mut u32) -> isize;
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn send(fd: c_int, buf: *const c_void, len: usize, flags: c_int) -> isize {
        unsafe { sendto(fd, buf, len, flags, ptr::null(), 0) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn recv(fd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize {
        unsafe { recvfrom(fd, buf, len, flags, ptr::null_mut(), ptr::null_mut()) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __recv_chk(fd: c_int, buf: *mut c_void, len: usize, room: usize, flags: c_int) -> isize {
        unsafe { __recvfrom_chk(fd, buf, len, room, flags, ptr::null_mut(), ptr::null_mut()) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn accept(fd: c_int, from: *mut c_void, size: *mut u32) -> c_int {
        unsafe { accept4(fd, from, size, 0) }
    }
}

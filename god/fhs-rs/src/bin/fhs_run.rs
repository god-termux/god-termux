//! `fhs-run` — seccomp user-notification supervisor for static binaries and direct syscalls.
//! Also provides `--prepare-arch-loader` to patch Arch Linux ARM `ld.so` and `libc.so.6`.
#![no_std]
#![no_main]

#[path = "../sys.rs"]
mod sys;
#[path = "../fast.rs"]
mod fast;
#[path = "../fhsmap.rs"]
mod fhsmap;
#[path = "../arch_loader.rs"]
mod arch_loader;

use arch_loader::prepare_arch_loader;
use core::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use fast::{FHS_FAST_ABI_CSTR, FHS_FAST_IP};
use fhsmap::{fhs_acct_open, fhs_arch_init, fmap};
use sys::*;

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    unsafe {
        raw_syscall6(SYS_exit_group, 127, 0, 0, 0, 0, 0);
    }
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() {}

const PR_SET_NO_NEW_PRIVS: c_long = 38;

const SECCOMP_SET_MODE_FILTER: c_long = 1;
const SECCOMP_GET_NOTIF_SIZES: c_long = 3;
const SECCOMP_FILTER_FLAG_NEW_LISTENER: c_long = 8;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_RET_USER_NOTIF: u32 = 0x7fc0_0000;

const SECCOMP_IOCTL_NOTIF_RECV: c_ulong = 0xc050_2100;
const SECCOMP_IOCTL_NOTIF_SEND: c_ulong = 0xc018_2101;
const SECCOMP_IOCTL_NOTIF_ID_VALID: c_ulong = 0x4008_2102;
const SECCOMP_IOCTL_NOTIF_ADDFD: c_ulong = 0x4018_2103;
const SECCOMP_IOCTL_NOTIF_SET_FLAGS: c_ulong = 0x4008_2104;
const SECCOMP_USER_NOTIF_FD_SYNC_WAKE_UP: c_ulong = 1;
const SECCOMP_USER_NOTIF_FLAG_CONTINUE: u32 = 1;
const SECCOMP_ADDFD_FLAG_SEND: u32 = 2;

const AF_UNIX: c_int = 1;
const SOCK_STREAM: c_int = 1;
const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;

const POLLIN: i16 = 0x0001;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;

// Classic BPF opcodes
const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

const NRS: [u32; 18] = [
    SYS_execve as u32,
    SYS_openat as u32,
    SYS_newfstatat as u32,
    SYS_faccessat as u32,
    SYS_faccessat2 as u32,
    SYS_readlinkat as u32,
    SYS_statx as u32,
    SYS_mkdirat as u32,
    SYS_unlinkat as u32,
    SYS_symlinkat as u32,
    SYS_linkat as u32,
    SYS_renameat as u32,
    SYS_renameat2 as u32,
    SYS_fchmodat as u32,
    SYS_fchownat as u32,
    SYS_utimensat as u32,
    SYS_bind as u32,
    SYS_connect as u32,
];

#[repr(C)]
#[derive(Copy, Clone)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SeccompData {
    nr: c_int,
    arch: u32,
    instruction_pointer: u64,
    args: [u64; 6],
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SeccompNotif {
    id: u64,
    pid: u32,
    flags: u32,
    data: SeccompData,
}

#[repr(C)]
struct SeccompNotifResp {
    id: u64,
    val: i64,
    error: i32,
    flags: u32,
}

#[repr(C)]
struct SeccompNotifAddfd {
    id: u64,
    flags: u32,
    srcfd: u32,
    newfd: u32,
    newfd_flags: u32,
}

#[repr(C)]
struct SeccompNotifSizes {
    seccomp_notif: u16,
    seccomp_notif_resp: u16,
    seccomp_data: u16,
}

#[repr(C)]
struct Iovec {
    iov_base: *mut c_void,
    iov_len: usize,
}

#[repr(C)]
struct Msghdr {
    msg_name: *mut c_void,
    msg_namelen: u32,
    msg_iov: *mut Iovec,
    msg_iovlen: usize,
    msg_control: *mut c_void,
    msg_controllen: usize,
    msg_flags: c_int,
}

#[repr(C)]
struct CmsghdrFd {
    cmsg_len: usize,
    cmsg_level: c_int,
    cmsg_type: c_int,
    fd: c_int,
}

/// `CMSG_LEN(sizeof(int))` и `CMSG_SPACE(sizeof(int))`.
const CMSG_LEN: usize = size_of::<usize>() + 12;
const CMSG_SPACE: usize = CMSG_LEN.next_multiple_of(size_of::<usize>());

#[repr(C)]
struct SockaddrUn {
    sun_family: u16,
    sun_path: [u8; 108],
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const _: () = assert!(core::mem::size_of::<SeccompNotif>() == 80);
const _: () = assert!(core::mem::size_of::<SeccompNotifResp>() == 24);
const _: () = assert!(core::mem::size_of::<SeccompNotifAddfd>() == 24);
const _: () = assert!(core::mem::size_of::<Msghdr>() == if cfg!(target_pointer_width = "64") { 56 } else { 28 });
const _: () = assert!(core::mem::size_of::<CmsghdrFd>() == CMSG_SPACE);
const _: () = assert!(core::mem::size_of::<SockaddrUn>() == 110);

#[inline(always)]
const fn bpf_stmt(code: u16, k: u32) -> SockFilter {
    SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

#[inline(always)]
const fn bpf_jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

unsafe fn send_fd(sock: c_int, fd: c_int) -> isize {
    let mut c: u8 = 1;
    let mut io = Iovec {
        iov_base: (&mut c as *mut u8) as *mut c_void,
        iov_len: 1,
    };
    let mut cb = CmsghdrFd {
        cmsg_len: CMSG_LEN,
        cmsg_level: SOL_SOCKET,
        cmsg_type: SCM_RIGHTS,
        fd,
    };
    let msg = Msghdr {
        msg_name: ptr::null_mut(),
        msg_namelen: 0,
        msg_iov: &mut io,
        msg_iovlen: 1,
        msg_control: (&mut cb as *mut CmsghdrFd) as *mut c_void,
        msg_controllen: CMSG_SPACE,
        msg_flags: 0,
    };
    unsafe { syscall3(SYS_sendmsg, sock as c_long, (&msg as *const Msghdr) as c_long, 0) as isize }
}

unsafe fn recv_fd(sock: c_int) -> c_int {
    let mut c: u8 = 0;
    let mut io = Iovec {
        iov_base: (&mut c as *mut u8) as *mut c_void,
        iov_len: 1,
    };
    let mut cb = CmsghdrFd {
        cmsg_len: 0,
        cmsg_level: 0,
        cmsg_type: 0,
        fd: -1,
    };
    let mut msg = Msghdr {
        msg_name: ptr::null_mut(),
        msg_namelen: 0,
        msg_iov: &mut io,
        msg_iovlen: 1,
        msg_control: (&mut cb as *mut CmsghdrFd) as *mut c_void,
        msg_controllen: CMSG_SPACE,
        msg_flags: 0,
    };
    let r = unsafe {
        syscall3(
            SYS_recvmsg,
            sock as c_long,
            (&mut msg as *mut Msghdr) as c_long,
            0,
        )
    };
    if r <= 0 || msg.msg_controllen < CMSG_LEN {
        return -1;
    }
    cb.fd
}

#[inline(always)]
fn untag(addr: u64) -> u64 {
    addr & 0x00ff_ffff_ffff_ffff
}

static VM_OK: AtomicBool = AtomicBool::new(!cfg!(feature = "no_vm_readv"));

fn fmt_u64(mut v: u64, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 24];
    let mut k = 0usize;
    loop {
        tmp[k] = b'0' + (v % 10) as u8;
        k += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let len = k;
    for i in 0..len {
        out[i] = tmp[k - 1 - i];
    }
    len
}

fn proc_mem_path(pid: u32, buf: &mut [u8; 64]) {
    let head = b"/proc/";
    buf[..head.len()].copy_from_slice(head);
    let mut pos = head.len();
    pos += fmt_u32(pid, &mut buf[pos..]);
    let tail = b"/mem\0";
    buf[pos..pos + tail.len()].copy_from_slice(tail);
}

unsafe fn rdmem(pid: u32, mut addr: u64, buf: *mut u8, n: usize) -> isize {
    addr = untag(addr);
    if VM_OK.load(Ordering::Relaxed) {
        let local = Iovec {
            iov_base: buf as *mut c_void,
            iov_len: n,
        };
        let remote = Iovec {
            iov_base: (addr as usize) as *mut c_void,
            iov_len: n,
        };
        let k = unsafe {
            syscall6(
                SYS_process_vm_readv,
                pid as c_long,
                (&local as *const Iovec) as c_long,
                1,
                (&remote as *const Iovec) as c_long,
                1,
                0,
            )
        };
        if k >= 0 {
            return k as isize;
        }
        let err = get_errno();
        if err == EFAULT {
            return -1;
        }
        if err == ENOSYS {
            VM_OK.store(false, Ordering::Relaxed);
        }
    }
    let mut pp = [0u8; 64];
    proc_mem_path(pid, &mut pp);
    let mem = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            pp.as_ptr() as c_long,
            (O_RDONLY | O_CLOEXEC) as c_long,
            0,
        )
    };
    if mem < 0 {
        return -1;
    }
    let k = unsafe { pread(mem, buf, n, addr) };
    let e = get_errno();
    let _ = unsafe { syscall1(SYS_close, mem) };
    set_errno(e);
    k as isize
}

unsafe fn rdstr(pid: u32, mut addr: u64, buf: &mut [u8]) -> i32 {
    addr = untag(addr);
    let max = buf.len();
    let mut got = 0usize;
    while got < max - 1 {
        let page_rem = 4096 - (((addr + got as u64) & 4095) as usize);
        let chunk = page_rem.min(max - 1 - got);
        let k = unsafe { rdmem(pid, addr + got as u64, buf.as_mut_ptr().add(got), chunk) };
        if k <= 0 {
            return -1;
        }
        let slice = &buf[got..got + (k as usize)];
        if slice.contains(&0) {
            return 0;
        }
        got += k as usize;
    }
    -1
}

unsafe fn wrmem(pid: u32, mut addr: u64, buf: *const u8, n: usize) -> i32 {
    addr = untag(addr);
    if VM_OK.load(Ordering::Relaxed) {
        let local = Iovec {
            iov_base: buf as *mut c_void,
            iov_len: n,
        };
        let remote = Iovec {
            iov_base: (addr as usize) as *mut c_void,
            iov_len: n,
        };
        let k = unsafe {
            syscall6(
                SYS_process_vm_writev,
                pid as c_long,
                (&local as *const Iovec) as c_long,
                1,
                (&remote as *const Iovec) as c_long,
                1,
                0,
            )
        };
        if k == (n as c_long) {
            return 0;
        }
    }
    let mut pp = [0u8; 64];
    proc_mem_path(pid, &mut pp);
    let mem = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            pp.as_ptr() as c_long,
            (O_RDWR | O_CLOEXEC) as c_long,
            0,
        )
    };
    if mem < 0 {
        return -1;
    }
    let k = unsafe { pwrite(mem, buf, n, addr) };
    let _ = unsafe { syscall1(SYS_close, mem) };
    if k == (n as c_long) { 0 } else { -1 }
}

unsafe fn reply(fd: c_int, rq: &SeccompNotif, val: i64, err: c_int, cont: bool) {
    let resp = SeccompNotifResp {
        id: rq.id,
        val,
        error: if err != 0 { -err } else { 0 },
        flags: if cont {
            SECCOMP_USER_NOTIF_FLAG_CONTINUE
        } else {
            0
        },
    };
    let _ = unsafe {
        syscall3(
            SYS_ioctl,
            fd as c_long,
            SECCOMP_IOCTL_NOTIF_SEND as c_long,
            (&resp as *const SeccompNotifResp) as c_long,
        )
    };
}

#[inline]
unsafe fn notif_valid(fd: c_int, id: &u64) -> bool {
    unsafe {
        syscall3(
            SYS_ioctl,
            fd as c_long,
            SECCOMP_IOCTL_NOTIF_ID_VALID as c_long,
            (id as *const u64) as c_long,
        ) >= 0
    }
}

unsafe fn mapat(
    pid: u32,
    addr: u64,
    orig: &mut [u8; PATH_MAX],
    mp: &mut [c_char; PATH_MAX],
) -> *const c_char {
    if unsafe { rdstr(pid, addr, orig) } != 0 || orig[0] != b'/' {
        return ptr::null();
    }
    let orig_ptr = orig.as_ptr() as *const c_char;
    let m = unsafe { fmap(orig_ptr, mp.as_mut_ptr()) };
    if ptr::eq(m, orig_ptr) {
        ptr::null()
    } else {
        m
    }
}

unsafe fn absat(pid: u32, dirfd: c_int, rel: *const c_char, out: &mut [u8; PATH_MAX]) -> *const c_char {
    let mut lp = [0u8; 64];
    let head = b"/proc/";
    lp[..head.len()].copy_from_slice(head);
    let mut pos = head.len();
    pos += fmt_u32(pid, &mut lp[pos..]);
    if dirfd == AT_FDCWD {
        let t = b"/cwd\0";
        lp[pos..pos + t.len()].copy_from_slice(t);
    } else {
        let t = b"/fd/";
        lp[pos..pos + t.len()].copy_from_slice(t);
        pos += t.len();
        if dirfd < 0 {
            return ptr::null();
        }
        pos += fmt_u32(dirfd as u32, &mut lp[pos..]);
        lp[pos] = 0;
    }

    let mut base = [0u8; PATH_MAX];
    let n = unsafe {
        syscall4(
            SYS_readlinkat,
            AT_FDCWD as c_long,
            lp.as_ptr() as c_long,
            base.as_mut_ptr() as c_long,
            (PATH_MAX - 1) as c_long,
        )
    };
    if n <= 0 {
        return ptr::null();
    }
    let blen = n as usize;
    let rslice = unsafe { c_slice(rel) };
    if blen + 1 + rslice.len() >= PATH_MAX {
        out[..PATH_MAX - 1].copy_from_slice(&base[..PATH_MAX - 1]);
        out[PATH_MAX - 1] = 0;
        return out.as_ptr() as *const c_char;
    }
    out[..blen].copy_from_slice(&base[..blen]);
    out[blen] = b'/';
    out[blen + 1..blen + 1 + rslice.len()].copy_from_slice(rslice);
    out[blen + 1 + rslice.len()] = 0;
    out.as_ptr() as *const c_char
}

unsafe fn handle_write(fd: c_int, rq: &SeccompNotif) -> bool {
    let pid = rq.pid;
    let nr = rq.data.nr as c_long;
    let a = &rq.data.args;
    let mut o1 = [0u8; PATH_MAX];
    let mut m1 = [0 as c_char; PATH_MAX];
    let mut o2 = [0u8; PATH_MAX];
    let mut m2 = [0 as c_char; PATH_MAX];
    let res: c_long;

    if nr == SYS_mkdirat
        || nr == SYS_unlinkat
        || nr == SYS_fchmodat
        || nr == SYS_fchownat
        || nr == SYS_utimensat
        || nr == SYS_utimensat_time64
    {
        let m = unsafe { mapat(pid, a[1], &mut o1, &mut m1) };
        if m.is_null() {
            return false;
        }
        if nr == SYS_mkdirat {
            res = unsafe { syscall3(SYS_mkdirat, AT_FDCWD as c_long, m as c_long, (a[2] as mode_t) as c_long) };
        } else if nr == SYS_unlinkat {
            res = unsafe { syscall3(SYS_unlinkat, AT_FDCWD as c_long, m as c_long, (a[2] as c_int) as c_long) };
        } else if nr == SYS_fchmodat {
            res = unsafe { syscall3(SYS_fchmodat, AT_FDCWD as c_long, m as c_long, (a[2] as mode_t) as c_long) };
        } else if nr == SYS_fchownat {
            res = unsafe {
                syscall5(
                    SYS_fchownat,
                    AT_FDCWD as c_long,
                    m as c_long,
                    (a[2] as uid_t) as c_long,
                    (a[3] as gid_t) as c_long,
                    (a[4] as c_int) as c_long,
                )
            };
        } else {
            let mut ts = [0u8; 32];
            let has = a[2] != 0;
            let size = if nr == SYS_utimensat { size_of::<[timespec; 2]>() } else { ts.len() };
            if has && unsafe { rdmem(pid, a[2], ts.as_mut_ptr(), size) } != size as isize {
                unsafe { reply(fd, rq, 0, EFAULT, false) };
                return true;
            }
            let ts_ptr = if has { ts.as_ptr() as c_long } else { 0 };
            res = unsafe {
                syscall4(
                    nr,
                    AT_FDCWD as c_long,
                    m as c_long,
                    ts_ptr,
                    (a[3] as c_int) as c_long,
                )
            };
        }
    } else if nr == SYS_symlinkat {
        let m = unsafe { mapat(pid, a[2], &mut o1, &mut m1) };
        if m.is_null() {
            return false;
        }
        let mut tgt = [0u8; PATH_MAX];
        if unsafe { rdstr(pid, a[0], &mut tgt) } != 0 {
            unsafe { reply(fd, rq, 0, EFAULT, false) };
            return true;
        }
        res = unsafe {
            syscall3(
                SYS_symlinkat,
                tgt.as_ptr() as c_long,
                AT_FDCWD as c_long,
                m as c_long,
            )
        };
    } else if nr == SYS_linkat || nr == SYS_renameat || nr == SYS_renameat2 {
        let mut p1 = unsafe { mapat(pid, a[1], &mut o1, &mut m1) };
        let mut p2 = unsafe { mapat(pid, a[3], &mut o2, &mut m2) };
        if p1.is_null() && p2.is_null() {
            return false;
        }
        let mut abs1 = [0u8; PATH_MAX];
        let mut abs2 = [0u8; PATH_MAX];
        if p1.is_null() {
            if unsafe { rdstr(pid, a[1], &mut o1) } != 0 {
                unsafe { reply(fd, rq, 0, EFAULT, false) };
                return true;
            }
            p1 = o1.as_ptr() as *const c_char;
            if o1[0] != b'/' {
                p1 = unsafe { absat(pid, a[0] as c_int, p1, &mut abs1) };
                if p1.is_null() {
                    return false;
                }
            }
        }
        if p2.is_null() {
            if unsafe { rdstr(pid, a[3], &mut o2) } != 0 {
                unsafe { reply(fd, rq, 0, EFAULT, false) };
                return true;
            }
            p2 = o2.as_ptr() as *const c_char;
            if o2[0] != b'/' {
                p2 = unsafe { absat(pid, a[2] as c_int, p2, &mut abs2) };
                if p2.is_null() {
                    return false;
                }
            }
        }
        if nr == SYS_linkat {
            res = unsafe {
                syscall5(
                    SYS_linkat,
                    AT_FDCWD as c_long,
                    p1 as c_long,
                    AT_FDCWD as c_long,
                    p2 as c_long,
                    (a[4] as c_int) as c_long,
                )
            };
        } else if nr == SYS_renameat2 {
            res = unsafe {
                syscall5(
                    SYS_renameat2,
                    AT_FDCWD as c_long,
                    p1 as c_long,
                    AT_FDCWD as c_long,
                    p2 as c_long,
                    (a[4] as c_uint) as c_long,
                )
            };
        } else {
            res = unsafe {
                syscall5(
                    SYS_renameat2,
                    AT_FDCWD as c_long,
                    p1 as c_long,
                    AT_FDCWD as c_long,
                    p2 as c_long,
                    0,
                )
            };
        }
    } else {
        return false;
    }

    if !unsafe { notif_valid(fd, &rq.id) } {
        return true;
    }
    let err = if res < 0 { get_errno() } else { 0 };
    unsafe { reply(fd, rq, if res < 0 { 0 } else { res as i64 }, err, false) };
    true
}

unsafe fn handle_sock(fd: c_int, rq: &SeccompNotif) -> bool {
    let a = &rq.data.args;
    let len = a[2] as usize;
    if !(3..=core::mem::size_of::<SockaddrUn>()).contains(&len) {
        return false;
    }
    let mut sa = SockaddrUn {
        sun_family: 0,
        sun_path: [0u8; 108],
    };
    if unsafe { rdmem(rq.pid, a[1], (&mut sa as *mut SockaddrUn) as *mut u8, len) } != (len as isize)
        || (sa.sun_family as c_int) != AF_UNIX
        || sa.sun_path[0] != b'/'
    {
        return false;
    }
    let path_bytes_max = len - 2; // offsetof(sockaddr_un, sun_path) == 2
    let mut orig = [0u8; PATH_MAX];
    let actual_len = sa.sun_path[..path_bytes_max]
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(path_bytes_max);
    orig[..actual_len].copy_from_slice(&sa.sun_path[..actual_len]);
    orig[actual_len] = 0;

    let orig_ptr = orig.as_ptr() as *const c_char;
    let mut mp = [0 as c_char; PATH_MAX];
    let m = unsafe { fmap(orig_ptr, mp.as_mut_ptr()) };
    if ptr::eq(m, orig_ptr) {
        return false;
    }
    let m_slice = unsafe { c_slice(m) };
    if m_slice.is_empty() || m_slice.len() >= sa.sun_path.len() {
        return false;
    }

    let mut na = SockaddrUn {
        sun_family: AF_UNIX as u16,
        sun_path: [0u8; 108],
    };
    na.sun_path[..m_slice.len()].copy_from_slice(m_slice);
    na.sun_path[m_slice.len()] = 0;
    let nl = (2 + m_slice.len() + 1) as socklen_t;

    let pfd = unsafe { syscall2(SYS_pidfd_open, rq.pid as c_long, 0) };
    if pfd < 0 {
        return false;
    }
    let tfd = unsafe { syscall3(SYS_pidfd_getfd, pfd, (a[0] as c_int) as c_long, 0) };
    let _ = unsafe { syscall1(SYS_close, pfd) };
    if tfd < 0 {
        return false;
    }
    if !unsafe { notif_valid(fd, &rq.id) } {
        let _ = unsafe { syscall1(SYS_close, tfd) };
        return true;
    }
    let sys_nr = if (rq.data.nr as c_long) == SYS_bind {
        SYS_bind
    } else {
        SYS_connect
    };
    let res = unsafe {
        syscall3(
            sys_nr,
            tfd,
            (&na as *const SockaddrUn) as c_long,
            nl as c_long,
        )
    };
    let e = if res < 0 { get_errno() } else { 0 };
    let _ = unsafe { syscall1(SYS_close, tfd) };
    unsafe { reply(fd, rq, if e != 0 { 0 } else { res as i64 }, e, false) };
    true
}

/// Файл, который ядро Android само не запустит: ему нужен загрузчик glibc или интерпретатор из Arch.
unsafe fn needs_launcher(host: *const c_char) -> bool {
    let fd = unsafe { syscall4(SYS_openat, AT_FDCWD as c_long, host as c_long, (O_RDONLY | O_CLOEXEC | O_NONBLOCK) as c_long, 0) };
    if fd < 0 {
        return false;
    }
    let mut head = [0u8; 4096];
    let n = unsafe { syscall3(SYS_read, fd, head.as_mut_ptr() as c_long, 4095) }.max(0) as usize;
    let _ = unsafe { syscall1(SYS_close, fd) };
    let interpreter = if head.starts_with(b"#!") {
        let start = 2 + head[2..].iter().take_while(|&&b| b == b' ' || b == b'\t').count();
        let len = head[start..].iter().take_while(|&&b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0)).count();
        head[start + len] = 0;
        start
    } else if head.starts_with(&[0x7f, b'E', b'L', b'F', ELF_CLASS]) && n >= size_of::<ElfEhdr>() {
        // SAFETY: чтение не выходит за `head`, а у полей нет запрещённых значений.
        let header: ElfEhdr = unsafe { ptr::read_unaligned(head.as_ptr().cast()) };
        let size = size_of::<ElfPhdr>();
        let segments = (0..usize::from(header.e_phnum).min(64)).filter_map(|i| header.e_phoff.checked_add(i * size)).filter(|&at| at <= 4095 - size);
        match segments.map(|at| unsafe { ptr::read_unaligned(head.as_ptr().add(at).cast::<ElfPhdr>()) }).find(|p| p.p_type == arch_loader::PT_INTERP) {
            Some(p) if p.p_offset < 4000 => p.p_offset,
            _ => return false,
        }
    } else {
        return false;
    };
    let name = head[interpreter..].as_ptr() as *const c_char;
    let mut buf = [0 as c_char; PATH_MAX];
    head[interpreter] == b'/' && !ptr::eq(unsafe { fmap(name, buf.as_mut_ptr()) }, name)
}

unsafe fn give_fd(fd: c_int, rq: &SeccompNotif, file: c_int, cloexec: bool) -> c_long {
    let add = SeccompNotifAddfd { id: rq.id, flags: 0, srcfd: file as u32, newfd: 0, newfd_flags: if cloexec { O_CLOEXEC as u32 } else { 0 } };
    unsafe { syscall3(SYS_ioctl, fd as c_long, SECCOMP_IOCTL_NOTIF_ADDFD as c_long, (&add as *const SeccompNotifAddfd) as c_long) }
}

/// `/proc/PID/ЧТО`.
fn proc_path(pid: u32, what: &[u8]) -> [u8; 64] {
    let mut out = [0u8; 64];
    out[..6].copy_from_slice(b"/proc/");
    let at = 6 + fmt_u32(pid, &mut out[6..]);
    out[at..at + what.len()].copy_from_slice(what);
    out
}

/// Программу Arch запускает `arch-launch`. Ядро берёт путь из памяти программы, поэтому на время вызова
/// там лежит `/dev/fd/N` с этим запускателем, а настоящий путь он читает из соседнего файла.
unsafe fn handle_exec(fd: c_int, rq: &SeccompNotif) {
    let (pid, a) = (rq.pid, &rq.data.args);
    let go = || unsafe { reply(fd, rq, 0, 0, true) };
    let mut path = [0u8; PATH_MAX];
    let mut place = [0 as c_char; PATH_MAX];
    let mut whole = [0u8; PATH_MAX];
    if unsafe { rdstr(pid, a[0], &mut path) } != 0 || path[0] == 0 {
        return go();
    }
    let name = path.as_ptr() as *const c_char;
    let host = if path[0] == b'/' { unsafe { fmap(name, place.as_mut_ptr()) } } else { unsafe { absat(pid, AT_FDCWD, name, &mut whole) } };
    if host.is_null() || !unsafe { needs_launcher(host) } {
        // Статическая программа Arch: ядро запустит её само, но путь к ней тоже надо подставить.
        if host.is_null() || ptr::eq(host, name) || path[0] != b'/' || unsafe { syscall4(SYS_faccessat, AT_FDCWD as c_long, host as c_long, X_OK as c_long, 0) } != 0 {
            return go();
        }
    }
    let length = unsafe { c_slice(name) }.len();

    // Содержимое записки: путь и нулевой аргумент, который программа могла задать сама.
    let mut arg = [0u8; PATH_MAX];
    let mut first = [0u8; size_of::<usize>()];
    if a[1] == 0 || unsafe { rdmem(pid, a[1], first.as_mut_ptr(), first.len()) } != first.len() as isize || unsafe { rdstr(pid, usize::from_ne_bytes(first) as u64, &mut arg) } != 0 {
        arg[0] = 0;
    }
    let note = unsafe { syscall2(SYS_memfd_create, c"god-exec".as_ptr() as c_long, 1) };
    if note < 0 {
        return go();
    }
    // Полный путь программа увидит таким, каким его задали.
    let host = if path[0] == b'/' { name } else { host };
    let host_len = unsafe { c_slice(host) }.len() + 1;
    let arg_len = unsafe { c_slice(arg.as_ptr() as *const c_char) }.len() + 1;
    let mut launcher = [0u8; PATH_MAX];
    let own = unsafe { syscall4(SYS_readlinkat, AT_FDCWD as c_long, c"/proc/self/exe".as_ptr() as c_long, launcher.as_mut_ptr() as c_long, (PATH_MAX - 32) as c_long) };
    let tail = b"arch-launch\0";
    let folder = launcher[..own.max(0) as usize].iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
    launcher[folder..folder + tail.len()].copy_from_slice(tail);
    let program = unsafe {
        syscall3(SYS_write, note, host as c_long, host_len as c_long);
        syscall3(SYS_write, note, arg.as_ptr() as c_long, arg_len as c_long);
        syscall4(SYS_openat, AT_FDCWD as c_long, launcher.as_ptr() as c_long, (O_RDONLY | O_CLOEXEC) as c_long, 0)
    };
    let mut there = -1;
    if program >= 0 && length >= 9 && unsafe { notif_valid(fd, &rq.id) } && unsafe { give_fd(fd, rq, note as c_int, false) } >= 0 {
        there = unsafe { give_fd(fd, rq, program as c_int, true) };
    }
    for file in [note, program] {
        let _ = unsafe { syscall1(SYS_close, file) };
    }
    let mut short = [0u8; 24];
    short[..8].copy_from_slice(b"/dev/fd/");
    if there < 0 || 8 + fmt_u32(there as u32, &mut short[8..]) > length {
        // Путь короче `/dev/fd/N`: за концом строки лежат чужие данные.
        return go();
    }

    // Открытый заранее файл памяти указывает на прежнюю память и после запуска.
    let at = untag(a[0]);
    let used = unsafe { c_slice(short.as_ptr() as *const c_char) }.len() + 1;
    let mem = unsafe { syscall4(SYS_openat, AT_FDCWD as c_long, proc_path(pid, b"/mem").as_ptr() as c_long, (O_RDWR | O_CLOEXEC) as c_long, 0) };
    if mem < 0 {
        return go();
    }
    let exe = |out: &mut [u8; 256]| unsafe {
        syscall4(SYS_readlinkat, AT_FDCWD as c_long, proc_path(pid, b"/exe").as_ptr() as c_long, out.as_mut_ptr() as c_long, 256)
    };
    let (mut before, mut after) = ([0u8; 256], [0u8; 256]);
    let had = exe(&mut before);
    let wrote = unsafe { pwrite(mem, short.as_ptr(), used, at) } == used as c_long;
    go();
    // Память после vfork общая с родителем: возвращаем путь, как только ядро его прочло.
    for turn in 0..if wrote { 4000 } else { 0 } {
        if exe(&mut after) != had || after != before {
            break;
        }
        let mut state = [0u8; 8];
        let file = unsafe { syscall4(SYS_openat, AT_FDCWD as c_long, proc_path(pid, b"/syscall").as_ptr() as c_long, (O_RDONLY | O_CLOEXEC) as c_long, 0) };
        if file >= 0 {
            let _ = unsafe { syscall3(SYS_read, file, state.as_mut_ptr() as c_long, 8) };
            let _ = unsafe { syscall1(SYS_close, file) };
            let digits = state.iter().take_while(|b| b.is_ascii_digit());
            if state[0].is_ascii_digit() && digits.fold(0, |v, b| v * 10 + c_long::from(b - b'0')) != SYS_execve {
                break;
            }
        }
        // Первую миллисекунду без сна: запуск обычно успевает в неё уложиться.
        if turn > 200 {
            let pause = timespec { tv_sec: 0, tv_nsec: 50_000 };
            let _ = unsafe { syscall2(SYS_nanosleep, (&raw const pause) as c_long, 0) };
        }
    }
    if wrote {
        let _ = unsafe { pwrite(mem, path.as_ptr(), used, at) };
    }
    let _ = unsafe { syscall1(SYS_close, mem) };
}

unsafe fn handle(fd: c_int, rq: &SeccompNotif) {
    // Старый вызов разбирается как его замена. Если путь менять не нужно, ядро выполнит сам старый.
    let old = core::array::from_fn(|i| rq.data.args[i] as c_long);
    if let Some((nr, args)) = modern(rq.data.nr as c_long, old) {
        let mut new = *rq;
        new.data.nr = nr as c_int;
        // Без расширения знака: выше 32 бит у таких программ пусто.
        new.data.args = args.map(|v| v as c_ulong as u64);
        return unsafe { handle_call(fd, &new) };
    }
    unsafe { handle_call(fd, rq) }
}

unsafe fn handle_call(fd: c_int, rq: &SeccompNotif) {
    let nr = rq.data.nr as c_long;
    let a = &rq.data.args;
    let pid = rq.pid;

    if nr == SYS_execve {
        unsafe { handle_exec(fd, rq) };
        return;
    }

    if nr == SYS_bind || nr == SYS_connect {
        if !unsafe { handle_sock(fd, rq) } {
            unsafe { reply(fd, rq, 0, 0, true) };
        }
        return;
    }

    let is_read_op = nr == SYS_openat
        || nr == SYS_newfstatat
        || nr == SYS_faccessat
        || nr == SYS_faccessat2
        || nr == SYS_readlinkat
        || nr == SYS_statx;
    if !is_read_op {
        if !unsafe { handle_write(fd, rq) } {
            unsafe { reply(fd, rq, 0, 0, true) };
        }
        return;
    }

    let mut path = [0u8; PATH_MAX];
    if unsafe { rdstr(pid, a[1], &mut path) } != 0 || path[0] != b'/' {
        unsafe { reply(fd, rq, 0, 0, true) };
        return;
    }
    let path_ptr = path.as_ptr() as *const c_char;
    if nr == SYS_openat && unsafe { fhs_acct_open(path_ptr, a[2] as c_int) } {
        unsafe { reply(fd, rq, 0, 0, true) };
        return;
    }
    let mut mp = [0 as c_char; PATH_MAX];
    let m = unsafe { fmap(path_ptr, mp.as_mut_ptr()) };
    if ptr::eq(m, path_ptr) {
        unsafe { reply(fd, rq, 0, 0, true) };
        return;
    }
    if !unsafe { notif_valid(fd, &rq.id) } {
        return;
    }

    let mut res: c_long = 0;
    let mut e: c_int = 0;

    if nr == SYS_openat {
        let mut fl = a[2] as c_int;
        if (fl & O_PATH) != 0 {
            fl = (fl & (O_CLOEXEC | O_DIRECTORY | O_NOFOLLOW)) | O_RDONLY | O_NONBLOCK;
        }
        let nf = unsafe {
            syscall4(
                SYS_openat,
                AT_FDCWD as c_long,
                m as c_long,
                fl as c_long,
                (a[3] as mode_t) as c_long,
            )
        };
        if nf < 0 {
            e = get_errno();
        } else {
            let af = SeccompNotifAddfd {
                id: rq.id,
                flags: SECCOMP_ADDFD_FLAG_SEND,
                srcfd: nf as u32,
                newfd: 0,
                newfd_flags: if (fl & O_CLOEXEC) != 0 {
                    O_CLOEXEC as u32
                } else {
                    0
                },
            };
            let add = |af: &SeccompNotifAddfd| unsafe {
                syscall3(SYS_ioctl, fd as c_long, SECCOMP_IOCTL_NOTIF_ADDFD as c_long, (af as *const SeccompNotifAddfd) as c_long)
            };
            let mut r = add(&af);
            let mut add_err = get_errno();
            if r < 0 && add_err == EINVAL {
                // До ядра 5.14 файл и ответ передаются по отдельности.
                r = add(&SeccompNotifAddfd { flags: 0, ..af });
                add_err = get_errno();
                if r >= 0 {
                    unsafe { reply(fd, rq, r as i64, 0, false) };
                }
            }
            let _ = unsafe { syscall1(SYS_close, nf) };
            if r >= 0 {
                return;
            }
            unsafe { reply(fd, rq, 0, add_err, false) };
            return;
        }
    } else if nr == SYS_newfstatat {
        let mut kst = [0u8; 256];
        res = unsafe {
            syscall4(
                SYS_newfstatat,
                AT_FDCWD as c_long,
                m as c_long,
                kst.as_mut_ptr() as c_long,
                (a[3] as c_int) as c_long,
            )
        };
        if res < 0 {
            e = get_errno();
        } else if unsafe { wrmem(pid, a[2], kst.as_ptr(), size_of::<Stat>()) } != 0 {
            e = EFAULT;
        }
    } else if nr == SYS_statx {
        let mut kst = [0u8; 256];
        res = unsafe {
            syscall5(
                SYS_statx,
                AT_FDCWD as c_long,
                m as c_long,
                (a[2] as c_int) as c_long,
                (a[3] as c_uint) as c_long,
                kst.as_mut_ptr() as c_long,
            )
        };
        if res < 0 {
            e = get_errno();
        } else if unsafe { wrmem(pid, a[4], kst.as_ptr(), 256) } != 0 {
            e = EFAULT;
        }
    } else if nr == SYS_faccessat || nr == SYS_faccessat2 {
        res = unsafe {
            syscall4(
                SYS_faccessat,
                AT_FDCWD as c_long,
                m as c_long,
                (a[2] as c_int) as c_long,
                0,
            )
        };
        if res < 0 {
            e = get_errno();
        }
    } else if nr == SYS_readlinkat {
        let mut lb = [0u8; PATH_MAX];
        let sz = (a[3] as usize).min(PATH_MAX);
        res = unsafe {
            syscall4(
                SYS_readlinkat,
                AT_FDCWD as c_long,
                m as c_long,
                lb.as_mut_ptr() as c_long,
                sz as c_long,
            )
        };
        if res < 0 {
            e = get_errno();
        } else if unsafe { wrmem(pid, a[2], lb.as_ptr(), res as usize) } != 0 {
            e = EFAULT;
        }
    }

    unsafe { reply(fd, rq, if e != 0 { 0 } else { res as i64 }, e, false) };
}

static STAT_CALLS: AtomicU64 = AtomicU64::new(0);

unsafe fn write_stats() {
    let f = unsafe { getenv(c"FHS_SUP_STATS".as_ptr()) };
    if f.is_null() || unsafe { *f == 0 } {
        return;
    }
    let o = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            f as c_long,
            (O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC) as c_long,
            0o600,
        )
    };
    if o < 0 {
        return;
    }
    let mut b = [0u8; 64];
    let head = b"notifications=";
    b[..head.len()].copy_from_slice(head);
    let mut pos = head.len();
    pos += fmt_u64(STAT_CALLS.load(Ordering::Relaxed), &mut b[pos..]);
    b[pos] = b'\n';
    pos += 1;
    let _ = unsafe { syscall3(SYS_write, o, b.as_ptr() as c_long, pos as c_long) };
    let _ = unsafe { syscall1(SYS_close, o) };
}

unsafe fn supervisor(sock: c_int) -> ! {
    let fd = unsafe { recv_fd(sock) };
    let _ = unsafe { syscall1(SYS_close, sock as c_long) };
    let dn = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            c"/dev/null".as_ptr() as c_long,
            O_RDWR as c_long,
            0,
        )
    };
    if dn >= 0 {
        let _ = unsafe { dup2(dn as c_int, 0) };
        let _ = unsafe { dup2(dn as c_int, 1) };
        let _ = unsafe { dup2(dn as c_int, 2) };
        if dn > 2 {
            let _ = unsafe { syscall1(SYS_close, dn) };
        }
    }
    if fd < 0 {
        let _ = unsafe { raw_syscall6(SYS_exit_group, 1, 0, 0, 0, 0, 0) };
        loop {}
    }

    if unsafe { getenv(c"FHS_SUP_NOSYNC".as_ptr()) }.is_null() {
        let _ = unsafe {
            syscall3(
                SYS_ioctl,
                fd as c_long,
                SECCOMP_IOCTL_NOTIF_SET_FLAGS as c_long,
                SECCOMP_USER_NOTIF_FD_SYNC_WAKE_UP as c_long,
            )
        };
    }

    let mut sz = SeccompNotifSizes {
        seccomp_notif: 80,
        seccomp_notif_resp: 24,
        seccomp_data: 64,
    };
    let _ = unsafe {
        syscall3(
            SYS_seccomp,
            SECCOMP_GET_NOTIF_SIZES,
            0,
            (&mut sz as *mut SeccompNotifSizes) as c_long,
        )
    };
    let alloc_len = (sz.seccomp_notif as usize).max(core::mem::size_of::<SeccompNotif>());
    let rq_raw = unsafe { malloc(alloc_len) as *mut u8 };
    if rq_raw.is_null() {
        let _ = unsafe { raw_syscall6(SYS_exit_group, 1, 0, 0, 0, 0, 0) };
        loop {}
    }

    loop {
        let mut pf = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        let pr = unsafe {
            syscall4(
                SYS_ppoll,
                (&mut pf as *mut PollFd) as c_long,
                1,
                0,
                0,
            )
        };
        if pr < 0 && get_errno() != EINTR {
            break;
        }
        if (pf.revents & (POLLHUP | POLLERR)) != 0 && (pf.revents & POLLIN) == 0 {
            break;
        }
        unsafe {
            ptr::write_bytes(rq_raw, 0, alloc_len);
        }
        let rr = unsafe {
            syscall3(
                SYS_ioctl,
                fd as c_long,
                SECCOMP_IOCTL_NOTIF_RECV as c_long,
                rq_raw as c_long,
            )
        };
        if rr < 0 {
            let err = get_errno();
            if err == EINTR || err == ENOENT {
                continue;
            }
            break;
        }
        STAT_CALLS.fetch_add(1, Ordering::Relaxed);
        let rq = unsafe { &*(rq_raw as *const SeccompNotif) };
        unsafe { handle(fd, rq) };
    }

    unsafe { write_stats() };
    let _ = unsafe { raw_syscall6(SYS_exit_group, 0, 0, 0, 0, 0, 0) };
    loop {}
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn main(argc: c_int, argv: *mut *mut c_char) -> c_int {
    unsafe { fhs_arch_init() };

    if argc == 2 && unsafe { c_eq(*argv.add(1), b"--prepare-arch-loader") } {
        return unsafe { prepare_arch_loader() };
    }
    if argc < 2 {
        unsafe { write_stderr(b"usage: fhs-run PROG [ARGS]\n") };
        return 2;
    }

    if !can_supervise() {
        // Пути не подменяются, зато программа запускается.
        let _ = unsafe { unsetenv(c"FHS_FAST_ABI".as_ptr()) };
        let _ = unsafe { setenv(c"FHS_SUP".as_ptr(), c"1".as_ptr(), 1) };
        return unsafe { run(argv.add(1)) };
    }

    let mut sp = [0 as c_int; 2];
    if unsafe {
        syscall4(
            SYS_socketpair,
            AF_UNIX as c_long,
            SOCK_STREAM as c_long,
            0,
            sp.as_mut_ptr() as c_long,
        )
    } != 0
    {
        return 127;
    }

    let p = unsafe { fork() };
    if p < 0 {
        return 127;
    }
    if p == 0 {
        let _ = unsafe { syscall1(SYS_close, sp[0] as c_long) };
        // Внук не числится ребёнком программы, и её `wait` без своих детей не ждёт вечно.
        if unsafe { fork() } != 0 {
            unsafe { raw_syscall6(SYS_exit_group, 0, 0, 0, 0, 0, 0) };
        }
        let _ = unsafe { syscall1(SYS_setsid, 0) };
        unsafe { supervisor(sp[1]) };
    }
    while unsafe { syscall4(SYS_wait4, p as c_long, 0, 0, 0) } < 0 && get_errno() == EINTR {}

    let _ = unsafe { syscall1(SYS_close, sp[1] as c_long) };
    let _ = unsafe { syscall5(SYS_prctl, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };

    const FILTER_LEN: usize = 9 + (NRS.len() + OLD_PATH_CALLS.len()) * 2 + 1;
    let mut f = [SockFilter {
        code: 0,
        jt: 0,
        jf: 0,
        k: 0,
    }; FILTER_LEN];
    let mut k = 0usize;

    // offsetof(seccomp_data, arch) == 4, instruction_pointer == 8, nr == 0
    f[k] = bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 4);
    k += 1;
    f[k] = bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH, 1, 0);
    k += 1;
    f[k] = bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW);
    k += 1;

    // Allow syscalls executed from the fast-path trampoline (FHS_FAST_IP).
    f[k] = bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 8);
    k += 1;
    f[k] = bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, FHS_FAST_IP as u32, 0, 3);
    k += 1;
    f[k] = bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 12);
    k += 1;
    f[k] = bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, (FHS_FAST_IP >> 32) as u32, 0, 1);
    k += 1;
    f[k] = bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW);
    k += 1;

    f[k] = bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 0);
    k += 1;
    for &nr in NRS.iter().chain(OLD_PATH_CALLS) {
        f[k] = bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr, 0, 1);
        k += 1;
        f[k] = bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_USER_NOTIF);
        k += 1;
    }
    f[k] = bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW);
    k += 1;

    let prog = SockFprog {
        len: k as u16,
        filter: f.as_ptr(),
    };

    let lfd = unsafe {
        syscall3(
            SYS_seccomp,
            SECCOMP_SET_MODE_FILTER,
            SECCOMP_FILTER_FLAG_NEW_LISTENER,
            (&prog as *const SockFprog) as c_long,
        )
    };
    if lfd < 0 {
        let _ = unsafe { unsetenv(c"FHS_FAST_ABI".as_ptr()) };
        let _ = unsafe { setenv(c"FHS_SUP".as_ptr(), c"1".as_ptr(), 1) };
    } else {
        let sent = unsafe { send_fd(sp[0], lfd as c_int) };
        let _ = unsafe { syscall1(SYS_close, lfd) };
        let _ = unsafe { setenv(c"FHS_SUP".as_ptr(), c"1".as_ptr(), 1) };
        if sent > 0 {
            let _ = unsafe { setenv(c"FHS_FAST_ABI".as_ptr(), FHS_FAST_ABI_CSTR, 1) };
        } else {
            let _ = unsafe { unsetenv(c"FHS_FAST_ABI".as_ptr()) };
        }
    }
    let _ = unsafe { syscall1(SYS_close, sp[0] as c_long) };

    unsafe { run(argv.add(1)) }
}

/// Отдавать программе открытый файл ядро умеет с 5.9. Раньше любой её вызов с путём кончался бы ошибкой.
fn can_supervise() -> bool {
    let mut name = [0u8; 65 * 6];
    // SAFETY: буфер равен struct utsname.
    if unsafe { syscall1(SYS_uname, name.as_mut_ptr() as c_long) } != 0 {
        return true;
    }
    let mut parts = name[65 * 2..65 * 3].split(|b| !b.is_ascii_digit()).map(|n| n.iter().fold(0u32, |v, d| v * 10 + u32::from(d - b'0')));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    major == 0 || (major, minor) >= (5, 9)
}

unsafe fn run(av: *mut *mut c_char) -> c_int {
    let prog_path = unsafe { *av };
    let _ = unsafe { syscall3(SYS_execve, prog_path as c_long, av as c_long, environ as c_long) };
    unsafe { write_stderr(b"fhs-run exec failed\n") };
    127
}

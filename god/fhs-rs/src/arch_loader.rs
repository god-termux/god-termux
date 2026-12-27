//! Arch Linux ARM `ld.so` and `libc.so.6` binary adapter for Android app seccomp filters.
//!
//! Android sends `SIGSYS` before any `LD_PRELOAD` constructor can run, or while signals are blocked
//! during `_Fork`, `posix_spawn` and `pthread` startup. Replaces optional `set_robust_list`, `rseq`, `clone3` and `close_range` `svc #0`
//! instructions with `mov x0, #-ENOSYS` (`0x928004a0`) in private copies under `$PFX/var/lib/garch/runtime`.

#![allow(dead_code)]
use crate::fhsmap::{
    arch_dst_libc_cstr, arch_ldso_cstr, arch_lib_dir_cstr, arch_lib_dirs_cstr, arch_root_bytes, arch_runtime_cstr, arch_src_ldso_cstr, arch_src_libc_cstr,
    arch_tmp_tmpl_bytes,
};
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long};
use core::ptr;

const ELFMAG: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ET_DYN: u16 = 3;
const EM_AARCH64: u16 = 183;
const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct Elf64Ehdr {
    pub e_ident: [u8; 16],
    pub e_type: u16,
    pub e_machine: u16,
    pub e_version: u32,
    pub e_entry: u64,
    pub e_phoff: u64,
    pub e_shoff: u64,
    pub e_flags: u32,
    pub e_ehsize: u16,
    pub e_phentsize: u16,
    pub e_phnum: u16,
    pub e_shentsize: u16,
    pub e_shnum: u16,
    pub e_shstrndx: u16,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct Elf64Phdr {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct Elf64Dyn {
    pub d_tag: i64,
    pub d_val: u64,
}

pub const PT_INTERP: u32 = 3;
pub const PT_DYNAMIC: u32 = 2;
pub const DT_NULL: i64 = 0;
pub const DT_STRTAB: i64 = 5;
pub const DT_RPATH: i64 = 15;
pub const DT_RUNPATH: i64 = 29;

struct Site {
    libc: bool,
    count: usize,
    insn: [u32; 7],
}

const SITES: [Site; 6] = [
    Site {
        libc: false,
        count: 7,
        insn: [
            0xd2800c68, 0xf9007681, 0x39400000, 0xd2800301, 0x39104680, 0xd1190260, 0xa90d8280,
        ],
    }, // ld.so: robust
    Site {
        libc: false,
        count: 3,
        insn: [0xd2978003, 0xd28024a8, 0xf2ba8503, 0, 0, 0, 0],
    }, // ld.so: rseq
    Site {
        libc: true,
        count: 3,
        insn: [0xd2800301, 0xd2800c68, 0xa90d80c0, 0, 0, 0, 0],
    }, // _Fork: robust
    Site {
        libc: true,
        count: 4,
        insn: [0xd2800301, 0xd2800c68, 0xf9400000, 0x91038000, 0, 0, 0],
    }, // pthread: robust
    Site {
        libc: true,
        count: 4,
        insn: [0xf2ba8503, 0xd28024a8, 0xb9000480, 0xaa0403e0, 0, 0, 0],
    }, // pthread: rseq
    // Старый Android убивает за clone3, а glibc зовёт его при заблокированных сигналах. С ENOSYS она берёт clone.
    Site {
        libc: true,
        count: 2,
        insn: [0xaa0a03e0, 0xd2803668, 0, 0, 0, 0, 0],
    }, // clone3
];
/// В старых glibc для arm64 этого вызова нет, его отсутствие не ошибка.
const CLONE3: usize = 5;
/// `mov x8, #436`. `posix_spawn` зовёт `close_range`, когда сигналы заблокированы, а обработчики сняты, и старый
/// Android убивает дочерний процесс (так запускает программы Python 3.14). С ENOSYS glibc закрывает файлы по списку.
const CLOSE_RANGE: u32 = 0xd280_3688;
const NO_SYSCALL: u32 = 0x9280_04a0; // mov x0, #-ENOSYS

pub unsafe fn adapt_arch_elf(data: *mut u8, size: usize, is_libc: bool) -> i32 {
    if size < core::mem::size_of::<Elf64Ehdr>() {
        return -1;
    }
    let e = unsafe { &*(data as *const Elf64Ehdr) };
    if e.e_ident[..4] != ELFMAG
        || e.e_ident[4] != ELFCLASS64
        || e.e_ident[5] != ELFDATA2LSB
        || e.e_type != ET_DYN
        || e.e_machine != EM_AARCH64
        || (e.e_phentsize as usize) != core::mem::size_of::<Elf64Phdr>()
        || (e.e_phoff as usize) % core::mem::align_of::<Elf64Phdr>() != 0
        || (e.e_phoff as usize) > size
        || (e.e_phnum as usize) > (size - e.e_phoff as usize) / core::mem::size_of::<Elf64Phdr>()
    {
        return -1;
    }

    let ph = unsafe { data.add(e.e_phoff as usize) as *const Elf64Phdr };
    let mut found: [*mut u32; SITES.len()] = [ptr::null_mut(); SITES.len()];

    for i in 0..(e.e_phnum as usize) {
        let p = unsafe { &*ph.add(i) };
        if p.p_type != PT_LOAD || (p.p_flags & PF_X) == 0 {
            continue;
        }
        let off = p.p_offset as usize;
        let len = p.p_filesz as usize;
        if off % 4 != 0 || off > size || len > size - off {
            return -1;
        }
        let words = unsafe { data.add(off) as *mut u32 };
        let nwords = len / 4;
        for j in 3..nwords {
            let cur = unsafe { words.add(j) };
            if unsafe { *cur } != 0xd400_0001 {
                continue; // svc #0
            }
            if is_libc && (1..=3).any(|back| unsafe { *words.add(j - back) } == CLOSE_RANGE) {
                unsafe { *cur = NO_SYSCALL };
                continue;
            }
            for (k, site) in SITES.iter().enumerate() {
                let n = site.count;
                if site.libc != is_libc || j < n {
                    continue;
                }
                let mut matched = true;
                for m in 0..n {
                    let mut word = unsafe { *words.add(j - n + m) };
                    if k == 0 && m == 2 {
                        word &= 0xffc0_03ff;
                    }
                    if word != site.insn[m] {
                        matched = false;
                        break;
                    }
                }
                if !matched {
                    continue;
                }
                if !found[k].is_null() {
                    return -1; // ambiguous duplicate site
                }
                found[k] = cur;
            }
        }
    }

    for (k, site) in SITES.iter().enumerate() {
        if site.libc != is_libc {
            continue;
        }
        if found[k].is_null() {
            if k == CLONE3 {
                continue;
            }
            return -1;
        }
        unsafe {
            *found[k] = NO_SYSCALL;
        }
    }
    0
}

/// Предел длины списка из `libdirs`.
pub const LIB_DIRS_MAX: usize = 4096;

/// Читает RUNPATH (или старый RPATH) файла ELF и возвращает его длину.
pub unsafe fn read_runpath(fd: c_long, out: &mut [u8]) -> usize {
    let read = |to: *mut u8, size: usize, at: u64| -> usize {
        unsafe { syscall4(SYS_pread64, fd, to as c_long, size as c_long, at as c_long) }.max(0) as usize
    };
    let mut eh: Elf64Ehdr = unsafe { core::mem::zeroed() };
    let mut ph: [Elf64Phdr; 32] = unsafe { core::mem::zeroed() };
    let eh_sz = core::mem::size_of::<Elf64Ehdr>();
    let ph_sz = core::mem::size_of::<Elf64Phdr>();
    if read((&mut eh as *mut Elf64Ehdr).cast(), eh_sz, 0) != eh_sz
        || eh.e_ident[..4] != ELFMAG
        || eh.e_phentsize as usize != ph_sz
        || eh.e_phnum as usize > ph.len()
    {
        return 0;
    }
    let count = eh.e_phnum as usize;
    if read(ph.as_mut_ptr().cast(), count * ph_sz, eh.e_phoff) != count * ph_sz {
        return 0;
    }
    let ph = &ph[..count];
    let Some(dynamic) = ph.iter().find(|p| p.p_type == PT_DYNAMIC) else { return 0 };

    let (mut strtab, mut rpath, mut runpath) = (0u64, 0u64, 0u64);
    let mut block: [Elf64Dyn; 32] = unsafe { core::mem::zeroed() };
    let dyn_sz = core::mem::size_of::<Elf64Dyn>();
    let mut at = 0u64;
    'table: while at < dynamic.p_filesz {
        let size = (block.len() * dyn_sz).min((dynamic.p_filesz - at) as usize);
        let n = read(block.as_mut_ptr().cast(), size, dynamic.p_offset + at) / dyn_sz;
        if n == 0 {
            break;
        }
        for d in &block[..n] {
            match d.d_tag {
                DT_NULL => break 'table,
                DT_STRTAB => strtab = d.d_val,
                DT_RPATH => rpath = d.d_val,
                DT_RUNPATH => runpath = d.d_val,
                _ => {}
            }
        }
        at += (n * dyn_sz) as u64;
    }
    if runpath == 0 {
        runpath = rpath;
    }
    let load = ph.iter().find(|p| p.p_type == PT_LOAD && strtab >= p.p_vaddr && strtab - p.p_vaddr < p.p_filesz);
    let (Some(load), true) = (load, runpath != 0) else { return 0 };
    let n = read(out.as_mut_ptr(), out.len(), strtab - load.p_vaddr + load.p_offset + runpath);
    // Без завершающего нуля путь обрезан, такой не нужен.
    out[..n].iter().position(|&b| b == 0).unwrap_or(0)
}

/// Записывает папки из RUNPATH библиотек Arch, если с прошлого раза пакеты менялись.
/// Список необязателен: без него программы работают, как раньше.
unsafe fn write_lib_dirs() {
    let stat = |path: *const c_char| -> Option<Stat> {
        let mut st: Stat = unsafe { core::mem::zeroed() };
        let out = (&mut st as *mut Stat) as c_long;
        (unsafe { syscall4(SYS_newfstatat, AT_FDCWD as c_long, path as c_long, out, 0) } == 0).then_some(st)
    };
    let Some(dir_stat) = stat(arch_lib_dir_cstr()) else { return };
    if let Some(old) = stat(arch_lib_dirs_cstr()) {
        let time = |st: &Stat| (st.st_mtim.tv_sec, st.st_mtim.tv_nsec);
        if time(&old) > time(&dir_stat) {
            return;
        }
    }
    let open = |at: c_long, path: *const c_char, flags: c_int| unsafe {
        syscall4(SYS_openat, at, path as c_long, (O_RDONLY | O_CLOEXEC | flags) as c_long, 0)
    };
    let dir = open(AT_FDCWD as c_long, arch_lib_dir_cstr(), 0);
    if dir < 0 {
        return;
    }
    let mut list = [0u8; LIB_DIRS_MAX];
    let mut len = 0usize;
    let mut entries = [0u64; 1024];
    loop {
        let size = core::mem::size_of_val(&entries);
        let n = unsafe { syscall3(SYS_getdents64, dir, entries.as_mut_ptr() as c_long, size as c_long) };
        if n <= 0 {
            break;
        }
        let bytes = unsafe { core::slice::from_raw_parts(entries.as_ptr() as *const u8, n as usize) };
        let mut at = 0usize;
        while at < bytes.len() {
            // struct linux_dirent64: ino, off, reclen (16), type (18), name (19).
            let reclen = u16::from_ne_bytes([bytes[at + 16], bytes[at + 17]]) as usize;
            let (kind, name) = (bytes[at + 18], &bytes[at + 19..at + reclen]);
            at += reclen;
            const REGULAR: u8 = 8;
            if kind != REGULAR || !name.windows(3).any(|w| w == b".so") {
                continue;
            }
            let fd = open(dir, name.as_ptr() as *const c_char, O_NOFOLLOW | O_NONBLOCK);
            if fd < 0 {
                continue;
            }
            let mut path = [0u8; 512];
            let path_len = unsafe { read_runpath(fd, &mut path) };
            let _ = unsafe { syscall1(SYS_close, fd) };
            for part in path[..path_len].split(|&b| b == b':') {
                len = add_lib_dir(&mut list, len, part);
            }
        }
    }
    let _ = unsafe { syscall1(SYS_close, dir) };
    // Время файла должно обновиться, даже если список тот же.
    let _ = unsafe { syscall3(SYS_unlinkat, AT_FDCWD as c_long, arch_lib_dirs_cstr() as c_long, 0) };
    let _ = unsafe { publish_arch_elf(arch_lib_dirs_cstr(), list.as_ptr(), len) };
}

/// Дописывает `:<корень Arch><part>`, если это новая папка внутри `/usr/lib`.
fn add_lib_dir(list: &mut [u8], len: usize, part: &[u8]) -> usize {
    let part = part.strip_suffix(b"/").unwrap_or(part);
    let root = arch_root_bytes();
    let size = 1 + root.len() + part.len();
    // Сам корень не сравнивается: сборка APK подставляет путь в готовый файл, а в сравнение
    // с константой компилятор уже вшил прежний.
    let known = list[..len].split(|&b| b == b':').any(|dir| dir.get(root.len()..) == Some(part));
    if !part.starts_with(b"/usr/lib/") || part.contains(&b'$') || part.windows(3).any(|w| w == b"/..") || known || len + size > list.len() {
        return len;
    }
    list[len] = b':';
    list[len + 1..][..root.len()].copy_from_slice(root);
    list[len + 1 + root.len()..][..part.len()].copy_from_slice(part);
    len + size
}

unsafe fn publish_arch_elf(dest: *const c_char, data: *const u8, size: usize) -> i32 {
    let fd = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            dest as c_long,
            (O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK) as c_long,
            0,
        )
    };
    if fd >= 0 {
        let mut st: Stat = unsafe { core::mem::zeroed() };
        if unsafe { syscall2(SYS_fstat, fd, (&mut st as *mut Stat) as c_long) } == 0
            && (st.st_mode & S_IFMT) == S_IFREG
            && (st.st_mode & 0o777) == 0o700
            && st.st_size == (size as i64)
        {
            let old = unsafe {
                raw_syscall6(
                    SYS_mmap,
                    0,
                    size as c_long,
                    PROT_READ as c_long,
                    MAP_PRIVATE as c_long,
                    fd,
                    0,
                )
            };
            if (old as usize) <= (-4096isize as usize) {
                let old_slice = unsafe { core::slice::from_raw_parts(old as *const u8, size) };
                let new_slice = unsafe { core::slice::from_raw_parts(data, size) };
                let same = old_slice == new_slice;
                let _ = unsafe { raw_syscall6(SYS_munmap, old, size as c_long, 0, 0, 0, 0) };
                if same {
                    let _ = unsafe { syscall1(SYS_close, fd) };
                    return 0;
                }
            }
        }
        let _ = unsafe { syscall1(SYS_close, fd) };
    }

    let tmpl = arch_tmp_tmpl_bytes();
    let mut tmp = [0u8; 512];
    tmp[..tmpl.len()].copy_from_slice(tmpl);
    let tmp_fd = unsafe { mkstemp(tmp.as_mut_ptr() as *mut c_char) };
    if tmp_fd < 0 {
        return -1;
    }

    let mut done = 0usize;
    while done < size {
        let n = unsafe {
            syscall3(
                SYS_write,
                tmp_fd as c_long,
                data.add(done) as c_long,
                (size - done) as c_long,
            )
        };
        if n < 0 && get_errno() == EINTR {
            continue;
        }
        if n <= 0 {
            break;
        }
        done += n as usize;
    }

    let ok = done == size
        && unsafe { syscall2(SYS_fchmod, tmp_fd as c_long, 0o700) } == 0
        && unsafe { syscall1(SYS_fsync, tmp_fd as c_long) } == 0;
    let closed = unsafe { syscall1(SYS_close, tmp_fd as c_long) } == 0;
    if closed
        && ok
        && unsafe {
            syscall5(
                SYS_renameat2,
                AT_FDCWD as c_long,
                tmp.as_ptr() as c_long,
                AT_FDCWD as c_long,
                dest as c_long,
                0,
            )
        } == 0
    {
        return 0;
    }

    let err = get_errno();
    let _ = unsafe { syscall3(SYS_unlinkat, AT_FDCWD as c_long, tmp.as_ptr() as c_long, 0) };
    set_errno(err);
    -1
}

unsafe fn prepare_arch_elf(src: *const c_char, dest: *const c_char, is_libc: bool) -> c_int {
    let fd = unsafe {
        syscall4(
            SYS_openat,
            AT_FDCWD as c_long,
            src as c_long,
            (O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK) as c_long,
            0,
        )
    };
    if fd < 0 {
        unsafe { write_stderr(b"garch: cannot open Arch ELF\n") };
        return 1;
    }
    let mut st: Stat = unsafe { core::mem::zeroed() };
    if unsafe { syscall2(SYS_fstat, fd, (&mut st as *mut Stat) as c_long) } != 0
        || (st.st_mode & S_IFMT) != S_IFREG
        || st.st_size <= 0
        || st.st_size > 4 * 1024 * 1024
    {
        let _ = unsafe { syscall1(SYS_close, fd) };
        unsafe { write_stderr(b"garch: invalid Arch ELF\n") };
        return 1;
    }
    let size = st.st_size as usize;
    let map = unsafe {
        raw_syscall6(
            SYS_mmap,
            0,
            size as c_long,
            (PROT_READ | PROT_WRITE) as c_long,
            MAP_PRIVATE as c_long,
            fd,
            0,
        )
    };
    let _ = unsafe { syscall1(SYS_close, fd) };
    if (map as usize) > (-4096isize as usize) {
        unsafe { write_stderr(b"garch: map Arch ELF failed\n") };
        return 1;
    }
    let data = map as *mut u8;
    let mut ret = unsafe { adapt_arch_elf(data, size, is_libc) };
    if ret != 0 {
        unsafe {
            write_stderr(b"garch: unsupported Arch glibc for Android: ");
            write_stderr(c_slice(src));
            write_stderr(b"\n");
        }
    } else {
        ret = unsafe { publish_arch_elf(dest, data, size) };
        if ret != 0 {
            unsafe { write_stderr(b"garch: publish Arch ELF failed\n") };
        }
    }
    let _ = unsafe { raw_syscall6(SYS_munmap, map, size as c_long, 0, 0, 0, 0) };
    if ret != 0 { 1 } else { 0 }
}

pub unsafe fn prepare_arch_loader() -> c_int {
    let rt = arch_runtime_cstr();
    let mk = unsafe { syscall3(SYS_mkdirat, AT_FDCWD as c_long, rt as c_long, 0o700) };
    if mk != 0 && get_errno() != EEXIST {
        unsafe { write_stderr(b"garch: invalid runtime directory\n") };
        return 1;
    }
    let mut st: Stat = unsafe { core::mem::zeroed() };
    if unsafe {
        syscall4(
            SYS_newfstatat,
            AT_FDCWD as c_long,
            rt as c_long,
            (&mut st as *mut Stat) as c_long,
            AT_SYMLINK_NOFOLLOW as c_long,
        )
    } != 0
        || (st.st_mode & S_IFMT) != S_IFDIR
    {
        unsafe { write_stderr(b"garch: invalid runtime directory\n") };
        return 1;
    }
    unsafe { write_lib_dirs() };
    if unsafe { prepare_arch_elf(arch_src_libc_cstr(), arch_dst_libc_cstr(), true) } != 0 {
        return 1;
    }
    if unsafe { prepare_arch_elf(arch_src_ldso_cstr(), arch_ldso_cstr(), false) } != 0 {
        return 1;
    }
    0
}

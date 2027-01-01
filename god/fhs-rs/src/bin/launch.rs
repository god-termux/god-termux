//! `god-arch-launch`: `bash`, `sh` and `git` of Arch for programs that bypass libc, such as those in Go.
//!
//! They start programs by a direct `execve`. The kernel then looks for the glibc loader in `/lib`,
//! which Android does not have. This file is static, so the kernel can run it by itself, with any
//! `LD_PRELOAD`. It is installed as `$PREFIX/libexec/god-arch-bin/NAME` and enters Arch the same way
//! as `garch run /usr/bin/NAME`.
//!
//! `fhs-run` also starts it as `/dev/fd/N` in place of any program of Arch that a static program asked
//! for. The path of that program and its `argv[0]` are then in the memfd `god-exec` below `N`.
#![no_std]
#![no_main]

use core::arch::global_asm;
use core::ffi::c_long;
use core::ptr;

type Str = *const u8;

#[cfg(target_arch = "aarch64")]
global_asm!(".globl _start", "_start:", "mov x29, xzr", "mov x30, xzr", "mov x0, sp", "and sp, x0, #-16", "b launch");
#[cfg(target_arch = "arm")]
global_asm!(".arm", ".globl _start", "_start:", "mov r11, #0", "mov lr, #0", "mov r0, sp", "bic sp, sp, #15", "ldr r1, =launch", "bx r1", ".ltorg");
#[cfg(target_arch = "x86_64")]
global_asm!(".globl _start", "_start:", "xor ebp, ebp", "mov rdi, rsp", "and rsp, -16", "call launch");

#[path = "../sys.rs"]
mod sys;
use sys::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    fail(b"internal error")
}

#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() {}

fn call(nr: c_long, a: [usize; 6]) -> isize {
    unsafe { raw_syscall6(nr, a[0] as c_long, a[1] as c_long, a[2] as c_long, a[3] as c_long, a[4] as c_long, a[5] as c_long) as isize }
}

fn fail(what: &[u8]) -> ! {
    for part in [&b"god-arch-launch: "[..], what, b"\n"] {
        call(SYS_write, [2, part.as_ptr() as usize, part.len(), 0, 0, 0]);
    }
    loop {
        call(SYS_exit_group, [127, 0, 0, 0, 0, 0]);
    }
}

/// Reads the note of `fhs-run` into `to`, returns its length.
unsafe fn note(name: Str, to: *mut u8) -> Option<usize> {
    unsafe {
        if name.is_null() || !starts(name, b"/dev/fd/") {
            return None;
        }
        let (mut at, mut own) = (name.add(8), 0usize);
        while (*at).is_ascii_digit() {
            own = own * 10 + (*at - b'0') as usize;
            at = at.add(1);
        }
        for fd in (0..own).rev() {
            let (mut path, mut digits, mut left, mut n) = ([0u8; 40], [0u8; 20], fd, 0);
            loop {
                digits[19 - n] = b'0' + (left % 10) as u8;
                (left, n) = (left / 10, n + 1);
                if left == 0 {
                    break;
                }
            }
            join(path.as_mut_ptr(), &[b"/proc/self/fd/", &digits[20 - n..]]);
            let len = call(SYS_readlinkat, [-100isize as usize, path.as_ptr() as usize, to as usize, 64, 0, 0]);
            if len > 15 && starts(to, b"/memfd:god-exec") {
                // Без `pread` из `sys`: ей нужна errno, а libc здесь нет. Место в файле — ноль при любом порядке аргументов.
                let len = call(SYS_pread64, [fd, to as usize, 2 * 4096, 0, 0, 0]);
                call(SYS_close, [fd, 0, 0, 0, 0, 0]);
                return (len > 0).then_some(len as usize);
            }
        }
        None
    }
}

unsafe fn starts(mut s: Str, head: &[u8]) -> bool {
    for &b in head {
        if unsafe { *s } != b {
            return false;
        }
        s = unsafe { s.add(1) };
    }
    true
}

/// Joins the parts into a C string at `to` and returns the place after it.
unsafe fn join(mut to: *mut u8, parts: &[&[u8]]) -> *mut u8 {
    for &b in parts.iter().copied().flatten().chain(b"\0") {
        unsafe {
            // Volatile: otherwise the loop becomes a call of memcpy, which is not here.
            to.write_volatile(b);
            to = to.add(1);
        }
    }
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn launch(stack: *const usize) -> ! {
    const DIR: &[u8] = b"/libexec/god-arch-bin/";
    const SHIM: &[u8] = b"/libexec/god-fhs/";
    unsafe {
        let argc = *stack;
        let argv = stack.add(1) as *const Str;
        let envp = argv.add(argc + 1);
        let mut envc = 0;
        while !(*envp.add(envc)).is_null() {
            envc += 1;
        }
        // Room for the pointers, the path of this file and the four strings made of it.
        let pointers = (argc + 6 + envc + 3) * size_of::<Str>();
        let memory = call(SYS_mmap, [0, pointers + 8 * 4096, 3, 0x22, usize::MAX, 0]);
        if memory as usize > -4096isize as usize {
            fail(b"no memory");
        }
        let args = memory as *mut Str;
        let env = args.add(argc + 6);
        let exe = (memory as *mut u8).add(pointers);
        let len = call(SYS_readlinkat, [-100isize as usize, c"/proc/self/exe".as_ptr() as usize, exe as usize, 4000, 0, 0]);
        if len <= 0 {
            fail(b"cannot read /proc/self/exe");
        }
        let exe = core::slice::from_raw_parts(exe, len as usize);
        let mut aux = envp.add(envc + 1) as *const [usize; 2];
        let mut own = ptr::null();
        while (*aux)[0] != 0 {
            if (*aux)[0] == 31 {
                own = (*aux)[1] as Str;
            }
            aux = aux.add(1);
        }
        let text = exe.as_ptr().add(5 * 4096) as *mut u8;
        let noted = note(own, text);
        // Сравнение срезов стало бы вызовом memcmp, которого здесь нет.
        let find = |name: &[u8]| exe.windows(name.len()).rposition(|part| starts(part.as_ptr(), name));
        let Some(at) = find(DIR).or_else(|| find(SHIM)) else {
            fail(b"must be in $PREFIX/libexec/god-arch-bin");
        };
        let prefix = &exe[..at];
        let sh = exe.as_ptr().add(4096) as *mut u8;
        // Only Bash can give a program another `argv[0]`.
        let mut same = true;
        let (program, preload) = if noted.is_some() {
            let (mut last, mut end) = (text as Str, text as Str);
            while *end != 0 {
                if *end == b'/' {
                    last = end.add(1);
                }
                end = end.add(1);
            }
            let arg = end.add(1);
            let (mut a, mut b) = (last, arg);
            let mut slash = arg;
            while *slash != 0 {
                if *slash == b'/' {
                    b = slash.add(1);
                }
                slash = slash.add(1);
            }
            while *a != 0 && *a == *b {
                (a, b) = (a.add(1), b.add(1));
            }
            same = *arg == 0 || *a == *b;
            if !same {
                own = arg;
            }
            (text as Str, join(sh, &[prefix, if same { b"/bin/sh" } else { b"/bin/bash" }]))
        } else {
            let program = join(sh, &[prefix, b"/bin/sh"]);
            (program as Str, join(program, &[b"/usr/bin/", &exe[at + DIR.len()..]]))
        };
        join(preload, &[b"LD_PRELOAD=", prefix, b"/libexec/god-fhs/libfhs-bionic.so"]);

        let (code, zero) = if same { (c"exec \"$@\"", c"sh".as_ptr() as Str) } else { (c"exec -a \"$0\" \"$@\"", own) };
        let head = [c"sh".as_ptr() as Str, c"-c".as_ptr() as Str, code.as_ptr() as Str, zero, program];
        for (i, &arg) in head.iter().enumerate() {
            args.add(i).write_volatile(arg);
        }
        for i in 1..argc {
            args.add(head.len() + i - 1).write_volatile(*argv.add(i));
        }
        args.add(head.len() + argc.max(1) - 1).write_volatile(ptr::null());

        let mut n = 0;
        for i in 0..envc {
            let var = *envp.add(i);
            let ours: [&[u8]; 5] = [b"LD_PRELOAD=", b"LD_LIBRARY_PATH=", b"FHS_EXE=", b"FHS_TERMUX_EXEC=", b"FHS_ARCH="];
            if !ours.iter().any(|name| starts(var, name)) {
                env.add(n).write_volatile(var);
                n += 1;
            }
        }
        for var in [preload as Str, c"FHS_ARCH=1".as_ptr() as Str, ptr::null()] {
            env.add(n).write_volatile(var);
            n += 1;
        }
        call(SYS_execve, [sh as usize, args as usize, env as usize, 0, 0, 0]);
        fail(b"cannot start sh")
    }
}

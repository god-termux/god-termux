//! `god-arch-launch`: `bash`, `sh` and `git` of Arch for programs that bypass libc, such as those in Go.
//!
//! They start programs by a direct `execve`. The kernel then looks for the glibc loader in `/lib`,
//! which Android does not have. This file is static, so the kernel can run it by itself, with any
//! `LD_PRELOAD`. It is installed as `$PREFIX/libexec/god-arch-bin/NAME` and enters Arch the same way
//! as `garch run /usr/bin/NAME`.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::ptr;

type Str = *const u8;

global_asm!(".globl _start", "_start:", "mov x29, xzr", "mov x30, xzr", "mov x0, sp", "and sp, x0, #-16", "b launch");

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    fail(b"internal error")
}

#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() {}

fn call(nr: usize, a: [usize; 6]) -> isize {
    let ret: isize;
    unsafe {
        asm!("svc #0", in("x8") nr, inlateout("x0") a[0] as isize => ret, in("x1") a[1], in("x2") a[2],
            in("x3") a[3], in("x4") a[4], in("x5") a[5], options(nostack));
    }
    ret
}

fn fail(what: &[u8]) -> ! {
    for part in [&b"god-arch-launch: "[..], what, b"\n"] {
        call(64, [2, part.as_ptr() as usize, part.len(), 0, 0, 0]);
    }
    loop {
        call(94, [127, 0, 0, 0, 0, 0]);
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
        let memory = call(222, [0, pointers + 5 * 4096, 3, 0x22, usize::MAX, 0]);
        if memory <= 0 {
            fail(b"no memory");
        }
        let args = memory as *mut Str;
        let env = args.add(argc + 6);
        let exe = (memory as *mut u8).add(pointers);
        let len = call(78, [-100isize as usize, c"/proc/self/exe".as_ptr() as usize, exe as usize, 4000, 0, 0]);
        if len <= 0 {
            fail(b"cannot read /proc/self/exe");
        }
        let exe = core::slice::from_raw_parts(exe, len as usize);
        let Some(at) = exe.windows(DIR.len()).rposition(|part| part == DIR) else {
            fail(b"must be in $PREFIX/libexec/god-arch-bin");
        };
        let (prefix, name) = (&exe[..at], &exe[at + DIR.len()..]);

        let sh = exe.as_ptr().add(4096) as *mut u8;
        let program = join(sh, &[prefix, b"/bin/sh"]);
        let preload = join(program, &[b"/usr/bin/", name]);
        join(preload, &[b"LD_PRELOAD=", prefix, b"/libexec/god-fhs/libfhs-bionic.so"]);

        let head = [c"sh".as_ptr() as Str, c"-c".as_ptr() as Str, c"exec \"$@\"".as_ptr() as Str, c"sh".as_ptr() as Str, program];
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
        call(221, [sh as usize, args as usize, env as usize, 0, 0, 0]);
        fail(b"cannot start sh")
    }
}

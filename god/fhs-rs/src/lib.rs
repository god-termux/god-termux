//! `libfhs-bionic.so` / `libfhs-glibc.so` — Rust `#![no_std]` LD_PRELOAD shim for god-termux.
//!
//! Build twice from the same crate:
//! - Default features -> `libfhs-bionic.so` (Android Bionic ABI)
//! - `--features glibc` -> `libfhs-glibc.so` (Arch/Termux glibc ABI)
#![no_std]

#[path = "sys.rs"]
pub mod sys;
#[path = "fast.rs"]
pub mod fast;
#[path = "fhsmap.rs"]
pub mod fhsmap;
#[path = "cache.rs"]
pub mod cache;
#[path = "arch_loader.rs"]
pub mod arch_loader;
#[path = "exec.rs"]
pub mod exec;

#[cfg(not(feature = "glibc"))]
#[path = "bionic_io.rs"]
pub mod bionic_io;

#[cfg(feature = "glibc")]
#[path = "glibc_io.rs"]
pub mod glibc_io;
#[cfg(feature = "glibc")]
#[path = "glibc_fs.rs"]
pub mod glibc_fs;
#[cfg(feature = "glibc")]
#[path = "proc.rs"]
pub mod proc;

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    unsafe {
        sys::raw_syscall6(sys::SYS_exit_group, 127, 0, 0, 0, 0, 0);
    }
    loop {}
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() {}

extern "C" fn fhs_ctor() {
    unsafe {
        fhsmap::fhs_arch_init();
        fast::fhs_fast_init();
        exec::exec_init();
        #[cfg(not(feature = "glibc"))]
        bionic_io::bionic_io_init();
        #[cfg(feature = "glibc")]
        glibc_io::fhs_sigsys_init();
    }
}

#[unsafe(link_section = ".init_array")]
#[used]
static FHS_INIT_ARRAY: extern "C" fn() = fhs_ctor;

#!/usr/bin/env python3
"""Head-to-head interleaved benchmark: C shim (god/fhs) vs Rust shim (god-fhs-rs)."""
import os
import pathlib
import statistics
import subprocess
import tempfile
import time

repo = pathlib.Path(__file__).resolve().parents[3]
rs_dir = pathlib.Path(__file__).resolve().parents[1]
prefix = pathlib.Path(os.environ["PREFIX"])
cache_dir = prefix.parents[1] / "cache"
gcc = prefix / "glibc/bin/aarch64-linux-gnu-gcc"
env0 = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_", "GARCH_"))}

with tempfile.TemporaryDirectory(prefix="fhs-bench-", dir=cache_dir) as tmp:
    root = pathlib.Path(tmp)
    c_bin = root / "c"
    r_bin = root / "rust"
    c_bin.mkdir()
    r_bin.mkdir()

    # Build C artifacts (-O2, same flags as build-local.sh)
    fhs_c = repo / "god/fhs"
    subprocess.run(["clang", "-O2", "-w", str(fhs_c / "fhs-run.c"), "-o", str(c_bin / "fhs-run")], check=True)
    subprocess.run(["clang", "-O2", "-w", "-shared", "-fPIC", str(fhs_c / "fhs.c"), "-ldl", "-o", str(c_bin / "libfhs-bionic.so")], check=True)
    genv = dict(os.environ, PATH=f"{gcc.parent}:{os.environ['PATH']}")
    subprocess.run(
        [str(gcc), "-O2", "-w", "-shared", "-fPIC", "-DGLIBC_BUILD", "-fuse-ld=bfd", str(fhs_c / "fhs.c"), "-ldl", "-o", str(c_bin / "libfhs-glibc.so")],
        check=True,
        env=genv,
    )

    # Build Rust artifacts
    subprocess.run([str(rs_dir / "build.sh"), str(r_bin)], check=True)

    # 1. Pure fmap benchmark (100,000 calls x 5 rounds per mode)
    subprocess.run(["clang", "-O2", "-I", str(fhs_c), str(repo / "god/tests/fhs/cache.c"), "-o", str(c_bin / "fmap_bench")], check=True)
    rs_fmap = root / "fmap_bench.rs"
    rs_fmap.write_text(f'''#![no_std]
#![no_main]
#[path = "{rs_dir}/src/sys.rs"] mod sys;
#[path = "{rs_dir}/src/fast.rs"] mod fast;
#[path = "{rs_dir}/src/fhsmap.rs"] mod fhsmap;
use core::ffi::{{c_char, c_int}};
#[panic_handler] fn ph(_: &core::panic::PanicInfo) -> ! {{ loop {{}} }}
#[unsafe(no_mangle)] pub extern "C" fn rust_eh_personality() {{}}
unsafe extern "C" {{
    fn clock_gettime(clk: c_int, tp: *mut sys::timespec) -> c_int;
    fn printf(fmt: *const c_char, ...) -> c_int;
    fn snprintf(s: *mut c_char, n: usize, fmt: *const c_char, ...) -> c_int;
}}
fn seconds() -> f64 {{
    let mut t = sys::timespec {{ tv_sec: 0, tv_nsec: 0 }};
    unsafe {{ clock_gettime(1, &mut t) }};
    (t.tv_sec as f64) + (t.tv_nsec as f64) * 1e-9
}}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn main() -> c_int {{
    unsafe {{ fhsmap::fhs_arch_init() }};
    let mut paths = [[0 as c_char; 320]; 16];
    let mut out = [0 as c_char; 4096];
    let mut checksum: u32 = 0;
    let names = [c"repeat".as_ptr(), c"round_robin".as_ptr(), c"long_repeat".as_ptr(), c"passthrough".as_ptr()];
    for mode in 0..4 {{
        for i in 0..16 {{
            let p = paths[i].as_mut_ptr();
            if mode == 0 {{ unsafe {{ core::ptr::copy_nonoverlapping(b"/usr/bin/sh\\0".as_ptr(), p as *mut u8, 12) }}; }}
            if mode == 1 {{ unsafe {{ snprintf(p, 320, c"/usr/share/fhs-cache-benchmark-%d".as_ptr(), i as c_int) }}; }}
            if mode == 2 {{
                unsafe {{
                    core::ptr::copy_nonoverlapping(b"/usr/share/".as_ptr(), p as *mut u8, 11);
                    core::ptr::write_bytes((p as *mut u8).add(11), b'a', 250);
                    *(p as *mut u8).add(261) = 0;
                }}
            }}
            if mode == 3 {{ unsafe {{ snprintf(p, 320, c"/data/data/com.termux/files/home/test-%d".as_ptr(), i as c_int) }}; }}
        }}
        for _ in 0..5 {{
            for i in 0..16 {{ unsafe {{ fhsmap::fmap(paths[i].as_ptr(), out.as_mut_ptr()) }}; }}
            let start = seconds();
            for i in 0..100000usize {{
                let inp = core::hint::black_box(paths[i & 15].as_ptr());
                let r = unsafe {{ fhsmap::fmap(inp, out.as_mut_ptr()) }};
                checksum = checksum.wrapping_add(unsafe {{ core::ptr::read_volatile(r as *const u8) }} as u32);
            }}
            unsafe {{ printf(c"%s %.9f\\n".as_ptr(), names[mode], seconds() - start) }};
        }}
    }}
    core::hint::black_box(checksum);
    0
}}
''')
    subprocess.run(
        ["rustc", "--edition=2024", "-C", "opt-level=2", "-C", "panic=abort", "-C", "codegen-units=1", "-C", "linker=clang", "-C", "link-arg=-lc",
         str(rs_fmap), "-o", str(r_bin / "fmap_bench")],
        check=True,
    )

    fmap_res = {"c": {}, "rust": {}}
    for variant, bdir in [("c", c_bin), ("rust", r_bin), ("rust", r_bin), ("c", c_bin)] * 2:
        out = subprocess.check_output(["/system/bin/linker64", str(bdir / "fmap_bench")], env=env0, text=True)
        for line in out.splitlines():
            k, v = line.split()
            if k in ("repeat", "round_robin", "long_repeat", "passthrough"):
                fmap_res[variant].setdefault(k, []).append(float(v) / 100000.0 * 1e9)
    print("=== 1. Pure fmap() path translation (ns per call, median) ===")
    for k in ("repeat", "round_robin", "long_repeat", "passthrough"):
        mc, mr = statistics.median(fmap_res["c"][k]), statistics.median(fmap_res["rust"][k])
        print(f"  {k:14s}: C={mc:6.1f} ns | Rust={mr:6.1f} ns | speedup = {mc/mr:.2f}x")

    # 2. Supervisor raw syscall benchmark (sup.c, n=800 interleaved)
    subprocess.run(["clang", "-O2", str(repo / "god/tests/fhs/sup.c"), "-o", str(root / "sup_load")], check=True)
    sup_res = {"c": {}, "rust": {}}
    N = 800
    for variant, bdir in [("c", c_bin), ("rust", r_bin), ("rust", r_bin), ("c", c_bin)]:
        out = subprocess.check_output(["/system/bin/linker64", str(bdir / "fhs-run"), str(root / "sup_load"), str(N)], env=env0, text=True)
        for line in out.splitlines():
            k, v = line.split()
            if k != "ok":
                sup_res[variant].setdefault(k, []).append(float(v) / N * 1e6)
    print("\n=== 2. Seccomp supervisor fhs-run (us per intercepted syscall, median) ===", flush=True)
    for k in ("stat_mapped", "stat_passthrough", "stat_relative", "open_mapped", "stat_many_missing"):
        mc, mr = statistics.median(sup_res["c"][k]), statistics.median(sup_res["rust"][k])
        print(f"  {k:18s}: C={mc:6.2f} us | Rust={mr:6.2f} us | speedup = {mc/mr:.2f}x", flush=True)

    # 3. glibc LD_PRELOAD hooks (direct & under ABI 2 fast-path trampoline)
    gbench_c = root / "gbench.c"
    gbench_c.write_text('''
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
static double sec(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec * 1e-9; }
int main(void) {
  struct stat st; int N = 10000; long ok = 0;
  double t = sec();
  for (int i = 0; i < N; i++) ok += stat("/usr/bin/sh", &st) == 0;
  printf("glibc_stat %.9f\\n", sec() - t);
  t = sec();
  for (int i = 0; i < N; i++) { int fd = open("/usr/bin/sh", O_RDONLY | O_CLOEXEC); if (fd >= 0) { ok++; close(fd); } }
  printf("glibc_open %.9f\\n", sec() - t);
  return ok != 2 * N;
}
''')
    subprocess.run([str(gcc), "-O2", "-fuse-ld=bfd", str(gbench_c), "-o", str(root / "gbench")], check=True, env=genv)
    gb_res = {"c_plain": {}, "rust_plain": {}, "c_fast": {}, "rust_fast": {}}
    for _ in range(4):
        for label, bdir, use_sup in [("c_plain", c_bin, False), ("rust_plain", r_bin, False), ("c_fast", c_bin, True), ("rust_fast", r_bin, True)]:
            ldso = str(prefix / "glibc/lib/ld-linux-aarch64.so.1")
            libpath = str(prefix / "glibc/lib")
            if use_sup:
                cmd = ["/system/bin/linker64", str(bdir / "fhs-run"), "/system/bin/env", f"LD_PRELOAD={bdir}/libfhs-glibc.so",
                       ldso, "--library-path", libpath, str(root / "gbench")]
            else:
                cmd = ["/system/bin/env", f"LD_PRELOAD={bdir}/libfhs-glibc.so",
                       ldso, "--library-path", libpath, str(root / "gbench")]
            out = subprocess.check_output(cmd, env=env0, text=True)
            for line in out.splitlines():
                k, v = line.split()
                gb_res[label].setdefault(k, []).append(float(v) / 10000.0 * 1e6)
    print("\n=== 3. glibc LD_PRELOAD hooks (us per call, median) ===", flush=True)
    for mode, c_k, r_k in [("Direct (no supervisor)", "c_plain", "rust_plain"), ("Under fhs-run (ABI 2 fast-path)", "c_fast", "rust_fast")]:
        print(f"  [{mode}]")
        for k in ("glibc_stat", "glibc_open"):
            mc, mr = statistics.median(gb_res[c_k][k]), statistics.median(gb_res[r_k][k])
            print(f"    {k:12s}: C={mc:6.3f} us | Rust={mr:6.3f} us | speedup = {mc/mr:.2f}x", flush=True)

    # 4. Real shell + process spawn workload (with self-contained FHS_PFX so spawned children load the matching shim)
    c_pfx, r_pfx = root / "cp", root / "rp"
    for pfx in (c_pfx, r_pfx):
        (pfx / "libexec/god-fhs").mkdir(parents=True)
        (pfx / "bin").symlink_to(prefix / "bin")
        (pfx / "lib").symlink_to(prefix / "lib")
        (pfx / "tmp").mkdir()
    subprocess.run(["clang", "-O2", "-w", f'-DPFX="{c_pfx}"', str(fhs_c / "fhs-run.c"), "-o", str(c_pfx / "libexec/god-fhs/fhs-run")], check=True)
    subprocess.run(["clang", "-O2", "-w", "-shared", "-fPIC", f'-DPFX="{c_pfx}"', str(fhs_c / "fhs.c"), "-ldl", "-o", str(c_pfx / "libexec/god-fhs/libfhs-bionic.so")], check=True)
    subprocess.run([str(rs_dir / "build.sh"), str(r_pfx / "libexec/god-fhs")], env=dict(os.environ, FHS_PFX=str(r_pfx)), check=True)

    sh_res = {"c": [], "rust": []}
    spawn_res = {"c": [], "rust": []}
    spawn_c = root / "spawnb.c"
    spawn_c.write_text('''
#include <spawn.h>
#include <stdio.h>
#include <sys/wait.h>
#include <time.h>
extern char** environ;
static double sec(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec * 1e-9; }
int main(void) {
  char* av[] = {"true", 0}; double t = sec();
  for (int i = 0; i < 60; i++) { pid_t p; if (posix_spawn(&p, "/usr/bin/true", 0, 0, av, environ)) return 1; int s = 0; if (waitpid(p, &s, 0) < 0 || s != 0) return 2; }
  printf("%.9f\\n", sec() - t);
  return 0;
}
''')
    subprocess.run(["clang", "-O2", str(spawn_c), "-o", str(root / "spawnb")], check=True)
    for variant, pfx in [("c", c_pfx), ("rust", r_pfx), ("rust", r_pfx), ("c", c_pfx), ("c", c_pfx), ("rust", r_pfx)]:
        t0 = time.perf_counter()
        subprocess.run(
            ["/system/bin/linker64", str(pfx / "libexec/god-fhs/fhs-run"), str(prefix / "bin/sh"), "-c", "ls -l /usr/bin >/dev/null"],
            env=env0,
            check=True,
        )
        sh_res[variant].append(time.perf_counter() - t0)
        out = subprocess.check_output(
            ["/system/bin/linker64", "/system/bin/env", f"LD_PRELOAD={pfx}/libexec/god-fhs/libfhs-bionic.so", str(root / "spawnb")],
            env=env0,
            text=True,
        )
        spawn_res[variant].append(float(out.strip()) / 60.0 * 1e3)
    print("\n=== 4. End-to-end workloads (median) ===", flush=True)
    mc_ls, mr_ls = statistics.median(sh_res["c"]), statistics.median(sh_res["rust"])
    print(f"  ls -l /usr/bin under fhs-run   : C={mc_ls:.3f} s  | Rust={mr_ls:.3f} s  | speedup = {mc_ls/mr_ls:.2f}x")
    mc_sp, mr_sp = statistics.median(spawn_res["c"]), statistics.median(spawn_res["rust"])
    print(f"  posix_spawn(/usr/bin/true)+wait: C={mc_sp:.3f} ms | Rust={mr_sp:.3f} ms | speedup = {mc_sp/mr_sp:.2f}x")

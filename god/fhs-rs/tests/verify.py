#!/usr/bin/env python3
"""Comprehensive empirical verification suite for god-fhs-rs against god-termux's C test suite."""
from pathlib import Path
import errno
import hashlib
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent.parent
BUILD_SH = HERE / "build.sh"
GOD_REPO = HERE.parents[1]
TESTS = GOD_REPO / "god/tests/fhs"
PREFIX = Path(os.environ["PREFIX"])
CACHE_DIR = PREFIX.parents[1] / "cache"
GCC = PREFIX / "glibc/bin/aarch64-linux-gnu-gcc"


def build_rust_shim(out_dir: Path, pfx: Path, vm_default: str = "1"):
    env = dict(os.environ, FHS_PFX=str(pfx), FHS_VM_DEFAULT=vm_default)
    subprocess.run([str(BUILD_SH), str(out_dir)], env=env, check=True)


def test_paths():
    print("=== [1/5] Testing fmap path mapping (612+ paths x 2 modes, 0 disk probes) ===")
    clean_env = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_", "GARCH_"))}

    def expected_map(prefix, path, arch):
        given, path = path, re.sub("^/+", "/", path)
        result = mapped_map(prefix, path, arch)
        return given if result == path else result

    def mapped_map(prefix, path, arch):
        first = path.split("/")[1:3] if path.startswith("/dev/") else path.split("/")[1:2]
        if not path.startswith("/"):
            return path
        if arch and (path == "/" or first[0] in ("srv", "run") or first == ["dev", "shm"]):
            return prefix + "/arch" + path
        if first[0] not in ("usr", "bin", "sbin", "lib", "lib64", "etc", "tmp", "var", "opt"):
            return path
        if arch:
            result = prefix + "/arch" + path
        else:
            tail = path[4:] if first == ["usr"] else path
            head, sep, rest = tail[1:].partition("/")
            head = {"sbin": "bin", "lib64": "lib"}.get(head, head)
            result = prefix + ("/" + head + sep + rest if tail else "")
        # Too long for the guest: the kernel refuses the path as it is.
        return result if len(result) < 4096 else path

    with tempfile.TemporaryDirectory(prefix="rs-paths-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        build_rust_shim(root / "dist", root)
        # Build a tiny Rust probe binary that calls fhsmap::fmap directly over the exact same test set as paths.c
        probe_rs = root / "probe.rs"
        probe_rs.write_text(f'''#![no_std]
#![no_main]
#[path = "{HERE}/src/sys.rs"] mod sys;
#[path = "{HERE}/src/fast.rs"] mod fast;
#[path = "{HERE}/src/fhsmap.rs"] mod fhsmap;
use core::ffi::{{c_char, c_int}};
#[panic_handler] fn ph(_: &core::panic::PanicInfo) -> ! {{ loop {{}} }}
#[unsafe(no_mangle)] pub extern "C" fn rust_eh_personality() {{}}
unsafe extern "C" {{ fn printf(fmt: *const c_char, ...) -> c_int; fn sprintf(s: *mut c_char, fmt: *const c_char, ...) -> c_int; }}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn main() -> c_int {{
    unsafe {{ fhsmap::fhs_arch_init() }};
    let fixed: &[&[u8]] = &[
        b"relative\\0", b"\\0", b"/\\0", b"//\\0", b"//usr/bin/sh\\0", b"///etc/passwd\\0", b"//data/a\\0", b"//usr\\0", b"/proc/self/exe\\0", b"/system/bin/sh\\0", b"/data/a\\0", b"/unknown/a\\0",
        b"/dev\\0", b"/dev/null\\0", b"/dev/shm\\0", b"/dev/shm/\\0", b"/dev/shm/.org.chromium.x\\0", b"/dev/shmx/a\\0",
        b"/usr/bin/sh\\0", b"/bin/sh\\0", b"/usr/lib/libc.so.6\\0", b"/lib64/libc.so.6\\0", b"/usr/share/mime\\0", b"/etc/passwd\\0",
        b"/tmp\\0", b"/var/lib/dpkg/status\\0", b"/opt/missing-fhs-test\\0", b"/usr/missing-fhs-test\\0",
        b"/usr/bin/aarch64-linux-gnu-c++\\0", b"/bin/aarch64-linux-gnu-c++\\0", b"/usr/sbin/aarch64-linux-gnu-c++\\0", b"/sbin/sh\\0", b"/usr/sbin/missing-fhs-test\\0",
        b"/usr/lib/GraphicsMagick-1.3.49\\0", b"/lib/GraphicsMagick-1.3.49\\0", b"/usr/lib64/GraphicsMagick-1.3.49\\0", b"/lib64/missing-fhs-test\\0",
        b"/usr/bin/X11\\0", b"/lib/ld-linux-aarch64.so.1\\0", b"/etc/X11\\0", b"/usr/share/gcc-14.2.1\\0",
        b"/usr\\0", b"/usr/\\0", b"/lib\\0", b"/lib/\\0", b"/lib64\\0", b"/bin\\0", b"/bin/\\0", b"/sbin\\0", b"/var\\0", b"/opt\\0", b"/etc\\0", b"/usr/lib\\0", b"/usr/lib/\\0", b"/usr/bin/\\0",
        b"/usr/libexec\\0", b"/usr/libexec/missing-fhs-test\\0", b"/usr/local/bin/missing-fhs-test\\0", b"/usr/binx/sh\\0", b"/usr/lib64x\\0", b"/usr/libx/a\\0",
        b"/libx\\0", b"/binx/sh\\0", b"/sbinx\\0", b"/etcx\\0", b"/tmpx\\0", b"/varx\\0", b"/optx\\0", b"/usrx/bin/sh\\0", b"/tmp/missing-fhs-test\\0",
        b"/etc/missing-fhs-dir/file\\0", b"/etc/X11/missing-fhs-file\\0", b"/usr/bin/missing-fhs-file\\0", b"/usr/lib/missing-fhs-dir/file\\0",
    ];
    let mut out = [0 as c_char; 4096];
    for &p in fixed {{
        let m = unsafe {{ fhsmap::fmap(p.as_ptr() as *const c_char, out.as_mut_ptr()) }};
        unsafe {{ printf(c"%s\\t%s\\n".as_ptr(), p.as_ptr(), m) }};
    }}
    let heads: &[&[u8]] = &[b"/usr/", b"/usr/bin/", b"/usr/lib64/", b"/lib/", b"/etc/", b"/tmp/"];
    let sizes: &[usize] = &[505, 3990, 4020, 4040, 4060, 4095];
    let mut q = [0u8; 4096];
    for &h in heads {{
        for &sz in sizes {{
            q[..h.len()].copy_from_slice(h);
            for b in &mut q[h.len()..sz] {{ *b = b'x'; }}
            q[sz] = 0;
            let m = unsafe {{ fhsmap::fmap(q.as_ptr() as *const c_char, out.as_mut_ptr()) }};
            unsafe {{ printf(c"%s\\t%s\\n".as_ptr(), q.as_ptr(), m) }};
        }}
    }}
    let mut changing = [0 as c_char; 128];
    for i in 0..512i32 {{
        unsafe {{
            sprintf(changing.as_mut_ptr(), c"/usr/share/fhs-test-%d".as_ptr(), i);
            let m = fhsmap::fmap(changing.as_ptr(), out.as_mut_ptr());
            printf(c"%s\\t%s\\n".as_ptr(), changing.as_ptr(), m);
        }}
    }}
    0
}}
''')
        probe = root / "paths_probe"
        subprocess.run(
            ["rustc", "--edition=2024", "-O", "-C", "panic=abort", "-C", "linker=clang", "-C", "link-arg=-lc",
             str(probe_rs), "-o", str(probe)],
            env=dict(os.environ, FHS_PFX=str(root)),
            check=True,
        )
        for mode in ("0", "1"):
            lines = subprocess.check_output(
                ["/system/bin/linker64", str(probe)],
                text=True,
                env=clean_env | {"FHS_ARCH": mode},
            ).splitlines()
            assert len(lines) > 600
            for line in lines:
                path, actual = line.split("\t")
                exp = expected_map(tmp, path, mode == "1")
                assert actual == exp, f"mode={mode} path={path[:80]!r} actual={actual[:80]!r} exp={exp[:80]!r}"
            print(f"  PASS: {len(lines)} paths matched with FHS_ARCH={mode}")


def test_supops():
    print("=== [2/5] Testing fhs-run seccomp supervisor (supops.c == supops.expected, vm_readv + /proc/PID/mem) ===")
    clean_env = {k: v for k, v in os.environ.items() if k not in ("LD_PRELOAD", "FHS_TRACE", "FHS_ARCH", "FHS_SUP")}
    expected = (TESTS / "supops.expected").read_text()
    with tempfile.TemporaryDirectory(prefix="rs-sup-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        build_rust_shim(root / "vm", PREFIX, vm_default="1")
        build_rust_shim(root / "fallback", PREFIX, vm_default="0")
        ops = root / "ops"
        subprocess.run(["clang", "-O2", "-w", str(TESTS / "supops.c"), "-o", str(ops)], check=True)
        for variant in ("vm", "fallback"):
            with tempfile.TemporaryDirectory(prefix="rs-supops-", dir=PREFIX / "tmp") as scratch:
                run = subprocess.run(
                    ["/system/bin/linker64", str(root / variant / "fhs-run"), str(ops), "/tmp/" + Path(scratch).name],
                    env=clean_env,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )
                assert run.returncode == 0, (variant, run.returncode, run.stderr)
                assert run.stdout == expected, f"{variant} mismatch:\n" + "\n".join(
                    f"  got: {a!r}\n  exp: {b!r}"
                    for a, b in zip(run.stdout.splitlines(), expected.splitlines())
                    if a != b
                )
                assert not list(Path(scratch).iterdir()), f"{variant}: scratch not empty"
            print(f"  PASS: {variant} matched all {len(expected.splitlines())} lines of supops.expected")


def test_sigsys():
    print("=== [3/5] Testing SIGSYS -> ENOSYS in libfhs-glibc.so ===")
    if not GCC.exists():
        print("  SKIP: glibc gcc not installed")
        return
    genv = dict(os.environ, PATH=f"{GCC.parent}:{os.environ['PATH']}")
    genv.pop("LD_PRELOAD", None)
    genv.pop("FHS_TEST_REPLAY", None)

    with tempfile.TemporaryDirectory(prefix="rs-sigsys-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        build_rust_shim(root / "dist", PREFIX)
        lib = root / "dist/libfhs-glibc.so"
        sig_bin = root / "sigsys"
        subprocess.run([str(GCC), "-O1", "-fuse-ld=bfd", "-o", str(sig_bin), str(TESTS / "sigsys.c")], check=True, env=genv)

        def run(preload_lib, mode, **extra):
            cmd = ["/system/bin/linker64", str(PREFIX / "bin/env")]
            if preload_lib:
                cmd.append(f"LD_PRELOAD={preload_lib}")
            cmd += [f"{k}={v}" for k, v in extra.items()] + [str(sig_bin), mode]
            p = subprocess.run(cmd, env=genv, capture_output=True, text=True, timeout=30)
            return p.stdout + p.stderr

        out0 = run(None, "raw")
        trapped = "убит сигналом 31" in out0
        if not trapped:
            assert "errno=0 (ok)" in out0 and "код 0" in out0, out0
            genv["FHS_TEST_REPLAY"] = "1"
            assert "SIGSYS default" in run(None, "raw")

        out1 = run(lib, "raw", FHS_SIGSYS_LOG=1)
        assert "errno=38" in out1 and "завершился сам, код 0" in out1, out1
        assert "openat fallback -> " in out1 and "openat fallback -> -" not in out1, out1
        assert "fhs: SIGSYS syscall 437 -> ENOSYS" in out1, out1
        print("  PASS: openat2 -> ENOSYS (38), fallback openat works, FHS_SIGSYS_LOG logs syscall 437")

        out2 = run(lib, "crash")
        assert "APP-обработчик" not in out2 and "errno=38" in out2 and "завершился сам, код 0" in out2, out2
        print("  PASS: application sigaction(SIGSYS) suppressed cleanly")

        out = run(lib, "blocked")
        assert "errno=38" in out and "завершился сам, код 0" in out, out
        print("  PASS: SIGSYS stays unblocked when the program blocks all signals")

        out3 = run(lib, "raw", FHS_SIGSYS=0)
        exp = "убит сигналом 31" if trapped else "SIGSYS default"
        assert exp in out3, out3
        print("  PASS: FHS_SIGSYS=0 preserves system default SIGSYS disposition")


def test_exec():
    print("=== [4/5] Testing exec/spawn/shebang/termux-exec/Arch glibc transitions (exec.py parity) ===")
    installed = Path(os.environ.get("GODTTY_TEST_TERMUX_EXEC", PREFIX / "lib/libtermux-exec-ld-preload.so"))
    with tempfile.TemporaryDirectory(prefix="rs-exec-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        shim_dir = root / "libexec/god-fhs"
        shim_dir.mkdir(parents=True)
        build_rust_shim(shim_dir, root)
        shim = shim_dir / "libfhs-bionic.so"
        probe = root / "bin/probe"
        probe.parent.mkdir()
        subprocess.run(["clang", "-O2", str(TESTS / "exec.c"), "-o", str(probe)], check=True)
        (root / "lib").mkdir()
        tre = root / "lib" / installed.name
        shutil.copy(installed, tre)
        shutil.copy(PREFIX / "bin/sh", root / "bin/sh")

        script = root / "script"
        script.write_text('#! /usr/bin/sh  \n[ "$1" = child ] && echo ran\n')
        script.chmod(0o700)
        blocked = root / "blocked"
        blocked.write_text("#!/bin/sh\necho should-not-run\n")
        blocked.chmod(0o600)
        loop = root / "loop"
        loop.write_text(f"#!{loop}\n")
        loop.chmod(0o700)
        preload = f"{shim}:{tre}"

        def check(label, op, target, expected="", code=0, intercept=False, stdin=None, **extra):
            env = dict(
                PATH="/usr/bin",
                LD_PRELOAD=preload,
                FHS_NOCACHE="1",
                TERMUX_EXEC__LOG_LEVEL="2",
                PREFIX=str(PREFIX),
                HOME=tmp,
            )
            env.update(extra)
            p = subprocess.run(
                ["/system/bin/env", "-i", *(f"{k}={v}" for k, v in env.items()), str(probe), op, str(target)],
                cwd=probe.parent,
                stdin=stdin,
                capture_output=True,
                text=True,
                timeout=15,
            )
            calls = p.stderr.count("execve() intercepted")
            assert p.returncode == code and p.stdout.strip() == expected and (not intercept or calls == 1), (
                label,
                p.returncode,
                code,
                p.stdout,
                expected,
                calls,
                p.stderr[:300],
            )
            print(f"  PASS: {label}")

        check("termux-exec gets mapped ELF once", "exec", "/usr/bin/probe", preload + "||", intercept=True)
        check("execle uses same mapping", "execle", "/usr/bin/probe", preload + "||", intercept=True)
        check("no termux-exec installed", "exec", probe, f"{shim}||", LD_PRELOAD=str(shim))
        check("explicit opt-out keeps termux-exec", "exec", probe, f"{tre}||", FHS_OFF="1")
        check("explicit empty preload", "clear", probe, "||")
        check("no stale loader identity", "exec", probe, preload + "||", FHS_EXE="/old")
        check("spawn through virtual PATH", "spawnp", "probe", preload + "||")
        check("shebang with trailing spaces", "exec", script, "ran")
        check("non-executable script", "exec", blocked, code=errno.EACCES)
        check("non-executable via spawn", "spawn", blocked, code=errno.EACCES)
        check("recursive script", "exec", loop, code=errno.ELOOP)
        check("missing PATH entry", "execvp", "not-there", code=errno.ENOENT)
        check("deduplicate preload", "exec", probe, preload + "||", LD_PRELOAD=f"{preload}:{tre}:{shim}")
        check("PATH preserves EACCES", "execvp", "blocked", code=errno.EACCES, PATH=f"{root}:/missing")
        check("empty PATH component", "spawnp", "probe", preload + "||", PATH=":/missing")

        sys_script = root / "system-sh"
        sys_script.write_text('#!/system/bin/sh\necho "$LD_PRELOAD|$FHS_EXE|$LD_LIBRARY_PATH"\n')
        sys_script.chmod(0o700)
        check("clean Android shell", "exec", sys_script, "||", FHS_EXE="/old", LD_LIBRARY_PATH="/old")

        if GCC.exists():
            genv = dict(os.environ, PATH=f"{GCC.parent}:{os.environ['PATH']}")
            arch_lib = root / "arch/usr/lib"
            arch_lib.mkdir(parents=True)
            source = Path(os.environ.get("GODTTY_TEST_ARCH_LIB", PREFIX / "glibc/lib"))
            runtime = root / "var/lib/garch/runtime"
            runtime.parent.mkdir(parents=True)
            for name in ("ld-linux-aarch64.so.1", "libc.so.6"):
                shutil.copy(source / name, arch_lib / name)
            shutil.copytree(arch_lib, runtime)

            runner = shim_dir / "fhs-run"
            loader = runtime / "ld-linux-aarch64.so.1"
            old = loader.read_bytes()
            original = arch_lib / loader.name
            original.write_bytes(b"not an ELF")
            assert subprocess.run([str(runner), "--prepare-arch-loader"], capture_output=True).returncode != 0
            assert loader.read_bytes() == old
            shutil.copy(source / loader.name, original)
            print("  PASS: --prepare-arch-loader rejects invalid ELF without corrupting runtime")

            lib = shim_dir / "libfhs-glibc.so"
            gprobe = root / "bin/glibc-probe"
            subprocess.run(
                [str(GCC), "-O2", "-pthread", "-fuse-ld=bfd", "-Wl,--dynamic-linker=/lib/ld-linux-aarch64.so.1",
                 str(TESTS / "exec.c"), "-o", str(gprobe)],
                env=genv,
                check=True,
            )
            check("glibc gets only its own shim", "exec", gprobe, f"{lib}|{gprobe}|")
            check("glibc back to Bionic", "exec", gprobe, preload + "||", RETURN_TO=str(probe))
            check("glibc does not add absent termux-exec", "exec", gprobe, f"{shim}||", RETURN_TO=str(probe), LD_PRELOAD=str(shim))
            check("direct Linux ELF uses Arch loader and libc", "exec", gprobe, "1|1|1", SHOW_ARCH_LIBC="1", CHILD_LIBS=str(PREFIX / "glibc/lib"))
            check("Arch spawn uses same pair", "spawn", gprobe, "1|1|1", FHS_ARCH="1", SHOW_ARCH_LIBC="1")
            check("Arch child processes and threads", "exec", gprobe, "fork and pthread OK", CHECK_ARCH_THREADS="1")
            master, slave = os.openpty()
            try:
                check("Arch line editing on real PTY", "exec", gprobe, "tty OK", stdin=slave, CHECK_ARCH_TTY="1")
            finally:
                os.close(slave)
                os.close(master)
            # perl keeps libperl.so in a folder named only by DT_RUNPATH.
            private = arch_lib / "private-test"
            private.mkdir()
            (root / "priv.c").write_text("int priv(void) { return 7; }\n")
            (root / "useprivate.c").write_text(
                '#include <stdio.h>\nint priv(void);\nint main(void) { printf("private %d\\n", priv()); }\n')
            subprocess.run([str(GCC), "-shared", "-fPIC", "-fuse-ld=bfd", str(root / "priv.c"),
                            "-o", str(private / "libpriv.so")], env=genv, check=True)
            for tag, flag in [("DT_RUNPATH", "--enable-new-dtags"), ("DT_RPATH", "--disable-new-dtags")]:
                out = root / "bin/useprivate"
                subprocess.run([str(GCC), "-fuse-ld=bfd", str(root / "useprivate.c"), str(private / "libpriv.so"),
                                f"-Wl,{flag},-rpath,/usr/lib/private-test,--dynamic-linker=/lib/ld-linux-aarch64.so.1",
                                "-o", str(out)], env=genv, check=True)
                check(f"private library folder from {tag}", "exec", out, "private 7")

            # libpulse finds libpulsecommon the same way, and the program itself names no folder.
            (root / "mid.c").write_text("int priv(void);\nint mid(void) { return priv(); }\n")
            (root / "usemid.c").write_text(
                '#include <stdio.h>\nint mid(void);\nint main(void) { printf("mid %d\\n", mid()); }\n')
            subprocess.run([str(GCC), "-shared", "-fPIC", "-fuse-ld=bfd", str(root / "mid.c"), str(private / "libpriv.so"),
                            "-Wl,-rpath,$ORIGIN/x:/usr/lib/private-test/", "-o", str(arch_lib / "libmid.so")], env=genv, check=True)
            subprocess.run([str(GCC), "-fuse-ld=bfd", str(root / "usemid.c"), str(arch_lib / "libmid.so"),
                            f"-Wl,-rpath-link,{private},--dynamic-linker=/lib/ld-linux-aarch64.so.1",
                            "-o", str(root / "bin/usemid")], env=genv, check=True)
            # The loader itself may be Termux's, which needs no patch and is refused.
            subprocess.run([str(runner), "--prepare-arch-loader"], capture_output=True)
            listed = (root / "var/lib/garch/runtime/libdirs").read_text()
            assert listed == f":{root}/arch/usr/lib/private-test", listed
            check("private folder named by a library", "exec", root / "bin/usemid", "mid 7")

            # Chromium loads our libgbm.so.1 while the GPU is on, other programs keep the one of Arch.
            (root / "gbm.c").write_text("int gbm(void) { return OURS; }\n")
            (root / "usegbm.c").write_text(
                '#include <stdio.h>\nint gbm(void);\nint main(void) { printf("gbm %d\\n", gbm()); }\n')
            ours = root / "var/lib/garch/gpu/gbm"
            ours.mkdir(parents=True)
            for value, folder in ((0, arch_lib), (1, ours)):
                subprocess.run([str(GCC), "-shared", "-fPIC", "-fuse-ld=bfd", f"-DOURS={value}", "-Wl,-soname,libgbm.so.1",
                                str(root / "gbm.c"), "-o", str(folder / "libgbm.so.1")], env=genv, check=True)
            browser = arch_lib / "chromium/chromium"
            browser.parent.mkdir()
            for out in (browser, root / "bin/usegbm"):
                subprocess.run([str(GCC), "-fuse-ld=bfd", str(root / "usegbm.c"), str(arch_lib / "libgbm.so.1"),
                                "-Wl,--dynamic-linker=/lib/ld-linux-aarch64.so.1", "-o", str(out)], env=genv, check=True)
            check("no data file, not Chromium", "exec", browser, "gbm 0")
            (browser.parent / "icudtl.dat").touch()
            check("Chromium gets our libgbm", "exec", browser, "gbm 1")
            check("other programs do not", "exec", root / "bin/usegbm", "gbm 0")
            (ours / "libgbm.so.1").unlink()
            check("GPU off", "exec", browser, "gbm 0")

            gprobe.chmod(0o600)
            check("glibc executable permission", "exec", gprobe, code=errno.EACCES)


def test_fast():
    print("=== [5/5] Testing ABI 2 fast-path trampoline, signal safety (sigops.c), and dpkg+nolink ===")
    env0 = {
        k: v
        for k, v in os.environ.items()
        if k not in ("LD_PRELOAD", "FHS_TRACE", "FHS_ARCH", "FHS_SUP", "FHS_FAST_ABI", "FHS_FAST_OFF", "FHS_SUP_ACCT")
    }
    tracer = next(
        (line.split()[1] for line in Path("/proc/self/status").read_text().splitlines() if line.startswith("TracerPid:")),
        "0",
    )
    try:
        nested = Path(f"/proc/{tracer}/comm").read_text().strip() == "proot"
    except OSError:
        nested = False
    env0.pop("FHS_TEST_NESTED", None)
    if nested:
        print("  PRoot detected: comparing private FHS fixture (same as god/tests/fhs/fast.py)")
        env0["FHS_TEST_NESTED"] = "1"

    with tempfile.TemporaryDirectory(prefix="rs-fast-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        for tree in [root, root / "arch"]:
            for name in ["tmp", "etc", "var", "lib"]:
                (tree / name).mkdir(parents=True)
            bindir = tree / ("usr/bin" if tree != root else "bin")
            bindir.mkdir(parents=True)
            shutil.copy(PREFIX / "bin/sh", bindir / "sh")
            if tree != root:
                (tree / "bin").symlink_to("usr/bin")

        shim_dir = root / "libexec/god-fhs"
        shim_dir.mkdir(parents=True)
        build_rust_shim(shim_dir, root)

        fhs_run = shim_dir / "fhs-run"
        shim = str(shim_dir / "libfhs-bionic.so")
        gshim = str(shim_dir / "libfhs-glibc.so")
        nolink = str(shim_dir / "libfhs-nolink.so")
        stats = root / "stats"

        subprocess.run(["clang", "-O2", "-w", str(TESTS / "fastops.c"), "-o", str(root / "ops")], check=True)
        subprocess.run(["clang", "-O2", "-w", str(TESTS / "sigops.c"), "-o", str(root / "sigops")], check=True)
        if GCC.exists():
            genv = dict(os.environ, PATH=f"{GCC.parent}:{os.environ['PATH']}")
            subprocess.run([str(GCC), "-O2", "-w", "-fuse-ld=bfd", str(TESTS / "fastops.c"), "-o", str(root / "gops"), "-ldl"], check=True, env=genv)

        def supervised(command, preload, **extra):
            stats.unlink(missing_ok=True)
            started = time.perf_counter()
            run = subprocess.run(
                ["/system/bin/linker64", str(fhs_run), "/system/bin/env", "LD_PRELOAD=" + preload] + command,
                env=dict(
                    env0,
                    FHS_SUP_STATS=str(stats),
                    FHS_TEST_ROOT=str(root / "arch" if extra.get("FHS_ARCH") else root),
                    **extra,
                ),
                cwd=root,
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            elapsed = time.perf_counter() - started
            assert run.returncode == 0, (command[:2], preload, extra, run.returncode, run.stdout[-350:], run.stderr[-400:])
            for _ in range(100):
                if stats.exists() and stats.read_text().endswith("\n"):
                    break
                time.sleep(0.02)
            return run.stdout, int(stats.read_text().split("=")[1]), elapsed

        def scratch_dir(mode):
            return (root / "arch" if mode else root) / "tmp"

        for mode in ({}, {"FHS_ARCH": "1"}):
            out = {}
            for name, preload, extra in [
                ("supervisor only", "", {}),
                ("fast path", shim, {}),
                ("fast path off", shim, {"FHS_FAST_OFF": "1"}),
            ]:
                with tempfile.TemporaryDirectory(prefix="rs-fastops-", dir=scratch_dir(mode)) as scratch:
                    text, count, _ = supervised([str(root / "ops"), "/tmp/" + Path(scratch).name], preload, **mode, **extra)
                    out[name] = (text.replace(Path(scratch).name, "SCRATCH"), count)
                    assert not list(Path(scratch).iterdir())
            base = out["supervisor only"]
            assert len(base[0].splitlines()) > 90
            for name in ["fast path", "fast path off"]:
                assert out[name][0] == base[0], f"bionic {name} {mode} differs:\n" + "\n".join(
                    f"  {i}: {a!r} != {b!r}"
                    for i, (a, b) in enumerate(zip(base[0].splitlines(), out[name][0].splitlines()))
                    if a != b
                )
            assert out["fast path"][1] * 1.5 < base[1], (out["fast path"][1], base[1])
            print(
                f"  PASS: Bionic ({'Arch' if mode else 'normal'}): {len(base[0].splitlines())} lines identical; "
                f"intercepts: sup={base[1]}, fast={out['fast path'][1]}, off={out['fast path off'][1]}"
            )

        if GCC.exists():
            for mode in ({}, {"FHS_ARCH": "1"}):
                out = {}
                for name, extra in [("fast path", {}), ("fast path off", {"FHS_FAST_OFF": "1"})]:
                    with tempfile.TemporaryDirectory(prefix="rs-fastops-", dir=scratch_dir(mode)) as scratch:
                        text, count, _ = supervised([str(root / "gops"), "/tmp/" + Path(scratch).name], gshim, **mode, **extra)
                        out[name] = (text.replace(Path(scratch).name, "SCRATCH"), count)
                        assert not list(Path(scratch).iterdir())
                assert out["fast path"][0] == out["fast path off"][0]
                assert out["fast path"][1] * 1.5 < out["fast path off"][1]
                print(
                    f"  PASS: glibc ({'Arch' if mode else 'normal'}): {len(out['fast path'][0].splitlines())} lines identical; "
                    f"intercepts: off={out['fast path off'][1]}, fast={out['fast path'][1]}"
                )

        calls, bad, runs, untranslated = map(int, supervised([str(root / "sigops")], shim)[0].split())
        assert bad == 0 and untranslated == 0 and runs > 500, (calls, bad, runs, untranslated)
        print(f"  PASS: sigops: {runs} signal handlers interrupted {calls} fast-path calls, 0 untranslated")

        if shutil.which("dpkg-deb") and shutil.which("dpkg"):
            files = 100
            pkg = root / "pkg"
            for i in range(files):
                d = pkg / "opt/fhs-bench" / f"d{i % 10}"
                d.mkdir(parents=True, exist_ok=True)
                (d / f"f{i}").write_text("x" * (100 + i % 300))
            (pkg / "opt/fhs-bench/link").symlink_to("d0/f0")
            (pkg / "DEBIAN").mkdir()
            (pkg / "DEBIAN/control").write_text(
                "Package: fhs-bench\nVersion: 1\nArchitecture: all\nMaintainer: t <t@localhost>\nDescription: test\n synthetic\n"
            )
            os.chmod(pkg, 0o755)
            os.chmod(pkg / "DEBIAN", 0o755)
            subprocess.run(["dpkg-deb", "--root-owner-group", "--build", "-Zgzip", str(pkg), str(root / "root.deb")], check=True, stdout=subprocess.DEVNULL)

            def install_deb(preload):
                with tempfile.TemporaryDirectory(prefix="rs-dpkg-", dir=root) as inst:
                    t = Path(inst)
                    (t / "var/lib/dpkg/info").mkdir(parents=True)
                    (t / "var/lib/dpkg/updates").mkdir()
                    (t / "var/lib/dpkg/status").write_text("")
                    (t / "var/lib/dpkg/available").write_text("")
                    command = [
                        str(PREFIX / "bin/dpkg"),
                        f"--admindir={t}/var/lib/dpkg",
                        f"--instdir={t}",
                        "--force-architecture",
                        "--force-script-chrootless",
                        "--force-depends",
                        "--log=/dev/null",
                        "-i",
                        str(root / "root.deb"),
                    ]
                    if nested:
                        subprocess.run(
                            ["/system/bin/linker64", "/system/bin/env", "LD_PRELOAD=" + preload] + command,
                            cwd=t,
                            env=env0,
                            check=True,
                            stdout=subprocess.DEVNULL,
                        )
                    else:
                        supervised(command, preload)
                    return sorted(
                        (
                            str(p.relative_to(t)),
                            p.lstat().st_mode,
                            p.lstat().st_size if p.is_file() and not p.is_symlink() else 0,
                            os.readlink(p) if p.is_symlink() else "",
                        )
                        for p in (t / "opt").rglob("*")
                    )

            plain_tree = install_deb("")
            fast_tree = install_deb(f"{nolink}:{shim}")
            assert len([e for e in plain_tree if e[2]]) == files and plain_tree == fast_tree
            print(f"  PASS: dpkg + libfhs-nolink.so + libfhs-bionic.so unpacked {files} files identically")


def test_old_android():
    """Android with a 5.4 kernel kills clone3, which glibc calls with all signals blocked."""
    print("=== Testing threads and child processes under an older Android filter ===")
    libs = os.environ.get("GODTTY_TEST_ARCH_LIB")
    if not libs or not GCC.exists():
        print("  SKIP: set GODTTY_TEST_ARCH_LIB to usr/lib of an unpacked Arch glibc")
        return
    with tempfile.TemporaryDirectory(prefix="rs-old-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        shim = root / "libexec/god-fhs"
        build_rust_shim(shim, root)
        (root / "arch/usr/lib").mkdir(parents=True)
        (root / "var/lib/garch").mkdir(parents=True)
        for name in ("ld-linux-aarch64.so.1", "libc.so.6"):
            shutil.copy(Path(libs) / name, root / "arch/usr/lib" / name)
        clean = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_"))}
        subprocess.run([str(shim / "fhs-run"), "--prepare-arch-loader"], check=True, env=clean)
        (root / "filter.c").write_text('''
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>
int main(int c, char** v) {
  struct sock_filter f[] = {BPF_STMT(BPF_LD | BPF_W | BPF_ABS, 0), BPF_JUMP(BPF_JMP | BPF_JGE | BPF_K, 425, 0, 1),
                            BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_TRAP), BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW)};
  struct sock_fprog p = {4, f};
  prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
  if (syscall(__NR_seccomp, SECCOMP_SET_MODE_FILTER, 0, &p)) return 9;
  execv(v[1], v + 1);
  return 9;
}
''')
        (root / "spawn.c").write_text('''
#define _GNU_SOURCE
#include <pthread.h>
#include <spawn.h>
#include <stdio.h>
#include <sys/wait.h>
extern char** environ;
static void* thread(void* p) { return p; }
int main(int c, char** v) {
  if (c > 1) return 7;
  pthread_t t; pid_t p; int st = 0; char* a[] = {v[0], "child", 0};
  if (pthread_create(&t, 0, thread, 0) || pthread_join(t, 0)) return 1;
  posix_spawn_file_actions_t fa; posix_spawn_file_actions_init(&fa); posix_spawn_file_actions_addclosefrom_np(&fa, 3);
  if (posix_spawn(&p, v[0], &fa, 0, a, environ) || waitpid(p, &st, 0) != p) return 2;
  printf("child %d\\n", WEXITSTATUS(st)); return 0;
}
''')
        subprocess.run(["clang", "-O2", str(root / "filter.c"), "-o", str(root / "filter")], check=True)
        subprocess.run([str(GCC), "-O1", "-fuse-ld=bfd", "-Wl,--dynamic-linker=/usr/lib/ld-linux-aarch64.so.1", str(root / "spawn.c"), "-o", str(root / "spawn")],
                       check=True, env=clean | {"PATH": f"{GCC.parent}:{os.environ['PATH']}"})
        run = subprocess.run(["/system/bin/env", "-i", "FHS_ARCH=1", f"LD_PRELOAD={shim}/libfhs-bionic.so", str(root / "filter"), str(root / "spawn")],
                             capture_output=True, text=True, timeout=15)
        assert run.returncode == 0 and run.stdout == "child 7\n", run
        print("  PASS: pthread_create and posix_spawn fall back from clone3 to clone")


def test_malformed_elf():
    print("=== Testing that a malformed ELF never kills the program that starts it ===")
    with tempfile.TemporaryDirectory(prefix="rs-badelf-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        build_rust_shim(root, root)
        (root / "spawn.c").write_text('''
#include <spawn.h>
#include <stdio.h>
#include <sys/wait.h>
extern char** environ;
int main(int c, char** v) {
  pid_t p; char* a[] = {v[1], 0};
  if (!posix_spawn(&p, v[1], 0, 0, a, environ)) waitpid(p, 0, 0);
  puts("alive"); return 0;
}
''')
        subprocess.run(["clang", "-O2", str(root / "spawn.c"), "-o", str(root / "spawn")], check=True)
        top = 2**64
        for name, phoff, offset, size in [
            ("PT_INTERP offset wraps", 64, top - 1, 1),
            ("PT_INTERP size wraps", 64, top - 4096, 4112),
            ("PT_INTERP too large", 64, 120, 1 << 40),
            ("program header offset wraps", top - 16, 120, 27),
            ("program header offset wraps to zero", top - 56, 120, 27),
            ("program header past the end", 1 << 40, 120, 27),
        ]:
            bad = root / "bad"
            bad.write_bytes(
                b"\x7fELF\x02\x01\x01" + bytes(9)
                + struct.pack("<HHIQQQIHHHHHH", 3, 183, 1, 0, phoff, 0, 0, 64, 56, 1, 0, 0, 0)
                + struct.pack("<IIQQQQQQ", 3, 4, offset, 0, 0, size, size, 1)
                + b"/lib/ld-linux-aarch64.so.1\0" + bytes(200))
            bad.chmod(0o700)
            run = subprocess.run(
                ["/system/bin/env", "-i", f"LD_PRELOAD={root}/libfhs-bionic.so", "FHS_NOCACHE=1", str(root / "spawn"), str(bad)],
                capture_output=True, text=True, timeout=15)
            assert run.returncode == 0 and run.stdout == "alive\n", (name, run)
            print(f"  PASS: {name}")


def test_nolink():
    print("=== Testing link()/linkat() copy fallback ===")
    with tempfile.TemporaryDirectory(prefix="rs-nolink-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        build_rust_shim(root, root)
        (root / "l.c").write_text('''
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>
int main(void) {
  int d = open("w", O_DIRECTORY);
  printf("%d ", link("w/a", "w/b") ? errno : 0);
  printf("%d ", linkat(d, "a", d, "c", 0) ? errno : 0);
  printf("%d ", link("w/a", "w/b") ? errno : 0);
  printf("%d\\n", link("w/none", "w/d") ? errno : 0);
}
''')
        subprocess.run(["clang", "-O2", str(root / "l.c"), "-o", str(root / "l")], check=True)
        (root / "w").mkdir()
        data = os.urandom(210001)
        (root / "w/a").write_bytes(data)
        (root / "w/a").chmod(0o700)
        out = subprocess.check_output(
            ["/system/bin/env", "-i", f"LD_PRELOAD={root}/libfhs-nolink.so:{root}/libfhs-bionic.so", str(root / "l")],
            cwd=root, text=True, timeout=15)
        assert out.split() == ["0", "0", str(errno.EEXIST), str(errno.ENOENT)], out
        for name in "bc":
            copy = root / "w" / name
            assert copy.read_bytes() == data and copy.stat().st_mode & 0o777 == 0o700
        assert sorted(p.name for p in (root / "w").iterdir()) == ["a", "b", "c"]
        print("  PASS: contents, mode, directory fds, EEXIST and ENOENT")


def test_files():
    print("=== Testing every path-taking glibc call from an Arch guest ===")
    if not GCC.exists():
        print("  SKIP: glibc gcc not installed")
        return
    env = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_"))}
    env["PATH"] = f"{GCC.parent}:{env['PATH']}"
    with tempfile.TemporaryDirectory(prefix="rs-files-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        # The APK pads the prefix with slashes after relocation.
        build_rust_shim(root / "dist", f"{root.parent}///////{root.name}")
        for name in ("usr/share", "etc", "tmp"):
            (root / "arch" / name).mkdir(parents=True)
        exe = root / "files"
        # The constructor of a library runs before `main`, and it needs the shim as well.
        early = root / "libearly.so"
        early.with_suffix(".c").write_text('''
#define _GNU_SOURCE
#include <fcntl.h>
#include <unistd.h>
int early = -1;
__attribute__((constructor)) static void start(void) {
  if (faccessat(AT_FDCWD, "/usr/share", R_OK, AT_EACCESS)) { early = 1; return; }
  int fd = open("/etc/passwd", O_RDONLY); early = fd < 0; close(fd);
}
''')
        subprocess.run([str(GCC), "-shared", "-fPIC", "-fuse-ld=bfd", "-o", str(early), str(early.with_suffix(".c"))], check=True, env=env)
        subprocess.run([str(GCC), "-O1", "-w", "-fuse-ld=bfd", f"-Wl,-rpath,{root}", "-o", str(exe), str(HERE / "tests/files.c"), str(early)], check=True, env=env)
        (root / "arch/etc/passwd").write_text("root:x:0:0::/root:/bin/sh\nguest:x:1234:7::/srv:/bin/sh\n")
        (root / "arch/etc/group").write_text("root:x:0:root\npeople:x:7:guest,root\n")
        # A static program has no loader. `fhs-run`, which is a program of Android, starts it.
        (root / "arch/srv").mkdir()
        fhs = root / "libexec/god-fhs"
        fhs.parent.mkdir()
        fhs.symlink_to(root / "dist")
        (root / "static.c").write_text('''
#include <errno.h>
#include <stdio.h>
#include <sys/wait.h>
#include <unistd.h>
int main(void) {
  int st; alarm(5); FILE *f = fopen("/etc/passwd", "r"); if (!f) return 3;
  return wait(&st) == -1 && errno == ECHILD ? 0 : 4;
}
''')
        subprocess.run([str(GCC), "-static", "-O1", "-fuse-ld=bfd", "-o", str(root / "arch/srv/static"), str(root / "static.c")], check=True, env=env)
        run = subprocess.run(
            ["/system/bin/linker64", str(PREFIX / "bin/env"), f"LD_PRELOAD={root}/dist/libfhs-glibc.so", "FHS_ARCH=1", str(exe)],
            env=env, cwd=root, capture_output=True, text=True, timeout=30)
        assert run.returncode == 0 and run.stdout == "done\n", run
        # The kernel itself can follow the link, without the shim.
        assert (root / "arch/etc/abs").resolve() == (root / "arch/usr/share/a").resolve()
        print("  PASS: files, links, temporary names, glob, sockets")


def test_proc():
    print("=== Testing stand-ins for closed /proc files ===")
    if not GCC.exists():
        print("  SKIP: glibc gcc not installed")
        return
    env = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_"))}
    env["PATH"] = f"{GCC.parent}:{env['PATH']}"
    with tempfile.TemporaryDirectory(prefix="rs-proc-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        # The APK pads the prefix with slashes after relocation.
        build_rust_shim(root / "dist", f"{root.parent}///////{root.name}")
        for name in ("var/empty", "tmp"):
            (root / "arch" / name).mkdir(parents=True)
        exe = root / "proc"
        subprocess.run([str(GCC), "-O1", "-w", "-fuse-ld=bfd", "-o", str(exe), str(HERE / "tests/proc.c")], check=True, env=env)
        run = subprocess.run(
            ["/system/bin/linker64", str(PREFIX / "bin/env"), f"LD_PRELOAD={root}/dist/libfhs-glibc.so", "FHS_ARCH=1", str(exe)],
            env=env, cwd=root, capture_output=True, text=True, timeout=30)
        assert run.returncode == 0 and run.stdout == "done\n", run
        print("  PASS: stand-ins for /proc files that Android closes")


def test_gpu():
    """garch gpu on asks the driver for the GPU name through a loadable Bash command."""
    print("=== Testing the GPU name command with a stand-in Vulkan driver ===")
    if not GCC.exists():
        print("  SKIP: glibc gcc not installed")
        return
    env = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_"))}
    env["PATH"] = f"{GCC.parent}:{env['PATH']}"
    with tempfile.TemporaryDirectory(prefix="rs-gpu-", dir=CACHE_DIR) as tmp:
        root = Path(tmp)
        build_rust_shim(root / "dist", root)
        (root / "driver.c").write_text('''
#include <string.h>
static int create(const int* info, const void* a, void** out) {
  static int instance; *out = &instance; return info[0] == 1 ? 0 : -3;
}
static int devices(void* i, unsigned* n, void** out) {
  static int device; if (COUNT) *out = &device; *n = COUNT; return 0;
}
static void about(void* d, char* out) { memset(out, 0, 824); strcpy(out + 20, "Test GPU 1"); }
void* vk_icdGetInstanceProcAddr(void* i, const char* n) {
  if (!strcmp(n, "vkCreateInstance")) return create;
  if (!strcmp(n, "vkEnumeratePhysicalDevices")) return devices;
  if (!strcmp(n, "vkGetPhysicalDeviceProperties")) return about;
  return 0;
}
''')
        (root / "shell.c").write_text('''
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
struct builtin { char* name; int (*run)(void*); int flags; char* const* doc; const char* use; char* handle; };
int main(int c, char** v) {
  void* lib = dlopen(v[1], RTLD_LAZY);
  char name[64]; sprintf(name, "%s_struct", v[2]);
  struct builtin* b = lib ? dlsym(lib, name) : 0;
  if (!b || strcmp(b->name, v[2]) || !(b->flags & 1) || !b->doc[0] || b->doc[1]) return 9;
  b->flags |= 4; b->handle = lib;  /* Bash does the same. */
  return b->run(0);
}
''')
        flags = [str(GCC), "-O1", "-w", "-fuse-ld=bfd"]
        for count in (0, 1):
            subprocess.run([*flags, "-shared", "-fPIC", f"-DCOUNT={count}", "-o", str(root / f"gpu{count}.so"), str(root / "driver.c")], check=True, env=env)
        subprocess.run([*flags, "-o", str(root / "shell"), str(root / "shell.c")], check=True, env=env)
        # The stand-in reports Vulkan 0.0, so the benchmark must stop there and say why.
        for command, driver, code, text in (
                ("god_gpu", "gpu1.so", 0, "Test GPU 1\n"), ("god_gpu", "gpu0.so", 1, ""), ("god_gpu", "missing.so", 1, ""),
                ("god_bench", "gpu1.so", 1, "step start\ngpu Test GPU 1\nvulkan 0.0\nerror Vulkan1.3 0\n"),
                ("god_bench", "gpu0.so", 1, "step start\nerror vkEnumeratePhysicalDevices 0\n"),
                ("god_bench", "missing.so", 1, "step start\nerror vkCreateInstance 0\n")):
            run = subprocess.run(
                ["/system/bin/linker64", str(PREFIX / "bin/env"), f"LD_PRELOAD={root}/dist/libfhs-glibc.so", "FHS_ARCH=1",
                 f"GOD_VK_DRIVER={root}/{driver}", str(root / "shell"), f"{root}/dist/libvulkan-god.so", command],
                env=env, cwd=root, capture_output=True, text=True, timeout=30)
            assert (run.returncode, run.stdout) == (code, text), (command, driver, run)
        print("  PASS: GPU name and benchmark: old Vulkan, no GPU, no driver")


if __name__ == "__main__":
    # verify.py sigsys exec: only these parts, so that they can run side by side.
    every = ["paths", "supops", "sigsys", "exec", "fast", "old_android", "malformed_elf", "nolink", "files", "proc", "gpu"]
    for name in sys.argv[1:] or every:
        globals()[f"test_{name}"]()
    print("\nALL RUST SHIM EMPIRICAL TESTS PASSED!")

"""Exercise FHS and the installed termux-exec together, using a private prefix."""
import errno
import hashlib
import os
import shutil
from pathlib import Path
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[3]
prefix = Path(os.environ['PREFIX'])
installed = Path(os.environ.get('GODTTY_TEST_TERMUX_EXEC', prefix / 'lib/libtermux-exec-ld-preload.so'))
failures = []

with tempfile.TemporaryDirectory(prefix='fhs-exec-', dir=prefix.parent.parent / 'cache') as tmp:
    root = Path(tmp)
    shim = root / 'libexec/god-fhs/libfhs-bionic.so'
    probe = root / 'bin/probe'
    shim.parent.mkdir(parents=True)
    probe.parent.mkdir()
    subprocess.run(['clang', '-O2', '-shared', '-fPIC', f'-DPFX="{root}"',
                    repo / 'god/fhs/fhs.c', '-ldl', '-o', shim], check=True)
    subprocess.run(['clang', '-O2', repo / 'god/tests/fhs/exec.c', '-o', probe], check=True)
    (root / "lib").mkdir()
    tre = root / "lib" / installed.name
    shutil.copy(installed, tre)
    shutil.copy(prefix / 'bin/sh', root / 'bin/sh')
    script = root / 'script'
    script.write_text('#! /usr/bin/sh  \n[ "$1" = child ] && echo ran\n')
    script.chmod(0o700)
    blocked = root / 'blocked'
    blocked.write_text('#!/bin/sh\necho should-not-run\n')
    blocked.chmod(0o600)
    loop = root / 'loop'
    loop.write_text(f'#!{loop}\n')
    loop.chmod(0o700)
    preload = f'{shim}:{tre}'

    def check(label, op, target, expected='', code=0, intercept=False, stdin=None, **extra):
        # A system env starts without the calling shell's already installed FHS.
        env = dict(PATH='/usr/bin', LD_PRELOAD=preload, FHS_NOCACHE='1',
                   TERMUX_EXEC__LOG_LEVEL='2', PREFIX=str(prefix), HOME=tmp)
        env.update(extra)
        p = subprocess.run(['/system/bin/env', '-i', *(f'{k}={v}' for k, v in env.items()),
                            probe, op, target], cwd=probe.parent, stdin=stdin, capture_output=True, text=True, timeout=10)
        calls = p.stderr.count('execve() intercepted')
        if p.returncode != code or p.stdout.strip() != expected or (intercept and calls != 1):
            print('FAIL', label, p.returncode, repr(p.stdout[:280]), p.stderr[:240])
            failures.append(label)
        else:
            print('PASS', label)

    check('termux-exec gets the mapped ELF once', 'exec', '/usr/bin/probe', preload+'||', intercept=True)
    check('execle uses the same mapping', 'execle', '/usr/bin/probe', preload+'||', intercept=True)
    check('no termux-exec installed', 'exec', probe, f'{shim}||', LD_PRELOAD=str(shim))
    check('explicit opt-out keeps termux-exec', 'exec', probe, f'{tre}||', FHS_OFF='1')
    check('explicit empty preload', 'clear', probe, '||')
    check('no stale loader identity', 'exec', probe, preload+'||', FHS_EXE='/old')
    check('spawn through virtual PATH', 'spawnp', 'probe', preload+'||')
    check('shebang with trailing spaces', 'exec', script, 'ran')
    check('non-executable script', 'exec', blocked, code=errno.EACCES)
    check('non-executable via spawn', 'spawn', blocked, code=errno.EACCES)
    check('recursive script', 'exec', loop, code=errno.ELOOP)
    check('missing PATH entry', 'execvp', 'not-there', code=errno.ENOENT)
    check('deduplicate preload', 'exec', probe, preload+'||', LD_PRELOAD=f'{preload}:{tre}:{shim}')
    check('PATH preserves EACCES', 'execvp', 'blocked', code=errno.EACCES, PATH=f'{root}:/missing')
    check('empty PATH component', 'spawnp', 'probe', preload+'||', PATH=':/missing')
    sys_script = root / 'system-sh'
    # Android sh may use an external printf, unavailable on the isolated PATH.
    sys_script.write_text('#!/system/bin/sh\necho "$LD_PRELOAD|$FHS_EXE|$LD_LIBRARY_PATH"\n')
    sys_script.chmod(0o700)
    check('clean Android shell', 'exec', sys_script, '||', FHS_EXE='/old', LD_LIBRARY_PATH='/old')
    # login may replace LD_PRELOAD. Source the real profile twice to check ordering
    # and idempotence without modifying the login files of the running Termux.
    marker = shim.parent / '.ok'
    sums = shim.parent / 'SHA256SUMS'
    sums.write_text(f'{hashlib.sha256(shim.read_bytes()).hexdigest()}  {shim.name}\n')
    profile = repo / 'god/runtime/glibc-fhs.sh'

    def login_profile(label, expected, **extra):
        variables = dict(HOME=tmp, PREFIX=tmp, PATH=str(prefix / 'bin'), **extra)
        cmd = 'LD_PRELOAD="$1"; . "$2"; . "$2"; printf "%s" "${LD_PRELOAD-}"'
        result = subprocess.run(['/system/bin/env', '-i', *(f'{k}={v}' for k, v in variables.items()),
                                 root / 'bin/sh', '-c', cmd, 'test', f'{tre} {shim}:{shim}', profile],
                                capture_output=True, text=True, timeout=10)
        assert result.returncode == 0 and result.stdout == expected, (label, result)
        print('PASS', label)

    login_profile('unverified shim stays off', str(tre))
    marker.touch()
    login_profile('verified shim first after repeated login', preload)
    login_profile('profile respects FHS_OFF', str(tre), FHS_OFF='1')
    sums.write_text('0' * 64 + f'  {shim.name}\n')
    login_profile('profile rejects mismatched hash', str(tre))
    gcc = prefix / 'glibc/bin/aarch64-linux-gnu-gcc'
    if gcc.exists():
        genv = dict(os.environ, PATH=str(gcc.parent)+':'+os.environ['PATH'])
        arch_lib = root / 'arch/usr/lib'
        arch_lib.mkdir(parents=True)
        # Offline tests use a copy of the compiler sysroot. A signed Arch
        # extraction can be supplied to verify the distribution's actual pair.
        source = Path(os.environ.get('GODTTY_TEST_ARCH_LIB', prefix / 'glibc/lib'))
        runtime = root / 'var/lib/garch/runtime'
        runtime.parent.mkdir(parents=True)
        for name in ('ld-linux-aarch64.so.1', 'libc.so.6'):
            shutil.copy(source / name, arch_lib / name)
        runner = shim.parent / 'fhs-run'
        subprocess.run(['clang', '-O2', f'-DPFX="{root}"', repo / 'god/fhs/fhs-run.c',
                        '-o', runner], check=True)
        prepare = [runner, '--prepare-arch-loader']
        loader = runtime / 'ld-linux-aarch64.so.1'
        if 'GODTTY_TEST_ARCH_LIB' in os.environ:
            subprocess.run(prepare, check=True)
            saved = {p: p.stat().st_ino for p in runtime.iterdir()}
            subprocess.run(prepare, check=True)
            assert saved == {p: p.stat().st_ino for p in runtime.iterdir()}
            for original in arch_lib.iterdir():
                data = original.read_bytes()
                assert data == (source / original.name).read_bytes()
                adapted = (runtime / original.name).read_bytes()
                assert len(data) == len(adapted) and adapted != data
            print('PASS private Arch runtime preserves original files and reuses unchanged copies')
        else:
            # Termux's compiler sysroot is already Android-compatible.
            shutil.copytree(arch_lib, runtime)
        old = loader.read_bytes()
        original = arch_lib / loader.name
        original.write_bytes(b'not an ELF')
        assert subprocess.run(prepare, capture_output=True).returncode != 0
        assert loader.read_bytes() == old
        shutil.copy(source / loader.name, original)
        print('PASS invalid runtime rejected without replacing the loader')
        lib = shim.parent / 'libfhs-glibc.so'
        gprobe = root / 'bin/glibc-probe'
        subprocess.run([gcc, '-O2', '-fuse-ld=bfd', '-DGLIBC_BUILD', '-shared', '-fPIC',
                        f'-DPFX="{root}"', repo / 'god/fhs/fhs.c', '-ldl', '-o', lib], env=genv, check=True)
        subprocess.run([gcc, '-O2', '-pthread', '-fuse-ld=bfd', '-Wl,--dynamic-linker=/lib/ld-linux-aarch64.so.1',
                        repo / 'god/tests/fhs/exec.c', '-o', gprobe], env=genv, check=True)
        check('glibc gets only its own shim', 'exec', gprobe, f'{lib}|{gprobe}|')
        check('glibc back to Bionic', 'exec', gprobe, preload+'||', RETURN_TO=str(probe))
        check('glibc does not add an absent termux-exec', 'exec', gprobe, f'{shim}||',
              RETURN_TO=str(probe), LD_PRELOAD=str(shim))
        check('direct Linux ELF uses the Arch loader and libc', 'exec', gprobe, '1|1|1',
              SHOW_ARCH_LIBC='1', CHILD_LIBS=str(prefix / 'glibc/lib'))
        check('Arch spawn uses the same pair', 'spawn', gprobe, '1|1|1', FHS_ARCH='1', SHOW_ARCH_LIBC='1')
        check('Arch child processes and threads', 'exec', gprobe, 'fork and pthread OK', CHECK_ARCH_THREADS='1')
        master, slave = os.openpty()
        try:
            check('Arch line editing on a real PTY', 'exec', gprobe, 'tty OK',
                  stdin=slave, CHECK_ARCH_TTY='1')
        finally:
            os.close(slave)
            os.close(master)
        # Stale libraries from a previous installation must never take over.
        (root / 'glibc').mkdir()
        (root / 'glibc/lib').symlink_to(prefix / 'glibc/lib')
        loader.rename(runtime / 'loader.off')
        check('no fallback to old glibc', 'exec', gprobe, code=errno.ENOENT)
        (runtime / 'loader.off').rename(loader)
        gprobe.chmod(0o600)
        check('glibc executable permission', 'exec', gprobe, code=errno.EACCES)
    if failures:
        raise SystemExit(f'{len(failures)} failed: {failures}')

"""Programs of Arch started by a direct execve, the way Go does it. Offline, with the glibc of the compiler."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[3]
host = Path(os.environ["PREFIX"])
glibc = host / "glibc"
env = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_", "GARCH_"))}
AGENT = r'''
#include <stdio.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>
extern char **environ;
int main(int argc, char **argv) {
    fflush(stdout);
    pid_t pid = fork();
    if (!pid) { syscall(SYS_execve, argv[1], argv + 1, environ); perror("execve"); _exit(126); }
    int st; waitpid(pid, &st, 0);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 255;
}
'''

with tempfile.TemporaryDirectory(prefix="fhs-launch-", dir=host.parents[1] / "cache") as tmp:
    prefix = Path(tmp).resolve()
    shim, launchers = prefix / "libexec/god-fhs", prefix / "libexec/god-arch-bin"
    subprocess.run(["bash", repo / "god/fhs-rs/build.sh", shim], env=env | {"FHS_PFX": str(prefix)}, check=True)
    for folder in (launchers, prefix / "bin", prefix / "tmp", prefix / "arch/usr/bin", prefix / "var/lib/garch"):
        folder.mkdir(parents=True)
    (prefix / "bin/sh").symlink_to(host / "bin/dash")
    libs, runtime = prefix / "arch/usr/lib", prefix / "var/lib/garch/runtime"
    libs.mkdir()
    for name in ("ld-linux-aarch64.so.1", "libc.so.6"):
        shutil.copy(glibc / "lib" / name, libs)
    shutil.copytree(libs, runtime)  # This glibc is Android-compatible already.
    for lib in glibc.glob("lib/lib*.so.[0-9]*"):
        if lib.name.startswith(("libreadline", "libhistory", "libncurses", "libtinfo", "libiconv", "libintl")):
            shutil.copy(lib, libs)
    bash = prefix / "arch/usr/bin/bash"
    shutil.copy(glibc / "bin/bash", bash)
    agent = prefix / "arch/usr/bin/agent"
    (prefix / "agent.c").write_text(AGENT)
    subprocess.run([glibc / "bin/aarch64-linux-gnu-gcc", "-O2", "-fuse-ld=bfd", prefix / "agent.c", "-o", agent],
                   env=env | {"PATH": f"{glibc}/bin:{env['PATH']}"}, check=True)
    for program in (bash, agent):
        subprocess.run(["patchelf", "--remove-rpath", "--set-interpreter", "/lib/ld-linux-aarch64.so.1", program], check=True)
    shutil.copy(bash, bash.with_name("sh"))
    for name in ("bash", "sh", "git"):
        shutil.copy(shim / "arch-launch", launchers / name)

    def run(*args, **more):
        guest = {"PREFIX": str(prefix), "HOME": tmp, "FHS_ARCH": "1", "LD_PRELOAD": str(shim / "libfhs-bionic.so"),
                 "PATH": f"{launchers}:{prefix}/arch/usr/bin", "KEEP": "a b"} | more
        return subprocess.run(["/system/bin/env", "-i", *(f"{k}={v}" for k, v in guest.items()),
                               prefix / "bin/sh", "-c", 'exec "$@"', "sh", *args],
                              text=True, capture_output=True, timeout=20)

    script = 'echo "$BASH_VERSION|$KEEP|$FHS_ARCH|$1|$2"; [[ -x /usr/bin/agent ]] && exit 7'
    normal = run("/usr/bin/bash", "-c", script, "x", "", "c  d")
    assert normal.returncode == 7 and normal.stdout.endswith("|a b|1||c  d\n"), normal
    # Without the launcher the kernel cannot start a program of Arch: this is what agy ran into.
    direct = run("/usr/bin/agent", bash, "-c", script, "x", "", "c  d")
    assert direct.returncode == 126 and "No such file" in direct.stderr, direct
    for name in ("bash", "sh"):
        launched = run("/usr/bin/agent", launchers / name, "-c", script, "x", "", "c  d")
        assert (launched.returncode, launched.stdout, launched.stderr) == (7, normal.stdout, ""), launched
    # The shim skips the launcher, a missing program is an ordinary error.
    assert run("bash", "-c", script, "x", "", "c  d").stdout == normal.stdout
    (launchers / "bash").write_text("broken")
    assert run("bash", "-c", script, "x", "", "c  d").stdout == normal.stdout
    missing = run("/usr/bin/agent", launchers / "git", "status")
    assert missing.returncode == 127 and "/usr/bin/git" in missing.stderr, missing
    print("PASS: programs that bypass libc start Bash of Arch with their arguments and environment")

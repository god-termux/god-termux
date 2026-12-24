"""Offline Arch regression tests. Uses a disposable prefix and no package downloads."""
import fcntl
import os
from pathlib import Path
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[3]
host = Path(os.environ["PREFIX"])
env = {k: v for k, v in os.environ.items()
       if not k.startswith(("LD_", "FHS_", "GARCH_"))}

with tempfile.TemporaryDirectory(prefix="fhs-arch-", dir=host.parents[1] / "cache") as tmp:
    prefix = Path(tmp)
    (prefix / "bin").mkdir()
    (prefix / "bin/host-only").touch()
    probe = prefix / "probe"
    subprocess.run(["clang", "-O2", f'-DPFX="{prefix}"', "-I", repo / "god/fhs",
                    repo / "god/tests/fhs/arch.c", "-o", probe], check=True)
    for mode, extra in [("host", {}), ("host", {"FHS_ARCH": "10"}),
                        ("arch", {"FHS_ARCH": "1"}),
                        ("host", {"GARCH_ROOT": str(prefix / "arch")})]:
        subprocess.run(["/system/bin/linker64", probe, mode], env=env | extra, check=True)

    shim = prefix / "libexec/god-fhs"
    shim.mkdir(parents=True)
    (shim / ".ok").touch()
    (shim / "SHA256SUMS").write_text("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  .ok\n")
    def stub(path, body):
        path.write_text(f"#!{host}/bin/bash\nset -eu\n" + body + "\n")
        path.chmod(0o700)

    for tool in ["id", "sha256sum"]:
        (prefix / "bin" / tool).symlink_to(host / "bin" / tool)
    stub(prefix / "bin/gpg", '[[ $* == *--version ]]')
    (prefix / "lib").mkdir()
    for lib in ["libarchive.so", "libgpgme.so", "libandroid-glob.so", "libnettle.so.8"]:
        (prefix / "lib" / lib).touch()
    (prefix / "libexec/garch-pacman").symlink_to(host / "bin/true")
    root = prefix / "arch"
    root.mkdir()
    (root / "keep").write_text("original")

    def reject(message, *args):
        result = subprocess.run([host / "bin/bash", repo / "god/runtime/garch", *args],
                                env=env | {"PREFIX": tmp}, text=True, capture_output=True)
        assert result.returncode and message in result.stderr, result

    reject("чужие файлы", "init", "--yes")
    reject("garch init", "run", "bash")
    assert (root / "keep").read_text() == "original"
    assert not (prefix / "var").exists()
    (prefix / "var/lib/garch").mkdir(parents=True)
    (prefix / "var/lib/garch/owner").touch()
    (root / ".garch-ready").touch()
    reject("Не найдены glibc", "run", "bash")
    for name in ["--root", "/etc", "a;id", "../escape", "two packages", ""]:
        reject("Некорректное имя", "pacman", "-S", name)
    reject("garch pacman", "pacman", "--config", "/tmp/unsafe")
    print("PASS: Arch path mapping, account lookups, existing trees and package arguments")

    # Simulate the Android bootstrap and package tools. No call may use live pkg.
    bindir = prefix / "bin"
    for source, target in [("runtime/nolink.c", "libfhs-nolink.so"), ("fhs/fhs.c", "libfhs-bionic.so")]:
        subprocess.run(["clang", "-shared", "-fPIC", f'-DPFX="{prefix}"', repo / "god" / source,
                        "-ldl", "-o", shim / target], check=True)
    for name in ["bash", "flock", "mkdir", "touch", "ln", "mv", "cat", "mktemp"]:
        (bindir / name).symlink_to(host / "bin" / name)
    (bindir / "garch").symlink_to(repo / "god/runtime/garch")
    (prefix / "tmp").mkdir()
    (prefix / "var/lib/garch/gnupg").mkdir()
    (root / "etc").mkdir()
    (root / ".garch-ready").unlink()
    (bindir / "gpg").unlink()
    profile = prefix / "etc/profile.d"
    profile.mkdir(parents=True)
    (profile / "01-termux-bootstrap-second-stage-fallback.sh").write_text('echo stage >>"$PREFIX/events"\n')

    def start():
        return subprocess.run([host / "bin/bash", bindir / "garch", "start"],
                              env={"PREFIX": tmp, "HOME": tmp}, capture_output=True,
                              text=True, timeout=15, check=True)

    stub(bindir / "login", 'echo HOST')
    stub(bindir / "pkg", 'echo offline >>"$PREFIX/events"; exit 1')
    updates = prefix / "var/lib/dpkg/updates"
    updates.mkdir(parents=True)
    (updates / "tmp.i").touch()
    stub(bindir / "dpkg", 'echo blocked >>"$PREFIX/events"; exit 2')
    events = prefix / "events"
    with (prefix / "tmp/garch-start.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        busy = start()
        assert "HOST" in busy.stdout and not events.exists(), busy
    offline = start()
    assert "HOST" in offline.stdout and not (root / ".garch-ready").exists(), offline
    assert events.read_text().splitlines() == ["stage", "offline"]

    # A failed recovery must stop before apt, keep the journal and allow a retry.
    (updates / "0000").touch()
    (updates / "0001").touch()
    blocked = start()
    assert "HOST" in blocked.stdout and "dpkg --audit" in blocked.stderr, blocked
    assert events.read_text().splitlines()[-2:] == ["stage", "blocked"]
    assert (updates / "0000").exists() and (updates / "0001").exists()
    stub(bindir / "dpkg", '''
[[ $DEBIAN_FRONTEND == noninteractive && /proc/self/fd/0 -ef /dev/null ]]
echo "dpkg $*" >>"$PREFIX/events"
''')
    # The previous attempt installed all files but left an incompatible
    # bootstrap libgcrypt. Even a successful pkg exit must not skip the probe.
    stub(bindir / "gpg", '''
[[ "$*" == "--no-options --batch --no-autostart --version" ]]
if [[ ! -e $PREFIX/lib/repaired ]]; then
    echo "gpg: Fatal: libgcrypt is too old" >&2
    exit 2
fi
''')
    stub(bindir / "pkg", 'echo outdated >>"$PREFIX/events"')
    outdated = start()
    assert "HOST" in outdated.stdout and "libgcrypt is too old" in outdated.stderr, outdated
    assert events.read_text().splitlines()[-1] == "outdated"
    assert not (root / ".garch-ready").exists()
    stub(bindir / "pkg", '''
[[ $DEBIAN_FRONTEND == noninteractive && /proc/self/fd/0 -ef /dev/null ]]
echo "$@" >>"$PREFIX/events"
touch "$PREFIX/lib/repaired"
''')
    (prefix / "libexec/garch-pacman").unlink()
    stub(prefix / "libexec/garch-pacman", '''
echo "$*" >>"$PREFIX/events"
mkdir -p "$PREFIX/arch/usr/"{bin,lib}
ln -sf "$PREFIX/bin/bash" "$PREFIX/arch/usr/bin/bash"
ln -sf "$PREFIX/bin/bash" "$PREFIX/arch/usr/lib/ld-linux-aarch64.so.1"
touch "$PREFIX/arch/usr/lib/libc.so.6"
''')
    stub(shim / "fhs-run", '[[ $1 == --prepare-arch-loader ]]; mkdir -p "$PREFIX/var/lib/garch/runtime"')
    stub(bindir / "sh", 'exit 159')
    failed = start()
    assert "HOST" in failed.stdout and "Arch Linux ARM готов" not in failed.stdout, failed
    assert "coreutils" in failed.stderr and not (root / ".garch-ready").exists(), failed
    (updates / "0000").unlink()
    (updates / "0001").unlink()
    stub(bindir / "sh", 'echo "GUEST $FHS_ARCH $*"')
    first = start()
    assert "GUEST 1" in first.stdout and (root / ".garch-ready").is_file(), first
    assert "/usr/bin/true" in first.stdout and "Arch Linux ARM готов" in first.stdout
    history = events.read_text()
    assert history.count("dpkg --force-confold --configure -a\ninstall -y") == 1
    assert history.count("dpkg ") == 2  # One recovery per start with journal entries.
    assert "install -y -o Dpkg::Options::=--force-confold gnupg libgcrypt gpgme libarchive libandroid-glob" in history
    assert "--noconfirm -Syu --needed glibc bash" in history
    again = start()
    assert "GUEST 1" in again.stdout and events.read_text() == history, again
    assert "/usr/bin/true" not in again.stdout
    # An old ready marker must not skip the probe after replacing the runtime.
    os.utime(root / ".garch-ready", (1, 1))
    stub(bindir / "sh", 'exit 159')
    migrated = start()
    assert "HOST" in migrated.stdout and events.read_text() == history, migrated
    print("PASS: concurrent setup, offline fallback, dpkg recovery, GnuPG repair and direct Arch sessions")

    # Keep yay in the host environment, with only the private pacman database.
    tools = prefix / "libexec/god-yay"
    tools.mkdir()
    stub(tools / "yay", '''
[[ $PACMAN_AUTH == /system/bin/env && $PATH == "$PREFIX/libexec/god-yay:"* ]]
[[ -z ${LD_PRELOAD:-} && -z ${FHS_ARCH:-} && $GARCH_ROOT == "$PREFIX/arch" ]]
exec "$PREFIX/bin/bash" "$PREFIX/libexec/god-yay/pacman" "$@"
''')
    (tools / "pacman").symlink_to(repo / "god/arch/yay-pacman")
    stub(prefix / "libexec/garch-pacman", '''
[[ $GARCH_ROOT == "$PREFIX/arch" && $LD_PRELOAD == *libfhs-nolink.so:* ]]
printf "%s\\n" "$@"
''')
    def yay(*args):
        return subprocess.run([host / "bin/bash", repo / "god/arch/yay", *args],
                              env={"PREFIX": tmp, "HOME": tmp, "FHS_ARCH": "1"},
                              text=True, capture_output=True, timeout=10)

    query = yay("-Q", "--", "bash")
    flags = query.stdout.splitlines()
    assert query.returncode == 0 and flags[-3:] == ["-Q", "--", "bash"], query
    assert flags[:2] == ["--root", str(root)] and flags.count("--config") == 1, flags
    assert flags[flags.index("--dbpath")+1] == str(root / "var/lib/pacman")
    assert yay().stdout.splitlines()[-1] == "-Syu"
    assert yay("--root", "/").returncode == 2 and yay("--config", "/etc/unsafe").returncode == 2
    # git and makepkg live in Arch: yay reaches them by name through garch.
    for tool in ("git", "makepkg"):
        (tools / tool).symlink_to(repo / "god/arch/yay-guest")
    garch = prefix / "bin/garch"
    kept = garch.read_bytes() if garch.exists() else None
    if garch.is_symlink() or garch.exists():
        garch.unlink()
    stub(garch, 'printf "%s\\n" "$@"')
    def guest(tool, *args):
        return subprocess.run([host / "bin/bash", tools / tool, *args], env={"PREFIX": tmp},
                              text=True, capture_output=True, timeout=10)
    for tool in ("git", "makepkg"):
        program = root / "usr/bin" / tool
        assert guest(tool).returncode == 1 and tool in guest(tool).stderr
        stub(program, "exit 0")
        assert guest(tool, "a b", "-C").stdout.splitlines() == ["run", "/usr/bin/" + tool, "a b", "-C"]
        program.unlink()
    garch.unlink()
    if kept is not None:
        garch.write_bytes(kept)
        garch.chmod(0o700)
    fake = lambda *args: subprocess.run([host / "bin/bash", repo / "god/arch/fakeroot", *args],
                                        text=True, capture_output=True, timeout=10)
    assert fake("-v").stdout.startswith("fakeroot version")
    assert fake("--", host / "bin/bash", "-c", 'echo "$1"; exit 3', "x", "a b").stdout == "a b\n"
    assert fake("--", host / "bin/bash", "-c", "exit 3").returncode == 3
    print("PASS: yay shares the private Arch database, reaches git and makepkg and does not request root")

"""Offline Arch regression tests. Uses a disposable prefix and no package downloads."""
import fcntl
import os
import pty
from pathlib import Path
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[3]
host = Path(os.environ["PREFIX"])
env = {k: v for k, v in os.environ.items()
       if not k.startswith(("LD_", "FHS_", "GARCH_"))}
def speak(home, language):
    (home / ".termux").mkdir(exist_ok=True)
    (home / ".termux/god-ui.json").write_text('{"ui": {"language": "%s"}}' % language)

with tempfile.TemporaryDirectory(prefix="fhs-arch-", dir=host.parents[1] / "cache") as tmp:
    prefix = Path(tmp)
    speak(prefix, "ru")
    env["HOME"] = tmp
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
    client = prefix / "libexec/garch-client"
    client.write_bytes((repo / "god/arch/client").read_bytes())
    client.chmod(0o700)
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
    speak(prefix, "en")
    reject("glibc or Bash of Arch is missing", "run", "bash")
    reject("Invalid package name: a;id", "pacman", "-S", "a;id")
    speak(prefix, "ru")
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
chmod 555 "$PREFIX/arch"  # as systemd-tmpfiles does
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
    assert root.stat().st_mode & 0o777 == 0o755
    assert "/usr/bin/true" in first.stdout and "Arch Linux ARM готов" in first.stdout
    history = events.read_text()
    assert history.count("dpkg --force-confold --configure -a\ninstall -y") == 1
    assert history.count("dpkg ") == 2  # One recovery per start with journal entries.
    assert "install -y -o Dpkg::Options::=--force-confold gnupg libgcrypt gpgme libarchive libandroid-glob" in history
    assert "--noconfirm -Syu --needed glibc bash" in history
    # A new Arch gets the tools for yay at once, after the base system is ready.
    assert history.splitlines()[-1].endswith("--noconfirm -Syu --needed pacman base-devel git"), history
    tools_done = prefix / "var/lib/garch/tools-v1"
    # Packages built from AUR have no signature. An older Arch gets the setting once.
    config = prefix / "var/lib/garch/pacman.conf"
    fresh = config.read_text()
    assert "SigLevel = Required DatabaseOptional\nLocalFileSigLevel = Optional\n" in fresh
    config.write_text(fresh.replace("LocalFileSigLevel = Optional\n", ""))
    for _ in range(2):
        start()
        assert config.read_text() == fresh
    assert tools_done.is_file()
    again = start()
    assert "GUEST 1" in again.stdout and events.read_text() == history, again
    assert "/usr/bin/true" not in again.stdout
    # Go programs need the certificates by their real path.
    stub(bindir / "sh", 'echo "GUEST $FHS_ARCH $* CERT=${SSL_CERT_FILE:-}"')
    assert "CERT=\n" in start().stdout
    bundle = root / "etc/ca-certificates/extracted/tls-ca-bundle.pem"
    bundle.parent.mkdir(parents=True)
    bundle.touch()
    assert f"CERT={bundle}\n" in start().stdout

    # Chromium gets its flags in the system file, which the user may take over.
    conf = root / "etc/chromium-flags.conf"
    start()
    flags = conf.read_text()
    assert flags.startswith("# God Terminal\n--ozone-platform=wayland --no-sandbox") and flags.endswith("--disable-gpu\n"), flags
    conf.write_text("# God Terminal\n--old\n")
    start()
    assert conf.read_text() == flags
    assert (root / "dev/shm").is_dir()
    conf.write_text("--mine\n")
    start()
    assert conf.read_text() == "--mine\n"

    # An existing Arch asks first, and only in a terminal.
    def session(answer):
        pid, terminal = pty.fork()
        if pid == 0:
            os.execve(host / "bin/bash", ["bash", str(bindir / "garch"), "start"], {"PREFIX": tmp, "HOME": tmp})
        os.write(terminal, answer)
        shown = b""
        try:
            while part := os.read(terminal, 4096):
                shown += part
        except OSError:  # The terminal is closed.
            pass
        assert os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) == 0, shown
        assert b"GUEST 1" in shown, shown
        os.close(terminal)
        return shown.decode()
    tools_done.unlink()
    assert "GUEST 1" in start().stdout and events.read_text() == history and not tools_done.exists()
    client = prefix / "libexec/garch-pacman"
    working = client.read_text()
    stub(client, "exit 1")
    shown = session(b"y\n")
    assert "[Y/n]" in shown and not tools_done.exists()
    assert "Добро пожаловать" in shown and "Добавить в Arch git" in shown, shown
    speak(prefix, "en")
    shown = session(b"y\n")
    assert "Welcome to god-termux!" in shown and "Add git and build tools" in shown, shown
    assert not any("а" <= c.lower() <= "я" for c in shown), shown
    speak(prefix, "ru")
    client.write_text(working)
    session(b"n\n")
    assert tools_done.exists() and events.read_text() == history
    tools_done.unlink()
    session(b"\n")
    assert tools_done.exists() and events.read_text().splitlines()[-1].endswith("pacman base-devel git")
    assert "[Y/n]" not in session(b"")
    history = events.read_text()

    # An old ready marker must not skip the probe after replacing the runtime.
    os.utime(root / ".garch-ready", (1, 1))
    stub(bindir / "sh", 'exit 159')
    migrated = start()
    assert "HOST" in migrated.stdout and events.read_text() == history, migrated
    print("PASS: concurrent setup, offline fallback, dpkg recovery, GnuPG repair, tools for yay and direct Arch sessions")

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
    assert query.returncode == 0 and flags[-3:] == ["-Q", "--", "bash"] and flags[-5:-3] == ["--answerclean", "None"], query
    assert flags[:2] == ["--root", str(root)] and flags.count("--config") == 1, flags
    assert flags[flags.index("--dbpath")+1] == str(root / "var/lib/pacman")
    # makepkg asks pacman from inside Arch and must reach the same client and settings.
    (tools / "pacman").chmod(0o700)
    inner = subprocess.run([host / "bin/bash", repo / "god/arch/pacman", "-T", "glibc>=2", "a b"],
                           env={"PREFIX": tmp, "HOME": tmp, "FHS_ARCH": "1"}, text=True, capture_output=True, timeout=10)
    assert inner.returncode == 0 and inner.stdout.splitlines()[-3:] == ["-T", "glibc>=2", "a b"], inner
    assert inner.stdout.splitlines()[:-3] == flags[:-5], inner
    # This way has the same preparation as garch: no hooks for a running system, a root that can be written to.
    hooks = prefix / "var/lib/garch/hooks"
    for hook in hooks.iterdir():
        hook.unlink()
    (root / "var").chmod(0o700)
    root.chmod(0o555)
    assert yay("-Q").returncode == 0 and len(list(hooks.iterdir())) == 8
    assert os.readlink(hooks / "dbus-reload.hook") == "/dev/null"
    assert [(d.stat().st_mode & 0o777) for d in (root, root / "var")] == [0o755, 0o755]
    assert yay().stdout.splitlines()[-1] == "-Syu"
    # Chromium of Arch Linux ARM does not name libatomic among its packages.
    assert yay("-S", "extra/chromium").stdout.splitlines()[-1] == "libatomic"
    assert yay("-S", "chromium-docs").stdout.splitlines()[-1] == "chromium-docs"
    assert yay("-Ss", "chromium").stdout.splitlines()[-1] == "chromium"
    assert yay("-Q", "chromium").stdout.splitlines()[-1] == "chromium"
    assert yay("--root", "/").returncode == 2 and yay("--config", "/etc/unsafe").returncode == 2
    # git and makepkg live in Arch: yay reaches them by name through garch.
    for tool in ("git", "makepkg"):
        (tools / tool).symlink_to(repo / "god/arch/yay-guest")
    garch = prefix / "bin/garch"
    kept = garch.read_bytes() if garch.exists() else None
    if garch.is_symlink() or garch.exists():
        garch.unlink()
    stub(garch, 'printf "%s\\n" "$@"')
    (prefix / "tmp").mkdir(exist_ok=True)
    def guest(tool, *args):
        return subprocess.run([host / "bin/bash", tools / tool, *args], env={"PREFIX": tmp, "PATH": f"{host}/bin"},
                              text=True, capture_output=True, timeout=10, start_new_session=True)
    for tool in ("git", "makepkg"):
        program = root / "usr/bin" / tool
        assert guest(tool).returncode == 1 and tool in guest(tool).stderr
        stub(program, "exit 0")
        assert guest(tool, "a b", "-C").stdout.splitlines() == ["run", "/usr/bin/env"] + ["PKGEXT=.pkg.tar"] * (tool == "makepkg") + ["/usr/bin/" + tool, "a b", "-C"]
        program.unlink()
    # With a terminal the missing tools are offered there, and only the answer of git reaches yay.
    stub(garch, f'''
if [[ $1 == install ]]; then
    read -r answer; echo "asked $*"
    [[ $answer == y ]] || exit 1
    printf "#!/bin/sh\\n" >"{root}/usr/bin/git"; chmod 700 "{root}/usr/bin/git"; exit
fi
printf "%s\\n" "$@"''')
    for answer, code, output in ((b"n\n", 1, b""), (b"y\n", 0, b"run\n/usr/bin/env\n/usr/bin/git\npull\n")):
        out, into = os.pipe()
        pid, terminal = pty.fork()
        if pid == 0:
            os.dup2(into, 1)
            os.execve(host / "bin/bash", ["bash", str(tools / "git"), "pull"],
                      {"PREFIX": tmp, "PATH": f"{host}/bin"})
        os.close(into)
        os.write(terminal, answer)
        with os.fdopen(out, "rb") as pipe:
            assert pipe.read() == output
        shown = os.read(terminal, 4096)
        assert os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) == code
        assert b"asked install pacman base-devel git" in shown, shown
        os.close(terminal)
    (root / "usr/bin/git").unlink()
    garch.unlink()
    if kept is not None:
        garch.write_bytes(kept)
        garch.chmod(0o700)
    fake = lambda *args: subprocess.run([host / "bin/bash", repo / "god/arch/fakeroot", *args],
                                        text=True, capture_output=True, timeout=10)
    assert fake("-v").stdout.startswith("fakeroot version")
    assert fake("--", host / "bin/bash", "-c", 'echo "$FAKEROOTKEY"').stdout == "1\n"  # makepkg checks it.
    assert fake("--", host / "bin/bash", "-c", 'echo "$1"; exit 3', "x", "a b").stdout == "a b\n"
    assert fake("--", host / "bin/bash", "-c", "exit 3").returncode == 3
    print("PASS: yay shares the private Arch database, reaches git and makepkg and does not request root")

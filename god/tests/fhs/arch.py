"""Offline Arch regression tests. Only the temporary prefix is writable by the fixture."""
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
                        ("arch", {"FHS_ARCH": "1", "FHS_DEBIAN": "1"}),
                        ("scriptlet", {"GARCH_ROOT": str(prefix / "arch")})]:
        subprocess.run(["/system/bin/linker64", probe, mode], env=env | extra, check=True)

    shim = prefix / "glibc/shim"
    shim.mkdir(parents=True)
    (shim / ".ok").touch()
    (shim / "SHA256SUMS").write_text("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  .ok\n")
    for tool in ["id", "sha256sum", "gpg"]:
        (prefix / "bin" / tool).symlink_to(host / "bin" / ("true" if tool == "gpg" else tool))
    (prefix / "lib").mkdir()
    for lib in ["libarchive.so", "libgpgme.so", "libandroid-glob.so", "libnettle.so.8"]:
        (prefix / "lib" / lib).touch()
    (prefix / "libexec").mkdir()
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
    for name in ["--root", "/etc", "a;id", "../debian", "two packages", ""]:
        reject("Некорректное имя", "pacman", "-S", name)
    reject("garch pacman", "pacman", "--config", "/tmp/unsafe")
    print("PASS: Arch path mapping, scriptlets, existing trees and package arguments")

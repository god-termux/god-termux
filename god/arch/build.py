#!/usr/bin/env python3
"""Build the Bionic pacman client and pin the official Arch Linux ARM signing keyring.

For another CPU (`--arch arm`) GODTTY_CLANG must be a clang that builds for Android on it."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
OUT = HERE.parents[1] / "app-rust/target/arch"
VERSION = "7.1.0"
SOURCE = f"pacman-{VERSION}.tar.xz"
PATCH = HERE / "pacman-android.patch"
INPUTS = {
    SOURCE: (f"https://gitlab.archlinux.org/pacman/pacman/-/releases/v{VERSION}/downloads/{SOURCE}",
             "530e50d7edbb2a22581c6d6707d2113240276c1bec4ee39a99488e1243c32171"),
    "archlinuxarm.gpg": ("https://raw.githubusercontent.com/archlinuxarm/archlinuxarm-keyring/master/archlinuxarm.gpg",
                        "50a08f82ce3cd524a552da4bfa37f3e04b2c9da468e2fce5783474b58a34c518"),
    # Shell extras, shipped as the upstream release archives.
    "bash-completion.tar.xz": ("https://github.com/scop/bash-completion/releases/download/2.17.0/bash-completion-2.17.0.tar.xz",
                               "dd9d825e496435fb3beba3ae7bea9f77e821e894667d07431d1d4c8c570b9e58"),
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


# Only the clang of Termux adds its own library path and knows the option against it.
RPATH = " -fno-termux-rpath" if os.environ.get("PREFIX", "").startswith("/data/data/") else ""


def cross(arch, work):
    """Meson settings for another CPU, with the libraries of Termux for it."""
    root = work / "dev"
    subprocess.run(["python3", HERE.parents[1] / "app-rust/bootstrap/extra.py", "--dev", arch, root], check=True)
    usr = "/data/data/com.termux/files/usr"
    # Private requirements are for static linking, and those packages are not here.
    for path in (root / usr[1:] / "lib/pkgconfig").glob("*.pc"):
        lines = path.read_text().splitlines(keepends=True)
        path.write_text("".join(line for line in lines if not line.startswith("Requires.private")))
    clang = os.environ.get("GODTTY_CLANG") or exit("GODTTY_CLANG is not set")
    family, cpu = {"arm": ("arm", "armv7a"), "x86_64": ("x86_64", "x86_64")}[arch]
    config = work / "cross.ini"
    config.write_text(f"""[binaries]
c = '{clang}'
ar = 'llvm-ar'
strip = 'llvm-strip'
pkg-config = 'pkg-config'
[properties]
sys_root = '{root}'
pkg_config_libdir = '{root}{usr}/lib/pkgconfig'
[host_machine]
system = 'android'
cpu_family = '{family}'
cpu = '{cpu}'
endian = 'little'
""")
    return ["--cross-file", config], f" -I{root}{usr}/include", f" -L{root}{usr}/lib -landroid-glob"


def build(offline, arch="aarch64"):
    sources, out = OUT, OUT if arch == "aarch64" else OUT / arch
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUT) as workdir:
        work = Path(workdir)
        for name, (url, expected) in INPUTS.items():
            path = sources / name
            if not path.exists():
                if offline:
                    print(f"SKIP: missing {name}, run python3 god/arch/build.py first")
                    raise SystemExit(77)
                download = work / name
                subprocess.run(["curl", "--proto", "=https", "--retry", "2", "-fsSL", url,
                                "-o", download], check=True)
                if digest(download) != expected:
                    raise SystemExit(f"Incorrect SHA-256 for {url}")
                download.replace(path)
            if digest(path) != expected:
                raise SystemExit(f"Incorrect SHA-256 for {path}")
        result = out / "garch-pacman"
        stamp = out / "build.sha256"
        inputs = digest(PATCH) + digest(Path(__file__)) + INPUTS[SOURCE][1]
        tools = {"pacman": result, "pacman-conf": out / "pacman-conf",
                 "libalpm.so": out / "libalpm.so"}

        def fingerprint():
            return inputs + "".join(digest(path) for path in tools.values())

        if all(path.is_file() for path in tools.values()) and stamp.exists() and stamp.read_text() == fingerprint():
            return
        with tarfile.open(sources / SOURCE) as archive:
            archive.extractall(work, filter="data")
        src = work / f"pacman-{VERSION}"
        subprocess.run(["patch", "--batch", "--fuzz=0", "-p1", "-i", PATCH], cwd=src, check=True)
        # Termux's pwd.h injects absolute home and shell paths from the build phone.
        # Use the Android libc lookups directly for this relocatable binary.
        (work / "pwd.h").write_text("""#include_next <pwd.h>
#undef getpwnam
#undef getpwuid
#undef getpwuid_r
""")
        options, include, link = ([], "", "") if arch == "aarch64" else cross(arch, work)
        env = dict(os.environ, CFLAGS=f"-O2{RPATH} -I{work}{include}", LDFLAGS=f"{RPATH}{link}".strip())
        if not options:
            env["CC"] = "clang"
        subprocess.run(["meson", "setup", "build", src, *options, "--buildtype=release", "-Ddoc=disabled",
                        "-Di18n=false", "-Dcrypto=nettle", "-Dgpgme=enabled", "-Dcurl=enabled",
                        "-Dscriptlet-shell=/bin/bash"], env=env, cwd=work, check=True)
        subprocess.run(["ninja", "-C", "build", "-j3", "pacman", "pacman-conf"], cwd=work, env=env, check=True)
        for name, dest in tools.items():
            binary = work / "build" / name
            if name == "libalpm.so":
                binary = binary.resolve(strict=True)
            subprocess.run(["llvm-strip", binary], check=True)
            rpath = "$ORIGIN/../lib" if name == "pacman" else "$ORIGIN:$ORIGIN/../../lib"
            subprocess.run(["patchelf", "--set-rpath", rpath, binary], check=True)
            if b"/data/data/com.termux/" in binary.read_bytes():
                raise SystemExit(f"Build phone path left in {name}")
            binary.replace(dest)
        stamp.write_text(fingerprint())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--arch", default="aarch64")
    args = parser.parse_args()
    build(args.offline, args.arch)

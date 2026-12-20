#!/usr/bin/env python3
"""Build the Bionic pacman client and pin the official Arch Linux ARM signing keyring."""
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
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build(offline):
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUT) as workdir:
        work = Path(workdir)
        for name, (url, expected) in INPUTS.items():
            path = OUT / name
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
        result = OUT / "garch-pacman"
        stamp = OUT / "build.sha256"
        inputs = digest(PATCH) + digest(Path(__file__)) + INPUTS[SOURCE][1]
        if result.exists() and stamp.exists() and stamp.read_text() == inputs + digest(result):
            return
        with tarfile.open(OUT / SOURCE) as archive:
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
        env = dict(os.environ, CC="clang", CFLAGS=f"-O2 -fno-termux-rpath -I{work}",
                   LDFLAGS="-fno-termux-rpath")
        subprocess.run(["meson", "setup", "build", src, "--buildtype=release", "-Ddoc=disabled",
                        "-Di18n=false", "-Dcrypto=nettle", "-Dgpgme=enabled", "-Dcurl=enabled",
                        "-Dscriptlet-shell=/bin/bash"], env=env, cwd=work, check=True)
        subprocess.run(["ninja", "-C", "build", "-j3", "pacman"], cwd=work, env=env, check=True)
        binary = work / "build/pacman"
        subprocess.run(["llvm-strip", binary], check=True)
        subprocess.run(["patchelf", "--set-rpath", "$ORIGIN/../lib", binary], check=True)
        if b"/data/data/com.termux/" in binary.read_bytes():
            raise SystemExit("Build phone path left in garch-pacman")
        binary.replace(result)
        stamp.write_text(inputs + digest(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    build(parser.parse_args().offline)

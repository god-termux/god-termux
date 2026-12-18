#!/usr/bin/env python3
"""Build offline assets for the standalone arm64 variant. Never read the live prefix as a bootstrap."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import posixpath
import subprocess
import tempfile
import zipfile

from bootstrap import source as native

ROOT = Path(__file__).resolve().parent.parent
GOD = ROOT / "god"
# app/build.gradle, downloadBootstraps, apt-android-7
VERSION = "2026.02.12-r1%2Bapt.android-7"
SHA256 = "ea2aeba8819e517db711f8c32369e89e7c52cee73e07930ff91185e1ab93f4f3"
ORIGINAL = "com.termux"
PACKAGE = native.PACKAGE
PREFIX = f"/data/data/{ORIGINAL}/files/usr"
PRIVATE = native.PREFIX


def relocate(data):
    # Preserve offsets in ELF string tables, including DT_RUNPATH.
    if len(ORIGINAL.encode()) != len(PACKAGE.encode()):
        raise ValueError("The package IDs must have identical byte lengths")
    return data.replace(ORIGINAL.encode(), PACKAGE.encode())


def bootstrap_files(z, from_source=False):
    if from_source:
        # Preserve the compiler output and dpkg records byte for byte.
        for entry in z.infolist():
            if not entry.is_dir() and entry.filename != "SYMLINKS.txt":
                yield entry.filename, z.read(entry)
        return
    # Keep dpkg's verification metadata consistent with the relocated files.
    sums = {}
    metadata = []
    for entry in z.infolist():
        name = entry.filename
        if entry.is_dir() or name == "SYMLINKS.txt":
            continue
        if name.startswith("var/lib/dpkg/info/") and name.endswith(".md5sums"):
            metadata.append(entry)
            continue
        data = relocate(z.read(entry))
        sums[f"{PRIVATE[1:]}/{name}".encode()] = hashlib.md5(data).hexdigest().encode()
        yield name, data
    for entry in metadata:
        lines = []
        for line in relocate(z.read(entry)).splitlines():
            old, path = line.split(b"  ", 1)
            lines.append(sums.get(path, old) + b"  " + path + b"\n")
        yield entry.filename, b"".join(lines)


def archive(source, cache, offline):
    if not source:
        source = next((p for p in (ROOT / "app/src/main/cpp/bootstrap-aarch64.zip",
                                   cache, Path.home() / "god-build/app/src/main/cpp/bootstrap-aarch64.zip")
                       if p.is_file()), None)
    if not source and offline:
        print("SKIP: нет локального bootstrap-aarch64.zip")
        raise SystemExit(77)
    if not source:
        url = f"https://github.com/termux/termux-packages/releases/download/bootstrap-{VERSION}/bootstrap-aarch64.zip"
        cache.parent.mkdir(exist_ok=True, parents=True)
        with tempfile.NamedTemporaryFile(dir=cache.parent) as tmp:
            subprocess.run(["curl", "-fLsS", "--retry", "2", "-o", tmp.name, url], check=True)
            data = Path(tmp.name).read_bytes()
            if hashlib.sha256(data).hexdigest() != SHA256:
                raise ValueError("Bootstrap download failed SHA-256 verification")
            cache.write_bytes(data)
        source = cache
    if hashlib.sha256(source.read_bytes()).hexdigest() != SHA256:
        raise ValueError(f"Wrong arm64 bootstrap SHA-256: {source}")
    return source


def runtime(temp):
    fhs = GOD / "fhs"
    scripts = GOD / "runtime"
    gcc = Path(os.environ["PREFIX"]) / "glibc/bin/aarch64-linux-gnu-gcc"
    files = {}
    for name, source, flags in [
        ("libfhs-bionic.so", fhs / "fhs.c", ["-shared", "-fPIC", "-ldl"]),
        ("libfhs-glibc.so", fhs / "fhs.c", ["-shared", "-fPIC", "-DGLIBC_BUILD", "-fuse-ld=bfd", "-ldl"]),
        ("fhs-run", fhs / "fhs-run.c", []),
        ("libdapt-nolink.so", scripts / "nolink.c", ["-shared", "-fPIC"]),
    ]:
        out = temp / name
        glibc = name == "libfhs-glibc.so"
        env = os.environ.copy()
        if glibc:
            env["PATH"] = str(gcc.parent) + ":" + env["PATH"]
        subprocess.run([str(gcc) if glibc else "clang", "-O2", f'-DPFX="{PRIVATE}"', str(source), *flags, "-o", str(out)],
                       env=env, check=True)
        files["glibc/shim/" + name] = relocate(out.read_bytes())
    files["glibc/shim/SHA256SUMS"] = "".join(
        f"{hashlib.sha256(data).hexdigest()}  {Path(name).name}\n" for name, data in files.items()
    ).encode()
    for name in ("dapt", "gsh", "dsu", "dsu-tx-server.py", "wlrun", "wlbench", "xfce-wl"):
        files["bin/" + name] = relocate((scripts / name).read_bytes())
    files["etc/profile.d/glibc-fhs.sh"] = (scripts / "glibc-fhs.sh").read_bytes()
    files["libexec/god-dpkg"] = Path(__file__).with_name("god-dpkg").read_bytes()
    files["etc/apt/apt.conf.d/99godtty"] = f'Dir::Bin::dpkg "{PRIVATE}/libexec/god-dpkg";\n'.encode()
    libs = Path(os.environ.get("GOD_LIBS", Path.home() / "god-libs"))
    for lib in sorted(libs.glob("lib*.so*")):
        if lib.is_file():
            files["glibc/god-lib/" + lib.name] = relocate(lib.read_bytes())
    return files


def pack(out, source, runtime_files, from_source=False):
    # The APK provides compression. Rust streams file contents in manifest order,
    # creates symlinks last and never needs a ZIP parser or a network connection.
    out.mkdir(parents=True, exist_ok=True)
    entries, links, managed = [], {}, []

    def append(stream, manifest, name, data, executable):
        stream.write(data)
        manifest.append(dict(path=name, size=len(data), sha256=hashlib.sha256(data).hexdigest(),
                             executable=executable))

    with zipfile.ZipFile(source) as z, (out / "bootstrap.bin").open("wb") as stream:
        directories = [e.filename.rstrip("/") for e in z.infolist() if e.is_dir()]
        for name, data in bootstrap_files(z, from_source):
            append(stream, entries, name, data,
                   name.startswith(("bin/", "libexec/", "lib/apt/apt-helper", "lib/apt/methods/")))
        for line in z.read("SYMLINKS.txt").decode().splitlines():
            target, dest = line.split("←")
            dest = dest.removeprefix("./")
            if dest in links or not dest or PurePosixPath(dest).is_absolute():
                raise ValueError(f"Bad link: {dest}")
            prefix = PRIVATE if from_source else PREFIX
            if target.startswith(prefix + "/"):
                target = posixpath.relpath(target, posixpath.dirname(prefix + "/" + dest))
            links[dest] = target if from_source else target.replace(ORIGINAL, PACKAGE)

    with (out / "runtime.bin").open("wb") as stream:
        for name, data in runtime_files.items():
            append(stream, managed, name, data, not name.endswith(("SHA256SUMS", "99godtty")))
    info = dict(version=2, package=PACKAGE, origin="source" if from_source else "upstream", files=entries, directories=directories, links=links, runtime=managed)
    (out / "manifest.json").write_text(json.dumps(info, separators=(",", ":")))
    print(f"Verified {source.name}, {len(entries)} files, {len(links)} links, {len(managed)} runtime files")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--offline", action="store_true", help="Never download a missing bootstrap")
    archives = parser.add_mutually_exclusive_group()
    archives.add_argument("--archive", type=Path, help="Original pinned Termux ZIP")
    archives.add_argument("--source-archive", type=Path, help="dev.godtty ZIP with adjacent .sha256")
    parser.add_argument("--out", type=Path, default=Path(__file__).parent / "target/standalone/assets/termux")
    args = parser.parse_args()
    upstream = args.archive or os.environ.get("TERMUX_BOOTSTRAP")
    local = args.source_archive or os.environ.get("GODTTY_BOOTSTRAP")
    if not local and not upstream and native.ARCHIVE.exists():
        local = native.ARCHIVE
    if local and upstream:
        raise SystemExit("Choose either GODTTY_BOOTSTRAP or TERMUX_BOOTSTRAP")
    if local:
        source = Path(local)
        native.verify(source)
        print(f"Using source build for {PACKAGE}: {source}")
    else:
        source = archive(Path(upstream) if upstream else None, Path(__file__).parent / "target" / f"bootstrap-{VERSION}.zip", args.offline)
        print("Using the pinned upstream bootstrap with path relocation")
    with tempfile.TemporaryDirectory() as temp:
        pack(args.out, source, runtime(Path(temp)), from_source=bool(local))


if __name__ == "__main__":
    main()

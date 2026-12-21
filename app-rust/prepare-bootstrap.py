#!/usr/bin/env python3
"""Build offline assets for the standalone arm64 variant. Never read the live prefix as a bootstrap."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import posixpath
import re
import subprocess
import tempfile
import zipfile

from bootstrap import source as native
from bootstrap.standalone import validate_id

ROOT = Path(__file__).resolve().parent.parent
GOD = ROOT / "god"
# app/build.gradle, downloadBootstraps, apt-android-7
VERSION = "2026.02.12-r1%2Bapt.android-7"
SHA256 = "ea2aeba8819e517db711f8c32369e89e7c52cee73e07930ff91185e1ab93f4f3"
ORIGINAL = "com.termux"
PACKAGE = native.LEGACY_PACKAGE
PREFIX = f"/data/data/{ORIGINAL}/files/usr"
PRIVATE = f"/data/data/{PACKAGE}/files/usr"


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


def runtime(temp, package=PACKAGE):
    private = f"/data/data/{package}/files/usr"
    fhs = GOD / "fhs"
    scripts = GOD / "runtime"
    gcc = Path(os.environ["PREFIX"]) / "glibc/bin/aarch64-linux-gnu-gcc"
    files = {}
    for name, source, flags in [
        ("libfhs-bionic.so", fhs / "fhs.c", ["-shared", "-fPIC", "-ldl"]),
        ("libfhs-glibc.so", fhs / "fhs.c", ["-shared", "-fPIC", "-DGLIBC_BUILD", "-fuse-ld=bfd", "-ldl"]),
        ("fhs-run", fhs / "fhs-run.c", []),
        ("libfhs-nolink.so", scripts / "nolink.c", ["-shared", "-fPIC"]),
    ]:
        out = temp / name
        glibc = name == "libfhs-glibc.so"
        env = os.environ.copy()
        if glibc:
            env["PATH"] = str(gcc.parent) + ":" + env["PATH"]
        if not glibc:
            # Termux clang otherwise adds the build phone's short RUNPATH.
            flags += ["-fno-termux-rpath", f"-Wl,-rpath={private}/lib"]
        subprocess.run([str(gcc) if glibc else "clang", "-O2", f'-DPFX="{private}"', str(source), *flags, "-o", str(out)],
                       env=env, check=True)
        files["libexec/god-fhs/" + name] = out.read_bytes()
    files["libexec/god-fhs/SHA256SUMS"] = "".join(
        f"{hashlib.sha256(data).hexdigest()}  {Path(name).name}\n" for name, data in files.items()
    ).encode()
    for name in ("garch", "gsh", "dsu", "dsu-tx-server.py", "wlrun", "wlbench", "xfce-wl"):
        files["bin/" + name] = (scripts / name).read_bytes().replace(ORIGINAL.encode(), package.encode())
    arch = ROOT / "app-rust/target/arch"
    files["libexec/garch-pacman"] = (arch / "garch-pacman").read_bytes()
    for name in ("yay", "pacman-conf", "libalpm.so"):
        files["libexec/god-yay/" + name] = (arch / name).read_bytes()
    for dest, src in [("god-arch-bin/yay", "yay"), ("god-yay/pacman", "yay-pacman"),
                      ("god-yay/makepkg", "yay-makepkg")]:
        files["libexec/" + dest] = (GOD / "arch" / src).read_bytes().replace(ORIGINAL.encode(), package.encode())
    files["share/garch/yay.LICENSE"] = (arch / "yay.LICENSE").read_bytes()
    files["share/garch/archlinuxarm.gpg"] = (arch / "archlinuxarm.gpg").read_bytes()
    files["share/garch/bashrc"] = (GOD / "arch/bashrc").read_bytes()
    files["etc/profile.d/glibc-fhs.sh"] = (scripts / "glibc-fhs.sh").read_bytes()
    files["libexec/god-dpkg"] = Path(__file__).with_name("god-dpkg").read_bytes().replace(
        PACKAGE.encode(), package.encode())
    files["etc/apt/apt.conf.d/99godtty"] = f'Dir::Bin::dpkg "{private}/libexec/god-dpkg";\n'.encode()
    for name, data in files.items():
        if b"/data/data/com.termux/" in data:
            raise ValueError(f"Build host path in {name}")
    return files


def pack(out, source, runtime_files, from_source=False, package=None):
    package = package or (native.PACKAGE if from_source else PACKAGE)
    private = f"/data/data/{package}/files/usr"
    marker = package.encode()
    # The APK provides compression. Rust streams file contents in manifest order,
    # creates symlinks last and never needs a ZIP parser or a network connection.
    out.mkdir(parents=True, exist_ok=True)
    entries, links, managed = [], {}, []

    def append(stream, manifest, name, data, executable):
        entry = dict(path=name, size=len(data), sha256=hashlib.sha256(data).hexdigest(),
                     executable=executable)
        if marker in data:
            offsets = [m.start() for m in re.finditer(re.escape(marker), data)]
            if b"\0" in data:
                if not data.startswith(b"\x7fELF") or any(
                        not i or data[i-1] != ord("/") or data[i+len(marker):i+len(marker)+1] not in
                        (b"/", b"\0") for i in offsets):
                    raise ValueError(f"Unsupported binary package reference in {name}")
            entry["offsets"] = offsets
        stream.write(data)
        manifest.append(entry)

    with zipfile.ZipFile(source) as z, (out / "bootstrap.bin").open("wb") as stream:
        directories = [e.filename.rstrip("/") for e in z.infolist() if e.is_dir()]
        # Checksums depend on installed bytes. Stream them last so Rust never
        # needs to reopen the files or cache more than their changed digests.
        sums = []
        for name, data in bootstrap_files(z, from_source):
            if name.startswith("var/lib/dpkg/info/") and name.endswith(".md5sums"):
                sums.append((name, data))
                continue
            append(stream, entries, name, data,
                   name.startswith(("bin/", "libexec/", "lib/apt/apt-helper", "lib/apt/methods/")))
        for name, data in sums:
            append(stream, entries, name, data, False)
        for line in z.read("SYMLINKS.txt").decode().splitlines():
            target, dest = line.split("←")
            dest = dest.removeprefix("./")
            if dest in links or not dest or PurePosixPath(dest).is_absolute():
                raise ValueError(f"Bad link: {dest}")
            prefix = private if from_source else PREFIX
            if target.startswith(prefix + "/"):
                target = posixpath.relpath(target, posixpath.dirname(prefix + "/" + dest))
            links[dest] = target if from_source else target.replace(ORIGINAL, PACKAGE)

    with (out / "runtime.bin").open("wb") as stream:
        for name, data in sorted(runtime_files.items(), key=lambda item: item[0].endswith("/SHA256SUMS")):
            append(stream, managed, name, data, not name.endswith(("SHA256SUMS", "99godtty", ".gpg", "bashrc", ".LICENSE")))
    info = dict(version=3, package=package, origin="source" if from_source else "upstream", files=entries, directories=directories, links=links, runtime=managed)
    (out / "manifest.json").write_text(json.dumps(info, separators=(",", ":")))
    print(f"Verified {source.name}, {len(entries)} files, {len(links)} links, {len(managed)} runtime files")


def compatible(marker, app_id):
    validate_id(app_id)
    if marker != native.PACKAGE and not (marker == app_id == PACKAGE):
        raise ValueError("Для другого ID нужен переносимый bootstrap. Запустите bootstrap/source.py на ПК.")


def reuse_assets(out, app_id):
    info = json.loads((out / "manifest.json").read_bytes())
    if info["version"] != 3:
        raise ValueError("Нужно заново подготовить ресурсы версии 3")
    compatible(info["package"], app_id)
    paths = {entry["path"] for entry in info["runtime"]}
    if not {"libexec/god-fhs/SHA256SUMS", "bin/garch", "libexec/garch-pacman", "libexec/god-arch-bin/yay",
            "libexec/god-yay/yay", "libexec/god-yay/libalpm.so", "libexec/god-yay/pacman-conf",
            "libexec/god-yay/pacman", "libexec/god-yay/makepkg"} <= paths:
        raise ValueError("Старые ресурсы. Выполните ./package.sh --standalone без --repackage")
    for section, name in [("files", "bootstrap.bin"), ("runtime", "runtime.bin")]:
        with (out / name).open("rb") as data:
            for entry in info[section]:
                buf = data.read(entry["size"])
                if len(buf) != entry["size"] or hashlib.sha256(buf).hexdigest() != entry["sha256"]:
                    raise ValueError(f"Corrupt asset: {entry['path']}")
            if data.read(1) or not info[section]:
                raise ValueError(f"Invalid asset: {name}")
    print(f"Reusing verified assets for {app_id}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--offline", action="store_true", help="Never download a missing bootstrap")
    archives = parser.add_mutually_exclusive_group()
    archives.add_argument("--archive", type=Path, help="Original pinned Termux ZIP")
    archives.add_argument("--source-archive", type=Path, help="Source-built ZIP with adjacent .sha256")
    archives.add_argument("--reuse-assets", action="store_true", help="Verify existing assets without compiling")
    parser.add_argument("--app-id", type=validate_id, default=PACKAGE)
    parser.add_argument("--out", type=Path, default=Path(__file__).parent / "target/standalone/assets/termux")
    args = parser.parse_args()
    if args.reuse_assets:
        return reuse_assets(args.out, args.app_id)
    upstream = args.archive or os.environ.get("TERMUX_BOOTSTRAP")
    local = args.source_archive or os.environ.get("GODTTY_BOOTSTRAP")
    if not local and not upstream and native.ARCHIVE.exists():
        local = native.ARCHIVE
    if local and upstream:
        raise SystemExit("Choose either GODTTY_BOOTSTRAP or TERMUX_BOOTSTRAP")
    if local:
        source = Path(local)
        package = native.verify(source)
        print(f"Using source build for {package}: {source}")
    else:
        package = PACKAGE
        compatible(package, args.app_id)
        source = archive(Path(upstream) if upstream else None, Path(__file__).parent / "target" / f"bootstrap-{VERSION}.zip", args.offline)
        print("Using the pinned upstream bootstrap with path relocation")
    compatible(package, args.app_id)
    for builder in ("build.py", "build-yay.py"):
        build = subprocess.run(["python3", GOD / "arch" / builder, *(["--offline"] if args.offline else [])])
        if build.returncode:
            raise SystemExit(build.returncode)
    with tempfile.TemporaryDirectory() as temp:
        pack(args.out, source, runtime(Path(temp), package), from_source=bool(local), package=package)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError) as error:
        raise SystemExit(str(error))

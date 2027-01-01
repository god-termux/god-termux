#!/usr/bin/env python3
"""Build offline assets for the standalone variant, for any CPU in bootstrap/arch.py. Never read the live prefix as a bootstrap."""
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

from bootstrap import extra as extras
from bootstrap import source as native
from bootstrap.arch import ARCHES
from bootstrap.standalone import validate_id

ROOT = Path(__file__).resolve().parent.parent
GOD = ROOT / "god"
# app/build.gradle, downloadBootstraps, apt-android-7
VERSION = "2026.02.12-r1%2Bapt.android-7"
ORIGINAL = "com.termux"
PACKAGE = native.LEGACY_PACKAGE
PREFIX = f"/data/data/{ORIGINAL}/files/usr"
PRIVATE = f"/data/data/{PACKAGE}/files/usr"

# A bundle without any of these is too old to reuse.
LINUX_FILES = {"libexec/god-fhs/SHA256SUMS", "bin/garch", "libexec/garch-pacman", "libexec/god-arch-bin/yay",
               "libexec/god-hook-bin/setcap", "libexec/garch-client", "libexec/god-yay/yay", "libexec/god-yay/libalpm.so", "libexec/god-yay/pacman-conf",
               "libexec/god-yay/pacman", "libexec/god-yay/makepkg", "libexec/god-yay/git",
               "share/garch/bash-completion.tar.xz"}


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


def archive(source, cache, offline, arch):
    if not source:
        source = next((p for p in (ROOT / "app/src/main/cpp" / arch.archive,
                                   cache, Path.home() / "god-build/app/src/main/cpp" / arch.archive)
                       if p.is_file()), None)
    if not source and offline:
        print(f"SKIP: нет локального {arch.archive}")
        raise SystemExit(77)
    if not source:
        url = f"https://github.com/termux/termux-packages/releases/download/bootstrap-{VERSION}/{arch.archive}"
        cache.parent.mkdir(exist_ok=True, parents=True)
        with tempfile.NamedTemporaryFile(dir=cache.parent) as tmp:
            subprocess.run(["curl", "-fLsS", "--retry", "2", "-o", tmp.name, url], check=True)
            data = Path(tmp.name).read_bytes()
            if hashlib.sha256(data).hexdigest() != arch.sha256:
                raise ValueError("Bootstrap download failed SHA-256 verification")
            cache.write_bytes(data)
        source = cache
    if hashlib.sha256(source.read_bytes()).hexdigest() != arch.sha256:
        raise ValueError(f"Wrong {arch.name} bootstrap SHA-256: {source}")
    return source


def runtime(temp, package=PACKAGE, cpu=ARCHES["aarch64"]):
    private = f"/data/data/{package}/files/usr"
    scripts = GOD / "runtime"
    files = linux_files(temp, package, private, cpu.name) if cpu.linux else {}
    for name in ("gsh", "dsu", "dsu-tx-server.py", "wlrun", "wlbench", "widget"):
        files["bin/" + name] = (scripts / name).read_bytes().replace(ORIGINAL.encode(), package.encode())
    for path in sorted((GOD / "docs").glob("??/*.md")):
        files[f"share/god-terminal/{path.parent.name}/{path.name}"] = path.read_bytes()
    files["libexec/god-dpkg"] = Path(__file__).with_name("god-dpkg").read_bytes().replace(
        PACKAGE.encode(), package.encode())
    files["etc/apt/apt.conf.d/99godtty"] = f'Dir::Bin::dpkg "{private}/libexec/god-dpkg";\n'.encode()
    for name, data in files.items():
        if b"/data/data/com.termux/" in data:
            raise ValueError(f"Build host path in {name}")
    return files


def linux_files(temp, package, private, cpu):
    """Arch Linux with its glibc shim."""
    scripts = GOD / "runtime"
    subprocess.run(["bash", GOD / "fhs-rs/build.sh", temp], check=True,
                   env=dict(os.environ, FHS_PFX=private, FHS_ARCH_NAME=cpu, FHS_CLANG=os.environ.get("GODTTY_CLANG", "clang")))
    files = {}
    for name in ("libfhs-bionic.so", "libfhs-glibc.so", "fhs-run", "libfhs-nolink.so", "libvulkan-god.so", "arch-launch", "SHA256SUMS"):
        files["libexec/god-fhs/" + name] = (temp / name).read_bytes()
    for name in ("bash", "sh", "git"):
        files["libexec/god-arch-bin/" + name] = (temp / "arch-launch").read_bytes()
    for name in ("garch", "gpubench", "xfce-wl"):
        files["bin/" + name] = (scripts / name).read_bytes().replace(ORIGINAL.encode(), package.encode())
    arch = ROOT / "app-rust/target/arch"
    built = arch if cpu == "aarch64" else arch / cpu
    files["libexec/garch-pacman"] = (built / "garch-pacman").read_bytes()
    for name in ("yay", "pacman-conf", "libalpm.so"):
        files["libexec/god-yay/" + name] = (built / name).read_bytes()
    for dest, src in [("god-arch-bin/yay", "yay"), ("god-yay/pacman", "yay-pacman"), ("god-hook-bin/pacman", "hook-pacman"), ("god-hook-bin/setcap", "setcap"), ("garch-client", "client"),
                      ("god-yay/makepkg", "yay-guest"), ("god-yay/git", "yay-guest"), ("god-arch-bin/fakeroot", "fakeroot"),
                      ("god-arch-bin/pacman", "pacman"), ("god-arch-bin/widget", "../runtime/widget"),
                      ("god-arch-bin/gpubench", "../runtime/gpubench"),
                      ("god-arch-bin/termux-open", "termux-open"), ("god-arch-bin/xdg-open", "termux-open"),
                      ("god-arch-bin/termux-setup-storage", "termux-open")]:
        files["libexec/" + dest] = (GOD / "arch" / src).read_bytes().replace(ORIGINAL.encode(), package.encode())
    files["share/garch/yay.LICENSE"] = (built / "yay.LICENSE").read_bytes()
    files["share/garch/archlinuxarm.gpg"] = (arch / "archlinuxarm.gpg").read_bytes()
    for name in ("bash-completion.tar.xz",):
        files["share/garch/" + name] = (arch / name).read_bytes()
    files["share/garch/bashrc"] = (GOD / "arch/bashrc").read_bytes()
    files["etc/profile.d/glibc-fhs.sh"] = (scripts / "glibc-fhs.sh").read_bytes()
    return files


def pack(out, source, runtime_files, from_source=False, package=None, arch=ARCHES["aarch64"], extra=None, app_id=None):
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
        names = set(z.namelist())
        gone = extra.replaced(lambda name: z.read(name) if name in names else None) if extra else set()
        if extra:
            directories += [d for d in dict.fromkeys(extra.directories) if d not in set(directories)]

        def everything():
            for name, data in bootstrap_files(z, from_source):
                if name in gone:
                    continue
                if extra and name in extra.files:
                    raise ValueError(f"{name} принадлежит двум пакетам")
                yield name, extra.merge_status(data) if extra and name == extras.STATUS else data
            if extra:
                yield from extra.files.items()

        # Checksums depend on installed bytes. Stream them last so Rust never
        # needs to reopen the files or cache more than their changed digests.
        sums = []
        for name, data in everything():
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
            if dest in gone:
                continue
            if dest in links or not dest or PurePosixPath(dest).is_absolute():
                raise ValueError(f"Bad link: {dest}")
            prefix = private if from_source else PREFIX
            if target.startswith(prefix + "/"):
                target = posixpath.relpath(target, posixpath.dirname(prefix + "/" + dest))
            links[dest] = target if from_source else target.replace(ORIGINAL, PACKAGE)
        if extra:
            clash = (set(links) | {e["path"] for e in entries}) & set(extra.links)
            if clash:
                raise ValueError(f"Ссылки двух пакетов: {sorted(clash)}")
            links.update(extra.links)

    with (out / "runtime.bin").open("wb") as stream:
        for name, data in sorted(runtime_files.items(), key=lambda item: item[0].endswith("/SHA256SUMS")):
            append(stream, managed, name, data, not name.endswith(("SHA256SUMS", "99godtty", ".gpg", ".xz", "bashrc", ".LICENSE")))
    info = dict(version=3, fhs="rust" if arch.linux else "", arch=arch.name, extra=app_id if extra else "", package=package, origin="source" if from_source else "upstream", files=entries, directories=directories, links=links, runtime=managed)
    (out / "manifest.json").write_text(json.dumps(info, separators=(",", ":")))
    print(f"Verified {source.name}, {len(entries)} files, {len(links)} links, {len(managed)} runtime files")


def compatible(marker, app_id):
    validate_id(app_id)
    if marker != native.PACKAGE and not (marker == app_id == PACKAGE):
        raise ValueError("Для другого ID нужен переносимый bootstrap. Запустите bootstrap/source.py на ПК.")


def reuse_assets(out, app_id, arch):
    info = json.loads((out / "manifest.json").read_bytes())
    if info["version"] != 3:
        raise ValueError("Нужно заново подготовить ресурсы версии 3")
    if info.get("arch") != arch.name or info.get("extra", "") not in ("", app_id):
        raise ValueError("Ресурсы собраны для другого процессора или ID. Выполните ./package.sh --standalone без --repackage")
    if arch.linux and info.get("fhs") != "rust":
        raise ValueError("Сначала пересоберите ресурсы с Rust-шимом без --repackage")
    compatible(info["package"], app_id)
    paths = {entry["path"] for entry in info["runtime"]}
    if arch.linux and not LINUX_FILES <= paths:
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
    global PACKAGE, PRIVATE
    parser = argparse.ArgumentParser()
    parser.add_argument("--offline", action="store_true", help="Never download a missing bootstrap")
    archives = parser.add_mutually_exclusive_group()
    archives.add_argument("--archive", type=Path, help="Original pinned Termux ZIP")
    archives.add_argument("--source-archive", type=Path, help="Source-built ZIP with adjacent .sha256")
    archives.add_argument("--reuse-assets", action="store_true", help="Verify existing assets without compiling")
    parser.add_argument("--arch", choices=ARCHES, default=os.environ.get("GODTTY_ARCH") or "aarch64")
    parser.add_argument("--app-id", type=validate_id, default=PACKAGE)
    parser.add_argument("--out", type=Path, default=Path(__file__).parent / "target/standalone/assets/termux")
    args = parser.parse_args()
    arch = ARCHES[args.arch]
    if arch.name != native.ARCH.name and len(args.app_id) == len(ORIGINAL):
        # Ready packages have room for exactly this many bytes, so any such ID fits, not only ours.
        PACKAGE, PRIVATE = args.app_id, f"/data/data/{args.app_id}/files/usr"
    if args.reuse_assets:
        return reuse_assets(args.out, args.app_id, arch)
    upstream = args.archive or os.environ.get("TERMUX_BOOTSTRAP")
    local = args.source_archive or os.environ.get("GODTTY_BOOTSTRAP")
    if arch.name != native.ARCH.name:
        # Only the upstream archive exists there, its ID has the same length as ours.
        local = args.source_archive
    elif not local and not upstream and native.ARCHIVE.exists():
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
        source = archive(Path(upstream) if upstream else None, Path(__file__).parent / "target" / f"bootstrap-{VERSION}-{arch.name}.zip", args.offline, arch)
        print("Using the pinned upstream bootstrap with path relocation")
    compatible(package, args.app_id)
    for builder in ("build.py", "build-yay.py") if arch.linux else ():
        build = subprocess.run(["python3", GOD / "arch" / builder, "--arch", arch.name, *(["--offline"] if args.offline else [])])
        if build.returncode:
            raise SystemExit(build.returncode)
    with tempfile.TemporaryDirectory() as temp:
        extra = None
        if len(args.app_id) <= len(ORIGINAL):
            extra = extras.Extra(extras.fetch(arch.name, args.offline), arch, package, args.app_id)
        else:
            print(f"adb не встроен: в готовых пакетах нет места для {args.app_id}")
        pack(args.out, source, runtime(Path(temp), package, arch), from_source=bool(local), package=package,
             arch=arch, extra=extra, app_id=args.app_id)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError) as error:
        raise SystemExit(str(error))

#!/usr/bin/env python3
"""Add official Termux packages to the bundled environment, with dpkg records, as if apt had installed them.

`extra.py --update [ARCH ...]` pins the current versions in extra.json. The Termux mirror keeps only the newest ones.
`extra.py --lib ARCH DIR` extracts libxkbcommon.so for the APK.
`extra.py --dev ARCH DIR` extracts the headers and libraries that pacman is built against."""
import argparse
import hashlib
import json
from pathlib import Path
import posixpath
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
if __name__ == "__main__":
    sys.path.insert(0, str(HERE.parent))
from bootstrap.arch import ARCHES

REPO = "https://packages.termux.dev/apt/"
MAIN = ("termux-main", "stable")
X11 = ("termux-x11", "x11")
PINS = HERE / "extra.json"
CACHE = HERE.parent / "target/bootstrap-extra"
ORIGINAL = "com.termux"
ROOT = f"data/data/{ORIGINAL}/files/usr/"
INFO = "var/lib/dpkg/info/"
STATUS = "var/lib/dpkg/status"
WANTED = ["android-tools"]
# adb needs a newer libc++ than the pinned bootstrap has.
RENEWED = ["libc++"]
# The Wayland compositor links it.
LIBRARY = "libxkbcommon"
# pacman for another CPU is built against these.
DEV = ("libarchive", "gpgme", "libcurl", "libnettle", "libandroid-glob", "libgpg-error", "libassuan", "openssl")


def curl(url, path):
    subprocess.run(["curl", "-fLsS", "--retry", "2", "-o", path, url], check=True)


def fields(paragraph):
    out = {}
    for line in paragraph.splitlines():
        if line[:1] not in (" ", "\t") and ":" in line:
            key, value = line.split(":", 1)
            out[key] = value.strip()
    return out


def closure(index, bundled):
    queue, found = WANTED + RENEWED, []
    while queue:
        name = queue.pop(0)
        if name in found:
            continue
        found.append(name)
        for dep in filter(None, index[name].get("Depends", "").split(",")):
            dep = dep.split("|")[0].split("(")[0].strip()
            if dep not in bundled:
                queue.append(dep)
    return sorted(found)


def index_of(repo, arch):
    with tempfile.NamedTemporaryFile() as tmp:
        curl(f"{REPO}{repo[0]}/dists/{repo[1]}/main/binary-{arch}/Packages", tmp.name)
        return {f["Package"]: dict(f, Filename=f"{repo[0]}/{f['Filename']}")
                for f in map(fields, Path(tmp.name).read_text().split("\n\n")) if f}


def update(arches):
    bundled = set((HERE / "packages.txt").read_text().split())
    pins = json.loads(PINS.read_text())
    for arch in arches or ARCHES:
        index = index_of(MAIN, arch)

        def pin(name, index=index):
            entry = index[name]
            return dict(package=name, version=entry["Version"], path=entry["Filename"], sha256=entry["SHA256"])

        pins[arch] = [pin(name) for name in closure(index, bundled)]
        pins[f"lib-{arch}"] = [pin(LIBRARY, index_of(X11, arch))]
        if arch != "aarch64" and ARCHES[arch].linux:
            pins[f"dev-{arch}"] = [pin(name) for name in DEV]
        print(arch, ", ".join(f"{p['package']} {p['version']}" for p in pins[arch]))
    PINS.write_text(json.dumps(pins, indent=1) + "\n")


def fetch(arch, offline=False):
    CACHE.mkdir(parents=True, exist_ok=True)
    out = []
    for pin in json.loads(PINS.read_text())[arch]:
        path = CACHE / f"{pin['sha256'][:16]}.deb"
        if not path.is_file():
            if offline:
                raise ValueError(f"Нет пакета {pin['package']} для {arch}. Запустите сборку с сетью")
            with tempfile.NamedTemporaryFile(dir=CACHE) as tmp:
                try:
                    curl(REPO + pin["path"], tmp.name)
                except subprocess.CalledProcessError:
                    raise ValueError(f"Пакет {pin['package']} {pin['version']} не скачался. "
                                     "Если версия устарела, запустите bootstrap/extra.py --update") from None
                data = Path(tmp.name).read_bytes()
                if hashlib.sha256(data).hexdigest() == pin["sha256"]:
                    path.write_bytes(data)
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != pin["sha256"]:
            raise ValueError(f"Неверная сумма пакета {pin['package']}")
        out.append(path)
    return out


def members(deb, part):
    with tempfile.TemporaryFile() as tmp:
        subprocess.run(["dpkg-deb", f"--{part}-tarfile", deb], stdout=tmp, check=True)
        tmp.seek(0)
        with tarfile.open(fileobj=tmp) as tar:
            for item in tar:
                yield item, tar.extractfile(item).read() if item.isreg() or item.islnk() else None


def library(arch, out):
    deb, = fetch(f"lib-{arch}")
    found = [(i, data) for i, data in members(deb, "fsys") if i.isreg() and posixpath.basename(i.name).startswith(f"{LIBRARY}.so")]
    (item, data), = found
    if not ARCHES[arch].is_native(data):
        raise ValueError(f"{item.name}: чужая архитектура")
    out.mkdir(parents=True, exist_ok=True)
    (out / f"{LIBRARY}.so").write_bytes(data)
    print(out / f"{LIBRARY}.so")


def develop(arch, out):
    for deb in fetch(f"dev-{arch}"):
        subprocess.run(["dpkg-deb", "-x", deb, out], check=True)
    print(out)


class Extra:
    """Packages with paths moved to the app. `marker` stands for the app ID until installation.

    Compiled files have ten bytes for the ID, too few for the marker, so they get the ID at once."""

    def __init__(self, debs, arch, marker, app_id):
        if len(app_id) > len(ORIGINAL):
            raise ValueError(f"В готовых пакетах нет места для ID {app_id}")
        slot = b"/" + app_id.encode().ljust(len(ORIGINAL), b"/")
        self.files, self.links, self.directories, self.status = {}, {}, [], {}
        prefix = f"data/data/{marker}/files/usr"
        for deb in debs:
            control = {posixpath.normpath(i.name): data for i, data in members(deb, "ctrl") if data is not None}
            stanza = control.pop("control").decode().strip()
            info = fields(stanza)
            name = info["Package"]
            if info["Architecture"] not in (arch.name, "all"):
                raise ValueError(f"{name}: пакет для {info['Architecture']}")
            control.pop("md5sums", None)
            if set(control) - {"preinst", "postinst", "prerm", "postrm"}:
                raise ValueError(f"{name}: неизвестные служебные файлы {sorted(control)}")
            listed, sums = ["/."], []
            for item, data in members(deb, "fsys"):
                path = posixpath.normpath(item.name)
                if path == ".":
                    continue
                listed.append("/" + path.replace(ORIGINAL, marker, 1))
                if item.isdir():
                    if path.startswith(ROOT):
                        self.directories.append(path.removeprefix(ROOT))
                    continue
                if not path.startswith(ROOT):
                    raise ValueError(f"{name}: файл вне среды {path}")
                dest = path.removeprefix(ROOT)
                if item.issym():
                    target = item.linkname
                    if target.startswith("/" + ROOT):
                        target = posixpath.relpath(target, posixpath.dirname("/" + path))
                    if ORIGINAL in target:
                        raise ValueError(f"{name}: ссылка наружу {target}")
                    self.links[dest] = target
                    continue
                if data is None:
                    raise ValueError(f"{name}: неизвестный тип {path}")
                data = self.relocate(data, marker, slot, path)
                if data[:4] == b"\x7fELF" and not arch.is_native(data):
                    raise ValueError(f"{name}: чужая архитектура {path}")
                self.files[dest] = data
                sums.append(f"{hashlib.md5(data).hexdigest()}  {prefix}/{dest}\n")
            self.files[f"{INFO}{name}.list"] = ("\n".join(listed) + "\n").encode()
            self.files[f"{INFO}{name}.md5sums"] = "".join(sums).encode()
            for script, data in control.items():
                self.files[f"{INFO}{name}.{script}"] = self.relocate(data, marker, slot, script)
            self.status[name] = stanza + "\nStatus: install ok installed\n"

    @staticmethod
    def relocate(data, marker, slot, path):
        if b"\0" not in data:
            return data.replace(ORIGINAL.encode(), marker.encode())
        data = data.replace(f"/{ORIGINAL}/".encode(), slot + b"/")
        if ORIGINAL.encode() in data:
            raise ValueError(f"Неизвестная ссылка на {ORIGINAL} в {path}")
        return data

    def replaced(self, read):
        """Files of the older versions. `read` returns a bootstrap file or None."""
        gone = set()
        for name in self.status:
            for line in (read(f"{INFO}{name}.list") or b"").decode().splitlines():
                gone.add(line.partition("/files/usr/")[2])
            gone.update(f"{INFO}{name}.{kind}" for kind in
                        ("list", "md5sums", "conffiles", "preinst", "postinst", "prerm", "postrm"))
        return gone - {""}

    def merge_status(self, data):
        kept = [p.strip("\n") for p in data.decode().split("\n\n") if p.strip()]
        kept = [p + "\n" for p in kept if fields(p)["Package"] not in self.status]
        return "\n".join(sorted(kept + list(self.status.values()), key=lambda p: fields(p)["Package"])).encode() + b"\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--update", nargs="*", choices=ARCHES, metavar="ARCH")
    action.add_argument("--lib", nargs=2, metavar=("ARCH", "DIR"))
    action.add_argument("--dev", nargs=2, metavar=("ARCH", "DIR"))
    args = parser.parse_args()
    if args.update is not None:
        update(args.update)
    elif args.dev:
        develop(args.dev[0], Path(args.dev[1]))
    else:
        library(args.lib[0], Path(args.lib[1]))

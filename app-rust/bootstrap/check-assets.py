#!/usr/bin/env python3
"""Unpack prepared assets as the app does and run the programs in them. Works on a phone with a matching CPU."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from bootstrap.arch import ARCHES
from bootstrap.extra import WANTED, PINS

APP = "dev.godtty"


def unpack(assets, info, root):
    marker = info["package"].encode()
    slot = APP.encode().ljust(len(marker), b"/")
    with (assets / "bootstrap.bin").open("rb") as stream:
        for entry in info["files"]:
            data = stream.read(entry["size"])
            assert hashlib.sha256(data).hexdigest() == entry["sha256"], entry["path"]
            data = data.replace(marker, slot if data[:4] == b"\x7fELF" else APP.encode())
            path = root / entry["path"]
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            path.chmod(0o700 if entry["executable"] else 0o600)
        assert not stream.read(1)
    for name, target in info["links"].items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(target.replace(marker.decode(), APP))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("assets", type=Path)
    args = parser.parse_args()
    info = json.loads((args.assets / "manifest.json").read_bytes())
    arch = ARCHES[info["arch"]]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        unpack(args.assets, info, root)
        native = 0
        for path in root.rglob("*"):
            if path.is_symlink() or not path.is_file():
                continue
            data = path.read_bytes()
            assert b"/data/data/com.termux/" not in data, path
            if data[:4] == b"\x7fELF" and path.suffix != ".o":
                assert arch.is_native(data), f"чужая архитектура: {path}"
                native += 1
        db = root / "var/lib/dpkg"
        packages = dict(line.split(" ") for line in subprocess.check_output(
            ["dpkg-query", f"--admindir={db}", "-W", "-f=${Package} ${Version}\n"], text=True).splitlines())
        states = subprocess.check_output(["dpkg-query", f"--admindir={db}", "-W", "-f=${Status}|${Architecture}\n"], text=True)
        assert set(states.splitlines()) <= {f"install ok installed|{arch.name}", "install ok installed|all"}, states
        for pin in json.loads(PINS.read_text())[arch.name]:
            assert packages[pin["package"]] == pin["version"], pin
            for line in (db / "info" / f"{pin['package']}.list").read_text().splitlines():
                inside = line.partition("/files/usr/")[2]
                assert not inside or os.path.lexists(root / inside), line
        assert set(WANTED) <= set(packages)
        # apt and dpkg read their settings from the app's private directory, so they run only inside the app.
        env = {"LD_LIBRARY_PATH": str(root / "lib"), "PATH": str(root / "bin"), "HOME": tmp, "TMPDIR": tmp, "TERM": "dumb"}
        for command in (["adb", "version"], ["fastboot", "--version"], ["bash", "-c", "echo $MACHTYPE"], ["curl", "--version"], ["nano", "--version"], ["brotli", "--version"]):
            done = subprocess.run([root / "bin" / command[0], *command[1:]], env=env, capture_output=True, text=True, timeout=20)
            assert done.returncode == 0, (command, done.returncode, done.stderr[-500:])
            print(f"  {done.stdout.splitlines()[0]}")
    print(f"PASS {arch.name}: {len(packages)} пакетов, {native} бинарников")


if __name__ == "__main__":
    main()

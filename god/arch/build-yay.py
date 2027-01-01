#!/usr/bin/env python3
"""Build upstream yay for Bionic. Keep the Go toolchain out of the APK."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

OUT = Path(__file__).resolve().parents[2] / "app-rust/target/arch"
VERSION = "13.1.0"
SOURCE = f"yay-{VERSION}.tar.gz"
SHA256 = "acd3c97fac52449ba3589fefc076b90f42fa5072ef274f5bcbcd381f50b2701a"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def go_overlay(goroot, work):
    # Termux Go embeds its own package ID in stdlib paths. Go strings have
    # fixed lengths in the ELF, so resolve the app prefix at runtime instead.
    replacements = {}
    for name in ("net/dnsclient_android.go", "net/conf_android.go",
                 "crypto/x509/root_linux.go", "os/file_unix.go"):
        source = goroot / "src" / name
        if not source.exists():
            continue
        text = source.read_text()
        literal = '"/data/data/com.termux/files/usr/'
        if literal not in text:
            continue
        if name.startswith("crypto/"):
            # The launcher sets SSL_CERT_FILE. Retain the system fallback.
            text = text.replace(literal, '"/')
        else:
            getter = "Getenv" if name.startswith("os/") else "os.Getenv"
            text = text.replace(literal, getter + '("PREFIX") + "/')
        overlay = work / source.name
        overlay.write_text(text)
        replacements[str(source)] = str(overlay)
    config = work / "overlay.json"
    config.write_text(json.dumps({"Replace": replacements}))
    return config


GOARCH = {"aarch64": "arm64", "arm": "arm", "x86_64": "amd64"}


def build(offline, arch="aarch64"):
    out = OUT if arch == "aarch64" else OUT / arch
    out.mkdir(parents=True, exist_ok=True)
    binary, license, stamp = out / "yay", out / "yay.LICENSE", out / "yay.sha256"
    key = SHA256 + digest(Path(__file__))
    if (binary.is_file() and license.is_file() and stamp.is_file()
            and stamp.read_text() == key + digest(binary) + digest(license)):
        return
    archive = OUT / SOURCE
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        work = Path(tmp)
        if not archive.exists():
            if offline:
                raise SystemExit(77)
            url = f"https://codeload.github.com/Jguer/yay/tar.gz/refs/tags/v{VERSION}"
            subprocess.run(["curl", "--proto", "=https", "-fsSL", "--retry", "2", url,
                            "-o", work / SOURCE], check=True)
            if digest(work / SOURCE) != SHA256:
                raise SystemExit("Unexpected yay source digest")
            (work / SOURCE).replace(archive)
        if digest(archive) != SHA256:
            raise SystemExit("Invalid cached yay archive")
        with tarfile.open(archive) as tar:
            tar.extractall(work, filter="data")
        # Never resolve 'go' via PATH. On some phones it is a desktop launcher.
        goroot = Path(os.environ.get("GOROOT") or Path(os.environ["PREFIX"]) / "lib/go")
        go = goroot / "bin/go"
        if not go.is_file():
            if offline:
                print("SKIP: missing Termux Go toolchain, set GOROOT or build online once")
                raise SystemExit(77)
            # apt checks the archive against its signed index. Extract privately
            # so the host's installed packages and bin/go are left untouched.
            subprocess.run(["apt-get", "download", "golang"], cwd=work, check=True)
            subprocess.run(["dpkg-deb", "-x", next(work.glob("golang_*.deb")), work], check=True)
            goroot = work / "data/data/com.termux/files/usr/lib/go"
            go = goroot / "bin/go"
        env = dict(os.environ, GOROOT=str(goroot), GOMAXPROCS="2", GOTOOLCHAIN="local",
                   CGO_ENABLED="1", CC="clang" if arch == "aarch64" else os.environ["GODTTY_CLANG"],
                   GOOS="android", GOARCH=GOARCH[arch], GOARM="7",
                   PATH=str(goroot / "bin") + ":" + os.environ["PATH"])
        if offline:
            env["GOPROXY"] = "off"
        src = work / f"yay-{VERSION}"
        flags = f"-s -w -X main.yayVersion={VERSION}"
        if os.environ.get("PREFIX", "").startswith("/data/data/"):
            flags += " -extldflags=-fno-termux-rpath"
        overlay = go_overlay(goroot, work)
        subprocess.run([go, "build", "-overlay", overlay, "-mod=readonly", "-trimpath", "-buildvcs=false",
                        "-ldflags", flags, "-o", work / "yay", "."], cwd=src, env=env, check=True)
        if b"/data/data/com.termux/" in (work / "yay").read_bytes():
            raise SystemExit("Build phone path left in yay")
        (work / "yay").replace(binary)
        (src / "LICENSE").replace(license)
        stamp.write_text(key + digest(binary) + digest(license))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--arch", default="aarch64")
    args = parser.parse_args()
    build(args.offline, args.arch)

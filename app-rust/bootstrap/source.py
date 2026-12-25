"""Build a relocatable arm64 bootstrap using upstream Termux sources."""
import argparse
import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
if __name__ == "__main__":
    import sys
    sys.path.insert(0, str(HERE.parent))
from bootstrap.arch import ARCHES

# The Docker build is only pinned and tested for this one.
ARCH = ARCHES["aarch64"]
WORK = HERE.parent / "target/bootstrap-source"
# 32 bytes leave space for two package IDs in termux-am's Unix socket path.
PACKAGE = "dev.godtty.bootstrap.placeholder"
LEGACY_PACKAGE = "dev.godtty"
PREFIX = f"/data/data/{PACKAGE}/files/usr"
PACKAGES = frozenset((HERE / "packages.txt").read_text().split())
# bootstrap-2026.02.12-r1+apt.android-7
REV = "4f7f86a4159a3f1b90ab839f8cd9be8c301138a5"
RECIPES_SHA = "96dfc08fcc539b0f0f2222988858297835f01ccdb1d03159e8106787a39267fd"
ARCHIVE = WORK / "bootstrap-aarch64.zip"
STAGE = "etc/termux/termux-bootstrap/second-stage/termux-bootstrap-second-stage.sh"


def sha256(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def download(url, path, digest):
    if not path.exists():
        with tempfile.NamedTemporaryFile(dir=path.parent) as tmp:
            subprocess.run(["curl", "-fLsS", "--retry", "3", "-o", tmp.name, url], check=True)
            if sha256(Path(tmp.name)) != digest:
                raise ValueError(f"Incorrect SHA-256 for {url}")
            shutil.copyfile(tmp.name, path)
    if sha256(path) != digest:
        raise ValueError(f"Incorrect SHA-256 for {path}")


def replace_once(file, old, new):
    data = file.read_text()
    if data.count(old) != 1:
        raise ValueError(f"Unexpected upstream format: {file}, {old}")
    file.write_text(data.replace(old, new))


def configure_runtime_recipes(root):
    # Avoid baking the placeholder into classes.dex inside the am helper APK.
    am = root / "packages/termux-am/build.sh"
    fragment, = [line for line in am.read_text().splitlines() if "FakeContext.java" in line]
    replace_once(am, fragment, r'''    sed -i -e 's|"@TERMUX_APP_PACKAGE@"|System.getenv("TERMUX_APP__PACKAGE_NAME")|' \
        -e 's/return TERMUX_PACKAGES_BUILD_PACKAGE_NAME.startsWith/return TERMUX_PACKAGES_BUILD_PACKAGE_NAME == null || TERMUX_PACKAGES_BUILD_PACKAGE_NAME.startsWith/' \
        "$TERMUX_PKG_SRCDIR/app/src/main/java/com/termux/termuxam/FakeContext.java"''')
    # configure.ac in termux-tools 1.45 falls back to com.termux unless
    # the shell exports these properties to the configure process.
    replace_once(root / "packages/termux-tools/build.sh", "termux_step_pre_configure() {",
                 '''termux_step_pre_configure() {
    export TERMUX_APP_PACKAGE TERMUX_BASE_DIR TERMUX_CACHE_DIR TERMUX_PREFIX TERMUX_ANDROID_HOME
    sed -i "s|/data/data/com[.]termux/files/home|$TERMUX_ANDROID_HOME|g" "$TERMUX_PKG_SRCDIR/termux.properties"''')
    # The preload helper includes an absolute example path in a diagnostic comment.
    replace_once(root / "packages/termux-exec/build.sh", "termux_step_install_license() {",
                 """termux_step_post_get_source() {
    local header="$TERMUX_PKG_SRCDIR/lib/termux-exec_nos_c/tre/include/termux/termux_exec__nos__c/v1"
    sed -i "s|/data/data/com[.]termux/files/usr/|$TERMUX_PREFIX/|g" "$header/termux/api/termux_exec/service/ld_preload/direct/exec/ExecIntercept.h"
    local scripts="$TERMUX_PKG_SRCDIR/app/main/scripts/termux/api/termux_exec/service/ld_preload"
    sed -i 's|/data/data/com[.]termux/files/usr/|@TERMUX__PREFIX@/|g' "$scripts/termux-exec-ld-preload-lib.in"
}

termux_step_install_license() {""")


def prepare(work):
    recipes = WORK / "recipes.tar.gz"
    download(f"https://codeload.github.com/termux/termux-packages/tar.gz/{REV}", recipes, RECIPES_SHA)
    with tarfile.open(recipes) as tar:
        tar.extractall(work, filter="data")
    root = work / f"termux-packages-{REV}"
    props = root / "scripts/properties.sh"
    replace_once(props, 'TERMUX_APP__PACKAGE_NAME="com.termux"',
                 f'TERMUX_APP__PACKAGE_NAME="{PACKAGE}"')
    configure_runtime_recipes(root)
    # These original URLs now return HTML, a 404 or a repacked archive.
    # Keep every recipe's pinned SHA-256, including foot's terminfo for ncurses.
    replace_once(root / "packages/dos2unix/build.sh", "https://waterlan.home.xs4all.nl/dos2unix/",
                 "https://downloads.sourceforge.net/project/dos2unix/dos2unix/${TERMUX_PKG_VERSION}/")
    replace_once(root / "packages/nano/build.sh", "nano-editor.org/dist/latest/", "nano-editor.org/dist/v8/")
    replace_once(root / "x11-packages/foot/build.sh", "https://codeberg.org/dnkl/foot/archive/",
                 "https://distfiles.alpinelinux.org/distfiles/v3.23/foot-")
    replace_once(root / "packages/attr/build.sh", "http://download.savannah.gnu.org/",
                 "https://download.savannah.gnu.org/")
    # Preserve the recipe's -DLIBXSLT_WITH_PYTHON=no when adding install paths.
    replace_once(root / "packages/libxslt/build.sh", 'TERMUX_PKG_EXTRA_CONFIGURE_ARGS="\n',
                 'TERMUX_PKG_EXTRA_CONFIGURE_ARGS+="\n')
    # The host compiler in Ubuntu 26.04 defaults to C23, where bool is a keyword.
    # Only change the host utilities that generate Bash's builtins.
    with (root / "packages/bash/build.sh").open("a") as recipe:
        recipe.write("""
termux_step_post_configure() {
    sed -i 's/^CC_FOR_BUILD = gcc$/CC_FOR_BUILD = gcc -std=gnu17/' Makefile builtins/Makefile
}
""")
    # Use the same reachable GNU mirror for releases and incremental patches.
    replace_once(root / "scripts/build/termux_download.sh", 'local URL="$1"',
                 '''local URL="$1"
    case "$URL" in
        http://mirrors.kernel.org/gnu/*|https://mirrors.kernel.org/gnu/*)
            URL="https://ftp.fau.de/gnu/${URL#*/gnu/}" ;;
    esac''')
    script = root / "scripts/build-bootstraps.sh"
    # The pinned upstream version passes an unset architecture and package manager.
    replace_once(script, 'add_termux_bootstrap_second_stage_files "$package_arch"',
                 'TERMUX_PACKAGE_MANAGER=apt add_termux_bootstrap_second_stage_files "$TERMUX_ARCH"')
    # curl, gpgv and several other packages are emitted as subpackages.
    parents = set()
    for name in PACKAGES:
        if (root / "packages" / name / "build.sh").is_file():
            parents.add(name)
        else:
            subpackage, = (root / "packages").glob(f"*/{name}.subpackage.sh")
            parents.add(subpackage.parent.name)
    replace_once(script, 'for package_name in "${PACKAGES[@]}"; do',
                 'for package_name in ' + ' '.join(sorted(parents)) + '; do')
    # Keep build-only dependencies out of the installed prefix.
    shutil.copyfile(HERE / "packages.txt", root / "godtty-packages.txt")
    replace_once(script, 'for deb in *.deb; do', '''for deb in *.deb; do
        grep -Fxq -- "${deb%%_*}" "$TERMUX_SCRIPTDIR/godtty-packages.txt" || continue''')
    subprocess.run(["bash", "-n", script], check=True)
    # Exercise the pinned second-stage generator with a disposable rootfs.
    # Running upstream main() here would touch /data on the build host.
    body = script.read_text()
    generator = body[body.index("add_termux_bootstrap_second_stage_files() {"):
                     body.index("# Final stage:")]
    call = next(line for line in body.splitlines() if "TERMUX_PACKAGE_MANAGER=apt add_" in line)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        subprocess.run(["bash", "-ec", """
            TERMUX_SCRIPTDIR="$PWD"
            . scripts/properties.sh
            test "$TERMUX_PREFIX" = "$1"
            test "$TERMUX_REPO_APP__PACKAGE_NAME" = com.termux
            BOOTSTRAP_ROOTFS="$2"
            TERMUX_ARCH=aarch64
            mkdir -p "$BOOTSTRAP_ROOTFS/$TERMUX__PREFIX__PROFILE_D_DIR"
        """ + generator + call, "check", PREFIX, tmp], cwd=root, check=True,
                       stdout=subprocess.DEVNULL)
        check_stage((Path(tmp) / PREFIX.lstrip("/") / STAGE).read_bytes())
    print(f"{len(parents)} source recipes for {len(PACKAGES)} packages, {PREFIX}", flush=True)
    return root


def check_stage(stage, prefix=PREFIX):
    if b'TERMUX_PACKAGE_MANAGER="apt"' not in stage or b'TERMUX_PACKAGE_ARCH="aarch64"' not in stage:
        raise ValueError("Missing second-stage configuration")
    if not stage.startswith(f"#!{prefix}/bin/bash\n".encode()):
        raise ValueError("Wrong second-stage interpreter")


def validate(z, package=PACKAGE):
    prefix = f"/data/data/{package}/files/usr"
    status = z.read("var/lib/dpkg/status").decode()
    packages = [line[9:] for line in status.splitlines() if line.startswith("Package: ")]
    if set(packages) != PACKAGES or len(packages) != len(PACKAGES):
        raise ValueError(f"Invalid package set, missing {PACKAGES-set(packages)}, extra {set(packages)-PACKAGES}")
    check_stage(z.read(STAGE), prefix)
    if not z.read("bin/login").startswith(f"#!{prefix}/bin/sh\n".encode()):
        raise ValueError("Wrong login interpreter")
    for name in ["bin/bash", "bin/dash", "bin/dpkg", "bin/apt", "lib/libtermux-exec-ld-preload.so"]:
        data = z.read(name)
        if not ARCH.is_native(data) or prefix.encode() not in data:
            raise ValueError(f"Expected an arm64 ELF for {package}: {name}")
    for entry in z.infolist():
        data = z.read(entry)
        if b"data/data/com.termux/" in data:
            raise ValueError(f"Original Termux path in {entry.filename}")
        if package == PACKAGE and entry.filename == "libexec/termux-am/am.apk":
            with zipfile.ZipFile(io.BytesIO(data)) as apk:
                dex = apk.read("classes.dex")
                if PACKAGE.encode() in dex or b"TERMUX_APP__PACKAGE_NAME" not in dex:
                    raise ValueError("termux-am must read the application ID from the environment")
    if not z.read("SYMLINKS.txt"):
        raise ValueError("No symlinks in bootstrap")


def verify(path):
    checksum = path.with_suffix(path.suffix + ".sha256")
    if checksum.read_text().split() != [sha256(path), path.name]:
        raise ValueError(f"Incorrect SHA-256 or filename for {path}")
    with zipfile.ZipFile(path) as z:
        package = LEGACY_PACKAGE if z.read("bin/login").startswith(
            f"#!/data/data/{LEGACY_PACKAGE}/files/usr/".encode()) else PACKAGE
        validate(z, package)
        return package


def build(root):
    if not shutil.which("docker"):
        raise SystemExit("Full cross-build requires Docker on Linux x86_64 or WSL.")
    name = f"godtty-portable-arm64-{REV[:12]}"
    image = os.environ.get("GODTTY_BUILDER_IMAGE")
    if not image:
        image = name + ":ndk29"
        subprocess.run(["docker", "build", "-t", image, str(root / "scripts")], check=True)
    # No host directories mounted. Versioned volumes keep dependencies and
    # package build markers together across interrupted builds.
    command = ["docker", "run", "--rm", "--init", "-i", "--name", name,
               "--security-opt", f"seccomp={root}/scripts/profile.json",
               "-v", f"{name}-home:/home/builder", "-v", f"{name}-data:/data",
               "-w", "/home/builder/termux-packages", image, "bash", "-ec", """
        sudo chown builder:builder . /data
        tar xf -
        ./scripts/build-bootstraps.sh --architectures aarch64 >&2
        cat bootstrap-aarch64.zip
    """]
    with tempfile.TemporaryDirectory(dir=WORK) as tmp, tempfile.TemporaryFile(dir=WORK) as src:
        subprocess.run(["tar", "-C", root, "-cf", "-", "."], stdout=src, check=True)
        src.seek(0)
        result = Path(tmp) / ARCHIVE.name
        with result.open("wb") as output:
            subprocess.run(command, stdin=src, stdout=output, check=True)
        with zipfile.ZipFile(result) as z:
            validate(z)
        digest = sha256(result)
        os.replace(result, ARCHIVE)
        ARCHIVE.with_suffix(".zip.sha256").write_text(f"{digest}  {ARCHIVE.name}\n")
        print(f"{digest}  {ARCHIVE}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prepare-only", action="store_true", help="Verify and configure recipes without Docker")
    args = parser.parse_args()
    WORK.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=WORK) as tmp:
        root = prepare(Path(tmp))
        if not args.prepare_only:
            build(root)

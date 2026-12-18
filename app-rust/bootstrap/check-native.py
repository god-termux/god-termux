#!/usr/bin/env python3
"""Build the two execution libraries on Termux in isolation and run the FHS tests."""
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

from source import HERE, PACKAGE, PREFIX, WORK, download, prepare

# Matched to packages/termux-{core,exec}/build.sh at the pinned bootstrap tag.
sources = {
    "core": ("0.4.0", "af6299f341292ca98d1748a06e342fe29fbc9eb485a7c1ba5c9f91ba72b4f44a"),
    "exec": ("2.4.0", "ed82c94592a4fc18845d5d45b6f2f36f78ad5910e5ffdccaaa10dbd9279e3682"),
}


def check(work):
    recipes = prepare(work)
    # The on-device compiler and its paths.h otherwise embed the host Termux path.
    include = work / "include"
    include.mkdir()
    header = (Path(os.environ["PREFIX"]) / "include/paths.h").read_text()
    (include / "paths.h").write_text(header.replace("/data/data/com.termux/", f"/data/data/{PACKAGE}/"))
    core = work / "pair/core"
    tre = work / "pair/exec"
    env = dict(os.environ, CPPFLAGS=f"-I{include} -I{core}/include/termux-core",
               LDFLAGS=f"-fno-termux-rpath -Wl,-rpath={PREFIX}/lib -L{core}/lib "
                       "-Wl,--enable-new-dtags,--as-needed,-z,relro,-z,now")
    common = ["CC=clang", "CXX=clang++", "AR=llvm-ar", f"TERMUX_PKGS__BUILD__REPO_ROOT_DIR={recipes}",
              f"TERMUX_APP__PACKAGE_NAME={PACKAGE}", "TERMUX_CORE_PKG__ARCH=aarch64",
              "TERMUX_EXEC_PKG__ARCH=aarch64", "TERMUX_EXEC_PKG__VERSION=1:2.4.0",
              f"TERMUX_CORE_PKG__INSTALL_PREFIX={core}", f"TERMUX_EXEC_PKG__INSTALL_PREFIX={tre}"]
    for name, (version, digest) in sources.items():
        project = f"termux-{name}-package"
        archive = WORK / f"{project}-{version}.tar.gz"
        download(f"https://codeload.github.com/termux/{project}/tar.gz/refs/tags/v{version}", archive, digest)
        with tarfile.open(archive) as tar:
            tar.extractall(work, filter="data")
        with (WORK / f"{project}.log").open("w") as log:
            subprocess.run(["make", *common, "all", "install"], cwd=work / f"{project}-{version}",
                           env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
        for so in (work / f"pair/{name}/lib").glob("*.so"):
            dynamic = subprocess.check_output(["readelf", "-d", so], text=True)
            if f"[{PREFIX}/lib]" not in dynamic or b"/data/data/com.termux/" in so.read_bytes():
                raise ValueError(f"Unexpected path in {so}")
        print(f"Built {project} {version}", flush=True)
    subprocess.run(["python3", HERE.parents[1] / "god/tests/fhs/exec.py"], check=True,
                   env=dict(os.environ, GODTTY_TEST_TERMUX_EXEC=str(tre / "lib/libtermux-exec-ld-preload.so")))


if __name__ == "__main__":
    WORK.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=WORK) as tmp:
        check(Path(tmp))

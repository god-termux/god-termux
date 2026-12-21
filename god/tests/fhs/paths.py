"""Check path isolation, namespace boundaries and length limits without probing disk."""
from pathlib import Path
import os
import subprocess
import tempfile

repo = Path(__file__).resolve().parents[3]
env = {k: v for k, v in os.environ.items() if not k.startswith(("LD_", "FHS_", "GARCH_"))}


def mapped(prefix, path, arch):
    first = path.split("/")[1:2]
    if not path.startswith("/"):
        return path
    if arch and (path == "/" or first[0] in ("srv", "run")):
        return prefix + "/arch" + path
    if first[0] not in ("usr", "bin", "sbin", "lib", "lib64", "etc", "tmp", "var", "opt"):
        return path
    if arch:
        result = prefix + "/arch" + path
    else:
        tail = path[4:] if first == ["usr"] else path
        head, sep, rest = tail[1:].partition("/")
        head = {"sbin": "bin", "lib64": "lib"}.get(head, head)
        result = prefix + ("/" + head + sep + rest if tail else "")
    return result if len(result) < 4096 else ""


with tempfile.TemporaryDirectory(prefix="fhs-paths-") as tmp:
    probe = Path(tmp) / "paths"
    subprocess.run(["clang", "-O2", f'-DPFX="{tmp}"', "-I", repo / "god/fhs",
                    repo / "god/tests/fhs/paths.c", "-o", probe], check=True)
    for mode in ("0", "1"):
        lines = subprocess.check_output(["/system/bin/linker64", probe], text=True,
                                        env=env | {"FHS_ARCH": mode}).splitlines()
        assert len(lines) > 600
        for line in lines:
            path, actual = line.split("\t")
            assert actual == mapped(tmp, path, mode == "1"), (mode, path[:100], actual[:100])
        print(f"PASS: {len(lines)} paths with FHS_ARCH={mode}, no filesystem probes")

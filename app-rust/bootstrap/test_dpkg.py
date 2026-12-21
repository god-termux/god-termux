"""Run god-dpkg against a disposable dpkg database and local Termux-style packages."""
import os
from pathlib import Path
import subprocess
import tempfile


def main():
    host = Path(os.environ["PREFIX"])
    source = Path(__file__).resolve().parents[1] / "god-dpkg"
    with tempfile.TemporaryDirectory(dir=host.parents[1] / "cache", prefix="god-deb-") as temp:
        work = Path(temp)
        root = work / "root"
        db = root / "var/lib/dpkg"
        (db / "info").mkdir(parents=True)
        (db / "updates").mkdir()
        (db / "status").touch()
        (db / "available").touch()
        (work / "tmp").mkdir()
        (work / "bin").symlink_to(host / "bin")
        wrapper = work / "god-dpkg"
        wrapper.write_text(source.read_text().replace("prefix=/data/data/dev.godtty/files/usr", f"prefix={work}"))
        env = {"HOME": temp, "TMPDIR": str(work / "tmp"), "PATH": f"{host}/bin:/system/bin"}
        command = [host / "bin/bash", wrapper, f"--admindir={db}", f"--instdir={root}",
                   "--log=/dev/null", "--force-script-chrootless", "--unpack"]
        batch = work / "apt-dpkg-install-test"
        batch.mkdir()
        originals = {}
        for i in range(8):
            name = f"god-fixture-{i}"
            pkg = work / name
            control = pkg / "DEBIAN"
            control.mkdir(parents=True)
            pkg.chmod(0o755)
            control.chmod(0o755)
            (control / "control").write_text(
                f"Package: {name}\nVersion: 1\nArchitecture: all\n"
                "Maintainer: Test <test@localhost>\nDescription: local fixture\n")
            payload = pkg / "data/data/com.termux/files/usr/share" / name
            payload.mkdir(parents=True)
            (payload / "path").write_text("/data/data/com.termux/files/usr/bin/sh\n")
            # A relative target stays literal even when the host aliases its prefix to /usr.
            (payload / "link").symlink_to("../../../../../com.termux/files/usr/bin/sh")
            archive = work / f"{name}.deb"
            subprocess.run(["dpkg-deb", "--build", pkg, archive], env=env, check=True, stdout=subprocess.DEVNULL)
            originals[archive] = archive.read_bytes()
            if i < 7:
                (batch / f"{i}-{name}_1_all.deb").symlink_to(archive)

        for args in [["--recursive", batch], [archive]]:
            subprocess.run(command + args, check=True, cwd=work, env=env, stdout=subprocess.DEVNULL)
            assert not list((work / "tmp").iterdir())
        assert not (root / "data/data/com.termux").exists()
        for archive, original in originals.items():
            assert archive.read_bytes() == original
            payload = root / "data/data/dev.godtty/files/usr/share" / archive.stem
            assert (payload / "path").read_text() == "/data/data/dev.godtty/files/usr/bin/sh\n"
            assert os.readlink(payload / "link") == "../../../../../dev.godtty/files/usr/bin/sh"
            subprocess.run(["md5sum", "--quiet", "-c", db / "info" / (archive.stem + ".md5sums")],
                           cwd=root, env=env, check=True)

        assert all(path.is_symlink() for path in batch.iterdir())
        (batch / "broken.deb").symlink_to(work / "missing")
        bad = subprocess.run(command + ["-R", batch], cwd=work, env=env, capture_output=True, text=True)
        assert bad.returncode and "Invalid archive" in bad.stderr, bad
        assert not list((work / "tmp").iterdir())
        print("PASS: seven APT symlinks, single archive, paths, checksums, originals and failed batch cleanup")


if __name__ == "__main__":
    main()

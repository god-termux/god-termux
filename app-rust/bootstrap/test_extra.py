"""Bundled Termux packages: records, paths and refusals, without network."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from bootstrap.arch import ARCHES
from bootstrap.extra import Extra, closure

ELF = {"aarch64": b"\x7fELF\x02\x01" + bytes(12) + b"\xb7\0", "arm": b"\x7fELF\x01\x01" + bytes(12) + b"\x28\0"}
MARKER = "dev.godtty.bootstrap.placeholder"


class ExtraTest(unittest.TestCase):
    def deb(self, tmp, arch):
        pkg = Path(tmp) / "pkg"
        root = pkg / "data/data/com.termux/files/usr"
        (root / "bin").mkdir(parents=True)
        (root / "bin/tool").write_bytes(ELF[arch] + b"\0/data/data/com.termux/files/usr/lib\0")
        (root / "bin/script").write_text("#!/data/data/com.termux/files/usr/bin/sh\n")
        (root / "bin/link").symlink_to("/data/data/com.termux/files/usr/bin/tool")
        (pkg / "DEBIAN").mkdir()
        (pkg / "DEBIAN").chmod(0o755)
        (pkg / "DEBIAN/control").write_text(
            f"Package: tool\nVersion: 2\nArchitecture: {arch}\nMaintainer: Test <t@example.invalid>\nDescription: Test\n more\n")
        out = Path(tmp) / "tool.deb"
        subprocess.run(["dpkg-deb", "-Zgzip", "-b", pkg, out], check=True, stdout=subprocess.DEVNULL)
        return out

    def test_every_cpu(self):
        for arch in ARCHES.values():
            with self.subTest(arch.name), tempfile.TemporaryDirectory() as tmp:
                deb = self.deb(tmp, arch.name)
                extra = Extra([deb], arch, MARKER, "a.b")
                # Compiled files keep their size, scripts get the marker.
                self.assertIn(b"/data/data/a.b///////" + b"/files/usr/lib\0", extra.files["bin/tool"])
                self.assertEqual(extra.files["bin/script"], f"#!/data/data/{MARKER}/files/usr/bin/sh\n".encode())
                self.assertEqual(extra.links, {"bin/link": "tool"})
                self.assertIn(f"/data/data/{MARKER}/files/usr/bin/tool\n".encode(), extra.files["var/lib/dpkg/info/tool.list"])
                old = b"Package: aaa\nStatus: install ok installed\n\nPackage: tool\nVersion: 1\nStatus: install ok installed\n\n"
                new = extra.merge_status(old).decode()
                self.assertEqual(new.count("Package: tool\n"), 1)
                self.assertIn("Version: 2\n", new)
                self.assertTrue(new.startswith("Package: aaa\n") and new.endswith("installed\n\n"))
                self.assertEqual(extra.replaced(lambda n: b"/data/data/x/files/usr/old\n" if n.endswith(".list") else None)
                                 & {"old"}, {"old"})
                other = next(a for a in ARCHES.values() if a != arch)
                with self.assertRaises(ValueError):
                    Extra([deb], other, MARKER, "a.b")
                with self.assertRaises(ValueError):
                    Extra([deb], arch, MARKER, "org.example.terminal")

    def test_closure(self):
        index = {"android-tools": {"Depends": "a (>= 1), zlib | x"}, "a": {"Depends": "b"}, "b": {}, "libc++": {}}
        self.assertEqual(closure(index, {"zlib", "libc++"}), ["a", "android-tools", "b", "libc++"])


if __name__ == "__main__":
    unittest.main()

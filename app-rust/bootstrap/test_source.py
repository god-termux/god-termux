"""Offline contract tests for accepting source-built bootstrap archives."""
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest
from xml.etree import ElementTree
import zipfile

app = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(app))
from bootstrap import source, standalone

spec = importlib.util.spec_from_file_location("prepare_bootstrap", app / "prepare-bootstrap.py")
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)


class BootstrapSourceTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.path = self.root / "bootstrap-aarch64.zip"
        # Synthetic headers exercise only the input contract, not the compiled programs.
        elf = b"\x7fELF\x02\x01" + bytes(12) + b"\xb7\0" + source.PREFIX.encode() + b"\0"
        self.files = {name: elf for name in ["bin/bash", "bin/dash", "bin/dpkg", "bin/apt",
                                               "lib/libtermux-exec-ld-preload.so"]}
        self.files.update({
            source.STAGE: f"#!{source.PREFIX}/bin/bash\n".encode() + b'TERMUX_PACKAGE_MANAGER="apt"\nTERMUX_PACKAGE_ARCH="aarch64"\n',
            "bin/login": f"#!{source.PREFIX}/bin/sh\n".encode(),
            "SYMLINKS.txt": f"{source.PREFIX}/bin/dash←./bin/sh\n".encode(),
            "var/lib/dpkg/status": "".join(f"Package: {p}\n\n" for p in source.PACKAGES).encode(),
            "var/lib/dpkg/info/bash.md5sums": b"metadata preserved\n",
            "etc/namespace": b"com.termux.termuxam.Am",
        })

    def write(self):
        with zipfile.ZipFile(self.path, "w") as z:
            for name, data in self.files.items():
                z.writestr(name, data)
        self.path.with_suffix(".zip.sha256").write_text(f"{source.sha256(self.path)}  {self.path.name}\n")

    def test_preserve_bytes_and_links(self):
        self.write()
        source.verify(self.path)
        prepare.pack(self.root, self.path, {}, from_source=True)
        info = json.loads((self.root / "manifest.json").read_bytes())
        self.assertEqual(info["origin"], "source")
        self.assertEqual(info["links"], {"bin/sh": "dash"})
        with (self.root / "bootstrap.bin").open("rb") as data:
            for item in info["files"]:
                buf = data.read(item["size"])
                self.assertEqual(buf, self.files[item["path"]])
                marker = source.PACKAGE.encode()
                offsets = item.get("offsets", [])
                self.assertEqual(len(offsets), buf.count(marker))
                for pos in offsets:
                    self.assertTrue(buf.startswith(marker, pos))

    def test_reuse_assets_for_another_app(self):
        self.write()
        prepare.pack(self.root, self.path, {"bin/tool": source.PREFIX.encode()}, from_source=True)
        with self.assertRaisesRegex(ValueError, "Старые ресурсы"):
            prepare.reuse_assets(self.root, "dev.godtty")
        assets = {key: source.PREFIX.encode() for key in
                  ("bin/garch", "libexec/garch-pacman", "libexec/god-fhs/SHA256SUMS")}
        prepare.pack(self.root, self.path, assets, from_source=True)
        for name in ("a.b", "dev.godtty", "org.example.terminal", "org.example.abcdefghijklmnopqrst"):
            prepare.reuse_assets(self.root, name)
            manifest = ElementTree.fromstring(standalone.manifest(name))
            self.assertEqual(manifest.get("package"), name)
            self.assertFalse(any(key.endswith("sharedUserId") for key in manifest.attrib))
        with (self.root / "runtime.bin").open("ab") as f:
            f.write(b"extra")
        with self.assertRaises(ValueError):
            prepare.reuse_assets(self.root, "org.example.terminal")

    def test_reject_invalid_ids_or_legacy_archive(self):
        for name in ("a", "a..b", "a.2b", "a.b/c", "com.termux", "dev.godtermux.rust",
                     "abc.я", source.PACKAGE, "org.example.abcdefghijklmnopqrstu"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                standalone.manifest(name)
        with self.assertRaises(ValueError):
            prepare.compatible(source.LEGACY_PACKAGE, "org.example.terminal")

    def test_reject_binary_without_a_path_slot(self):
        for data in (b"\0" + source.PREFIX.encode(), b"\x7fELF\0" + source.PACKAGE.encode() + b"\0"):
            self.files["bin/bad"] = data
            self.write()
            with self.assertRaisesRegex(ValueError, "binary package reference"):
                prepare.pack(self.root, self.path, {}, from_source=True)

    def test_reject_wrong_hash(self):
        self.write()
        with self.path.open("ab") as f:
            f.write(b"extra")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            source.verify(self.path)

    def test_reject_bad_content_even_with_matching_hash(self):
        for name, data in [("bin/login", b"#!/data/data/com.termux/files/usr/bin/sh\n"),
                           ("var/lib/dpkg/status", b"Package: apt\n"),
                           ("bin/bash", b"not arm64"), (source.STAGE, b""),
                           ("share/examples/termux/termux.properties", b"# /data/data/com.termux/files/home"),
                           ("etc/profile", b"export HOME=/data/data/com.termux/files/home")]:
            with self.subTest(name=name):
                original = self.files.get(name)
                self.files[name] = data
                self.write()
                with self.assertRaises(ValueError):
                    source.verify(self.path)
                if original is None:
                    del self.files[name]
                else:
                    self.files[name] = original


if __name__ == "__main__":
    unittest.main()

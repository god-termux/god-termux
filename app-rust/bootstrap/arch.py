"""Everything that differs between the supported CPU architectures. A new one starts with a row here."""
from dataclasses import dataclass


@dataclass(frozen=True)
class Arch:
    name: str           # Termux and dpkg name
    abi: str            # directory in the APK
    rust: str           # Rust target
    elf: tuple          # EI_CLASS and e_machine
    sha256: str         # pinned upstream bootstrap-NAME.zip, the same as in app/build.gradle
    linux: bool         # Arch Linux with the glibc shim and yay is ported

    @property
    def archive(self):
        return f"bootstrap-{self.name}.zip"

    def is_native(self, data):
        return (data[:4] == b"\x7fELF" and data[4] == self.elf[0]
                and int.from_bytes(data[18:20], "little") == self.elf[1])


ARCHES = {a.name: a for a in (
    Arch("aarch64", "arm64-v8a", "aarch64-linux-android", (2, 183),
         "ea2aeba8819e517db711f8c32369e89e7c52cee73e07930ff91185e1ab93f4f3", True),
    Arch("arm", "armeabi-v7a", "armv7-linux-androideabi", (1, 40),
         "a38f4d3b2f735f83be2bf54eff463e86dc32a3e2f9f861c1557c4378d249c018", False),
    Arch("x86_64", "x86_64", "x86_64-linux-android", (2, 62),
         "b7fd0f2e3a4de534be3144f9f91acc768630fc463eaf134ab2e64c545e834f7a", False),
    Arch("i686", "x86", "i686-linux-android", (1, 3),
         "f5bc0b025b9f3b420b5fcaeefc064f888f5f22a0d6fd7090f4aac0c33eb3555b", False),
)}

"""Validate an Android application ID and render the standalone manifest."""
from pathlib import Path
import re
import sys

from bootstrap.source import PACKAGE


def validate_id(name):
    if (len(name) > len(PACKAGE) or name in ("com.termux", "dev.godtermux.rust", PACKAGE)
            or not re.fullmatch(r"[a-zA-Z][a-zA-Z0-9_]*(?:\.[a-zA-Z][a-zA-Z0-9_]*)+", name)):
        raise ValueError(f"Недопустимый ID приложения {name!r}. Пример до {len(PACKAGE)} байт — org.example.terminal")
    return name


def manifest(name):
    validate_id(name)
    template = (Path(__file__).resolve().parents[1] / "AndroidManifest.xml").read_text()
    result = template.replace('package="dev.godtermux.rust"',
                              f'package="{name}" android:installLocation="internalOnly"')
    result = re.sub(r'(?m)^\s*android:sharedUserId="com\.termux"\n', '', result)
    if 'sharedUserId' in result or f'package="{name}"' not in result:
        raise ValueError("Unexpected companion manifest")
    return result.replace("GPUI Terminal Demo", "God Terminal")


if __name__ == "__main__":
    print(manifest(sys.argv[1]), end="")

"""Validate an Android application ID and render the standalone manifest."""
from pathlib import Path
import os
import re
import sys

from bootstrap.source import PACKAGE


PERMISSIONS = ("READ_EXTERNAL_STORAGE", "WRITE_EXTERNAL_STORAGE", "REQUEST_IGNORE_BATTERY_OPTIMIZATIONS",
               "REQUEST_INSTALL_PACKAGES")
# Termux's own scripts address the receiver by this class name and action.
COMPONENTS = """
        <activity
            android:name="dev.gpui.mobile.ShareActivity"
            android:label="God Terminal"
            android:exported="true"
            android:excludeFromRecents="true"
            android:taskAffinity=""
            android:theme="@android:style/Theme.Translucent.NoTitleBar">
            <intent-filter>
                <action android:name="android.intent.action.SEND" />
                <action android:name="android.intent.action.SEND_MULTIPLE" />
                <category android:name="android.intent.category.DEFAULT" />
                <data android:mimeType="*/*" />
            </intent-filter>
        </activity>

        <receiver android:name="{id}.app.TermuxOpenReceiver" android:exported="false">
            <intent-filter>
                <action android:name="{id}.app.reload_style" />
            </intent-filter>
        </receiver>

        <provider
            android:name="dev.gpui.mobile.TerminalFiles"
            android:authorities="{id}.files"
            android:exported="false"
            android:grantUriPermissions="true" />
"""
# Only in builds with GODTTY_TEST=1. DUMP belongs to adb shell, ordinary apps cannot get it.
TEST = """
        <provider
            android:name="dev.gpui.mobile.TestProvider"
            android:authorities="{id}.test"
            android:exported="true"
            android:permission="android.permission.DUMP" />
"""


def receiver(name):
    validate_id(name)
    return (f"package {name}.app;\n"
            "public final class TermuxOpenReceiver extends dev.gpui.mobile.TerminalReceiver {}\n")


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
    uses = "".join(f'    <uses-permission android:name="android.permission.{p}" />\n' for p in PERMISSIONS)
    if result.count("\n    <application") != 1 or result.count("    </application>") != 1:
        raise ValueError("Unexpected companion manifest")
    result = result.replace("\n    <application", uses + "\n    <application")
    components = COMPONENTS + (TEST if os.environ.get("GODTTY_TEST") == "1" else "")
    result = result.replace("    </application>", components.replace("{id}", name) + "    </application>")
    if 'sharedUserId' in result or f'package="{name}"' not in result:
        raise ValueError("Unexpected companion manifest")
    return result.replace("GPUI Terminal Demo", "God Terminal")


if __name__ == "__main__":
    print((receiver if sys.argv[2:] == ["--receiver"] else manifest)(sys.argv[1]), end="")

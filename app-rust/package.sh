#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="$HOME/android-sdk/platforms/android-36/android.jar"
mkdir -p target/{dex,lib/arm64-v8a}
bash compile-java.sh target
d8 --min-api 28 --lib "$sdk" --output target/dex target/classes/dev/gpui/mobile/*.class target/classes/dev/godtermux/rust/*.class
cp target/dex/classes.dex target/
if [[ ${1:-} == --java-only ]]; then exit 0; fi
cp ../god/tests/render/gpui/target/release/libterminal_demo.so target/lib/arm64-v8a/
cd target
cp base.apk unsigned.apk
zip -q unsigned.apk classes.dex lib/arm64-v8a/*.so
# Reuse the project's existing public test-key configuration.
export GPUI_TEST_STORE_PASS="$(awk '/^[[:space:]]*storePassword / {print $2;exit}' "$HOME/god-termux/termux-app/app/build.gradle" | tr -d "\\047\\042")"
apksigner sign --ks "$HOME/god-termux/termux-app/app/testkey_untrusted.jks" --ks-key-alias alias --ks-pass env:GPUI_TEST_STORE_PASS --key-pass env:GPUI_TEST_STORE_PASS --out GPUI-Terminal-Demo.apk unsigned.apk
apksigner verify --verbose GPUI-Terminal-Demo.apk
cp GPUI-Terminal-Demo.apk "$HOME/storage/downloads/GPUI-Terminal-Demo.apk"

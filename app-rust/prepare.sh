#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
rev=391d8b5bf9803020cf6eba09c5d0758d21fd17f5
if [[ ! -f target/mobile/src/android/jni.rs ]]; then
  mkdir -p target/mobile
  curl -fsSL "https://codeload.github.com/itsbalamurali/gpui-mobile/tar.gz/$rev" | tar xz --strip-components=1 -C target/mobile
fi
../god/tests/render/prepare-gpui.sh
cargo fetch --locked --target aarch64-linux-android

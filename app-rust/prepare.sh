#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
rev=391d8b5bf9803020cf6eba09c5d0758d21fd17f5
if [[ ! -f target/mobile/src/android/jni.rs ]]; then
  mkdir -p target/mobile
  curl -fsSL "https://codeload.github.com/itsbalamurali/gpui-mobile/tar.gz/$rev" | tar xz --strip-components=1 -C target/mobile
  echo "$rev" >target/mobile/.rev
fi
if [[ -f target/mobile/.rev && $(<target/mobile/.rev) != "$rev" ]]; then
  echo "target/mobile взят из другой ревизии $(<target/mobile/.rev), нужна $rev. Сохраните правки и уберите каталог." >&2
  exit 1
fi
# Локальные правки gpui-mobile (замеры для профайлера, публичные реэкспорты).
grep -q '^pub static PROBE' target/mobile/src/lib.rs || patch -d target/mobile -p1 <gpui-mobile.patch
../god/tests/render/prepare-gpui.sh
cargo fetch --locked --target aarch64-linux-android

#!/usr/bin/env bash
# Библиотека приложения на Linux x86_64 через Android NDK: ./build-ndk.sh aarch64|arm|x86_64|i686
# Нужны ANDROID_NDK_HOME, dpkg-deb и цель Rust из bootstrap/arch.py.
set -euo pipefail
cd "$(dirname "$0")"
arch=${1:?aarch64, arm, x86_64 или i686}
ndk=${ANDROID_NDK_HOME:?путь к NDK}
rust=$(python3 -c 'import sys; from bootstrap.arch import ARCHES; print(ARCHES[sys.argv[1]].rust)' "$arch")
case $arch in arm) clang=armv7a-linux-androideabi28 ;; *) clang=${rust}28 ;; esac
bin=$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/../god/tests/render/gpui/target}
libs=$CARGO_TARGET_DIR/xkb-$arch
python3 bootstrap/extra.py --lib "$arch" "$libs"
name=${rust//-/_}
export "CC_$name=$bin/$clang-clang" "CXX_$name=$bin/$clang-clang++" "AR_$name=$bin/llvm-ar"
export "CARGO_TARGET_${name^^}_LINKER=$bin/$clang-clang"
export "CARGO_TARGET_${name^^}_RUSTFLAGS=-L native=$libs"
cargo build --release --locked --lib --target "$rust"
so=$CARGO_TARGET_DIR/$rust/release/libterminal_demo.so
"$bin/llvm-strip" --strip-unneeded "$so"
"$bin/llvm-readelf" -hd "$so" | grep -E "Class|Machine|NEEDED"

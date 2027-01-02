#!/usr/bin/env bash
# Библиотека приложения на Linux x86_64 через Android NDK: ./build-ndk.sh aarch64|arm|x86_64|i686
# С GODTTY_TESTS=1 вместо библиотеки собираются тесты: app-tests и mobile-tests. Запускать их на телефоне.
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
out=$CARGO_TARGET_DIR/$rust/release
if [[ ${GODTTY_TESTS:-} != 1 ]]; then
    cargo build --release --locked --lib --target "$rust"
    so=$out/libterminal_demo.so
    "$bin/llvm-strip" --strip-unneeded "$so"
    "$bin/llvm-readelf" -hd "$so" | grep -E "Class|Machine|NEEDED"
else
    tests=$(cargo test --release --locked --lib --no-run --target "$rust" --message-format=json-render-diagnostics |
        python3 -c 'import json, sys; print(*filter(None, (json.loads(line).get("executable") for line in sys.stdin)))')
    "$bin/llvm-strip" --strip-unneeded -o "$out/app-tests" "$tests"
    # Тесты gpui-mobile собираются отдельно, с той же правкой из Git и теми же версиями.
    mobile=$CARGO_TARGET_DIR/gpui-mobile-tests
    rev=$(sed -n 's|^gpui-mobile=.*rev="\([0-9a-f]*\)".*|\1|p' Cargo.toml)
    rm -rf "$mobile"
    git init -q "$mobile"
    git -C "$mobile" fetch -q --depth 1 https://github.com/god-termux/gpui-mobile "$rev"
    git -C "$mobile" checkout -q FETCH_HEAD
    cp Cargo.lock "$mobile/"
    tests=$(cargo test --release --lib --no-run --no-default-features --manifest-path "$mobile/Cargo.toml" --target "$rust" --message-format=json-render-diagnostics |
        python3 -c 'import json, sys; print(*filter(None, (json.loads(line).get("executable") for line in sys.stdin)))')
    "$bin/llvm-strip" --strip-unneeded -o "$out/mobile-tests" "$tests"
fi

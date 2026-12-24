#!/bin/bash
# Сборка драйвера PanVK (Mesa 27 + компилятор шейдеров Kraid) для Android.
#   NDK=…/android-ndk-r27c MESA=папка_Mesa_с_патчами HOST=… DEPS=… ./build.sh ПАПКА_СБОРКИ
# HOST/bin — программы Mesa для ПК, их собирает scripts/bootstrap-host-tools.sh из panvk-kbase-android,
# DEPS — библиотеки для Android, их собирает scripts/build-android-deps.sh оттуда же.
# Ещё нужны meson, ninja, bindgen, LLVM 20 и Rust с целью aarch64-linux-android.
set -euo pipefail
: "${NDK:?}" "${MESA:?}" "${HOST:?}" "${DEPS:?}"
out=$(realpath -m "${1:?папка сборки}"); api=29
tools=$NDK/toolchains/llvm/prebuilt/linux-x86_64
export PATH=$HOST/bin:$tools/bin:$PATH
mkdir -p "$out"
cat > "$out/android.ini" <<X
[binaries]
c = 'aarch64-linux-android$api-clang'
cpp = 'aarch64-linux-android$api-clang++'
ar = 'llvm-ar'
strip = 'llvm-strip'
pkg-config = '/usr/bin/pkg-config'
rust = ['rustc', '--target=aarch64-linux-android']
[host_machine]
system = 'android'
cpu_family = 'aarch64'
cpu = 'aarch64'
endian = 'little'
[properties]
pkg_config_libdir = ['$DEPS/lib/pkgconfig']
bindgen_clang_arguments = ['--target=aarch64-linux-android$api', '--sysroot=$tools/sysroot']
X
# Библиотеки ПК не должны попасть в сборку для телефона.
unset PKG_CONFIG_PATH
again=(); if [ -f "$out/mesa/build.ninja" ]; then again=(--reconfigure); fi
meson setup "${again[@]}" "$out/mesa" "$MESA" --cross-file "$out/android.ini" -Dbuildtype=release \
    -Dplatforms=android -Dandroid-stub=true -Dandroid-strict=false \
    -Dgallium-drivers= -Dvulkan-drivers=panfrost -Dpanfrost-kmds=kbase -Dpanfrost-rust=true \
    -Dmesa-clc=system -Dprecomp-compiler=system -Degl=disabled -Dgles1=disabled -Dgles2=disabled \
    -Dopengl=false -Dglx=disabled -Dgbm=disabled -Dlibunwind=disabled -Dzstd=disabled \
    -Dcpp_link_args=-static-libstdc++
ninja -C "$out/mesa" -j "${JOBS:-$(nproc)}"
llvm-strip -o "$out/libvulkan_panfrost.so" "$out/mesa/src/panfrost/vulkan/libvulkan_panfrost.so"
sha256sum "$out/libvulkan_panfrost.so"

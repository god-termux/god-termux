#!/data/data/com.termux/files/usr/bin/bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${1:-$HERE/dist}"
PFX="${FHS_PFX:-/data/data/com.termux/files/usr}"
# aarch64, arm или x86_64. Для чужого процессора нужен FHS_CLANG: clang, который собирает под Android на нём.
ARCH="${FHS_ARCH_NAME:-aarch64}"
GCC="${PREFIX:-/data/data/com.termux/files/usr}/glibc/bin/aarch64-linux-gnu-gcc"
CLANG="${FHS_CLANG:-clang}"
RUSTC="${RUSTC:-rustc}"
TARGET=()
# Только clang из Termux сам добавляет свой путь к библиотекам и знает этот ключ.
RPATH=()
if [[ ${PREFIX:-} == /data/data/* ]]; then RPATH=(-C link-arg=-fno-termux-rpath); fi
GLIBC=(-C "linker=$GCC" -C link-arg=-fuse-ld=bfd -C link-arg=-lc -C link-arg=-ldl)
case $ARCH in
  aarch64) ;;
  arm) TARGET=(--target armv7-linux-androideabi); gnu=armv7-linux-gnueabihf ;;
  x86_64) TARGET=(--target x86_64-linux-android); gnu=x86_64-linux-gnu ;;
  *) echo "Unknown CPU $ARCH" >&2; exit 2 ;;
esac
if [[ ${FHS_SYSROOT:-} ]]; then TARGET+=(--sysroot "$FHS_SYSROOT"); fi
if [[ $ARCH != aarch64 ]]; then
  GCC=$CLANG
  # Своей glibc для чужого процессора здесь нет. Хватает пустой библиотеки с её именем:
  # функции загрузчик найдёт в настоящей.
  GLIBC=(-C linker=clang)
  for arg in "--target=$gnu" -nostdlib -fuse-ld=lld -Wl,--no-as-needed "$OUT/stub/libc.so.6"; do GLIBC+=(-C "link-arg=$arg"); done
fi
EXTRA_CFG=()
if [[ "${FHS_VM_DEFAULT:-1}" == "0" ]]; then
  EXTRA_CFG+=(--cfg 'feature="no_vm_readv"')
fi

if ! command -v "$GCC" >/dev/null; then
  echo "Missing glibc cross compiler: $GCC" >&2
  exit 1
fi
# Panic locations must not carry the build folder into the APK.
COMMON=(--remap-path-prefix "$HERE=fhs-rs" "${TARGET[@]}")
mkdir -p "$OUT"
if [[ $ARCH != aarch64 ]]; then
  mkdir -p "$OUT/stub"
  clang "--target=$gnu" -nostdlib -fuse-ld=lld -shared -Wl,-soname,libc.so.6 -o "$OUT/stub/libc.so.6" -x c /dev/null
fi

# 1. libfhs-bionic.so (Android Bionic ABI)
FHS_PFX="$PFX" "$RUSTC" "${COMMON[@]}" --edition=2024 --crate-name=fhs_bionic --crate-type=cdylib \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C "linker=$CLANG" \
  "${RPATH[@]}" \
  -C "link-arg=-Wl,-rpath=$PFX/lib" \
  -C link-arg=-lc -C link-arg=-ldl \
  "$HERE/src/lib.rs" \
  -o "$OUT/libfhs-bionic.so"

# 2. fhs-run (Bionic seccomp supervisor + --prepare-arch-loader)
FHS_PFX="$PFX" "$RUSTC" "${COMMON[@]}" --edition=2024 --crate-name=fhs_run --crate-type=bin \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C "linker=$CLANG" \
  "${RPATH[@]}" \
  -C "link-arg=-Wl,-rpath=$PFX/lib" \
  -C link-arg=-lc \
  "${EXTRA_CFG[@]}" \
  "$HERE/src/bin/fhs_run.rs" \
  -o "$OUT/fhs-run"

# 3. libfhs-nolink.so (Bionic hardlink->copy fallback)
FHS_PFX="$PFX" "$RUSTC" "${COMMON[@]}" --edition=2024 --crate-name=fhs_nolink --crate-type=cdylib \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C "linker=$CLANG" \
  "${RPATH[@]}" \
  -C "link-arg=-Wl,-rpath=$PFX/lib" \
  -C link-arg=-lc -C link-arg=-ldl \
  "$HERE/src/nolink.rs" \
  -o "$OUT/libfhs-nolink.so"

# 4. libfhs-glibc.so (Arch/Termux glibc ABI). initfirst: constructors of other libraries already need the hooks.
PATH="$(dirname "$GCC"):$PATH" FHS_PFX="$PFX" "$RUSTC" "${COMMON[@]}" --edition=2024 --crate-name=fhs_glibc --crate-type=cdylib \
  --cfg 'feature="glibc"' \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  "${GLIBC[@]}" \
  -C link-arg=-Wl,-z,initfirst \
  "$HERE/src/lib.rs" \
  -o "$OUT/libfhs-glibc.so"

# 5. libvulkan-god.so (Vulkan driver front for Mali and Adreno, loaded by Arch programs)
PATH="$(dirname "$GCC"):$PATH" "$RUSTC" "${COMMON[@]}" --edition=2024 --crate-name=vulkan_god --crate-type=cdylib \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=symbols \
  "${GLIBC[@]}" \
  "$HERE/src/gpu.rs" \
  -o "$OUT/libvulkan-god.so"

# 6. arch-launch (static: Arch programs for callers that bypass libc, see src/bin/launch.rs)
"$RUSTC" "${COMMON[@]}" --edition=2024 --crate-name=arch_launch --crate-type=bin -A linker_messages \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=symbols -C relocation-model=static \
  -C "linker=$CLANG" \
  "${RPATH[@]}" -C link-arg=-nostdlib -C link-arg=-static \
  "$HERE/src/bin/launch.rs" \
  -o "$OUT/arch-launch"

if [[ $ARCH == arm ]]; then
  # The glibc loader of armhf refuses libraries marked as soft-float, and rustc for Android marks them so.
  # No function here takes or returns a float, so the two conventions are the same: set e_flags to EABI5, hard-float.
  for lib in libfhs-glibc.so libvulkan-god.so; do
    printf '\x00\x04\x00\x05' | dd of="$OUT/$lib" bs=1 seek=36 conv=notrunc status=none
  done
fi
rm -rf "$OUT/stub"
(cd "$OUT" && sha256sum libfhs-bionic.so libfhs-glibc.so fhs-run libfhs-nolink.so libvulkan-god.so arch-launch > SHA256SUMS)
(cd "$OUT" && sha256sum --quiet -c SHA256SUMS)

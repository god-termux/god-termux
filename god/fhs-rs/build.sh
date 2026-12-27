#!/data/data/com.termux/files/usr/bin/bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${1:-$HERE/dist}"
PFX="${FHS_PFX:-/data/data/com.termux/files/usr}"
GCC="${PREFIX:-/data/data/com.termux/files/usr}/glibc/bin/aarch64-linux-gnu-gcc"
EXTRA_CFG=()
if [[ "${FHS_VM_DEFAULT:-1}" == "0" ]]; then
  EXTRA_CFG+=(--cfg 'feature="no_vm_readv"')
fi

if [[ ! -x "$GCC" ]]; then
  echo "Missing glibc cross compiler: $GCC" >&2
  exit 1
fi
# Panic locations must not carry the build folder into the APK.
COMMON=(--remap-path-prefix "$HERE=fhs-rs")
mkdir -p "$OUT"

# 1. libfhs-bionic.so (Android Bionic ABI)
FHS_PFX="$PFX" rustc "${COMMON[@]}" --edition=2024 --crate-name=fhs_bionic --crate-type=cdylib \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C linker=clang \
  -C link-arg=-fno-termux-rpath \
  -C "link-arg=-Wl,-rpath=$PFX/lib" \
  -C link-arg=-lc -C link-arg=-ldl \
  "$HERE/src/lib.rs" \
  -o "$OUT/libfhs-bionic.so"

# 2. fhs-run (Bionic seccomp supervisor + --prepare-arch-loader)
FHS_PFX="$PFX" rustc "${COMMON[@]}" --edition=2024 --crate-name=fhs_run --crate-type=bin \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C linker=clang \
  -C link-arg=-fno-termux-rpath \
  -C "link-arg=-Wl,-rpath=$PFX/lib" \
  -C link-arg=-lc \
  "${EXTRA_CFG[@]}" \
  "$HERE/src/bin/fhs_run.rs" \
  -o "$OUT/fhs-run"

# 3. libfhs-nolink.so (Bionic hardlink->copy fallback)
FHS_PFX="$PFX" rustc "${COMMON[@]}" --edition=2024 --crate-name=fhs_nolink --crate-type=cdylib \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C linker=clang \
  -C link-arg=-fno-termux-rpath \
  -C "link-arg=-Wl,-rpath=$PFX/lib" \
  -C link-arg=-lc -C link-arg=-ldl \
  "$HERE/src/nolink.rs" \
  -o "$OUT/libfhs-nolink.so"

# 4. libfhs-glibc.so (Arch/Termux glibc ABI). initfirst: constructors of other libraries already need the hooks.
PATH="$(dirname "$GCC"):$PATH" FHS_PFX="$PFX" rustc "${COMMON[@]}" --edition=2024 --crate-name=fhs_glibc --crate-type=cdylib \
  --cfg 'feature="glibc"' \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=debuginfo \
  -C "linker=$GCC" \
  -C link-arg=-fuse-ld=bfd \
  -C link-arg=-Wl,-z,initfirst \
  -C link-arg=-lc -C link-arg=-ldl \
  "$HERE/src/lib.rs" \
  -o "$OUT/libfhs-glibc.so"

# 5. libvulkan-god.so (Vulkan driver front for Mali and Adreno, loaded by Arch programs)
PATH="$(dirname "$GCC"):$PATH" rustc "${COMMON[@]}" --edition=2024 --crate-name=vulkan_god --crate-type=cdylib \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=symbols \
  -C "linker=$GCC" \
  -C link-arg=-fuse-ld=bfd \
  -C link-arg=-lc -C link-arg=-ldl \
  "$HERE/src/gpu.rs" \
  -o "$OUT/libvulkan-god.so"

# 6. arch-launch (static: Arch programs for callers that bypass libc, see src/bin/launch.rs)
rustc "${COMMON[@]}" --edition=2024 --crate-name=arch_launch --crate-type=bin -A linker_messages \
  -C opt-level=2 -C panic=abort -C codegen-units=1 -C strip=symbols -C relocation-model=static \
  -C linker=clang \
  -C link-arg=-fno-termux-rpath -C link-arg=-nostdlib -C link-arg=-static \
  "$HERE/src/bin/launch.rs" \
  -o "$OUT/arch-launch"
(cd "$OUT" && sha256sum libfhs-bionic.so libfhs-glibc.so fhs-run libfhs-nolink.so libvulkan-god.so arch-launch > SHA256SUMS)
(cd "$OUT" && sha256sum --quiet -c SHA256SUMS)

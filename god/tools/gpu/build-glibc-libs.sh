#!/data/data/com.termux/files/usr/bin/bash
# Stage optional PanVK dependencies from the local Arch Linux ARM tree.
# The runtime loads Wayland directly from Arch. This directory is only for
# manual driver builds and is never bundled with the Android bootstrap.
set -e
LIB=$PREFIX/arch/usr/lib
if [[ ! -f "$LIB/libwayland-client.so.0" ]]; then
  echo 'Missing Arch Wayland client. Run garch install wayland' >&2
  exit 1
fi
OUT=${GOD_LIBS:-$HOME/god-libs-arch}
W=${TMPDIR:-/tmp}/god-libs-arch-build
mkdir -p "$OUT" "$W"
cp -L "$LIB/libwayland-client.so.0" "$OUT/libwayland-client.so.0"
if [[ -f "$LIB/libSPIRV-Tools.so" ]]; then
  cp -L "$LIB/libSPIRV-Tools.so" "$OUT/libSPIRV-Tools.so"
fi
cd "$W"
export PATH="$PREFIX/glibc/bin:$PATH"
# --- libSPIRV-Tools.so
if [ ! -f "$OUT/libSPIRV-Tools.so" ]; then
  [ -d SPIRV-Tools ] || git clone --depth 1 https://github.com/KhronosGroup/SPIRV-Tools.git
  HREV=$(grep -o "spirv_headers_revision': '[0-9a-f]*" SPIRV-Tools/DEPS | grep -o '[0-9a-f]\{40\}')
  if [ ! -d SPIRV-Headers ]; then git clone https://github.com/KhronosGroup/SPIRV-Headers.git; fi
  git -C SPIRV-Headers checkout -q "$HREV"
  [ -f b/build.ninja ] || cmake -S SPIRV-Tools -B b -G Ninja -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON -DSPIRV_SKIP_TESTS=ON -DSPIRV_SKIP_EXECUTABLES=ON \
    -DSPIRV-Headers_SOURCE_DIR="$W/SPIRV-Headers" -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
    -DCMAKE_C_COMPILER=aarch64-linux-gnu-gcc -DCMAKE_CXX_COMPILER=aarch64-linux-gnu-g++ -DCMAKE_INSTALL_RPATH= -DCMAKE_SKIP_RPATH=ON
  cmake --build b -j2
  # the shared target is libSPIRV-Tools-shared.so; the driver asks for the name libSPIRV-Tools.so (C API only: spvContextCreate, spvBinaryToText, ...)
  cp -L b/source/libSPIRV-Tools-shared.so "$OUT/libSPIRV-Tools.so"; echo "libSPIRV-Tools.so: $(readelf -d "$OUT/libSPIRV-Tools.so" | grep SONAME)"
fi
ls -l "$OUT"

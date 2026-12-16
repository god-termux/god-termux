#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
case "$(rustc -vV)" in
  *"host: aarch64-linux-android"*) ;;
  *) echo "Run natively in arm64 Android Termux" >&2; exit 1 ;;
esac
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export WGPU_BACKEND=vulkan
export WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER=1
./prepare-gpui.sh
config="paths=[\"$PWD/gpui/target/gpui-pre-wgpu-0.3.12\"]"
if [[ -z ${VK_ICD_FILENAMES:-} && -z ${VK_DRIVER_FILES:-} && -f "$HOME/gpu-drivers/zenith/icd-android.json" ]]; then
  export VK_ICD_FILENAMES="$HOME/gpu-drivers/zenith/icd-android.json"
  export PANVK_NO_AFBC=1
fi
for project in wgpu gpui; do
  cargo build --config "$config" --release --locked --manifest-path "$project/Cargo.toml"
done
# Balance first-run and thermal effects. No compilation during measurements.
for project in wgpu gpui gpui wgpu; do
  echo "=== $project ==="
  cargo run --config "$config" --quiet --release --locked --manifest-path "$project/Cargo.toml"
done

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
./prepare-gpui.sh
export WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER=1
if [[ -z ${VK_ICD_FILENAMES:-} && -z ${VK_DRIVER_FILES:-} && -f "$HOME/gpu-drivers/zenith/icd-android.json" ]]; then
 export VK_ICD_FILENAMES="$HOME/gpu-drivers/zenith/icd-android.json" PANVK_NO_AFBC=1
fi
exec cargo run --offline --locked --config "paths=[\"$PWD/gpui/target/gpui-pre-wgpu-0.3.12\"]" --release --manifest-path gpui/Cargo.toml --example terminal -- --test

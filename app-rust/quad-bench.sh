#!/usr/bin/env bash
# Run after cargo build --release --examples with the demo's local wgpu override.
set -euo pipefail
cd "$(dirname "$0")"
export WGPU_BACKEND=vulkan WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER=1
if [[ -z ${VK_DRIVER_FILES:-} && -z ${VK_ICD_FILENAMES:-} ]]; then
    export VK_ICD_FILENAMES="$HOME/gpu-drivers/zenith/icd-android.json" PANVK_NO_AFBC=1
fi
info=$(vulkaninfo --summary 2>&1)
grep -E 'deviceName|deviceType|driverName' <<<"$info"
if grep -q 'PHYSICAL_DEVICE_TYPE_CPU' <<<"$info"; then
    echo 'Software Vulkan detected, skipping hardware measurements.' >&2
    exit 1
fi
bin=../god/tests/render/gpui/target/release/examples
"$bin/quad_check"
for v in 0 1 1 0; do
    echo "uniform=$v clear=$v"
    GPUI_BENCH_CONFIG="$(printf 'timestamps=1\nuniform=%s\nclear=%s' "$v" "$v")" "$bin/quad_bench"
done

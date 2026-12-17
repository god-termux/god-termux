#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
# Use a local source copy so the shared Cargo registry stays unchanged.
dest="$PWD/gpui/target/gpui-pre-wgpu-0.3.12"
if [[ ! -f "$dest/.prepared" ]]; then
  cargo fetch --locked --manifest-path gpui/Cargo.toml --target aarch64-linux-android
  src=$(cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android --manifest-path gpui/Cargo.toml |
    python -c 'import json, sys, os; print(next(os.path.dirname(p["manifest_path"]) for p in json.load(sys.stdin)["packages"] if p["name"]=="gpui-pre-wgpu" and p["version"]=="0.3.12"))')
  mkdir -p "$dest"
  cp -R "$src/." "$dest/"
  # Restore the mobile renderer and its profiling hooks after a clean build.
  # Only patch a fresh copy. Keep local edits in an already prepared tree.
  chmod u+w "$dest"/src/{gpui_wgpu.rs,wgpu_context.rs,wgpu_atlas.rs,wgpu_renderer.rs,shaders.wgsl,shaders_webgl.wgsl}
  patch --batch --forward -p1 -d "$dest" < "$PWD/../../../app-rust/gpui-renderer.patch"
  touch "$dest/.prepared"
fi

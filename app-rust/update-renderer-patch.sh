#!/usr/bin/env bash
# Save local changes to the pinned renderer without modifying Cargo's registry.
set -euo pipefail
cd "$(dirname "$0")"
name=gpui-pre-wgpu-0.3.12
local_src="../god/tests/render/gpui/target/$name/src"
registries=("${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$name"/src)
[[ ${#registries[@]} -eq 1 && -d ${registries[0]} ]] || { echo "Expected one registry copy of $name" >&2; exit 1; }
original=${registries[0]}
tmp=$(mktemp -d "$PWD/target/renderer-patch.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cp -R "$original" "$tmp/src"
chmod -R u+w "$tmp/src"
for f in gpui_wgpu.rs wgpu_context.rs wgpu_atlas.rs shaders.wgsl shaders_webgl.wgsl wgpu_renderer.rs retained.rs; do
    source="$original/$f"
    label="a/src/$f"
    if [[ $f == retained.rs ]]; then source=/dev/null; label=/dev/null; fi
    diff -u --label "$label" --label "b/src/$f" "$source" "$local_src/$f" || test "$?" = 1
done >"$tmp/renderer.patch"
# Empty context lines also parse without a space and pass git diff --check.
sed -i 's/^ $//' "$tmp/renderer.patch"
patch --batch --forward -s -p1 -d "$tmp" <"$tmp/renderer.patch"
diff -qr "$tmp/src" "$local_src"
mv "$tmp/renderer.patch" gpui-renderer.patch

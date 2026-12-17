#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
repo="$(cd .. && pwd)"
cache="$repo/god/tests/render/gpui/target"
export CARGO_TARGET_DIR="$cache"
export RUSTC_WRAPPER=""
grep -q "^pub fn mark_text_input_dirty()" target/mobile/src/lib.rs || sed -i 's/^pub(crate) fn mark_text_input_dirty()/pub fn mark_text_input_dirty()/' target/mobile/src/lib.rs
grep -q "^pub use raw_window_handle;" target/mobile/src/lib.rs || sed -i 's/^pub use gpui;/pub use anyhow;\npub use futures::channel::oneshot;\npub use gpui;\npub use raw_window_handle;/' target/mobile/src/lib.rs
exec taskset -c 0-7 cargo build -j3 --release --offline --manifest-path Cargo.toml --config "paths=[\"$cache/gpui-pre-wgpu-0.3.12\"]"

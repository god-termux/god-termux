#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
repo="$(cd .. && pwd)"
cache="$repo/god/tests/render/gpui/target"
export CARGO_TARGET_DIR="$cache"
exec taskset -c 0-7 cargo build -j3 --release --offline --locked --manifest-path Cargo.toml

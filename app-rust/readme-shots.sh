#!/usr/bin/env bash
# Снимает картинки для README тестом readme_pictures и кладёт их в docs/images. Телефон и экран не нужны.
set -euo pipefail
cd "$(dirname "$0")"
command -v cwebp >/dev/null || { echo "Нужен cwebp: pkg install libwebp" >&2; exit 1; }
command -v script >/dev/null || { echo "Нужен script: pkg install util-linux" >&2; exit 1; }
out=$(mktemp -d); trap 'rm -r "$out"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/cargo-test}"
MACRO_PNG=$out cargo test -j4 --locked --offline --release --lib readme_pictures -- --ignored
mkdir -p ../docs/images
for f in "$out"/*.png; do cwebp -quiet -q 85 "$f" -o "../docs/images/$(basename "$f" .png).webp"; done
ls -l ../docs/images

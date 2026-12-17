#!/usr/bin/env bash
# Исходники gpui-mobile и рендерера лежат в vendor/; здесь только загрузка остальных крейтов.
set -euo pipefail
cd "$(dirname "$0")"
cargo fetch --locked --target aarch64-linux-android

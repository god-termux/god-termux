#!/usr/bin/env bash
# Подписывает APK, собранный на GitHub: ./sign.sh unsigned.apk God-Termux-arm.apk
# Ключ тот же, что у package.sh --standalone. Если его нет, скрипт остановится, а не создаст новый.
set -euo pipefail
in=${1:?unsigned.apk} out=${2:?имя готового APK}
keys="${GPUI_SIGNING_DIR:-$HOME/.config/god-termux/standalone}"
[[ -s $keys/signing.p12 && -s $keys/pass ]] || { echo "Нет ключа в $keys" >&2; exit 1; }
apksigner sign --ks "$keys/signing.p12" --ks-key-alias gpui --ks-pass "file:$keys/pass" --out "$out" "$in"
apksigner verify "$out"
aapt2 dump badging "$out" | grep -E "^(package|native-code)"

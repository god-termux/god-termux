#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="$HOME/android-sdk/platforms/android-36/android.jar"
out=target
variant=()
native=../god/tests/render/gpui/target/release/libterminal_demo.so
case "${1:-}" in
    --standalone)
        out=target/standalone
        variant=(--standalone)
        native=${GPUI_NATIVE_LIB:-$native}
        if ! LC_ALL=C grep -aqF '.gpui-bootstrap-v1' "$native"; then
            echo "Сначала соберите библиотеку с bootstrap через ./build-native.sh" >&2
            exit 1
        fi
        ./prepare-bootstrap.py
        ;;
    ""|--java-only) ;;
    *) echo "Использование: ./package.sh [--standalone|--java-only]" >&2; exit 2 ;;
esac
mkdir -p "$out"/{dex,lib/arm64-v8a}
bash compile-java.sh "$out" "${variant[@]}"
d8 --min-api 28 --lib "$sdk" --output "$out/dex" "$out"/classes/dev/gpui/mobile/*.class "$out"/classes/dev/godtermux/rust/*.class
cp "$out/dex/classes.dex" "$out/"
if [[ ${1:-} == --java-only ]]; then exit 0; fi
cp "$native" "$out/lib/arm64-v8a/libterminal_demo.so"
cd "$out"
cp base.apk unsigned.apk
zip -q unsigned.apk classes.dex lib/arm64-v8a/libterminal_demo.so
if [[ ${1:-} == --standalone ]]; then
    zip -q unsigned.apk assets/termux/{manifest.json,bootstrap.bin,runtime.bin}
    # A separate key keeps this clean-install build away from the companion's public test key.
    umask 077
    keys="${GPUI_SIGNING_DIR:-$HOME/.config/god-termux/standalone}"
    mkdir -p "$keys"
    if [[ ! -e "$keys/signing.p12" ]]; then
        if [[ ! -e "$keys/pass" ]]; then
            python3 -c 'import secrets; print(secrets.token_hex(32))' >"$keys/pass"
        fi
        keytool -genkeypair -alias gpui -keystore "$keys/signing.p12" -storetype PKCS12 \
            -storepass:file "$keys/pass" -keyalg RSA -keysize 3072 -validity 10000 -dname "CN=God Termux GPUI"
    fi
    apk=God-Termux-Standalone.apk
    apksigner sign --ks "$keys/signing.p12" --ks-key-alias gpui --ks-pass "file:$keys/pass" \
        --out "$apk" unsigned.apk
    apksigner verify --verbose "$apk"
    aapt2 dump badging "$apk" | grep "^package: name='com.termux'"
    echo "Готово: $PWD/$apk. Для чистой установки, не обновляйте работающий Termux."
    exit 0
fi
# Reuse the project's existing public test-key configuration.
export GPUI_TEST_STORE_PASS="$(awk '/^[[:space:]]*storePassword / {print $2;exit}' "$HOME/god-termux/termux-app/app/build.gradle" | tr -d "\\047\\042")"
apksigner sign --ks "$HOME/god-termux/termux-app/app/testkey_untrusted.jks" --ks-key-alias alias --ks-pass env:GPUI_TEST_STORE_PASS --key-pass env:GPUI_TEST_STORE_PASS --out GPUI-Terminal-Demo.apk unsigned.apk
apksigner verify --verbose GPUI-Terminal-Demo.apk
cp GPUI-Terminal-Demo.apk "$HOME/storage/downloads/GPUI-Terminal-Demo.apk"

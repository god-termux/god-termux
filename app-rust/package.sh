#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="${GODTTY_SDK:-$HOME/android-sdk}/platforms/android-36/android.jar"
out=target
# aarch64, arm, x86_64 or i686, see bootstrap/arch.py.
export GODTTY_ARCH=${GODTTY_ARCH:-aarch64}
read -r abi rust < <(python3 -c 'import sys; from bootstrap.arch import ARCHES; a = ARCHES[sys.argv[1]]; print(a.abi, a.rust)' "$GODTTY_ARCH")
[[ ${abi:-} ]] || { echo "Неизвестный процессор $GODTTY_ARCH" >&2; exit 2; }
variant=()
repackage=false
cache=../god/tests/render/gpui/target
if [[ $GODTTY_ARCH == aarch64 ]]; then native=$cache/release/libterminal_demo.so; else native=$cache/$rust/release/libterminal_demo.so; fi
case "${1:-}" in
    --standalone)
        out=target/standalone
        if [[ $GODTTY_ARCH != aarch64 ]]; then out+=-$GODTTY_ARCH; fi
        variant=(--standalone)
        native=${GPUI_NATIVE_LIB:-$native}
        export GODTTY_PACKAGE=${GODTTY_PACKAGE:-dev.godtty}
        opts=("${@:2}")
        if [[ ${opts[0]:-} && ${opts[0]} != --* ]]; then
            GODTTY_PACKAGE=${opts[0]}
            opts=("${opts[@]:1}")
        fi
        if [[ ${#opts[@]} == 1 && ${opts[0]} == --repackage ]]; then
            repackage=true
            native="$out/lib/$abi/libterminal_demo.so"
            variant+=(--manifest-only)
            opts=(--reuse-assets)
            if [[ ! -s $out/classes.dex || ! -s $out/res/res.zip ]]; then
                echo "Сначала выполните ./package.sh --standalone без --repackage" >&2
                exit 1
            fi
        elif (( ${#opts[@]} )); then
            echo "Использование: ./package.sh --standalone [ID] [--repackage]" >&2
            exit 2
        fi
        # The compiler may inline the marker's bytes, so look for the text of the relocation error.
        if ! LC_ALL=C grep -aqF 'нужен переносимый bootstrap' "$native"; then
            echo "Сначала соберите библиотеку с bootstrap через ./build-native.sh" >&2
            exit 1
        fi
        ./prepare-bootstrap.py --out "$out/assets/termux" --app-id "$GODTTY_PACKAGE" "${opts[@]}"
        ;;
    ""|--java-only) ;;
    *) echo "Использование: ./package.sh [--standalone|--java-only]" >&2; exit 2 ;;
esac
mkdir -p "$out"/{dex,lib/$abi}
bash compile-java.sh "$out" "${variant[@]}"
if ! $repackage; then
    mapfile -d '' classes < <(find "$out/classes" -name '*.class' -print0)
    d8 --min-api 28 --lib "$sdk" --output "$out/dex" "${classes[@]}"
    cp "$out/dex/classes.dex" "$out/"
    if [[ ${1:-} == --java-only ]]; then exit 0; fi
    cp "$native" "$out/lib/$abi/libterminal_demo.so"
    # The Wayland compositor links it for keyboard layouts.
    if [[ $GODTTY_ARCH != aarch64 && -z ${GPUI_XKB_LIB:-} ]]; then
        python3 bootstrap/extra.py --lib "$GODTTY_ARCH" "$out/xkb"
        GPUI_XKB_LIB=$out/xkb/libxkbcommon.so
    fi
    cp -L "${GPUI_XKB_LIB:-$PREFIX/lib/libxkbcommon.so}" "$out/lib/$abi/libxkbcommon.so"
    rm -f "$out/lib/$abi/libwlshot.so"
    # Android unpacks and allows running only files named like libraries.
    if [[ ${GODTTY_TEST:-} == 1 ]]; then cp "${native%/*}/examples/wlshot" "$out/lib/$abi/libwlshot.so"; fi
fi
# The packed GPU driver and its number, see gpu-driver/README.md. Without it the app has no such option.
driver=$PWD/gpu-driver/driver.xz
rm -rf "$out/assets/gpu"
if [[ $GODTTY_ARCH == aarch64 && -s $driver ]]; then
    mkdir -p "$out/assets/gpu"
    cp "$driver" "$out/assets/gpu/"
    sha256sum "$driver" | cut -c1-16 >"$out/assets/gpu/id"
fi
cd "$out"
cp base.apk unsigned.apk
zip -q unsigned.apk classes.dex lib/$abi/*.so
if [[ -d assets/gpu ]]; then zip -q unsigned.apk assets/gpu/{id,driver.xz}; fi
if [[ ${1:-} == --standalone ]]; then
    zip -q unsigned.apk assets/termux/{manifest.json,bootstrap.bin,runtime.bin}
    # GitHub stops here: the signing key stays with its owner, see sign.sh.
    if [[ ${GODTTY_UNSIGNED:-} == 1 ]]; then
        echo "Готово без подписи: $PWD/unsigned.apk"
        exit 0
    fi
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
    if [[ $GODTTY_PACKAGE != dev.godtty ]]; then apk="God-Termux-$GODTTY_PACKAGE.apk"; fi
    if [[ $GODTTY_ARCH != aarch64 ]]; then apk="${apk%.apk}-$GODTTY_ARCH.apk"; fi
    apksigner sign --ks "$keys/signing.p12" --ks-key-alias gpui --ks-pass "file:$keys/pass" \
        --out "$apk" unsigned.apk
    apksigner verify --verbose "$apk"
    aapt2 dump badging "$apk" | grep -F "package: name='$GODTTY_PACKAGE'"
    echo "Готово: $PWD/$apk. Отдельный пакет $GODTTY_PACKAGE."
    exit 0
fi
# Reuse the project's existing public test-key configuration.
export GPUI_TEST_STORE_PASS="$(awk '/^[[:space:]]*storePassword / {print $2;exit}' "$HOME/god-termux/termux-app/app/build.gradle" | tr -d "\\047\\042")"
apksigner sign --ks "$HOME/god-termux/termux-app/app/testkey_untrusted.jks" --ks-key-alias alias --ks-pass env:GPUI_TEST_STORE_PASS --key-pass env:GPUI_TEST_STORE_PASS --out GPUI-Terminal-Demo.apk unsigned.apk
apksigner verify --verbose GPUI-Terminal-Demo.apk
cp GPUI-Terminal-Demo.apk "$HOME/storage/downloads/GPUI-Terminal-Demo.apk"

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="${GODTTY_SDK:-$HOME/android-sdk}/platforms/android-36/android.jar"
out=${1:?output directory required}
shift
mkdir -p "$out"/{classes,gen,res}
manifest=AndroidManifest.xml
receiver=()
if [[ ${1:-} == --standalone ]]; then
    shift
    manifest="$out/AndroidManifest.xml"
    python3 -m bootstrap.standalone "${GODTTY_PACKAGE:-dev.godtty}" >"$manifest"
    receiver=("$out/gen/TermuxOpenReceiver.java")
    python3 -m bootstrap.standalone "${GODTTY_PACKAGE:-dev.godtty}" --receiver >"${receiver[0]}"
    if [[ ${GODTTY_TEST:-} == 1 ]]; then receiver+=(TestProvider.java); fi
fi
if [[ ${1:-} != --manifest-only ]]; then
    aapt2 compile --dir res -o "$out"/res/res.zip
fi
aapt2 link -I "$sdk" --manifest "$manifest" -R "$out"/res/res.zip -o "$out"/base.apk
if [[ ${1:-} == --manifest-only ]]; then exit 0; fi
javac -classpath "$sdk" -d "$out"/classes Rust.java Editor.java TerminalActivity.java TerminalService.java \
    TerminalReceiver.java TerminalFiles.java ShareActivity.java "${receiver[@]}" "$@"

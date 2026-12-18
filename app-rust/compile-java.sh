#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="$HOME/android-sdk/platforms/android-36/android.jar"
out=${1:?output directory required}
shift
mkdir -p "$out"/{classes,gen,res}
manifest=AndroidManifest.xml
if [[ ${1:-} == --standalone ]]; then
    shift
    manifest="$out/AndroidManifest.xml"
    sed -e 's/package="dev.godtermux.rust"/package="dev.godtty" android:installLocation="internalOnly"/' \
        -e '/android:sharedUserId=/d' -e 's/GPUI Terminal Demo/God Terminal/' \
        AndroidManifest.xml >"$manifest"
    grep -q 'package="dev.godtty"' "$manifest"
    if grep -q 'sharedUserId' "$manifest"; then exit 1; fi
fi
aapt2 compile --dir res -o "$out"/res/res.zip
aapt2 link -I "$sdk" --manifest "$manifest" --custom-package dev.godtermux.rust -R "$out"/res/res.zip --java "$out"/gen -o "$out"/base.apk
java_src=vendor/gpui-mobile/src/android/java/dev/gpui/mobile
sed -e 's/private static native void nativeIme(long session, int kind, String text, int start, int end);/private void nativeIme(long session, int kind, String text, int start, int end) { if(kind==1) TerminalActivity.commit(text); else if(kind==2 || kind==3) for(int i=0;i<start;i++) TerminalActivity.commit(String.valueOf((char)127)); }/' \
    -e 's/int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE;/int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;/' \
    "$java_src/GpuiInputActivity.java" >"$out"/GpuiInputActivity.java
javac -classpath "$sdk" -d "$out"/classes "$out"/gen/dev/godtermux/rust/R.java "$out"/GpuiInputActivity.java "$java_src/GpuiPlatformView.java" DraftEditText.java TerminalActivity.java TerminalService.java "$@"

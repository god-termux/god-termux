#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sdk="$HOME/android-sdk/platforms/android-36/android.jar"
mkdir -p target/{classes,dex,gen,res,lib/arm64-v8a}
aapt2 compile --dir res -o target/res/res.zip
aapt2 link -I "$sdk" --manifest AndroidManifest.xml -R target/res/res.zip --java target/gen -o target/base.apk
java_src=target/mobile/src/android/java/dev/gpui/mobile
sed -e 's/private static native void nativeIme(long session, int kind, String text, int start, int end);/private void nativeIme(long session, int kind, String text, int start, int end) { if(kind==1) TerminalActivity.commit(text); else if(kind==2 || kind==3) for(int i=0;i<start;i++) TerminalActivity.commit(String.valueOf((char)127)); }/' \
    -e 's/int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE;/int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;/' \
    "$java_src/GpuiInputActivity.java" >target/GpuiInputActivity.java
javac -classpath "$sdk" -d target/classes target/gen/dev/godtermux/rust/R.java target/GpuiInputActivity.java "$java_src/GpuiPlatformView.java" DraftEditText.java TerminalActivity.java TerminalService.java
d8 --min-api 28 --lib "$sdk" --output target/dex target/classes/dev/gpui/mobile/*.class target/classes/dev/godtermux/rust/*.class
cp target/dex/classes.dex target/
if [[ ${1:-} == --java-only ]]; then exit 0; fi
cp ../god/tests/render/gpui/target/release/libterminal_demo.so target/lib/arm64-v8a/
cd target
cp base.apk unsigned.apk
zip -q unsigned.apk classes.dex lib/arm64-v8a/*.so
# Reuse the project's existing public test-key configuration.
export GPUI_TEST_STORE_PASS="$(awk '/^[[:space:]]*storePassword / {print $2;exit}' "$HOME/god-termux/termux-app/app/build.gradle" | tr -d "\\047\\042")"
apksigner sign --ks "$HOME/god-termux/termux-app/app/testkey_untrusted.jks" --ks-key-alias alias --ks-pass env:GPUI_TEST_STORE_PASS --key-pass env:GPUI_TEST_STORE_PASS --out GPUI-Terminal-Demo.apk unsigned.apk
apksigner verify --verbose GPUI-Terminal-Demo.apk
cp GPUI-Terminal-Demo.apk "$HOME/storage/downloads/GPUI-Terminal-Demo.apk"

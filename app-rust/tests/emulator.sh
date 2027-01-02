#!/usr/bin/env bash
# Проверка APK в эмуляторе Android на GitHub: ./emulator.sh файл.apk папка_для_снимков
# Ставит APK, открывает, вводит команду в терминал и читает её ответ из файла.
set -uo pipefail
apk=$1 out=$2 id=dev.godtty
mkdir -p "$out"
home=/data/data/$id/files/home
adb root >/dev/null; sleep 3; adb wait-for-device
adb shell getprop ro.product.cpu.abi
adb install "$apk" || exit 1
adb shell pm grant $id android.permission.POST_NOTIFICATIONS 2>/dev/null
# Иначе Android спросит о работе в фоне, и окно вопроса заберёт ввод.
adb shell dumpsys deviceidle whitelist +$id
adb logcat -c
adb shell am start -W -n $id/dev.gpui.mobile.TerminalActivity
shot() { adb exec-out screencap -p >"$out/$1.png"; }
for _ in $(seq 40); do
    sleep 3
    if adb shell "ps -A -o NAME,ARGS" | grep -qE "^(bash|login)|/bash"; then break; fi
done
sleep 8; shot 1-start
# Кавычки нужны оболочке Android: без них она сама выполнит то, что после `;` и `>`.
say() { adb shell "input text '${1// /%s}'"; adb shell input keyevent 66; sleep "${2:-4}"; }
say "uname -m >out.txt; bash --version | head -1 >>out.txt; curl --version | head -1 >>out.txt; echo done >>out.txt" 6
shot 2-command
adb shell cat $home/out.txt | tee "$out/out.txt"

# Терминал в браузере: включаем его в настройках, как сделал бы пользователь, и открываем в Chrome.
if command -v google-chrome >/dev/null; then
    key=test-test-test port=23456 ui=$home/.termux/god-ui.json
    adb shell am force-stop $id
    owner=$(adb shell stat -c %U $home)
    adb shell "echo '{\"ui\":{\"asked_background\":true,\"web\":{\"on\":true,\"port\":$port,\"key\":\"$key\"}}}' >$ui; chown $owner:$owner $ui; chmod 600 $ui; restorecon $ui"
    adb shell am start -W -n $id/dev.gpui.mobile.TerminalActivity
    sleep 8
    adb forward tcp:$port tcp:$port
    npm install --silent --no-save --prefix "$RUNNER_TEMP/web" puppeteer-core
    cp "$(dirname "$0")/browser.mjs" "$RUNNER_TEMP/web/"
    timeout 240 node "$RUNNER_TEMP/web/browser.mjs" "http://127.0.0.1:$port/" "$key" "$out" 2>&1 | tee "$out/browser.txt"
    web=${PIPESTATUS[0]}
    shot 3-phone-with-browser
fi
adb shell "ps -A -o USER,PID,RSS,NAME | grep -E 'godtty|bash'" | tee "$out/ps.txt"
adb logcat -d >"$out/logcat.txt"
grep -E "FATAL EXCEPTION|Fatal signal|RustPanic|panicked" -A12 "$out/logcat.txt" | head -60
grep -q '^done' "$out/out.txt" && [[ ${web:-0} == 0 ]]

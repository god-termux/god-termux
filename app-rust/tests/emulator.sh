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

# Мод «Терминал в браузере» из каталога: кладём его, включаем в настройках, как сделал бы пользователь, и открываем в Chrome.
if command -v google-chrome >/dev/null; then
    key=test-test-test port=23456 site=https://god-termux.github.io/mods/
    work=$RUNNER_TEMP/web mod=$home/.termux/mods/browser data=$home/.config/god-termux/mods/browser
    mkdir -p "$work/browser"
    cpu=$(adb shell getprop ro.product.cpu.abi | tr -d '\r')
    url=$(curl -fsS "$site/v2/index.json" | python3 -c 'import json, sys; print(next(m for m in json.load(sys.stdin)["mods"] if m["name"] == "browser")["files"][sys.argv[1]]["url"])' "$cpu")
    curl -fsS "$site$url" | tar xz -C "$work/browser"
    curl -fsS -o "$work/check.mjs" "https://raw.githubusercontent.com/god-termux/mods/main/mods/browser/check.mjs"
    adb shell am force-stop $id
    owner=$(adb shell stat -c %U $home)
    adb push "$work/browser" /data/local/tmp/ >/dev/null
    adb shell "mkdir -p $home/.termux/mods $data; rm -rf $mod; cp -r /data/local/tmp/browser $mod; chmod 755 $mod/bin/browser
        echo '{\"port\":$port,\"key\":\"$key\"}' >$data/settings.json
        echo '{\"ui\":{\"asked_background\":true,\"mods\":[\"browser\"]}}' >$home/.termux/god-ui.json
        chown -R $owner:$owner $home/.termux $home/.config; restorecon -R $home/.termux $home/.config"
    adb shell am start -W -n $id/dev.gpui.mobile.TerminalActivity
    sleep 8
    adb forward tcp:$port tcp:$port
    npm install --silent --no-save --prefix "$work" puppeteer-core
    timeout 240 node "$work/check.mjs" "http://127.0.0.1:$port/" "$key" "$out" 2>&1 | tee "$out/browser.txt"
    web=${PIPESTATUS[0]}
    shot 3-phone-with-browser
    adb shell "cat $home/../usr/var/run/god-mods/browser.log" | tee "$out/mod.log"
fi
adb shell "ps -A -o USER,PID,RSS,NAME | grep -E 'godtty|bash'" | tee "$out/ps.txt"
adb logcat -d >"$out/logcat.txt"
grep -E "FATAL EXCEPTION|Fatal signal|RustPanic|panicked" -A12 "$out/logcat.txt" | head -60
grep -q '^done' "$out/out.txt" && [[ ${web:-0} == 0 ]]

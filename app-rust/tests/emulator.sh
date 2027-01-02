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
adb shell "ps -A -o USER,PID,RSS,NAME | grep -E 'godtty|bash'" | tee "$out/ps.txt"
adb logcat -d >"$out/logcat.txt"
grep -E "FATAL EXCEPTION|Fatal signal|RustPanic|panicked" -A12 "$out/logcat.txt" | head -60
grep -q '^done' "$out/out.txt"

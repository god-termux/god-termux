#!/usr/bin/env bash
# Один шаг для проверки на телефоне: сборка → APK → установка (dsu) → запуск → скриншот → ошибки из логов.
# Использование: ./dev.sh [--no-build] [--no-install] [--no-launch]
# Установка перезапускает приложение и закрывает сеансы. Окно «Установка через ADB» для обновления не показывается.
set -uo pipefail
cd "$(dirname "$0")"
build=1; install=1; launch=1
for a in "$@"; do
  case "$a" in
    --no-build) build=0 ;;
    --no-install) install=0 ;;
    --no-launch) launch=0 ;;
    *) echo "неизвестный ключ: $a"; exit 2 ;;
  esac
done
step() { printf '\n== %s\n' "$*"; }

if [ $build = 1 ]; then
  step "сборка (rust)"
  ./build-native.sh > target/dev-build.log 2>&1 || { grep -E '^error' -A8 target/dev-build.log | head -40; echo "СБОРКА УПАЛА, полный журнал: target/dev-build.log"; exit 1; }
  tail -1 target/dev-build.log
  step "упаковка APK"
  ./package.sh 2>&1 | grep -E 'v3 scheme|rror' || true
fi

if [ $install = 1 ]; then
  step "установка"
  dsu -c 'f=$(mktemp /data/local/tmp/rust.XXXXXX) && cp /sdcard/Download/GPUI-Terminal-Demo.apk "$f" && chmod 644 "$f" && pm install -r "$f"; r=$?; unlink "$f"; exit $r' 2>&1 | tail -3
  dsu -c 'dumpsys package dev.godtermux.rust | grep -E "versionName|lastUpdateTime"' 2>&1
fi

if [ $launch = 1 ]; then
  step "запуск"
  dsu -c 'logcat -c; am start -n dev.godtermux.rust/dev.gpui.mobile.TerminalActivity | tail -1; sleep 6; dumpsys window | grep mCurrentFocus | head -1' 2>&1
  step "скриншот → ~/s.png"
  dsu -c 'screencap -p /sdcard/Download/s.png' 2>&1 | tail -1
  cp ~/storage/downloads/s.png ~/s.png 2>/dev/null && ls -l ~/s.png
  step "ошибки в журнале"
  dsu -c 'logcat -d | grep -E "FATAL|panicked|AndroidRuntime|TerminalDemo.*(E|F) |avc: denied.*godtermux" | tail -15' 2>&1
  dsu -c 'uptime' 2>&1 | head -1
fi

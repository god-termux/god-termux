#!/usr/bin/env bash
# release.sh APK RU.txt EN.txt: выпускает сборку для «Настройки → Обновление приложения».
# Кладёт APK в релизы GitHub, потом записывает в ветку update.json и changelog.json. С --dry-run только проверяет и показывает.
# Строки описаний начинаются с «+» (новое), «!» (исправлено) или «•», см. changelog.py.
set -euo pipefail
cd "$(dirname "$0")"
die() { echo "$1" >&2; exit 1; }
dry=0
if [[ ${1:-} == --dry-run ]]; then dry=1; shift; fi
(( $# == 3 )) || die "release.sh [--dry-run] APK RU.txt EN.txt"
apk=$1 ru=$2 en=$3
[[ -r $apk && -s $ru && -s $en ]] || die "Нет APK или описаний"

# Сборки 51–55 ищут обновления в старой ветке, поэтому она идёт следом за main. Удалять её нельзя.
branch=main old=arch-linux-arm repo=god-termux/god-termux
# Отпечаток ключа, которым подписаны прошлые сборки: с другим Android не поставит обновление.
signer=edaa9ad5c59956ee8211f87974835c689cdb24959790a3eab9355815c3857a98
info=$(aapt2 dump badging "$apk")
[[ $info =~ package:\ name=\'dev\.godtty\'\ versionCode=\'([0-9]+)\' ]] || die "Это не dev.godtty"
build=${BASH_REMATCH[1]}
certs=$(apksigner verify --print-certs "$apk")
[[ $certs == *"certificate SHA-256 digest: $signer"* ]] || die "APK подписан другим ключом"
tree=$(aapt2 dump xmltree --file AndroidManifest.xml "$apk")
[[ $tree != *TestProvider* ]] || die "Сборка с GODTTY_TEST=1, для раздачи она не годится"
grep -q "android:versionCode=\"$build\"" AndroidManifest.xml || die "Номер в AndroidManifest.xml не $build"
unpacked=$(unzip -Z1 "$apk")
case $unpacked in
    *lib/arm64-v8a/*) arch=aarch64 ;;
    *lib/armeabi-v7a/*) arch=arm ;;
    *) die "Неизвестный процессор" ;;
esac
[[ $(git branch --show-current) == "$branch" ]] || die "Нужна ветка $branch"

tag=arch-linux-arm-$build name=God-Terminal-$build-$arch.apk
sum=$(sha256sum "$apk" | cut -c1-64)
new=$(python3 - update.json "$build" "$arch" "https://github.com/$repo/releases/download/$tag/$name" "$(stat -c %s "$apk")" "$sum" "$ru" "$en" <<'PY'
import datetime, json, re, sys
path, build, arch, url, size, sum_, ru, en = sys.argv[1:]
old = json.load(open(path))
# Другие процессоры той же сборки остаются.
apk = old["apk"] if old["build"] == int(build) else {}
apk[arch] = {"url": url, "size": int(size), "sha256": sum_}
if old["build"] > int(build):
    sys.exit(f"В ветке уже сборка {old['build']}")
# Сборки до 56 показывают текст как есть, метки понимает только changelog.json.
text = lambda p: re.sub(r"^[+!]\s*", "• ", open(p).read().strip(), flags=re.M)
print(json.dumps({"build": int(build), "date": datetime.date.today().isoformat(), "ru": text(ru), "en": text(en), "apk": apk}, ensure_ascii=False, indent=2))
PY
)
today=$(date +%F)
notes=$(./changelog.py --notes "$build" "$today" "$ru" "$en")
if (( dry )); then printf '%s\n\n%s\n' "$new" "$notes"; exit 0; fi

# В релиз идёт то, из чего собран APK, поэтому исходники уже должны быть на GitHub.
git diff --quiet HEAD -- .. || die "Есть незакоммиченные изменения"
git fetch -q origin "$branch"
[[ $(git rev-parse HEAD) == "$(git rev-parse "origin/$branch")" ]] || die "Сначала отправьте ветку на GitHub"

upload=$(mktemp -d "${TMPDIR:-/tmp}/god-release.XXXXXX")
trap 'rm -rf "$upload"' EXIT
cp "$apk" "$upload/$name"
printf '%s\n' "$notes" >"$upload/notes.md"
gh release create "$tag" "$upload/$name" -R "$repo" --target "$branch" --title "God Terminal $build" --notes-file "$upload/notes.md"

# Приложения увидят сборку только после этого, когда файл уже можно скачать.
printf '%s\n' "$new" >update.json
./changelog.py "$build" "$today" "$ru" "$en"
git commit -q -m "Обновление: сборка $build" -- update.json changelog.json
git push -q --atomic origin "HEAD:$branch" "HEAD:$old"
echo "Сборка $build выпущена: https://github.com/$repo/releases/tag/$tag"

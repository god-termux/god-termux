#!/usr/bin/env python3
"""changelog.py СБОРКА ДАТА RU.txt EN.txt [ОТ [ДО]]: дописывает сборку в changelog.json.

Его показывает страница «Обновление приложения». Коммиты берутся из git от прошлой сборки до HEAD.
Строки описания начинаются с «+» (новое), «!» (исправлено) или «•» (остальное).
Аватарки и логины авторов берутся с GitHub, поэтому коммиты к этому времени уже отправлены.
С --notes печатает описание для релиза на GitHub, файл не меняет.
"""
import base64, json, pathlib, re, subprocess, sys, urllib.request

HERE = pathlib.Path(__file__).resolve().parent
FILE = HERE / "changelog.json"
KEEP = 30
# Прежняя ветка main: влита при переезде, к сборкам God Terminal не относится.
OLD_MAIN = "c457669d"
SKIP = re.compile(r"^Обновление: сборка \d+$")


def git(*args):
    return subprocess.run(["git", "-C", str(HERE), *args], check=True, capture_output=True, text=True).stdout


def commits(first, last):
    form = "%x1e%h%x1f%ad%x1f%an%x1f%s%x1f%(trailers:key=Co-Authored-By,valueonly)"
    out = []
    for entry in git("log", "--no-merges", "--abbrev=8", "--date=short", f"--format={form}", f"{first}..{last}", f"^{OLD_MAIN}").split("\x1e")[1:]:
        id_, date, author, title, others = entry.strip("\n").split("\x1f")
        if SKIP.match(title):
            continue
        # Почта авторов в файл не идёт.
        names = [author, *(re.sub(r"\s*<.*?>", "", line).strip() for line in others.splitlines())]
        out.append({"id": id_, "date": date, "title": title, "by": [n for n in dict.fromkeys(names) if n]})
    return out


ASK = """query($id: String!) { repository(owner: "god-termux", name: "god-termux") { object(expression: $id) {
  ... on Commit { authors(first: 20) { nodes { name user { login avatarUrl(size: 120) } } } } } } }"""


def people(entries, known):
    """Логин и аватарка каждого автора. Чего GitHub не знает, того на странице нет: там будут буквы."""
    last = {}
    for c in (c for e in reversed(entries) for c in reversed(e["commits"])):
        last.update(dict.fromkeys(c["by"], c["id"]))
    found = {}
    for id_ in sorted(set(last.values())):
        try:
            answer = subprocess.run(["gh", "api", "graphql", "-f", f"query={ASK}", "-f", f"id={id_}"], check=True, capture_output=True, text=True).stdout
            nodes = json.loads(answer)["data"]["repository"]["object"]["authors"]["nodes"]
        except (OSError, subprocess.CalledProcessError, TypeError, KeyError, ValueError):
            print(f"GitHub не рассказал об авторах {id_}", file=sys.stderr)
            continue
        found.update({n["name"]: n["user"] for n in nodes if n["user"]})
    out = {}
    for name in last:
        if name not in found:
            if name in known:
                out[name] = known[name]
            continue
        user = found[name]
        try:
            raw = urllib.request.urlopen(user["avatarUrl"], timeout=20).read()
            # Rakit читает только PNG, а 128 цветов втрое легче.
            small = "scale=120:120:flags=lanczos,split[a][b];[a]palettegen=max_colors=128[p];[b][p]paletteuse"
            face = subprocess.run(["ffmpeg", "-loglevel", "error", "-i", "-", "-vf", small, "-f", "image2pipe", "-c:v", "png", "-"], input=raw, check=True, capture_output=True).stdout
            out[name] = {"login": user["login"], "face": base64.b64encode(face).decode()}
        except (OSError, subprocess.CalledProcessError):
            print(f"Нет аватарки {name}", file=sys.stderr)
            out[name] = known.get(name, {"login": user["login"], "face": ""})
    return out


def previous(build):
    """Коммит, которым выпущена прошлая сборка."""
    for id_, title in (line.split(" ", 1) for line in git("log", "--format=%h %s", "-500").splitlines()):
        found = re.match(r"^Обновление: сборка (\d+)$", title)
        if found and int(found[1]) < build:
            return id_
    sys.exit("Прошлая сборка в git не найдена")


def main():
    notes = "--notes" in sys.argv
    args = [a for a in sys.argv[1:] if a != "--notes"]
    if len(args) not in (4, 5, 6):
        sys.exit(__doc__)
    build, date = int(args[0]), args[1]
    ru, en = (pathlib.Path(p).read_text().strip() for p in args[2:4])
    first = args[4] if len(args) > 4 else previous(build)
    entry = {"build": build, "date": date, "ru": ru, "en": en, "commits": commits(first, args[5] if len(args) > 5 else "HEAD")}
    if notes:
        plain = lambda text: re.sub(r"^[+!•]\s*", "- ", text, flags=re.M)
        print(plain(ru), "\n\n", plain(en), "\n\n### Коммиты / Commits\n", sep="")
        for c in entry["commits"]:
            print(f"- {c['id']} {c['title']} · {', '.join(c['by'])}")
        return
    saved = json.loads(FILE.read_text()) if FILE.exists() else {"builds": []}
    old = saved["builds"]
    builds = sorted([entry, *(b for b in old if b["build"] != build)], key=lambda b: -b["build"])[:KEEP]
    FILE.write_text(json.dumps({"builds": builds, "people": people(builds, saved.get("people", {}))}, ensure_ascii=False, indent=1) + "\n")


main()

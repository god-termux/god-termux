# Widgets

The strip above the terminal shows memory, processor, network, clock and widgets made by programs. A tap opens a card, a tap outside
it or Back closes it. The `widget` command works the same in Arch and in Termux.

## Commands

| Command | What it does |
|---|---|
| `widget set NAME --KEY VALUE …` | creates a widget or changes its values |
| `widget remove NAME` | removes it |
| `widget open NAME`, `widget close` | opens the card, closes it |
| `widget off NAME`, `widget on NAME` | hides and shows it, also `mem`, `cpu`, `storage`, `net`, `clock` |
| `widget list` | names of the widgets added by programs |
| `widget new NAME` | makes files for your own look, see `widget-design.md` |
| `widget panel`, `widget panel reset` | makes files for your own strip, brings the usual one back |
| `widget docs [FOLDER]` | puts `AGENTS.md` and `docs/god-terminal` into the folder |

A name has up to 32 Latin letters, digits, `-` and `_`, and starts with a letter or a digit.

## Keys

| Key | Shown in | Value |
|---|---|---|
| `label` | strip | small grey text, the name is shown without it |
| `text` | strip and card | main text |
| `progress` | strip and card | bar from 0 to 100 |
| `color` | bar and chart | `#RRGGBB`, `#RGB` or `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `pink`, `gray`, `white` |
| `title` | card | heading |
| `body` | card | text, line breaks are kept |
| `rows` | card | table, `name=value` on each line |
| `history` | card | chart: numbers separated by spaces, the last 48 are shown |
| `button` | card | `Caption=command`, may be repeated |
| `tap` | strip | command to run on tap if the card has nothing to show |

- The value `-` is read from standard input, an empty value removes the key.
- `set` changes only the keys you name. The exception is `button`: it replaces all earlier buttons.
- A button runs its command in the background, in the Termux shell. If the command fails, a message pops up.
- `tap` opens a new tab and runs the command there.
- To run an Arch program from a button, write `garch run COMMAND`.

## Examples

Progress in Bash:

```sh
total=20
for ((i = 1; i <= total; i++)); do
    sleep 1                       # the real work goes here
    widget set load --text "$i/$total" --progress $((i * 100 / total))
done
widget remove load
```

A table from a command's output and two buttons:

```sh
df -h ~ | awk 'NR == 2 { print "Free=" $4; print "Used=" $5 }' | widget set space --text disk --rows - \
    --button "Refresh=garch run bash ~/space.sh" --button "Remove=widget remove space"
```

Python without starting a command: values are plain files, the app notices every write.

```python
import os, pathlib

folder = pathlib.Path(os.environ["PREFIX"], "var/run/god-widgets/train")
folder.mkdir(parents=True, exist_ok=True)

def show(**values):
    for key, value in values.items():
        (folder / key).write_text(str(value))

show(label="Training", text="epoch 3", progress=30, history="9 7 5 4 3")
```

In files the key is `buttons` instead of `button`: all buttons at once, one per line.

## Rules

- Values live until the app is closed. After a start your program writes them again.
- Limits: 24 program widgets, 32 keys each, 16 KB per value.
- The built-in widgets take the same keys: `widget set cpu --label Core`.
- If an item is missing, scroll the strip sideways and check Settings → Widgets.

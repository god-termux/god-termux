# God Terminal: where you are working

This is a terminal on an Android phone. A normal tab opens Arch Linux ARM (aarch64) without root and without a virtual machine.
To check: `$PREFIX` points into the app folder, for example `/data/data/dev.godtty/files/usr`.

## Basics

- `sudo`, systemd, Docker, kernel modules and ports below 1024 do not work. Do not suggest them.
- Packages: `pacman -S NAME` (also updates the system), `pacman -Ss WORD`, AUR with `yay -S NAME`.
- Phone files are in `~/storage`. Open a file or a link in another app with `termux-open`.
- Memory and battery are limited: do not build on all cores unless asked.
- A program with a window opens in its own tab, no display setup is needed.

## Show the progress of long work in a widget

There is a strip above the terminal. The `widget` command adds an item with a card to it:

```sh
widget set build --label Build --text "0 %" --progress 0 --title "Building the project"
widget set build --text "42 %" --progress 42 --body "About 3 minutes left"
widget set build --text done --progress 100 --color "#30a46c"
widget remove build
```

- Send only what changed, at most once a second.
- Remove the widget with `widget remove` when it is no longer needed.
- Do not open the card with `widget open` unless asked: it covers the terminal.

## More

- `docs/god-terminal/widgets.md`: all keys, Bash and Python examples
- `docs/god-terminal/widget-design.md`: your own look in HTML and CSS
- `docs/god-terminal/environment.md`: Arch, packages, windows, GPU, Android limits

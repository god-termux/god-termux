# The God Terminal environment

## Two environments

- **Arch Linux ARM** opens in a normal tab. Programs use glibc, the root is `$PREFIX/arch`, and `/usr`, `/etc` and `/tmp` lead there.
- **Termux** (Android, bionic) opens from Settings → Arch Linux ARM → Open a Termux session. Packages come from `pkg`.

They share the home folder. From Termux, `garch run COMMAND` runs an Arch command.

## Packages

```sh
pacman -Ss word      # search
pacman -S name       # install, also updates the system
pacman -Syu          # update
pacman -R name       # remove
yay -S name          # build from the AUR
```

`-Syu`, `-S`, `-R`, `-Q`, `-Qk`, `-Ss`, `-Si` and `-Qi` work. `sudo` is not needed.

## What is missing

- root, systemd, services, Docker, FUSE, kernel modules. Start servers as plain commands and use ports from 1024 up.
- `/proc` shows only the terminal's own processes. Arch sees `/proc/stat` and similar files, but their data comes from other sources.
- Isolation: Arch programs can reach all files of the app. Trust foreign build scripts as carefully as on a computer.
- Android may close the app in the background. For long work turn on Settings → Background work and Keep the processor awake.

## Windows

Start a program with a window like any command, it opens in its own tab. It needs Wayland support, there is no X11.
For Chromium and Electron: `--ozone-platform=wayland --no-sandbox --disable-gpu`.

## GPU

On phones with Mali, `garch gpu on` turns on Vulkan and OpenGL for Arch programs and `garch gpu off` turns them off. The driver is
experimental, the first start downloads 34 MB. It applies to new tabs.

## Android

| Command | What it does |
|---|---|
| `termux-setup-storage` | gives access to phone files, they appear in `~/storage` |
| `termux-open FILE` or `LINK` | opens in another app, in Arch `xdg-open` works too |
| `termux-open --send FILE` | Share |
| `widget …` | widgets above the terminal, see `widgets.md` |

Files shared to God Terminal land in `~/downloads`.

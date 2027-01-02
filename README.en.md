# God Termux

[Русский](README.md) · **English**

An Android terminal that runs real Arch Linux ARM with no root, no virtual machine and no PRoot.
Linux programs run directly on the phone's kernel, windowed programs open in tabs, and on Mali and Adreno the GPU draws them.

[**Download the APK**](https://github.com/god-termux/god-termux/releases/latest) · [What's new](https://github.com/god-termux/god-termux/releases) · [Full documentation (Russian)](app-rust/README.md)

<img src="docs/images/panes-en.webp" width="100%" alt="Two terminals side by side, widgets on top, extra keys below">

| Built-in keyboard | Calculator | Translator |
|---|---|---|
| <img src="docs/images/keyboard-en.webp" width="250" alt="See-through keyboard with macros above the letters"> | <img src="docs/images/calculator-en.webp" width="250" alt="Scientific calculator in place of the letters"> | <img src="docs/images/translator-en.webp" width="250" alt="A translated line above the keyboard"> |

| Text input | Block-based macro | Your own widget |
|---|---|---|
| <img src="docs/images/text-en.webp" width="250" alt="A selected word with the copy menu, light theme"> | <img src="docs/images/macros-en.webp" width="250" alt="Macro editor"> | <img src="docs/images/widgets-en.webp" width="250" alt="A widget card over the terminal"> |

<sub>The app draws these frames itself in an [automated test](app-rust/readme-shots.sh), with no phone screen involved. The “Kernel build” widget shows made-up example numbers.</sub>

> This is an unofficial fork of [Termux](https://github.com/termux/termux-app). The Termux, Arch Linux and Google teams neither
> publish nor support it. Please bring questions and bugs [here](https://github.com/god-termux/god-termux/issues), not to them.

## Features

**Linux**
- Arch Linux ARM installs itself on first launch: `pacman`, plus `yay` for the AUR.
- A regular Termux environment with `pkg` and `apt` sits next to it.
- Windowed (Wayland) programs open in their own tabs; the server is built in.
- Vulkan and OpenGL on Mali and Adreno GPUs: `garch gpu on`. Check the driver and its speed with `gpubench`.

**Terminal**
- Several sessions, with up to four panes on screen.
- Mouse and hardware keyboard support, including in htop, mc and program windows.
- A widget strip at the top: memory, CPU, network, storage, clock. Make your own with the `widget` command or in HTML.
- Mods: a catalogue of add-ons in “Settings → Mods”, and you can add other repositories. The first mod is a terminal in a browser: the same tabs, keys and macros on a page opened on the phone or a computer. New mods are off until you turn them on. How to write your own: [god-termux/mods](https://github.com/god-termux/mods).
- English and Russian interface, with settings search in both languages.

**Built-in keyboard** (off by default, Settings → Appearance)
- It lies over the terminal, which does not shrink under it. The keys can be see-through.
- It works in Linux program windows too, see-through over the window if you like, where arrows and Enter can be held down as on a real keyboard.
- It also opens in the settings, the macro editor and when renaming a session.
- A panel above the letters holds macros, extra keys, text input, a translator and a scientific calculator. The ▦ button hides it.
- English and Russian layouts are built in, 16 more can be downloaded one by one.

**Macros and Android**
- Macros are put together from blocks like a puzzle: text, keys, pauses, repeats. Run them with a tap, while held, or in a loop.
- `dsu` runs commands as the `shell` user (like `adb shell`) right on the phone. This is not root.
- `termux-open`, `termux-setup-storage` and Share → God Termux work in both Termux and Arch.

## Installation

You need Android 9 or newer, an arm64 processor, and an internet connection for the first launch, when Arch is downloaded.

1. Download `God-Termux-…-aarch64.apk` from the [latest release](https://github.com/god-termux/god-termux/releases/latest).
2. Open the file and allow the installation.
3. Start the app and wait for Arch to install.

The app ID is `dev.godtty`, so it installs alongside regular Termux and neither sees nor touches its files.
The app tells you about new builds, downloads them only when you press the button, and checks the SHA-256 before installing.

## First steps

```sh
pacman -Syu               # update the system
pacman -S htop            # install a program; this also updates the system
yay -Ss --aur name        # search the AUR
garch gpu on              # turn the GPU on; gpubench checks it
pacman -S chromium && chromium   # a browser in its own tab
widget help               # widgets above the terminal
```

| What you need | Where it is |
|---|---|
| `pkg` and `apt` | Settings → Arch Linux ARM → Open a Termux session |
| Session list | the arrow at the left edge, or swipe right from that edge |
| Two panes side by side | the session's `⋯` menu → Open on the right or Open below |
| Phone files | Settings → Phone storage; links appear in `~/storage` |
| Commands as `shell` | Settings → Privileged shell; needs Wireless debugging |

## What leaves the phone

There are no accounts and no analytics. The app goes online for updates and release notes (GitHub), for packages
(Termux and Arch Linux ARM servers), and for the GPU driver and keyboard layouts when you ask for them. The translator sends what you
typed to [MyMemory](https://mymemory.translated.net) only when you press Enter or Translate, so don't paste passwords or keys into it.

The app gets the list of mods from GitHub when you open Mods or Repositories, and from the addresses of the repositories you added.
Mods have the rights of the terminal, so install them only from people you trust. The browser terminal, once turned on, is served by the phone itself. Without the key the page shows nothing, and opening it over Wi‑Fi
needs a separate switch. That connection is not encrypted, so use it only on your own network.

## Limitations

- No root and no systemd. Programs that need their own services or device access may not work.
- Programs are not isolated from each other: anything you run can see the app's files.
- Android 12 and newer may kill background programs when there are many of them ("phantom processes").
- 32-bit ARM and x86_64 are not supported yet.

## Repository layout

| Folder | Contents |
|---|---|
| [`app-rust/`](app-rust/README.md) | God Termux: the Rust and GPUI app, how to build and test it |
| [`app-rust/rakit/`](app-rust/rakit/README.md) | the HTML and CSS interface library, also published as [god-rakit-ui](https://github.com/god-termux/god-rakit-ui) |
| [`app-rust/gpu-driver/`](app-rust/gpu-driver/README.md) | the PanVK driver for Mali |
| [`god/`](god/README.md) | the glibc and FHS shim, `garch`, `dsu` and other commands |
| `app/`, `terminal-*`, `termux-shared/` | the earlier Java fork of Termux (`com.termux`) with mods |

## Building and contributing

The app is built on the phone itself, in Termux; the steps are in [app-rust/README.md](app-rust/README.md#сборка-в-termux) (Russian).
Run the checks with `./test` from the root: `./test list` lists them, `./test changed` runs those your changes affect.

In a bug report, include the build number, phone model, Android version and what you did before the problem.

## License

The code is under [GPLv3](LICENSE.md), like Termux; the exceptions are listed there. `rakit` is under the zlib license.
The project builds on [Termux](https://github.com/termux/termux-app), [GPUI](https://github.com/zed-industries/zed),
[gpui-mobile](https://github.com/itsbalamurali/gpui-mobile), [Rakit UI](https://github.com/rakithq/rakit-ui),
[Mesa](https://mesa3d.org) and [Arch Linux ARM](https://archlinuxarm.org). Keyboard layouts come from
[HeliBoard](https://github.com/HeliBorg/HeliBoard).

The robot head on the icon is based on the Android robot, created and shared by Google under the
Creative Commons Attribution 3.0 license.

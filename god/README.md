# god-termux

Unofficial fork of [Termux](https://github.com/termux/termux-app) (GPLv3). Not affiliated with the Termux project.

## What is added
- **Mod system**: built-in mods (compiled in) and third-party mods in `~/.termux/mods/` (`mod.json` + `classes.dex` + `lib/`), crash-loop guard (`~/.termux/mods/DISABLED`).
- **Built-in mods**: *Mods* manager, *Privileged shell* (built-in ADB over Wireless debugging, `gsh` command, no Shizuku needed), *Arch Linux ARM* (runtime + UI), GL demo.
- **glibc/FHS shim** (`god/fhs-rs`): run stock glibc binaries without a runner, `/lib /usr /bin /etc /tmp /var` path emulation (LD_PRELOAD for dynamic programs, seccomp supervisor `fhs-run` for static ones).
- **`dsu`** (`god/runtime/dsu`): commands as the Android `shell` user (uid 2000) via Shizuku (`rish`) or ADB wireless debugging; not root, and Termux programs are not visible to that user. `dsu -c 'cmd'`, `dsu cmd args`, `dsu status`, `dsu pair CODE`, interactive `dsu` (adb PTY), `dsu push FILE`, `dsu install FILE.apk` (installs without the Android prompt, adb only), experimental `dsu --tx` (`tx CMD` runs a Termux program from the shell session); wrappers `gpm gam gset gcmd gdumpsys gwm gappops` (`dsu --install-wrappers`). `gsh` is kept as a compatibility wrapper. Plan: `dsu-plan.md`.
- **`god/mods/dsuset`**: external mod (build with `modbuild god/mods/dsuset`, loaded at Termux start) that switches Wireless debugging on/off from the app via `am broadcast -a dsu.ADB_WIFI --ei value 0|1`; `dsu` uses it to re-enable debugging automatically.
- **`garch`** installs Arch Linux ARM under `$PREFIX/arch`. The Bionic pacman client manages the Arch loader and glibc. See [setup and commands](../app-rust/README.md#arch-linux-arm).
- **New UI**: palette, rounded cards, restyled drawer/settings/dialogs (console untouched).

## Layout
- `app/src/main/java/com/termux/mod` loader (`ModLoader`, `Builtin`, `GodRuntime`, `ModActivity`)
- `app/src/main/java/{modsmgr,adbfind,glibcrt,gldemo,godui}` built-in mods and the UI kit
- `god/fhs-rs` Rust shim sources, `god/fhs` C reference for tests, `god/runtime` scripts, `god/build-local.sh` on-device build

## Build
`god/build-local.sh` builds the APK on an aarch64 Termux device (Java 17 and Rust with edition 2024 support, no NDK needed; native libs are built with Termux clang).
The debug build is signed with Termux's public test key (`app/testkey_untrusted.jks`): do not distribute builds signed with it
to other people; create your own keystore for releases.

## Tests
One entry point for every language; it needs Python 3, Git and CMake/CTest 3.29+ and works from any directory.

```bash
./test list                 # modules and tests
./test changed              # modules touched by uncommitted files, plus their dependents
./test changed --base main  # also commits since the merge base
./test wlcomp               # one module
./test all -j 2             # everything in the default groups
./test failed               # only what failed last time
./test report               # last result, without running
```

`--dry-run` shows the selection and why. Only the `unit` and `integration` groups run by default; `--group benchmark` or
`--group device` are opt-in. A test whose requirement is missing is reported as `skip`. Logs, `run.json` and JUnit XML go to
`.test-results/` (ignored by Git). One `skip`/`ok` line is one CTest test, which may hold many checks (`terminal-emulator.junit`
is a whole JUnit run, `app-rust.cargo` a whole `cargo test`). The first `app-rust.cargo` run builds the test profile of all
dependencies and takes tens of minutes on the phone.

To add a module, put a `TEST_MAPPING` file next to it. Paths are relative to the repository root, `command` is an argument list
(no shell) run from the root, `timeout` is in seconds. `requires` (programs or files, `$VAR` allowed) and `serial` are optional.
Exit code 77 means skipped.

```json
{
  "module": "example",
  "paths": ["god/example/"],
  "depends_on": [],
  "tests": [
    {"name": "example.unit", "group": "unit", "platform": "any",
     "command": ["python3", "god/example/test.py"], "timeout": 60}
  ]
}
```

### Android keyboard checks

`./test app-rust-java` compiles the Java shell in a temporary directory using the same sources as
`package.sh` and checks hardware key classification on the JVM. It requires the prepared GPUI sources.
Changes to the Java shell select this check in `./test changed` independently of the Rust build.

`./test app-rust-java --group integration,device` also runs the real draft editor on Android. The device
test runs a temporary DEX as Android shell through `dsu --no-autoadb`. It skips if an existing channel
or the Android mock library is unavailable. It opens no window and installs no APK. The test uses
private framework APIs to initialize a headless context, so other Android versions may need adjustments.
It drives InputConnection directly. Check Gboard and the GPUI toolbar separately on screen.

Not registered: `god/tests/render/` (`compare.sh`, `text.sh` are benchmarks that build GPU programs)
and Gradle tests of `app/` (Gradle does not configure here without the NDK).

## License
GPLv3, same as Termux (see `LICENSE.md`). Termux is a trademark of its authors.

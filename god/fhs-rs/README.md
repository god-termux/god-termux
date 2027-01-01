# god-fhs-rs

Полная `#![no_std]` копия шима FHS/glibc и seccomp-супервизора из `god-termux` на Rust (AArch64 Android / Termux / Arch Linux ARM).

Обе сборки APK используют эти исходники. Реализация на C в `god/fhs/` и `god/runtime/nolink.c` служит для сравнения. Внутренние символы компиляторов различаются.

| Артефакт | Назначение | ABI / Линковка |
|---|---|---|
| `libfhs-bionic.so` | Перехват `exec*`/`posix_spawn*`/`system`, разбор shebang и ELF (`PT_INTERP`, `DT_RUNPATH`), цепочка к `termux-exec`, быстрый путь ABI 2 (`0x46480000`) | Android Bionic (`clang`) |
| `libfhs-glibc.so` | Всё вышеперечисленное + перехват файловых операций (`open*`, `stat*`, `fopen*`, `access*`, `readlink*`, `opendir`, `dlopen`, `popen`/`pclose`, legacy `__xstat*`/`_FORTIFY`), PTY fallback (`TCGETS`/`TCSETS`), `SIGSYS -> ENOSYS` | GNU glibc (`aarch64-linux-gnu-gcc -fuse-ld=bfd`) |
| `fhs-run` | Seccomp user-notification супервизор (`process_vm_readv`/`writev` + fallback `/proc/PID/mem`, `O_PATH` workaround, `AF_UNIX` `bind`/`connect` через `pidfd_getfd`, `SECCOMP_USER_NOTIF_FD_SYNC_WAKE_UP`) и `--prepare-arch-loader` | Android Bionic (`clang`, `#![no_main]`) |
| `arch-launch` | `bash`, `sh` и `git` из Arch для программ, которые запускают их прямым `execve` мимо libc (Go): включает шим и входит в Arch через `sh` | Без libc, статический (`clang`, `#![no_main]`) |
| `libfhs-nolink.so` | Замена запрещённых Android `link`/`linkat` на копирование файла (`EACCES`/`EPERM`) для `pacman`/`dpkg` | Android Bionic (`clang`) |

## Структура проекта

- `src/sys.rs` — прямые AArch64 `svc #0` системные вызовы, структуры ABI Bionic/glibc, `VaList` для AArch64 AAPCS64.
- `src/fhsmap.rs` — детерминированный маппинг путей FHS (`/usr`, `/bin`, `/sbin`, `/lib`, `/lib64`, `/etc`, `/tmp`, `/var`, `/opt`, плюс `/`, `/run`, `/srv` при `FHS_ARCH=1`) без обращений к диску.
- `src/fast.rs` — трамплин быстрого пути ABI 2 по фиксированному адресу `0x46480000` (`FHS_FAST_IP = 0x46480008`).
- `src/cache.rs` — общий межпроцессный `mmap`-кеш классификации ELF (`$PFX/tmp/fhs-elf.v1.cache`, 4096 слотов, lock-free seqlock).
- `src/arch_loader.rs` — патчер копий `ld-linux-aarch64.so.1` и `libc.so.6` (`set_robust_list`, `rseq`, `clone3`, `close_range` -> `mov x0, #-ENOSYS`).
- `src/exec.rs` — перехват семейства `exec*` / `posix_spawn*` / `system`, управление `LD_PRELOAD`, `FHS_EXE`, `FHS_ARCH=1`, `FHS_TERMUX_EXEC=1`.
- `src/bionic_io.rs` — адаптеры файловых вызовов Bionic для трамплина ABI 2 и `chdir` в режиме Arch.
- `src/glibc_io.rs` — файловые хуки glibc, `isatty`/`tcgetattr`/`tcsetattr`, `popen`/`pclose`, обработчик `SIGSYS -> ENOSYS`. Заблокировать `SIGSYS` программа не может: иначе Android убивает её, не вызвав обработчик.
- `src/glibc_fs.rs` — остальные функции с путями, `getcwd`, общая память и именованные семафоры. На запрет жёстких ссылок `link` отвечает `EXDEV`: программы сами копируют файл. Внутри одной папки ответ `EPERM`: там ссылкой ставят замок (`fontconfig`), и программа берёт другой способ. По той же причине `O_TMPFILE` без `O_EXCL` получает `EOPNOTSUPP`. В скриптах пакетов (`FHS_HOOK=1`) смена владельца отвечает «готово», хотя владелец остаётся прежним.
- `src/glibc_id.rs` — `setuid` и другие для своего пользователя, `getpw*`/`getgr*` из `/etc` Arch (с записью о себе), `getifaddrs` и имена интерфейсов.

- `src/glibc_net.rs` — серверы DNS из `/etc/resolv.conf` и имена из `/etc/hosts` в Arch. Без него glibc спрашивает 127.0.0.1.
- `src/glibc_shm.rs` — общая память SysV поверх файлов `/tmp/.sysv-*`.
- `src/bin/fhs_run.rs`, `src/bin/launch.rs` — статическая программа зовёт `execve` с путём Arch; супервизор на время вызова пишет на его место `/dev/fd/N`, где открыт `arch-launch`, а путь передаёт через memfd `god-exec`.

`libfhs-glibc.so` собирается с `-z initfirst`: конструкторы библиотек программы уже работают через неё.

## Чего шим не умеет

- Android и ядро не дают: `chroot`, `mount`, пространства имён, `io_uring`, запуск из `memfd`, настоящую смену пользователя, очереди и семафоры SysV, очереди POSIX.
- Статические программы на ядрах младше 5.9 запускаются без подмены путей: ядро не умеет передать им открытый файл.
- Статическая программа не запустит программу Arch по пути короче девяти знаков, кроме `/bin/…` (например, скрипт `./a.sh`): супервизору некуда записать `/dev/fd/N`.
- `shmctl(IPC_STAT)` показывает чужие подключения как одно. Программам Android эти сегменты не видны.
- `src/glibc_fs.rs` — остальные функции glibc с путями: `rename*`, `symlink*`, `chmod*`, `mkstemp*`, `realpath`, `eaccess`, `glob`, `statfs`, `shm_open`, сокеты UNIX и другие.
- `src/bin/fhs_run.rs` — бинарник супервизора `fhs-run`.
- `src/bin/launch.rs` — статический запускатель `arch-launch`.
- `src/nolink.rs` — библиотека `libfhs-nolink.so`.
- `build.sh` — сборка всех артефактов и генерация `SHA256SUMS` (настраиваемый префикс через `FHS_PFX`).
- `tests/verify.py` — полный набор эмпирических тестов (паритет с `paths.py`, `sup.py`, `sigsys.py`, `exec.py`, `fast.py`). Можно назвать отдельные части: `verify.py sigsys exec`. Части `old_android` нужна папка `usr/lib` распакованной glibc из Arch в `GODTTY_TEST_ARCH_LIB`: она проверяет потоки и `posix_spawn` там, где Android запрещает `clone3`.

## Сборка и проверка

```bash
./build.sh              # собирает артефакты и SHA256SUMS в ./dist
/system/bin/env -u LD_PRELOAD python3 tests/verify.py # гоняет все регрессионные тесты во временных каталогах
```

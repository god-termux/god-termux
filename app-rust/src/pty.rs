//! Запуск PTY-сеансов с полным окружением `TermuxShellEnvironment` и `GodEnvironment`.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};

pub const TERMUX_PREFIX: &str = "/data/data/com.termux/files/usr";
pub const TERMUX_HOME: &str = "/data/data/com.termux/files/home";

/// Дескрипторы и канал записи запущенного PTY-сеанса.
pub struct PtySpawned {
    pub fd: i32,
    pub pid: i32,
    pub shell_name: String,
    pub writer_tx: mpsc::Sender<Vec<u8>>,
}

/// Обратные вызовы фонового потока чтения PTY.
pub struct PtyCallbacks {
    pub on_output: Box<dyn FnMut(&[u8]) + Send + 'static>,
    pub on_exit: Box<dyn FnOnce(Option<i32>) + Send + 'static>,
}

/// Обновляет размер окна PTY (`TIOCSWINSZ`).
pub fn resize(fd: i32, rows: u16, cols: u16) {
    if fd < 0 || rows == 0 || cols == 0 {
        return;
    }
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `fd` — валидный master-дескриптор открытого PTY, `winsize` инициализирован на стеке.
    unsafe {
        libc::ioctl(fd, libc::TIOCSWINSZ, &size);
    }
}

/// Определяет отображаемое имя оболочки пользователя (`~/.termux/shell`, `bash`, `zsh` или `login`).
fn detect_termux_shell_name() -> String {
    let user_shell = Path::new(TERMUX_HOME).join(".termux/shell");
    if let Ok(target) = fs::read_link(&user_shell) {
        if let Some(name) = target.file_name().and_then(|s| s.to_str()) {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    for candidate in ["bash", "zsh", "fish", "sh"] {
        if Path::new(TERMUX_PREFIX).join("bin").join(candidate).exists() {
            return candidate.to_string();
        }
    }
    "login".to_string()
}

/// Проверяет условие активации glibc/FHS-шима `GodEnvironment`.
pub(crate) fn resolve_god_fhs_shim() -> Option<String> {
    let shim_so = Path::new(TERMUX_PREFIX).join("glibc/shim/libfhs-bionic.so");
    let shim_ok = Path::new(TERMUX_PREFIX).join("glibc/shim/.ok");
    let shim_off = Path::new(TERMUX_HOME).join(".termux/fhs.off");
    if shim_so.exists() && shim_ok.exists() && !shim_off.exists() {
        Some(shim_so.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// Открывает новую псевдотерминальную пару и запускает login-оболочку Termux (или `/system/bin/sh`).
pub fn spawn_session(
    rows: u16,
    cols: u16,
    session_id: u64,
    fallback_home: &Path,
    extra_env: &[(String, String)],
    mut callbacks: PtyCallbacks,
) -> io::Result<PtySpawned> {
    let _ = fs::create_dir_all(fallback_home);

    let (mut master_fd, mut slave_fd) = (-1, -1);
    // SAFETY: передаём валидные указатели на локальные `c_int`, остальные аргументы `NULL`.
    if unsafe {
        libc::openpty(
            &mut master_fd,
            &mut slave_fd,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: `openpty` вернул два новых открытых файловых дескриптора.
    let mut master = unsafe { File::from_raw_fd(master_fd) };
    // SAFETY: `slave_fd` принадлежит текущему процессу и закрывается при выходе из области видимости.
    let slave = unsafe { File::from_raw_fd(slave_fd) };

    for fd in [master_fd, slave_fd] {
        // SAFETY: `fd` открыт выше; установка `FD_CLOEXEC` предотвращает утечку в дочерний процесс.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }

    resize(master_fd, rows.max(2), cols.max(2));

    let login = Path::new(TERMUX_PREFIX).join("bin/login");
    let has_termux = login.exists() && Path::new(TERMUX_HOME).is_dir();

    let (mut cmd, shell_name) = if has_termux {
        let name = detect_termux_shell_name();
        let mut c = Command::new(&login);
        c.arg0("-login")
            .current_dir(TERMUX_HOME)
            .env_remove("LD_LIBRARY_PATH");

        for (k, v) in std::env::vars() {
            if k.starts_with("ANDROID_") || k == "EXTERNAL_STORAGE" || k == "BOOTCLASSPATH" {
                c.env(k, v);
            }
        }
        for (k, v) in extra_env {
            c.env(k, v);
        }

        let tmp_dir = format!("{TERMUX_PREFIX}/tmp");
        let _ = fs::create_dir_all(&tmp_dir);

        c.env("HOME", TERMUX_HOME)
            .env("PREFIX", TERMUX_PREFIX)
            .env("PATH", format!("{TERMUX_PREFIX}/bin"))
            .env("TMPDIR", tmp_dir)
            .env("LANG", "en_US.UTF-8")
            .env("COLORTERM", "truecolor")
            .env("TERM", "xterm-256color")
            .env("SHELL_CMD__RUNNER_NAME", "terminal-session")
            .env("SHELL_CMD__PACKAGE_NAME", "com.termux")
            .env("SHELL_CMD__SHELL_ID", session_id.to_string());

        if let Some(shim) = resolve_god_fhs_shim() {
            c.env("LD_PRELOAD", shim);
        } else {
            c.env_remove("LD_PRELOAD");
        }
        (c, name)
    } else {
        let mut c = Command::new("/system/bin/sh");
        c.arg("-i")
            .current_dir(fallback_home)
            .env_remove("LD_LIBRARY_PATH")
            .env_remove("LD_PRELOAD")
            .env("HOME", fallback_home)
            .env("PATH", "/system/bin:/system/xbin")
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("PS1", "$ ")
            .env("TMPDIR", fallback_home);
        (c, "sh".to_string())
    };

    cmd.stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));

    // SAFETY: в `pre_exec` вызываются только async-signal-safe системные вызовы `setsid`, `ioctl`, `signal`.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            for sig in [
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGPIPE,
                libc::SIGHUP,
                libc::SIGTSTP,
                libc::SIGTERM,
                libc::SIGCHLD,
            ] {
                libc::signal(sig, libc::SIG_DFL);
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn()?;
    let pid = child.id() as i32;
    let raw_master_fd = master.as_raw_fd();
    let mut writer = master.try_clone()?;
    let (writer_tx, writer_rx) = mpsc::channel::<Vec<u8>>();

    thread::Builder::new()
        .name(format!("pty-tx-{session_id}"))
        .spawn(move || {
            while let Ok(bytes) = writer_rx.recv() {
                if bytes.is_empty() {
                    continue;
                }
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        })?;

    thread::Builder::new()
        .name(format!("pty-rx-{session_id}"))
        .spawn(move || {
            let mut buf = [0u8; 16384];
            loop {
                match master.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => (callbacks.on_output)(&buf[..n]),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let exit_code = match child.wait() {
                Ok(status) => status
                    .code()
                    .or_else(|| status.signal().map(|sig| 128 + sig)),
                Err(_) => None,
            };
            (callbacks.on_exit)(exit_code);
        })?;

    Ok(PtySpawned {
        fd: raw_master_fd,
        pid,
        shell_name,
        writer_tx,
    })
}

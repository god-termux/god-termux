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

use crate::paths::paths;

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
    let user_shell = Path::new(paths().home.as_str()).join(".termux/shell");
    if let Ok(target) = fs::read_link(&user_shell) {
        if let Some(name) = target.file_name().and_then(|s| s.to_str()) {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    for candidate in ["bash", "zsh", "fish", "sh"] {
        if Path::new(paths().prefix())
            .join("bin")
            .join(candidate)
            .exists()
        {
            return candidate.to_string();
        }
    }
    "login".to_string()
}

/// FHS resolves virtual paths first, then termux-exec handles Android executables.
fn shell_preload(prefix: &Path, home: &Path, fhs_off: bool) -> Option<String> {
    let mut libraries = Vec::with_capacity(2);
    let shim = prefix.join("libexec/god-fhs/libfhs-bionic.so");
    if !fhs_off
        && !home.join(".termux/fhs.off").exists()
        && shim.with_file_name(".ok").is_file()
        && shim.is_file()
    {
        libraries.push(shim);
    }
    for name in ["lib/libtermux-exec-ld-preload.so", "lib/libtermux-exec.so"] {
        let lib = prefix.join(name);
        if lib.is_file() {
            libraries.push(lib);
            break;
        }
    }
    if libraries.is_empty() {
        None
    } else {
        std::env::join_paths(libraries).ok()?.into_string().ok()
    }
}

pub(crate) fn configure_preload(command: &mut Command) {
    let off = std::env::var("FHS_OFF").as_deref() == Ok("1");
    match shell_preload(Path::new(paths().prefix()), Path::new(paths().home.as_str()), off) {
        Some(value) => command.env("LD_PRELOAD", value),
        None => command.env_remove("LD_PRELOAD"),
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionKind {
    #[default]
    Default,
    Arch,
    Termux,
    /// Оболочка Android без окружения Termux: починить его, когда остальное не запускается.
    Failsafe,
}

impl SessionKind {
    fn use_arch(self, standalone: bool, fhs_off: bool) -> bool {
        standalone && (self == Self::Arch || (self == Self::Default && !fhs_off))
    }
}

/// Запускает Arch в автономной сборке или обычную оболочку для команд Android.
pub fn spawn_session(
    rows: u16,
    cols: u16,
    session_id: u64,
    fallback_home: &Path,
    extra_env: &[(String, String)],
    kind: SessionKind,
    cwd: Option<&Path>,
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

    let login = Path::new(paths().prefix()).join("bin/login");
    let has_termux = kind != SessionKind::Failsafe && login.exists() && Path::new(paths().home.as_str()).is_dir();

    let (mut cmd, shell_name) = if has_termux {
        let prefix = Path::new(paths().prefix());
        let fhs_off = std::env::var("FHS_OFF").as_deref() == Ok("1")
            || Path::new(&paths().config).join("fhs.off").exists();
        let (mut c, name) = if kind.use_arch(paths().standalone(), fhs_off)
            && prefix.join("bin/garch").is_file() && prefix.join("bin/bash").is_file()
        {
            let mut c = Command::new(prefix.join("bin/bash"));
            c.arg(prefix.join("bin/garch")).arg("start");
            (c, "Arch".to_string())
        } else {
            let mut c = Command::new(&login);
            c.arg0("-login");
            (c, detect_termux_shell_name())
        };
        c.current_dir(paths().home.as_str())
            .env_remove("LD_LIBRARY_PATH");

        for (k, v) in std::env::vars() {
            if k.starts_with("ANDROID_") || k == "EXTERNAL_STORAGE" || k == "BOOTCLASSPATH" {
                c.env(k, v);
            }
        }
        for (k, v) in extra_env {
            c.env(k, v);
        }

        let tmp_dir = format!("{}/tmp", paths().prefix());
        let _ = fs::create_dir_all(&tmp_dir);

        c.env("HOME", paths().home.as_str())
            .env("PREFIX", paths().prefix())
            .env("TERMUX_APP__PACKAGE_NAME", &paths().package)
            .env("PATH", format!("{}/bin", paths().prefix()))
            .env("TMPDIR", tmp_dir)
            .env("LANG", "en_US.UTF-8")
            .env("COLORTERM", "truecolor")
            .env("TERM", "xterm-256color")
            .env("SHELL_CMD__RUNNER_NAME", "terminal-session")
            .env("SHELL_CMD__PACKAGE_NAME", paths().package.as_str())
            .env("SHELL_CMD__SHELL_ID", session_id.to_string());

        configure_preload(&mut c);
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

    if let Some(dir) = cwd.filter(|dir| dir.is_dir()) {
        cmd.current_dir(dir);
    }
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

#[cfg(test)]
mod preload_tests {
    use super::*;

    #[test]
    fn standalone_defaults_to_arch_except_recovery_and_host_commands() {
        use SessionKind::*;
        assert!(Default.use_arch(true, false));
        assert!(!Default.use_arch(true, true));
        assert!(Arch.use_arch(true, true));
        assert!(!Termux.use_arch(true, false));
        for kind in [Default, Arch, Termux] {
            assert!(!kind.use_arch(false, false));
        }
    }

    #[test]
    fn checked_shim_before_one_termux_exec_and_independent_opt_out() {
        let tmp = std::env::temp_dir().join(crate::macros::new_id());
        let prefix = tmp.join("usr");
        let home = tmp.join("home");
        let shim = prefix.join("libexec/god-fhs/libfhs-bionic.so");
        let modern = prefix.join("lib/libtermux-exec-ld-preload.so");
        let legacy = prefix.join("lib/libtermux-exec.so");
        let preload = || shell_preload(&prefix, &home, false);
        fs::create_dir_all(shim.parent().unwrap()).unwrap();
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::create_dir_all(home.join(".termux")).unwrap();
        File::create(&shim).unwrap();
        assert_eq!(preload(), None);
        File::create(&legacy).unwrap();
        assert_eq!(preload().as_deref(), legacy.to_str());
        File::create(&modern).unwrap();
        File::create(shim.with_file_name(".ok")).unwrap();
        assert_eq!(
            preload().unwrap(),
            format!("{}:{}", shim.display(), modern.display())
        );
        assert_eq!(
            shell_preload(&prefix, &home, true).as_deref(),
            modern.to_str()
        );
        File::create(home.join(".termux/fhs.off")).unwrap();
        assert_eq!(preload().as_deref(), modern.to_str());
        fs::remove_dir_all(tmp).unwrap();
    }
}

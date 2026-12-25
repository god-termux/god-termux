//! Move the private prefix before the first PTY. Compiled paths still use files/usr.
use crate::i18n::tr;
use super::{fs, invalid, io, symlink, CString, Path, OWNER};
use std::{os::unix::ffi::OsStrExt, sync::OnceLock};

const DEFAULT: &str = "usr";
const REQUEST: &str = ".gpui-prefix-next";
static STARTED: OnceLock<(String, Option<String>)> = OnceLock::new();

fn validate(name: &str) -> io::Result<()> {
    if name == "home"
        || name.len() > 48
        || !name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err(invalid(tr("Введите имя папки до 48 символов. Начните с латинской буквы или цифры. Допустимы также точка, дефис и подчёркивание. Имя home занято.", "Enter a folder name of up to 48 characters. Start with a Latin letter or a digit. Dots, hyphens and underscores are allowed too. The name home is taken.")));
    }
    Ok(())
}

fn owned(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        && fs::symlink_metadata(dir.join(OWNER)).is_ok_and(|m| m.is_file())
}

pub(super) fn current(files: &Path) -> io::Result<String> {
    let alias = files.join(DEFAULT);
    match fs::symlink_metadata(&alias) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DEFAULT.into()),
        Err(e) => Err(e),
        Ok(m) if !m.is_symlink() => Ok(DEFAULT.into()),
        Ok(_) => {
            let target = fs::read_link(alias)?;
            let name = target
                .to_str()
                .ok_or_else(|| invalid(tr("Некорректная ссылка usr", "Invalid usr link")))?;
            validate(name)?;
            if name == DEFAULT || !owned(&files.join(name)) {
                return Err(invalid(tr("Ссылка usr не ведёт к окружению приложения", "The usr link does not lead to the app environment")));
            }
            Ok(name.into())
        }
    }
}

fn check_destination(files: &Path, old: &str, name: &str) -> io::Result<()> {
    validate(name)?;
    if !owned(&files.join(old)) {
        return Err(invalid(tr("Нет установленного окружения приложения", "The app environment is not installed")));
    }
    if name != DEFAULT && name != old {
        match fs::symlink_metadata(files.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(invalid(tr("Имя уже занято. Выберите свободное имя папки.", "This name is taken. Choose a free folder name."))),
        }
    }
    Ok(())
}

// The pending name is stored as a link and read only with read_link. No target is opened.
pub(crate) fn pending(files: &Path) -> io::Result<Option<String>> {
    match fs::read_link(files.join(REQUEST)) {
        Ok(p) => {
            let name = p.to_str().ok_or_else(|| invalid(tr("Неверное имя папки", "Invalid folder name")))?;
            validate(name)?;
            Ok(Some(name.into()))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn request(files: &Path, name: &str) -> io::Result<String> {
    let _lock = super::lock_tree(files)?;
    let old = current(files)?;
    check_destination(files, &old, name)?;
    let request = files.join(REQUEST);
    if old == name {
        if fs::symlink_metadata(&request).is_ok_and(|m| m.is_symlink()) {
            fs::remove_file(request)?;
        }
        return Ok(tr("Оставлен текущий путь.", "The current path was kept.").into());
    }
    let tmp = files.join(format!(".gpui-prefix-{}", crate::macros::new_id()));
    symlink(name, &tmp)?;
    if let Err(e) = fs::rename(&tmp, request) {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(trf!(
        "После полного перезапуска окружение переместится в files/{name}.", "After a full restart the environment will move to files/{name}."
    ))
}

// Exchange the directory with a relative symlink in one operation. Even if killed
// between exchanges, usr always names the complete tree. Never copy or delete it.
fn exchange(files: &Path, name: &str) -> io::Result<()> {
    let path = |s: &str| {
        CString::new(files.join(s).as_os_str().as_bytes())
            .map_err(|_| invalid(tr("Неверный путь окружения", "Invalid environment path")))
    };
    let usr = path(DEFAULT)?;
    let target = path(name)?;
    // SAFETY: both strings live across the call and refer to validated siblings.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            usr.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            2u32, /* RENAME_EXCHANGE */
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn apply(files: &Path) -> io::Result<()> {
    let Some(name) = pending(files)? else {
        return Ok(());
    };
    let old = current(files)?;
    check_destination(files, &old, &name)?;
    if old != name {
        if old != DEFAULT {
            exchange(files, &old)?;
            fs::remove_file(files.join(&old))?;
        }
        if name != DEFAULT {
            let dest = files.join(&name);
            symlink(&name, &dest)?;
            if let Err(e) = exchange(files, &name) {
                let _ = fs::remove_file(dest);
                return Err(e);
            }
        }
    }
    fs::remove_file(files.join(REQUEST))
}

pub(super) fn start(files: &Path) -> io::Result<()> {
    let _lock = super::lock_tree(files)?;
    if STARTED.get().is_some() {
        return Ok(());
    }
    let failure = apply(files)
        .err()
        .map(|e| trf!("Перенос не выполнен. {e}", "The move failed. {e}"));
    let name = current(files)?;
    let dir = files.join(&name);
    if !owned(&dir) {
        return Err(invalid(tr("Не найдено окружение приложения", "The app environment was not found")));
    }
    super::check_login(&dir)?;
    let base = crate::paths::paths().prefix.strip_suffix("/usr").unwrap();
    let _ = STARTED.set((format!("{base}/{name}"), failure));
    Ok(())
}

pub(crate) fn active() -> Option<&'static str> {
    STARTED.get().map(|(path, _)| path.as_str())
}

pub(crate) fn notice() -> Option<&'static str> {
    STARTED.get().and_then(|(_, msg)| msg.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn switches_without_copying_or_overwriting_directories() {
        let files = std::env::temp_dir().join(crate::macros::new_id());
        let usr = files.join(DEFAULT);
        fs::create_dir_all(&usr).unwrap();
        fs::write(usr.join(OWNER), "").unwrap();
        fs::write(usr.join("data"), "keep").unwrap();
        let inode = fs::metadata(&usr).unwrap().ino();
        for bad in [
            "",
            ".",
            "..",
            "home",
            "a/b",
            "../outside",
            "/sdcard",
            "name with spaces",
            ".private",
        ] {
            assert!(request(&files, bad).is_err());
        }
        for new in ["tools", "dev-2", "usr"] {
            let old = current(&files).unwrap();
            request(&files, new).unwrap();
            assert_eq!(current(&files).unwrap(), old);
            apply(&files).unwrap();
            assert_eq!(current(&files).unwrap(), new);
            assert_eq!(fs::metadata(files.join(new)).unwrap().ino(), inode);
            assert_eq!(fs::read(usr.join("data")).unwrap(), b"keep");
            assert!(pending(&files).unwrap().is_none());
        }
        request(&files, "taken").unwrap();
        fs::create_dir(files.join("taken")).unwrap();
        assert!(apply(&files).is_err());
        assert!(request(&files, "taken").is_err());
        request(&files, "usr").unwrap();
        assert!(pending(&files).unwrap().is_none());
        assert_eq!(fs::metadata(&usr).unwrap().ino(), inode);
        fs::remove_dir_all(files).unwrap();
    }

    #[test]
    fn refuses_links_outside_the_managed_tree() {
        let files = std::env::temp_dir().join(crate::macros::new_id());
        fs::create_dir(&files).unwrap();
        symlink("../bad", files.join(DEFAULT)).unwrap();
        assert!(current(&files).is_err());
        fs::remove_file(files.join(DEFAULT)).unwrap();
        symlink("other", files.join(DEFAULT)).unwrap();
        symlink("..", files.join("other")).unwrap();
        assert!(current(&files).is_err());
        fs::remove_dir_all(files).unwrap();
    }
}

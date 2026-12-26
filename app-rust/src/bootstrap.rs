//! Standalone variant only. Build a complete prefix beside usr before publishing it.
use crate::i18n::tr;
pub(crate) mod prefix;
mod relocate;
use relocate::Relocation;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

const OWNER: &str = ".gpui-bootstrap-v1";
const STAGING: &str = ".gpui-bootstrap-staging";
const SHIM: &str = "libexec/god-fhs";
const SHIM_FILES: [&str; 4] = [
    "libfhs-bionic.so",
    "libfhs-glibc.so",
    "fhs-run",
    "libfhs-nolink.so",
];

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    package: String,
    directories: Vec<String>,
    files: Vec<Entry>,
    links: BTreeMap<String, String>,
    runtime: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    path: String,
    size: usize,
    sha256: String,
    executable: bool,
    #[serde(default)]
    offsets: Vec<usize>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn safe_path(root: &Path, name: &str) -> io::Result<PathBuf> {
    if name.is_empty()
        || !Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(invalid(trf!("Недопустимый путь {name}", "Invalid path {name}")));
    }
    Ok(root.join(name))
}

// Do not follow symlinks into HOME or outside the prefix during a runtime refresh.
fn directory(root: &Path, path: &Path) -> io::Result<()> {
    let mut dir = root.to_owned();
    for part in path
        .strip_prefix(root)
        .map_err(|_| invalid(tr("Путь вне PREFIX", "Path is outside PREFIX")))?
    {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => (),
            Ok(_) => return Err(invalid(trf!("Ожидался каталог {}", "Expected a directory: {}", dir.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&dir)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn link(root: &Path, name: &str, target: &str) -> io::Result<()> {
    let dest = safe_path(root, name)?;
    let mut depth = Path::new(name).components().count() - 1;
    for part in Path::new(target).components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => (),
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return Err(invalid(trf!("Ссылка вне PREFIX {name}", "Link points outside PREFIX: {name}"))),
        }
    }
    directory(root, dest.parent().unwrap())?;
    if fs::read_link(&dest).is_ok_and(|t| t == Path::new(target)) {
        return Ok(());
    }
    symlink(target, dest)
}

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hash = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        write!(hash, "{b:02x}").unwrap();
    }
    hash
}

fn unpack(
    root: &Path,
    entries: &[Entry],
    input: impl Read,
    refresh: bool,
    relocation: &mut Relocation,
) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(128 * 1024, input);
    let mut buf = Vec::new();
    for entry in entries {
        let dest = safe_path(root, &entry.path)?;
        if entry.size > 64 * 1024 * 1024 {
            return Err(invalid(tr("Слишком большой файл bootstrap", "The bootstrap file is too large")));
        }
        buf.resize(entry.size, 0);
        reader.read_exact(&mut buf)?;
        if digest(&buf) != entry.sha256 {
            return Err(invalid(trf!("Ошибка SHA-256 {}", "SHA-256 mismatch: {}", entry.path)));
        }
        relocation.adapt(entry, &mut buf, refresh)?;
        directory(root, dest.parent().unwrap())?;
        let mode = if entry.executable { 0o700 } else { 0o600 };
        if refresh
            && fs::symlink_metadata(&dest).is_ok_and(|m| m.is_file() && m.len() == buf.len() as u64)
            && fs::read(&dest)? == buf
        {
            if fs::metadata(&dest)?.permissions().mode() & 0o777 != mode {
                fs::set_permissions(&dest, fs::Permissions::from_mode(mode))?;
            }
            continue;
        }
        let tmp = if refresh {
            dest.with_file_name(format!(
                ".gpui-{}.tmp",
                dest.file_name().unwrap().to_string_lossy()
            ))
        } else {
            dest.clone()
        };
        if refresh {
            // A previous process may have been killed between create_new and rename.
            match fs::remove_file(&tmp) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        let mut out = OpenOptions::new()
            .mode(mode)
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        out.write_all(&buf)?;
        drop(out);
        if refresh {
            fs::rename(tmp, dest)?;
        }
    }
    if reader.read(&mut [0])? != 0 {
        return Err(invalid(tr("Лишние данные в bootstrap", "Extra data in the bootstrap")));
    }
    Ok(())
}

fn runtime(
    root: &Path,
    manifest: &Manifest,
    data: impl Read,
    relocation: &mut Relocation,
) -> io::Result<()> {
    let sums = format!("{SHIM}/SHA256SUMS");
    if cfg!(not(target_arch = "aarch64")) && !manifest.runtime.iter().any(|entry| entry.path == sums) {
        // Для этого процессора Arch ещё не перенесён, шима в комплекте нет.
        return unpack(root, &manifest.runtime, data, true, relocation);
    }
    let shim = root.join(SHIM);
    directory(root, &shim)?;
    let ok = shim.join(".ok");
    match fs::remove_file(&ok) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    unpack(root, &manifest.runtime, data, true, relocation)?;
    let sums = fs::read_to_string(shim.join("SHA256SUMS"))?;
    for name in SHIM_FILES {
        let expected = format!("{}  {name}", digest(&fs::read(shim.join(name))?));
        if !sums.lines().any(|line| line == expected) {
            return Err(invalid(trf!("Ошибка проверки шима {name}", "Shim check failed: {name}")));
        }
    }
    File::create_new(ok)?;
    Ok(())
}

fn check_login(root: &Path) -> io::Result<()> {
    for name in ["bin/login", "bin/sh"] {
        let m = fs::metadata(root.join(name)).map_err(|e| invalid(format!("{name} — {e}")))?;
        if !m.is_file() || m.permissions().mode() & 0o100 == 0 {
            return Err(invalid(trf!("Не запускается {name}", "{name} does not start")));
        }
    }
    Ok(())
}

fn lock_tree(files: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(files.join(".gpui-bootstrap.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn install_for<R: Read>(
    files: &Path,
    package: &str,
    mut open: impl FnMut(&str) -> io::Result<R>,
) -> io::Result<()> {
    let _lock = lock_tree(files)?;
    let root = files.join(prefix::current(files)?);
    let fresh = match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
        Ok(m) if !m.is_dir() => return Err(invalid(tr("usr не является каталогом", "usr is not a directory"))),
        Ok(_) if fs::symlink_metadata(root.join(OWNER)).is_ok_and(|m| m.is_file()) => false,
        Ok(_) if fs::read_dir(&root)?.next().is_none() => true,
        Ok(_) => {
            return Err(invalid(
                tr("Найден существующий usr без метки GPUI. Файлы сохранены.", "Found an existing usr without the GPUI mark. The files were kept."),
            ))
        }
    };
    let manifest: Manifest = serde_json::from_reader(BufReader::new(open("manifest.json")?))?;
    let mut relocation = Relocation::new(manifest.version, &manifest.package, package)?;
    directory(files, &files.join("home"))?;
    if !fresh {
        check_login(&root)?;
        return runtime(&root, &manifest, open("runtime.bin")?, &mut relocation);
    }

    let stage = files.join(STAGING);
    // Only this private staging directory can be discarded after interruption.
    match fs::symlink_metadata(&stage) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(&stage)?,
        Ok(_) => return Err(invalid(tr("Некорректный каталог распаковки", "Invalid extraction directory"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    fs::create_dir(&stage)?;
    let result = (|| {
        for name in &manifest.directories {
            fs::create_dir_all(safe_path(&stage, name)?)?;
        }
        unpack(
            &stage,
            &manifest.files,
            open("bootstrap.bin")?,
            false,
            &mut relocation,
        )?;
        for (name, target) in &manifest.links {
            link(&stage, name, &relocation.link(target))?;
        }
        check_login(&stage)?;
        runtime(&stage, &manifest, open("runtime.bin")?, &mut relocation)?;
        File::create_new(stage.join(OWNER))?;
        fs::rename(&stage, &root)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    result
}

pub fn setup(app: &android_activity::AndroidApp) -> io::Result<()> {
    let files = app
        .internal_data_path()
        .ok_or_else(|| invalid(tr("Нет доступа к данным приложения", "No access to the app data")))?;
    let package = crate::paths::package_from_files(&files).ok_or_else(|| {
        invalid(tr("Нужен основной профиль Android и допустимый ID приложения до 32 байт", "The main Android profile and an app ID of up to 32 bytes are required"))
    })?;
    let assets = app.asset_manager();
    install_for(&files, package, |name| {
        let path = CString::new(format!("termux/{name}")).unwrap();
        assets
            .open(&path)
            .ok_or_else(|| invalid(trf!("В APK отсутствует {name}", "The APK has no {name}")))
    })?;
    prefix::start(&files)
}

// Android must keep pumping lifecycle events while the prefix is unpacked.
pub struct Setup {
    app: android_activity::AndroidApp,
    error: Option<String>,
}

use crate::{lock, start_session, Root};
use gpui::{div, prelude::*, px, rgb, AnyElement, Context};

impl Root {
    pub(super) fn begin_setup(
        &mut self,
        app: android_activity::AndroidApp,
        cx: &mut Context<Self>,
    ) {
        self.setup = Some(Setup {
            app: app.clone(),
            error: None,
        });
        let task = cx.background_executor().spawn(async move { setup(&app) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |root, cx| {
                if lock(&root.core).quit {
                    return;
                }
                match result {
                    Ok(()) => {
                        root.setup = None;
                        start_session(&root.core, 24, 80);
                        root.started();
                    }
                    Err(e) => {
                        log::error!("bootstrap: {e}");
                        if let Some(state) = root.setup.as_mut() {
                            state.error = Some(e.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn setup_view(&self, state: &Setup, cx: &mut Context<Self>) -> AnyElement {
        let app = state.app.clone();
        div()
            .size_full()
            .bg(rgb(0x0e0f12))
            .p(px(26.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(16.))
            .text_color(rgb(0xedeeef))
            .text_size(px(19.))
            .child(if state.error.is_some() {
                tr("Не удалось подготовить Termux", "Could not set up Termux")
            } else {
                tr("Подготовка Termux…", "Setting up Termux…")
            })
            .child(
                div().text_size(px(14.)).text_color(rgb(0xb6beca)).child(
                    state.error.clone().unwrap_or_else(|| {
                        tr("Проверка окружения и установка компонентов из APK", "Checking the environment and installing components from the APK").into()
                    }),
                ),
            )
            .when(state.error.is_some(), |d| {
                d.child(
                    div()
                        .id("retry-bootstrap")
                        .rounded(px(12.))
                        .p(px(14.))
                        .bg(rgb(0x7aa7ff))
                        .text_color(rgb(0x0b1220))
                        .text_size(px(15.))
                        .child(tr("Повторить", "Retry"))
                        .on_click(
                            cx.listener(move |root, _, _, cx| root.begin_setup(app.clone(), cx)),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install<R: Read>(files: &Path, open: impl FnMut(&str) -> io::Result<R>) -> io::Result<()> {
        install_for(files, crate::paths::DEFAULT_PACKAGE, open)
    }

    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Self {
            let path = std::env::temp_dir().join(crate::macros::new_id());
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rejects_escape_and_existing_usr() {
        let tmp = Sandbox::new();
        let files = &tmp.0;
        assert!(safe_path(files, "../outside").is_err());
        assert!(safe_path(files, "/outside").is_err());
        assert!(link(files, "bin/link", "../../outside").is_err());
        assert!(link(files, "bin/link", "/system/bin/sh").is_err());
        fs::create_dir(files.join("usr")).unwrap();
        fs::write(files.join("usr/keep"), "unchanged").unwrap();
        symlink("keep", files.join("usr").join(OWNER)).unwrap();
        assert!(install(files, |_| -> io::Result<File> {
            panic!("must not fetch assets")
        })
        .is_err());
        assert_eq!(fs::read(files.join("usr/keep")).unwrap(), b"unchanged");
        symlink(files, files.join("usr/bin")).unwrap();
        assert!(directory(&files.join("usr"), &files.join("usr/bin/sub")).is_err());
        assert!(!files.join("sub").exists());
    }

    #[test]
    fn failed_extraction_never_publishes_partial_prefix() {
        let tmp = Sandbox::new();
        let manifest = serde_json::json!({"version":2,"package":"dev.godtty","directories":[],"links":{},"runtime":[],
            "files":[{"path":"bin/login","size":3,"executable":true,"sha256":digest(b"abc")}]});
        for contents in [b"x".as_slice(), b"bad", b"abc"] {
            let result = install(&tmp.0, |name| {
                Ok(io::Cursor::new(if name == "manifest.json" {
                    manifest.to_string().into_bytes()
                } else {
                    contents.to_vec()
                }))
            });
            assert!(result.is_err());
            assert!(!tmp.0.join("usr").exists());
            assert!(!tmp.0.join(STAGING).exists());
        }
    }

    #[test]
    #[ignore = "run after ./prepare-bootstrap.py"]
    fn full_offline_install_and_refresh() {
        let assets = Path::new("target/standalone/assets/termux");
        let manifest: Manifest =
            serde_json::from_reader(File::open(assets.join("manifest.json")).unwrap()).unwrap();
        check_install(assets, &manifest, crate::paths::DEFAULT_PACKAGE);
        if manifest.package == crate::paths::TEMPLATE {
            for name in [
                "a.b",
                "org.example.terminal",
                "org.example.abcdefghijklmnopqrst",
            ] {
                check_install(assets, &manifest, name);
            }
        }
    }

    fn check_install(assets: &Path, manifest: &Manifest, package: &str) {
        let tmp = Sandbox::new();
        let files = &tmp.0;
        let open = |name: &str| File::open(assets.join(name));
        fs::create_dir(files.join(STAGING)).unwrap();
        fs::write(files.join(STAGING).join("stale"), b"partial").unwrap();
        install_for(files, package, open).unwrap();
        let root = files.join("usr");
        assert!(!root.join("stale").exists());
        for name in [
            "bin/login",
            "bin/sh",
            "bin/bash",
            "bin/pkg",
            "bin/apt",
            "bin/dpkg",
            "bin/garch",
            "libexec/garch-pacman",
            "bin/dsu",
            "bin/gsh",
            "bin/widget",
            "libexec/god-arch-bin/widget",
            "lib/apt/methods/https",
            "libexec/god-fhs/fhs-run",
        ] {
            assert_ne!(
                fs::metadata(root.join(name))
                    .unwrap_or_else(|e| panic!("{name} {e}"))
                    .permissions()
                    .mode()
                    & 0o100,
                0
            );
        }
        assert!(matches!(
            manifest.package.as_str(),
            crate::paths::TEMPLATE | crate::paths::DEFAULT_PACKAGE
        ));
        assert!(fs::read_to_string(root.join("bin/login"))
            .unwrap()
            .starts_with(&format!("#!/data/data/{package}/files/usr/bin/sh\n")));
        assert!(fs::read_to_string(root.join("var/lib/dpkg/info/bash.list"))
            .unwrap()
            .contains(&format!("/data/data/{package}/files/usr/bin/bash")));
        assert!(fs::read_to_string(root.join("etc/apt/apt.conf.d/99godtty"))
            .unwrap()
            .contains(&format!("/data/data/{package}/files/usr/libexec/god-dpkg")));
        for file in [
            "bin/bash",
            "bin/dpkg",
            "libexec/god-fhs/libfhs-bionic.so",
            "libexec/god-dpkg",
        ] {
            let data = fs::read(root.join(file)).unwrap();
            let path = format!("/data/data/{package}");
            let path = path.as_bytes();
            assert!(data.windows(path.len()).any(|w| w == path), "{file}");
        }
        for (n, target) in &manifest.links {
            let target = target.replace(&manifest.package, package);
            assert_eq!(fs::read_link(root.join(n)).unwrap(), Path::new(&target));
        }
        if manifest.package == crate::paths::TEMPLATE {
            use md5::{Digest as _, Md5};
            let base = format!("data/data/{package}/files/usr/");
            let mut count = 0;
            for entry in manifest
                .files
                .iter()
                .filter(|e| e.path.ends_with(".md5sums"))
            {
                let sums = fs::read_to_string(root.join(&entry.path)).unwrap();
                for line in sums.lines() {
                    let (expected, path) = line.split_once("  ").unwrap();
                    let data = fs::read(root.join(path.strip_prefix(&base).unwrap())).unwrap();
                    assert_eq!(format!("{:x}", Md5::digest(data)), expected, "{path}");
                    count += 1;
                }
            }
            assert!(count > 0);
        }
        assert!(root.join("libexec/god-fhs/.ok").is_file());
        assert!(root.join("share/garch/archlinuxarm.gpg").is_file());
        assert!(root.join("share/garch/bashrc").is_file());
        assert!(root.join("share/god-terminal/ru/AGENTS.md").is_file());
        let profile = fs::read_to_string(root.join("etc/profile.d/glibc-fhs.sh")).unwrap();
        assert!(profile.contains(SHIM));
        assert!(!profile.contains("/debian/"));
        for path in ["arch", "debian", "glibc", "bin/dapt", "bin/dapt-get", "bin/dapt-cache"] {
            assert!(root.join(path).symlink_metadata().is_err(), "{path}");
        }
        fs::create_dir(root.join("arch")).unwrap();
        fs::write(root.join("arch/keep"), "installed").unwrap();
        prefix::request(files, "tools").unwrap();
        prefix::apply(files).unwrap();
        assert_eq!(fs::read_link(&root).unwrap(), Path::new("tools"));
        check_login(&files.join("tools")).unwrap();
        fs::write(root.join("bin/dsu"), "broken").unwrap();
        fs::write(root.join("bin/.gpui-dsu.tmp"), "incomplete").unwrap();
        fs::write(root.join("etc/profile"), "custom").unwrap();
        fs::write(files.join("home/.bashrc"), "personal").unwrap();
        let refresh = |name: &str| {
            assert_ne!(name, "bootstrap.bin");
            open(name)
        };
        install_for(files, package, refresh).unwrap();
        assert_eq!(
            fs::read(root.join("bin/dsu")).unwrap(),
            include_str!("../../god/runtime/dsu")
                .replace("com.termux", package)
                .as_bytes()
        );
        assert_eq!(fs::read(root.join("etc/profile")).unwrap(), b"custom");
        assert_eq!(fs::read(root.join("arch/keep")).unwrap(), b"installed");
        assert_eq!(fs::read(files.join("home/.bashrc")).unwrap(), b"personal");
        assert!(root.join("libexec/god-fhs/.ok").is_file());
        let bad = |name: &str| {
            if name == "runtime.bin" {
                File::open("/dev/null")
            } else {
                open(name)
            }
        };
        assert!(install_for(files, package, bad).is_err());
        assert!(!root.join("libexec/god-fhs/.ok").exists());
        install_for(files, package, refresh).unwrap();
        assert!(root.join("libexec/god-fhs/.ok").is_file());
        prefix::request(files, "usr").unwrap();
        prefix::apply(files).unwrap();
        assert!(fs::symlink_metadata(&root).unwrap().is_dir());
        check_login(&root).unwrap();
        assert_eq!(fs::read(root.join("etc/profile")).unwrap(), b"custom");
    }
}

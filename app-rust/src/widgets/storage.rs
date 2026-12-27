//! Сколько места занимает терминал. Обход десятков тысяч файлов стоит секунды работы
//! диска, поэтому идёт в своём потоке и только для раскрытой карточки.
use crate::java::lock;
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Насколько долго верить прошлому подсчёту.
const FRESH: Duration = Duration::from_secs(120);

/// Байты на диске.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub arch: u64,
    pub home: u64,
    pub termux: u64,
    /// Скачанные пакеты и временные файлы: их можно удалить.
    pub cache: u64,
    pub app: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.arch + self.home + self.termux + self.cache + self.app
    }
}

#[derive(Default)]
struct State {
    last: Option<(Instant, Usage)>,
    running: bool,
}

static STATE: Mutex<State> = Mutex::new(State { last: None, running: false });

/// Последний подсчёт. Устаревший обновляется сам, по окончании зовётся `done`.
pub fn usage(done: fn()) -> Option<Usage> {
    if cfg!(test) {
        // Настоящие папки в проверках не трогаем.
        return Some(Usage { arch: 3_400_000_000, home: 1_250_000_000, termux: 610_000_000, cache: 820_000_000, app: 190_000_000 });
    }
    let mut state = lock(&STATE);
    if !state.running && state.last.is_none_or(|(at, _)| at.elapsed() > FRESH) {
        let work = move || {
            // SAFETY: меняет приоритет только этого потока.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
            let paths = crate::paths::paths();
            let mut found = measure(Path::new("/data/data").join(&paths.package).as_path(), Path::new(paths.prefix()), Path::new(&paths.home));
            found.app += package();
            *lock(&STATE) = State { last: Some((Instant::now(), found)), running: false };
            done();
        };
        state.running = std::thread::Builder::new().name("storage".into()).spawn(work).is_ok();
    }
    state.last.map(|(_, usage)| usage)
}

/// Сам установленный APK: система держит его отдельно от данных.
fn package() -> u64 {
    let maps = fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let apk = maps.lines().filter_map(|l| l.find("/data/app/").map(|i| &l[i..])).find(|p| p.ends_with(".apk") && p.contains(&crate::paths::paths().package));
    apk.and_then(|p| fs::metadata(p).ok()).map_or(0, |m| m.len())
}

fn measure(data: &Path, prefix: &Path, home: &Path) -> Usage {
    let arch = prefix.join("arch");
    let caches = [arch.join("var/cache"), arch.join("tmp"), prefix.join("tmp"), prefix.join("var/cache"), home.join(".cache"), data.join("cache"), data.join("code_cache")];
    let mut walk = Walk { seen: HashSet::new() };
    let cache = caches.iter().map(|dir| walk.size(dir, &[])).sum();
    let mut skip = caches.to_vec();
    let mut part = |dir: &Path| {
        let size = walk.size(dir, &skip);
        skip.push(dir.to_path_buf());
        size
    };
    let (arch, home, termux) = (part(&arch), part(home), part(prefix));
    Usage { arch, home, termux, cache, app: part(data) }
}

struct Walk {
    /// Файлы с несколькими именами считаются один раз.
    seen: HashSet<(u64, u64)>,
}

impl Walk {
    fn size(&mut self, root: &Path, skip: &[PathBuf]) -> u64 {
        // Ссылка могла бы увести в чужие папки или по кругу.
        if !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
            return 0;
        }
        let (mut total, mut dirs) = (0, vec![root.to_path_buf()]);
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    let path = entry.path();
                    if skip.contains(&path) {
                        continue;
                    }
                    dirs.push(path);
                } else if meta.nlink() > 1 && !self.seen.insert((meta.dev(), meta.ino())) {
                    continue;
                }
                total += meta.blocks() * 512;
            }
        }
        total
    }
}

#[test]
fn every_file_is_counted_once_and_in_its_place() {
    let data = std::env::temp_dir().join(format!("god-storage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&data);
    let (prefix, home) = (data.join("files/usr"), data.join("files/home"));
    let write = |path: PathBuf, kb: usize| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7; kb * 1024]).unwrap();
    };
    write(prefix.join("arch/usr/lib/a"), 400);
    // Android запрещает приложениям жёсткие ссылки, но на ПК проверка полная.
    let _ = fs::hard_link(prefix.join("arch/usr/lib/a"), prefix.join("arch/usr/lib/b"));
    write(prefix.join("arch/var/cache/pacman/pkg/p"), 300);
    write(prefix.join("bin/sh"), 200);
    write(home.join("doc"), 100);
    write(home.join(".cache/yay/x"), 160);
    write(data.join("shared_prefs/x"), 40);
    // Ссылка на весь диск ничего не добавляет.
    std::os::unix::fs::symlink("/", home.join("root")).unwrap();
    let u = measure(&data, &prefix, &home);
    let near = |got: u64, kb: u64| (kb * 1024..(kb + 60) * 1024).contains(&got);
    assert!(near(u.arch, 400) && near(u.cache, 460) && near(u.termux, 200) && near(u.home, 100) && near(u.app, 40), "{u:?}");
    fs::remove_dir_all(&data).unwrap();
}

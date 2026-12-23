//! Имена пакетов Arch для подсказок: установленные и доступные в репозиториях.
//! Читаются прямо из баз pacman в фоне и только после их изменения.
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Отсортированные имена.
pub(crate) type Names = Arc<Vec<String>>;
type Stamp = Vec<(PathBuf, Option<SystemTime>, u64)>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum From {
    Installed,
    Repos,
}

struct Lists {
    installed: Names,
    repos: Names,
    /// Состояние баз, из которых прочитаны имена.
    seen: Option<(Stamp, Stamp)>,
    busy: bool,
}

static LISTS: Mutex<Option<Lists>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Lists) -> T) -> T {
    let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    f(lists.get_or_insert_with(|| Lists {
        installed: Names::default(),
        repos: Names::default(),
        seen: None,
        busy: false,
    }))
}

pub(crate) fn names(from: From) -> Names {
    with(|l| if from == From::Installed { l.installed.clone() } else { l.repos.clone() })
}

/// Вызывается перед каждым приглашением: сверяет время баз и, если надо, читает их в фоне.
pub(crate) fn refresh() {
    let db = PathBuf::from(format!("{}/arch/var/lib/pacman", crate::paths::paths().prefix()));
    let now = (stamp(vec![db.join("local")]), stamp(databases(&db.join("sync"))));
    let old = with(|l| {
        if l.busy || l.seen.as_ref() == Some(&now) {
            return None;
        }
        l.busy = true;
        Some(l.seen.clone())
    });
    let Some(old) = old else { return };
    let started = std::thread::Builder::new().name("packages".into()).spawn(move || {
        let local = old.as_ref().is_none_or(|o| o.0 != now.0).then(|| installed(&db.join("local")));
        let repos = old.as_ref().is_none_or(|o| o.1 != now.1).then(|| available(&now.1));
        with(|l| {
            if let Some(names) = local {
                l.installed = names;
            }
            if let Some(names) = repos {
                l.repos = names;
            }
            l.seen = Some(now);
            l.busy = false;
        });
    });
    if started.is_err() {
        with(|l| l.busy = false);
    }
}

fn stamp(paths: Vec<PathBuf>) -> Stamp {
    let look = |path: PathBuf| {
        let meta = fs::metadata(&path).ok();
        (path, meta.as_ref().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len()))
    };
    paths.into_iter().map(look).collect()
}

fn databases(sync: &Path) -> Vec<PathBuf> {
    let list = fs::read_dir(sync).into_iter().flatten().flatten().map(|e| e.path());
    let mut list: Vec<_> = list.filter(|p| p.extension().is_some_and(|e| e == "db")).collect();
    list.sort();
    list
}

/// `zenity-4.0.5-1` → `zenity`.
fn name(entry: &str) -> Option<&str> {
    let mut parts = entry.rsplitn(3, '-');
    let (_release, _version) = (parts.next()?, parts.next()?);
    parts.next().filter(|n| crate::suggest::plain(n))
}

fn installed(local: &Path) -> Names {
    let list = fs::read_dir(local).into_iter().flatten().flatten();
    let names: BTreeSet<_> = list.filter_map(|e| name(e.file_name().to_str()?).map(str::to_string)).collect();
    Arc::new(names.into_iter().collect())
}

fn available(databases: &Stamp) -> Names {
    let mut names = BTreeSet::new();
    for (path, ..) in databases {
        // Повреждённая или недокачанная база: остаётся то, что успело прочитаться.
        if let Err(e) = fs::File::open(path).and_then(|f| repo(BufReader::with_capacity(1 << 16, f), &mut names)) {
            log::warn!("{}: {e}", path.display());
        }
    }
    Arc::new(names.into_iter().collect())
}

/// Имена из базы репозитория: это `tar.gz` с каталогом на каждый пакет.
fn repo(file: impl io::BufRead, names: &mut BTreeSet<String>) -> io::Result<()> {
    let mut tar = flate2::bufread::MultiGzDecoder::new(file);
    let mut header = [0u8; 512];
    loop {
        tar.read_exact(&mut header)?;
        // Архив кончается пустым блоком.
        if header[0] == 0 {
            return Ok(());
        }
        let text = |field: &[u8]| {
            let len = field.iter().position(|&b| b == 0).unwrap_or(field.len());
            String::from_utf8_lossy(&field[..len]).trim().to_string()
        };
        // Служебные записи pax и GNU несут не пакеты, а длинные имена и время.
        if matches!(header[156], 0 | b'0' | b'5') {
            if let Some(name) = text(&header[..100]).split('/').next().and_then(name) {
                if !names.contains(name) {
                    names.insert(name.to_string());
                }
            }
        }
        let size = u64::from_str_radix(&text(&header[124..136]), 8)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "размер записи tar"))?;
        let padded = size.next_multiple_of(512);
        if io::copy(&mut (&mut tar).take(padded), &mut io::sink())? != padded {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn package_names_lose_version_and_release() {
        assert_eq!(name("gtk-layer-shell-0.9.0-1"), Some("gtk-layer-shell"));
        assert_eq!(name("libstdc++5-3.3.6-9"), Some("libstdc++5"));
        assert_eq!(name("ALPM_DB_VERSION"), None);
    }

    #[test]
    fn repository_is_read_and_damage_keeps_the_start() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut entry = |path: &str, kind: u8, body: &[u8]| {
            let mut h = [0u8; 512];
            h[..path.len()].copy_from_slice(path.as_bytes());
            h[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
            h[156] = kind;
            gz.write_all(&h).unwrap();
            gz.write_all(body).unwrap();
            gz.write_all(&vec![0; body.len().next_multiple_of(512) - body.len()]).unwrap();
        };
        entry("PaxHeader/evil-1-1", b'x', b"30 mtime=1\n");
        entry("zenity-4.0.5-1/", b'5', b"");
        entry("zenity-4.0.5-1/desc", b'0', &[b'a'; 700]);
        entry("foot-1.2-3/desc", b'0', b"x");
        gz.write_all(&[0; 1024]).unwrap();
        let bytes = gz.finish().unwrap();
        let mut names = BTreeSet::new();
        repo(&bytes[..], &mut names).unwrap();
        assert_eq!(names.iter().collect::<Vec<_>>(), ["foot", "zenity"]);
        assert!(repo(&bytes[..bytes.len() / 2], &mut BTreeSet::new()).is_err());
    }

    /// Настоящие базы: `GODTTY_SYNC=каталог cargo test real_repositories -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_repositories() {
        let started = std::time::Instant::now();
        let names = available(&stamp(databases(Path::new(&std::env::var("GODTTY_SYNC").unwrap()))));
        println!("{} имён за {:?}", names.len(), started.elapsed());
        assert!(names.binary_search(&"zenity".to_string()).is_ok());
        let started = std::time::Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(crate::suggest::shortest(&names, std::hint::black_box("li")));
        }
        println!("поиск {:?}", started.elapsed() / 1000);
        for typed in ["zen", "fire", "py", "neo", "gi", "chrom"] {
            println!("{typed} -> {:?}", crate::suggest::shortest(&names, typed));
        }
    }
}

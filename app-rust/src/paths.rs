//! Select the app's private tree before loading configuration or starting a PTY.
use std::{
    path::Path,
    sync::{LazyLock, OnceLock},
};

pub(crate) const DEFAULT_PACKAGE: &str = "dev.godtty";
const COMPANION: &str = "com.termux";
pub(crate) const TEMPLATE: &str = "dev.godtty.bootstrap.placeholder";

pub(crate) struct Paths {
    pub package: String,
    pub prefix: String,
    pub home: String,
    pub config: String,
}

impl Paths {
    fn new(package: &str) -> Self {
        let files = format!("/data/data/{package}/files");
        Self {
            package: package.into(),
            prefix: format!("{files}/usr"),
            home: format!("{files}/home"),
            config: format!("{files}/home/.termux"),
        }
    }

    pub fn standalone(&self) -> bool {
        self.package != COMPANION
    }

    pub fn prefix(&self) -> &str {
        if self.standalone() {
            return crate::bootstrap::prefix::active().unwrap_or(&self.prefix);
        }
        &self.prefix
    }
}

// Only the main Android user has the /data/data alias used by our templates.
pub(crate) fn package_from_files(files: &Path) -> Option<&str> {
    let path = files.to_str()?;
    let name = path
        .strip_prefix("/data/user/0/")
        .or_else(|| path.strip_prefix("/data/data/"))?
        .strip_suffix("/files")?;
    let valid = name.len() <= TEMPLATE.len()
        && name.contains('.')
        && !matches!(name, COMPANION | "dev.godtermux.rust" | TEMPLATE)
        && name.split('.').all(|part| {
            let mut chars = part.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    valid.then_some(name)
}

static ACTIVE: OnceLock<Paths> = OnceLock::new();
static FALLBACK: LazyLock<Paths> = LazyLock::new(|| Paths::new(COMPANION));

pub(crate) fn init(standalone: bool, files: Option<&Path>) {
    // An unsupported standalone directory will be rejected before bootstrap installation.
    let package = if standalone {
        files
            .and_then(package_from_files)
            .unwrap_or(DEFAULT_PACKAGE)
    } else {
        COMPANION
    };
    assert_eq!(ACTIVE.get_or_init(|| Paths::new(package)).package, package);
}

pub(crate) fn paths() -> &'static Paths {
    ACTIVE.get().unwrap_or(&FALLBACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_private_tree_from_android_files_dir() {
        for base in ["/data/data", "/data/user/0"] {
            for name in [
                DEFAULT_PACKAGE,
                "a.b",
                "org.example.terminal",
                "org.example.app_2",
            ] {
                let files = format!("{base}/{name}/files");
                let package = package_from_files(Path::new(&files)).unwrap();
                let paths = Paths::new(package);
                assert_eq!(paths.prefix, format!("/data/data/{name}/files/usr"));
                assert_eq!(
                    paths.config,
                    format!("/data/data/{name}/files/home/.termux")
                );
            }
        }
        for path in [
            "/data/user/11/a.b/files",
            "/data/data/com.termux/files",
            "/data/data/../a.b/files",
            "/data/data/a..b/files",
            "/data/data/a.b/files/home",
            "/data/data/org.thispackageislongerthanthetemplate/files",
        ] {
            assert_eq!(package_from_files(Path::new(path)), None);
        }
    }
}

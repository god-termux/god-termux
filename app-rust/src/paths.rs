//! Select the package's private tree before reading any configuration or starting a PTY.
use std::sync::OnceLock;

pub(crate) struct Paths {
    pub package: &'static str,
    pub prefix: &'static str,
    pub home: &'static str,
    pub config: &'static str,
}

impl Paths {
    pub fn prefix(&self) -> &'static str {
        if self.package == STANDALONE.package {
            return crate::bootstrap::prefix::active().unwrap_or(self.prefix);
        }
        self.prefix
    }
}

macro_rules! paths {
    ($package:literal) => {
        Paths {
            package: $package,
            prefix: concat!("/data/data/", $package, "/files/usr"),
            home: concat!("/data/data/", $package, "/files/home"),
            config: concat!("/data/data/", $package, "/files/home/.termux"),
        }
    };
}

pub(crate) const STANDALONE: Paths = paths!("dev.godtty");
const COMPANION: Paths = paths!("com.termux");
static ACTIVE: OnceLock<&Paths> = OnceLock::new();

pub(crate) fn init(standalone: bool) {
    let selected = if standalone { &STANDALONE } else { &COMPANION };
    assert_eq!(ACTIVE.get_or_init(|| selected).package, selected.package);
}

pub(crate) fn paths() -> &'static Paths {
    ACTIVE.get().copied().unwrap_or(&COMPANION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_trees_match_the_package_ids() {
        for p in [&COMPANION, &STANDALONE] {
            let files = format!("/data/data/{}/files", p.package);
            assert_eq!(p.prefix, format!("{files}/usr"));
            assert_eq!(p.home, format!("{files}/home"));
            assert_eq!(p.config, format!("{files}/home/.termux"));
        }
        assert_ne!(STANDALONE.package, COMPANION.package);
        assert_eq!(STANDALONE.package.len(), COMPANION.package.len());
    }
}

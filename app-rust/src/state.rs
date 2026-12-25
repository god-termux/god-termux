//! Вид приложения и открытые сеансы, которые переживают перезапуск (`~/.termux/god-ui.json`).
use crate::pty::SessionKind;
use crate::split::{PaneManager, SplitNode, MAX_PANES};
use serde::{Deserialize, Serialize};
use std::{fs, io, os::unix::fs::OpenOptionsExt, path::{Path, PathBuf}};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Ui {
    pub dark: bool,
    pub font_size: f32,
    pub toolbar_nav: bool,
    pub pane_titles: bool,
    pub keep_screen_on: bool,
    pub windows: crate::wayland::Settings,
    /// Драйвер PanVK вместо системного, см. `gpu_driver`. Пусто, пока не решено, подходит ли он.
    pub gpu_driver: Option<bool>,
    pub language: crate::i18n::Lang,
    /// Разрешение работать в фоне уже спрашивали.
    pub asked_background: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            dark: true,
            font_size: 14.0,
            toolbar_nav: true,
            pane_titles: true,
            keep_screen_on: false,
            windows: Default::default(),
            gpu_driver: None,
            language: Default::default(),
            asked_background: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Tab {
    pub name: Option<String>,
    pub kind: SessionKind,
    pub cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub ui: Ui,
    pub tabs: Vec<Tab>,
    pub active: usize,
    /// Раскладка панелей. В листьях номера из `tabs`.
    pub panes: Option<SplitNode>,
}

fn file() -> PathBuf {
    Path::new(&crate::paths::paths().config).join("god-ui.json")
}

impl State {
    /// Повреждённый файл не должен мешать запуску.
    pub fn load() -> Self {
        Self::load_from(&file())
    }

    fn load_from(path: &Path) -> Self {
        let mut state: Self =
            fs::read(path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let size = state.ui.font_size;
        state.ui.font_size = if size.is_finite() { size.clamp(6.0, 48.0) } else { 14.0 };
        state
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&file())
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        serde_json::to_writer_pretty(&out, self)?;
        out.sync_all()?;
        fs::rename(tmp, path)
    }

    /// Раскладка для только что созданных сеансов; `ids[i]` соответствует `tabs[i]`.
    pub fn restore_panes(&self, ids: &[Option<u64>]) -> Option<PaneManager> {
        let id = |tab: usize| ids.get(tab).copied().flatten();
        let first = || (0..ids.len()).find_map(id);
        let saved = self.panes.clone().and_then(|mut tree| {
            let leaves = tree.leaf_ids();
            let mut unique = leaves.clone();
            unique.sort_unstable();
            unique.dedup();
            if leaves.len() > MAX_PANES || unique.len() != leaves.len() {
                return None;
            }
            tree.clamp_ratios();
            let sessions = leaves.iter().map(|&t| Some((t, id(t as usize)?))).collect::<Option<Vec<_>>>()?;
            Some(PaneManager::restore(tree, sessions, self.active as u32))
        });
        saved.or_else(|| Some(PaneManager::new(id(self.active).or_else(first)?)))
    }
}

/// Папка, в которой сейчас работает процесс сеанса.
pub(crate) fn cwd(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok().filter(|dir| dir.is_dir())
}

const SHARED: &str = "/storage/emulated/0";

pub(crate) fn storage_ready() -> bool {
    fs::read_dir(SHARED).is_ok()
}

/// Ссылки `~/storage/*`, как у termux-setup-storage. Настоящие файлы и папки не трогает.
pub(crate) fn link_storage(home: &Path) -> io::Result<()> {
    let dir = home.join("storage");
    fs::create_dir_all(&dir)?;
    for (name, folder) in [
        ("shared", ""),
        ("documents", "Documents"),
        ("downloads", "Download"),
        ("dcim", "DCIM"),
        ("pictures", "Pictures"),
        ("music", "Music"),
        ("movies", "Movies"),
        ("podcasts", "Podcasts"),
        ("audiobooks", "Audiobooks"),
    ] {
        let link = dir.join(name);
        match fs::symlink_metadata(&link) {
            Ok(meta) if meta.is_symlink() => fs::remove_file(&link)?,
            Ok(_) => continue,
            Err(_) => {}
        }
        let target = if folder.is_empty() { SHARED.to_string() } else { format!("{SHARED}/{folder}") };
        std::os::unix::fs::symlink(target, link)?;
    }
    Ok(())
}

/// Текст из другого приложения: управляющие символы нажали бы клавиши за пользователя.
pub(crate) fn clean_shared(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let text: String = text.chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).collect();
    // Tab в Readline запускает дополнение.
    text.trim_end_matches('\n').replace('\t', "    ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::split::SplitOrientation;

    fn dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("godtty-state-{}", crate::macros::new_id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn state_survives_restart_and_a_broken_file() {
        let dir = dir();
        let path = dir.join("god-ui.json");
        assert_eq!(State::load_from(&path), State::default());
        let tree = SplitNode::branch(SplitOrientation::Vertical, SplitNode::leaf(2), SplitNode::leaf(0));
        let tab = |name: &str, kind| Tab { name: Some(name.into()), kind, cwd: Some("/data".into()) };
        let state = State {
            ui: Ui { dark: false, font_size: 19.0, ..Ui::default() },
            tabs: vec![tab("a", SessionKind::Arch), tab("b", SessionKind::Termux), tab("c", SessionKind::Failsafe)],
            active: 2,
            panes: Some(tree),
        };
        state.save_to(&path).unwrap();
        assert_eq!(State::load_from(&path), state);

        let panes = state.restore_panes(&[Some(10), Some(11), Some(12)]).unwrap();
        assert_eq!((panes.count(), panes.focused_session_id()), (2, Some(12)));
        assert_eq!(panes.pane_for_session(11), None);
        // Один из сеансов раскладки не запустился: показываем активный целиком.
        let panes = state.restore_panes(&[None, Some(11), Some(12)]).unwrap();
        assert_eq!((panes.count(), panes.focused_session_id()), (1, Some(12)));
        assert!(state.restore_panes(&[None, None, None]).is_none());

        fs::write(&path, r#"{"ui":{"font_size":900},"unknown":1}"#).unwrap();
        assert_eq!(State::load_from(&path).ui.font_size, 48.0);
        for bad in ["{", "", r#"{"tabs":5}"#] {
            fs::write(&path, bad).unwrap();
            assert_eq!(State::load_from(&path), State::default());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn repeated_panes_are_rejected() {
        let twice = SplitNode::branch(SplitOrientation::Vertical, SplitNode::leaf(0), SplitNode::leaf(0));
        let state = State { panes: Some(twice), ..State::default() };
        assert_eq!(state.restore_panes(&[Some(1)]).unwrap().count(), 1);
    }

    #[test]
    fn storage_links_keep_real_files() {
        let home = dir();
        fs::create_dir_all(home.join("storage/music")).unwrap();
        fs::write(home.join("storage/music/mine"), "x").unwrap();
        for _ in 0..2 {
            link_storage(&home).unwrap();
        }
        assert_eq!(fs::read_link(home.join("storage/downloads")).unwrap(), Path::new("/storage/emulated/0/Download"));
        assert_eq!(fs::read(home.join("storage/music/mine")).unwrap(), b"x");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn shared_text_cannot_press_keys() {
        assert_eq!(clean_shared("a\u{1b}[201~\u{3}b\tc\r\nd\r\n"), "a[201~b    c\nd");
    }
}

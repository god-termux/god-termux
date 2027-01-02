//! Вид приложения, который переживает перезапуск (`~/.termux/god-ui.json`).
use serde::{Deserialize, Serialize};
use std::{fs, io, os::unix::fs::OpenOptionsExt, path::{Path, PathBuf}};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Ui {
    pub dark: bool,
    pub font_size: f32,
    pub toolbar_nav: bool,
    pub pane_titles: bool,
    pub keep_screen_on: bool,
    /// Строка состояния Android над терминалом.
    pub status_bar: bool,
    /// Кнопки навигации Android под терминалом.
    pub nav_bar: bool,
    /// Сквозь клавиши внизу виден терминал.
    pub glass_keys: bool,
    /// Вместо клавиатуры Android своя, поверх терминала.
    pub own_keyboard: bool,
    /// Вид её прозрачных клавиш.
    pub keys_look: crate::softkeys::Look,
    /// Над своей клавиатурой держится панелька с макросами, текстом и переводом.
    pub keys_dock: bool,
    /// На какой язык переводит клавиатура.
    pub translate_to: String,
    pub windows: crate::wayland::Settings,
    /// Снежинки на праздники, см. `snow`.
    pub snow: bool,
    /// Драйвер PanVK вместо системного, см. `gpu_driver`. Пусто, пока не решено, подходит ли он.
    pub gpu_driver: Option<bool>,
    pub language: crate::i18n::Lang,
    /// Разрешение работать в фоне уже спрашивали.
    pub asked_background: bool,
    /// При запуске смотреть на GitHub, вышла ли новая сборка.
    pub updates: bool,
    /// Об этой сборке просили не напоминать.
    pub skipped_build: u64,
    /// Имена включённых модов.
    pub mods: std::collections::BTreeSet<String>,
    /// Репозитории с модами.
    pub mod_repos: Vec<crate::mods::Repo>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            dark: true,
            font_size: 14.0,
            toolbar_nav: true,
            pane_titles: true,
            keep_screen_on: false,
            status_bar: true,
            nav_bar: true,
            glass_keys: true,
            own_keyboard: false,
            keys_look: Default::default(),
            keys_dock: true,
            translate_to: "en".into(),
            windows: Default::default(),
            snow: true,
            gpu_driver: None,
            language: Default::default(),
            asked_background: false,
            updates: true,
            skipped_build: 0,
            mods: Default::default(),
            mod_repos: crate::mods::repos(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub ui: Ui,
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
        let state = State { ui: Ui { dark: false, font_size: 19.0, ..Ui::default() } };
        state.save_to(&path).unwrap();
        assert_eq!(State::load_from(&path), state);
        // Прежние сборки хранили здесь и вкладки. Теперь они пропускаются, вид остаётся.
        fs::write(&path, r#"{"ui":{"dark":false,"font_size":19},"tabs":[{"name":"a","kind":"Arch"}],"active":2}"#).unwrap();
        assert_eq!(State::load_from(&path), state);

        fs::write(&path, r#"{"ui":{"font_size":900},"unknown":1}"#).unwrap();
        assert_eq!(State::load_from(&path).ui.font_size, 48.0);
        for bad in ["{", "", r#"{"ui":5}"#] {
            fs::write(&path, bad).unwrap();
            assert_eq!(State::load_from(&path), State::default());
        }
        fs::remove_dir_all(dir).unwrap();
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

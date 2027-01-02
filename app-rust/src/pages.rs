//! Страницы на GPUI: настройки, «Моды», «Привилегированный шелл», «Совместимость Linux» и другие.
//! Данные собираются в фоновых потоках, рисуется снимок `PageData`.

use crate::i18n::{tr, Lang};
use std::{
    collections::HashSet,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, FontWeight, Hsla, Pixels, ScrollHandle,
    SharedString, Window,
};

use crate::{
    draft_field::{self, DraftCommand},
    ui_chrome::UiCommand,
    lock,
    paths::paths,
    softkeys::Look,
    talk,
    theme::argb,
    Shared,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    Settings,
    Prefix,
    Mods,
    Adb,
    Arch,
    Glibc,
    Widgets,
    /// Страница одного мода, его имя в [`PageData::mod_name`].
    Mod,
    /// Откуда брать моды.
    Repos,
    /// Языки своей клавиатуры.
    Keyboard,
    Update,
    /// Страница пользователя на HTML и CSS.
    Rakit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Err,
    Sub,
}

#[derive(Clone, Debug)]
pub struct StatusRow {
    pub key: String,
    pub value: String,
    pub tone: Tone,
}

/// Состояние, которое показывает страница настроек (заполняет корневой вид перед каждым кадром).
#[derive(Clone, Debug, Default)]
pub struct SettingsInfo {
    pub sessions: usize,
    pub font_size: f32,
    pub dark: bool,
    pub wake_lock: bool,
    pub keep_screen: bool,
    pub status_bar: bool,
    pub nav_bar: bool,
    pub glass_keys: bool,
    pub own_keyboard: bool,
    pub keys_look: Look,
    pub toolbar_nav: bool,
    pub show_pane_titles: bool,
    pub profiler: bool,
    /// Включён ли PanVK и что с ним.
    pub gpu_driver: Option<(bool, String)>,
    /// Узнаются при открытии страницы, а не в каждом кадре.
    pub storage: bool,
    pub background: bool,
    pub language: Lang,
    pub updates: bool,
    pub snow: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PageData {
    pub kind: Option<PageKind>,
    pub parent: Option<PageKind>,
    pub settings: SettingsInfo,
    pub field: String,
    pub field_focused: bool,
    /// Откуда и докуда выделено в поле, курсор на втором месте.
    pub field_sel: talk::Sel,
    /// Открыто меню «Вырезать, копировать, вставить».
    pub field_menu: bool,
    pub output: String,
    pub running: bool,
    pub status: Vec<StatusRow>,
    pub mods: crate::mods::View,
    pub mod_name: String,
    /// Нажали «Удалить», ждём второго нажатия.
    pub mod_delete: bool,
    pub shim_off: bool,
    pub no_adb: bool,
    /// Свежие APK из Загрузок: путь и подпись.
    pub apks: Vec<(String, String)>,
    /// Папка, в которой стоит активный сеанс, если это не домашняя.
    pub folder: Option<String>,
}

impl PageData {
    /// Выделение могло остаться от прежнего текста.
    fn sel(&self) -> talk::Sel {
        let fit = |at| self.field.floor_char_boundary(at);
        (fit(self.field_sel.0), fit(self.field_sel.1))
    }
    pub fn set_field(&mut self, text: String) {
        self.field_sel = (text.len(), text.len());
        (self.field, self.field_menu) = (text, false);
    }
    /// Код сопряжения — шесть цифр, остальное вводится свободно.
    fn allowed(&self, text: &str) -> (String, usize) {
        if self.kind == Some(PageKind::Adb) {
            (text.chars().filter(char::is_ascii_digit).collect(), 6)
        } else {
            (text.into(), usize::MAX)
        }
    }
    /// Набранное на клавиатуре.
    pub fn type_text(&mut self, text: &str) {
        self.field_sel = self.sel();
        self.field_menu = false;
        for c in text.chars() {
            match c {
                '\u{7f}' | '\u{8}' => _ = talk::put(&mut self.field, &mut self.field_sel, "\u{7f}", usize::MAX),
                '\n' | '\r' => {}
                c => {
                    let (c, most) = self.allowed(c.encode_utf8(&mut [0; 4]));
                    talk::put(&mut self.field, &mut self.field_sel, &c, most);
                }
            }
        }
    }
    /// Стрелки, Home, End и Delete. Их же шлёт Gboard, когда ведут по пробелу.
    pub fn walk(&mut self, name: &str, extend: bool) {
        self.field_sel = self.sel();
        self.field_menu = false;
        talk::walk(&mut self.field, &mut self.field_sel, name, extend);
    }
    pub fn edit(&mut self, command: DraftCommand) {
        let paste = (command == DraftCommand::Menu(draft_field::PASTE)).then(|| self.allowed(&crate::android::get_clipboard()).0);
        let most = self.allowed("").1;
        self.field_sel = self.sel();
        self.field_menu = talk::apply(&mut self.field, &mut self.field_sel, command, most, self.field_menu, paste);
    }
}

#[derive(Clone, Debug)]
pub enum PageCmd {
    /// Команда общего интерфейса (переключатели, диалоги): выполняет корневой вид.
    Ui(UiCommand),
    Close,
    Refresh,
    FocusField,
    /// Из середины настроек: перелистнуть вверх и открыть поиск.
    ToSearch,
    /// Касание поля или пункт его меню.
    Edit(DraftCommand),
    /// Коснулись страницы мимо поля.
    Blur,
    ClearField,
    Language(Lang),
    KeysLook(Look),
    Widgets(bool),
    /// Спросить каталог модов ещё раз.
    ModsLook,
    ModOpen(String),
    ModTurn(String, bool),
    /// Поставить или обновить мод из этого репозитория.
    ModGet { from: String, name: String },
    /// Добавить репозиторий из поля.
    RepoAdd,
    RepoTurn(String, bool),
    RepoDrop(String),
    /// Первое нажатие переспрашивает, второе удаляет.
    ModDrop(String),
    /// Кнопка или переключатель, которые нарисовал сам мод.
    ModTell(String, serde_json::Value),
    /// Показать или спрятать один виджет.
    ShowWidget { name: String, on: bool },
    /// Положить `AGENTS.md` и `docs` в эту папку.
    WidgetDocs(String),
    KeyboardGet(String),
    KeyboardDrop(String),
    UpdateCheck,
    UpdateLoad,
    UpdateStop,
    UpdateInstall,
    UpdateDsu,
    /// Проверять обновления при запуске.
    UpdateAuto(bool),
    Snow(bool),
    OpenMod(PageKind),
    RequestStorage,
    RequestBackground,
    SavePrefix,
    ResetPrefix,
    AdbPair,
    AdbConnect,
    AdbTest,
    AdbOpenTerminal,
    AdbDevSettings,
    AdbInstall,
    /// Поставить APK через `dsu`.
    ApkInstall(String),
    GlibcToggleShim,
    TermuxShell,
    /// Новый сеанс с командой, которую вызвала страница пользователя.
    RunCommand(String),
    ArchShell,
    ArchUpdate,
    /// Рисовать программы Arch видеокартой или процессором.
    ArchGpu(bool),
    ArchList,
    ArchSearch,
    ArchInstall,
    ArchRemove,
}

/// Действие, которое страница просит выполнить корневой вид.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageEffect {
    None,
    NewSession(crate::pty::SessionKind, Option<String>),
    OpenDevSettings,
    RequestStorage,
    RequestBackground,
}

pub type PageSink = Rc<dyn Fn(PageCmd, &mut Window, &mut App)>;

// ---- данные и файлы ---------------------------------------------------------------------------

fn termux_file(rel: &str) -> PathBuf {
    Path::new(paths().prefix()).join(rel)
}

fn home_file(rel: &str) -> PathBuf {
    Path::new(paths().home.as_str()).join(rel)
}

/// Имена выключенных встроенных модов из `~/.termux/builtin-mods.disabled`.
pub fn disabled_builtins(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn builtin_enabled(name: &str) -> bool {
    !disabled_builtins(&fs::read_to_string(home_file(".termux/builtin-mods.disabled")).unwrap_or_default()).contains(name)
}

/// Виджеты — единственный мод внутри приложения.
fn set_builtin_enabled(name: &str, on: bool) -> std::io::Result<()> {
    let path = home_file(".termux/builtin-mods.disabled");
    let mut set = disabled_builtins(&fs::read_to_string(&path).unwrap_or_default());
    if on {
        set.remove(name);
    } else {
        set.insert(name.to_string());
    }
    if let Some(p) = path.parent() {
        fs::create_dir_all(p)?;
    }
    let mut names: Vec<_> = set.into_iter().collect();
    names.sort();
    fs::write(path, names.iter().map(|n| format!("{n}\n")).collect::<String>())
}

/// Команда из `$PREFIX/bin` с окружением Termux (как у `GlibcScreen.exec`).
pub(crate) fn termux_command(argv: &[String]) -> Command {
    let prog = if argv[0].starts_with('/') {
        PathBuf::from(&argv[0])
    } else {
        termux_file(&format!("bin/{}", argv[0]))
    };
    let mut c = Command::new(prog);
    c.args(&argv[1..])
        .current_dir(paths().home.as_str())
        .env("HOME", paths().home.as_str())
        .env("PREFIX", paths().prefix())
        .env("TERMUX_APP__PACKAGE_NAME", &paths().package)
        .env("TMPDIR", termux_file("tmp"))
        .env("PATH", termux_file("bin"))
        .env("LANG", "C.UTF-8")
        .env_remove("LD_LIBRARY_PATH");
    crate::pty::configure_preload(&mut c);
    c
}

fn run_capture(argv: &[&str]) -> String {
    let v: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    termux_command(&v)
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn row(key: &str, value: impl Into<String>, tone: Tone) -> StatusRow {
    StatusRow { key: key.to_string(), value: value.into(), tone }
}

#[cfg(test)]
#[test]
fn settings_are_found_in_both_languages() {
    let find = |q: &str| ENTRIES.iter().filter(|e| e.matches(q)).map(|e| e.id).collect::<Vec<_>>();
    assert_eq!(find("  ").len(), ENTRIES.len());
    assert_eq!(find("шрифт"), find("Font"));
    assert_eq!(find("РАЗМЕР шрифта"), ["st-font", "st-style"]);
    assert_eq!(find("темная тема"), ["st-dark"]);
    assert_eq!(find("dark"), ["st-dark"]);
    assert_eq!(find("язык"), ["st-lang", "st-langs"]);
    assert_eq!(find("lang"), ["st-lang", "st-langs"]);
    assert_eq!(find("отладка"), ["st-adb"]);
    assert_eq!(find("debugging"), ["st-adb"]);
    assert!(find("нетакогослова").is_empty());
    // Поиск проверяет и номера: у каждой строки он свой.
    let ids: HashSet<_> = ENTRIES.iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), ENTRIES.len());
}

#[cfg(test)]
#[test]
fn arch_glibc_requires_a_complete_pair() {
    let root = std::env::temp_dir().join(crate::macros::new_id());
    let lib = root.join("usr/lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("libc.so.6"), []).unwrap();
    assert!(!arch_glibc_ready(&root));
    fs::write(lib.join(ARCH_LOADER), []).unwrap();
    assert!(arch_glibc_ready(&root));
    fs::remove_dir_all(root).unwrap();
}

fn arch_glibc_ready(root: &Path) -> bool {
    root.join("usr/lib").join(ARCH_LOADER).is_file() && root.join("usr/lib/libc.so.6").is_file()
}

/// Arch и шим glibc есть для 64- и 32-битного ARM. На остальных процессорах работает Termux.
const ARCH_READY: bool = cfg!(any(target_arch = "aarch64", target_arch = "arm"));

/// Загрузчик программ Arch.
const ARCH_LOADER: &str = if cfg!(target_arch = "arm") { "ld-linux-armhf.so.3" } else { "ld-linux-aarch64.so.1" };

fn arch_missing() -> Vec<StatusRow> {
    vec![row("Arch Linux", tr("Для этого процессора пока недоступен. Работают сессии Termux.", "Not available for this CPU yet. Termux sessions work."), Tone::Warn)]
}

/// Включена ли видеокарта для Arch. `None` — не Mali и не Adreno, драйвера для неё нет.
/// Оба драйвера собраны только для 64-битного ARM.
fn arch_gpu() -> Option<bool> {
    if cfg!(not(target_arch = "aarch64")) {
        return None;
    }
    ["/dev/mali0", "/dev/kgsl-3d0"].iter().any(|device| Path::new(device).exists()).then(|| termux_file("var/lib/garch/gpu/on").is_file())
}

fn arch_status() -> Vec<StatusRow> {
    if !ARCH_READY {
        return arch_missing();
    }
    let root = termux_file("arch");
    let glibc = arch_glibc_ready(&root);
    let ready = root.join(".garch-ready").is_file() && root.join("usr/bin/bash").is_file() && glibc;
    let deps = ["bin/gpg", "lib/libarchive.so", "lib/libgpgme.so", "lib/libandroid-glob.so", "lib/libnettle.so.8"]
        .iter().all(|name| termux_file(name).is_file());
    let count = fs::read_dir(root.join("var/lib/pacman/local")).map(|entries| {
        entries.flatten().filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir())).count()
    }).unwrap_or(0);
    let gpu = arch_gpu().map(|on| {
        row(tr("Видеокарта", "GPU"), if on { tr("Включена", "On") } else { tr("Выключена, рисует процессор", "Off, the CPU does the drawing") }, if on { Tone::Ok } else { Tone::Warn })
    });
    let mut rows = vec![
        row("Arch Linux ARM", if ready { trf!("Установлено пакетов: {count}", "Packages installed: {count}") }
            else { tr("Требуется установка", "Needs to be installed").into() }, if ready { Tone::Ok } else { Tone::Warn }),
        row("glibc Arch", if glibc { tr("Установлена", "Installed") } else { tr("Требуется установка", "Needs to be installed") },
            if glibc { Tone::Ok } else { Tone::Warn }),
        row(tr("Зависимости pacman", "pacman dependencies"), if deps { tr("Готовы", "Ready") } else { tr("Устанавливаются через pkg", "Installed through pkg") },
            if deps { Tone::Ok } else { Tone::Warn }),
    ];
    rows.extend(gpu);
    rows
}

fn glibc_status() -> (Vec<StatusRow>, bool) {
    if !ARCH_READY {
        return (arch_missing(), false);
    }
    let shim_dir = termux_file("libexec/god-fhs");
    let sums = shim_dir.join("SHA256SUMS");
    let shim = if !sums.exists() {
        row(tr("Шим (запуск и пути)", "Shim (launching and paths)"), tr("не установлен", "not installed"), Tone::Err)
    } else {
        let n = fs::read_to_string(&sums).map(|t| t.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
        let mut c = termux_command(&["sha256sum".into(), "-c".into(), "--quiet".into(), "SHA256SUMS".into()]);
        c.current_dir(&shim_dir).stdin(Stdio::null());
        match c.output() {
            Ok(o) if o.status.success() && n > 0 => row(tr("Шим (запуск и пути)", "Shim (launching and paths)"), trf!("установлен, хэши совпадают ({n} файла)", "installed, hashes match (files: {n})"), Tone::Ok),
            Ok(o) => row(
                tr("Шим (запуск и пути)", "Shim (launching and paths)"),
                trf!("хэши не совпали: {}", "hashes do not match: {}", String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("?")),
                Tone::Err,
            ),
            Err(e) => row(tr("Шим (запуск и пути)", "Shim (launching and paths)"), trf!("не проверен: {e}", "not checked: {e}"), Tone::Warn),
        }
    };
    let off = home_file(".termux/fhs.off").exists();
    let profile = termux_file("etc/profile.d/glibc-fhs.sh").exists();
    let glibc = arch_glibc_ready(&termux_file("arch"));
    let rows = vec![
        row(
            "glibc Arch",
            if glibc { "$PREFIX/arch/usr/lib" } else { tr("Установите Arch Linux ARM", "Install Arch Linux ARM") },
            if glibc { Tone::Ok } else { Tone::Err },
        ),
        shim,
        row(
            tr("Автоподключение", "Loaded automatically"),
            if !profile { tr("нет profile.d-скрипта", "no profile.d script") } else if off { tr("выключено", "off") } else { tr("включено для новых сессий", "on for new sessions") },
            if !profile { Tone::Err } else if off { Tone::Warn } else { Tone::Ok },
        ),
    ];
    (rows, off)
}

fn adb_status() -> Vec<StatusRow> {
    let ep = fs::read_to_string(termux_file("tmp/adb-connect-port")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let pair = fs::read_to_string(termux_file("tmp/adb-pair-port")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let (state, tone) = match &ep {
        Some(ep) => {
            let _ = run_capture(&["adb", "connect", ep]);
            if run_capture(&["adb", "-s", ep, "get-state"]) == "device" {
                (tr("Подключено (shell, uid 2000)", "Connected (shell, uid 2000)").to_string(), Tone::Ok)
            } else {
                (tr("Не подключено — нужно сопряжение", "Not connected, pairing is needed").to_string(), Tone::Warn)
            }
        }
        None => ("—".to_string(), Tone::Sub),
    };
    vec![
        row(
            tr("Точка подключения", "Connection address"),
            ep.clone().unwrap_or_else(|| tr("не найдена — включите «Беспроводная отладка»", "not found, turn on “Wireless debugging”").to_string()),
            if ep.is_some() { Tone::Ok } else { Tone::Err },
        ),
        row(
            tr("Окно сопряжения", "Pairing window"),
            pair.as_ref().map(|p| trf!("открыто ({p})", "open ({p})")).unwrap_or_else(|| tr("закрыто", "closed").to_string()),
            if pair.is_some() { Tone::Ok } else { Tone::Sub },
        ),
        row("ADB", state, tone),
        row(tr("Команда в терминале", "Terminal command"), tr("dsu  (dsu --tab - в новой вкладке)", "dsu  (dsu --tab opens a new tab)"), Tone::Sub),
    ]
}

// ---- управление ---------------------------------------------------------------------------------

pub fn open(core: &Shared, kind: PageKind) {
    {
        let mut c = lock(core);
        // «Назад» возвращает на предыдущую страницу (настройки → моды → …), а не сразу в терминал.
        c.pages.parent = c.pages.kind.filter(|k| *k != kind);
        c.pages.kind = Some(kind);
        c.pages.output.clear();
        c.pages.set_field(String::new());
        if kind == PageKind::Prefix {
            let prefix = crate::bootstrap::prefix::pending(&c.home);
            let name = prefix.ok().flatten().unwrap_or_else(|| paths().prefix().rsplit('/').next().unwrap_or("usr").into());
            c.pages.set_field(name);
            c.pages.output = crate::bootstrap::prefix::notice().unwrap_or_default().into();
            if !paths().prefix().ends_with(&format!("/{}", c.pages.field)) && c.pages.output.is_empty() {
                c.pages.output = trf!("После перезапуска — files/{}", "After a restart: files/{}", c.pages.field);
            }
        }
        c.pages.field_focused = false;
        c.pages.status.clear();
        c.repaint();
    }
    crate::wifi_adb::watch(kind == PageKind::Adb);
    refresh(core);
}

pub fn close(core: &Shared) {
    let (parent, kind) = {
        let mut c = lock(core);
        let parent = c.pages.parent.take();
        let kind = c.pages.kind;
        c.pages.kind = None;
        c.pages.field_focused = false;
        // Вывод команд доходит до 64 КБ, после закрытия он не нужен.
        c.pages.output = String::new();
        c.pages.status = Vec::new();
        c.repaint();
        (parent, kind)
    };
    match parent {
        Some(p) => {
            open(core, p);
            // Со страницы мода назад к списку, а оттуда в настройки.
            if matches!(kind, Some(PageKind::Mod | PageKind::Repos)) {
                lock(core).pages.parent = Some(PageKind::Settings);
            }
        }
        None => crate::wifi_adb::watch(false),
    }
}

pub fn refresh(core: &Shared) {
    let Some(kind) = lock(core).pages.kind else { return };
    let core = core.clone();
    std::thread::spawn(move || {
        let _p = crate::prof::scope("page.load");
        match kind {
            PageKind::Prefix | PageKind::Keyboard | PageKind::Mod => {}
            PageKind::Repos => crate::mods::look(&core, false),
            // Номер сборки узнаётся здесь, чтобы не спрашивать Android при рисовании.
            PageKind::Update => {
                crate::update::installed();
                crate::update::look_for_dsu();
            }
            PageKind::Widgets => {
                let pid = lock(&core).sessions.active().map(|s| s.pid);
                let dir = pid.filter(|p| *p > 0).and_then(crate::state::cwd).and_then(|d| d.into_os_string().into_string().ok());
                lock(&core).pages.folder = dir.filter(|d| fs::canonicalize(d).ok() != fs::canonicalize(&paths().home).ok());
            }
            PageKind::Rakit => crate::rakit_page::watch(core.clone()),
            PageKind::Settings => {
                crate::update::installed();
                let (storage, background) = (crate::state::storage_ready(), crate::android::is_unrestricted());
                let mut c = lock(&core);
                c.pages.settings.storage = storage;
                c.pages.settings.background = background;
            }
            PageKind::Mods => {
                crate::mods::reload(&core);
                crate::mods::look(&core, false);
            }
            PageKind::Arch => {
                let rows = arch_status();
                lock(&core).pages.status = rows;
            }
            PageKind::Glibc => {
                let (rows, off) = glibc_status();
                let mut c = lock(&core);
                c.pages.status = rows;
                c.pages.shim_off = off;
            }
            PageKind::Adb => {
                let apks = apks(&[Path::new("/storage/emulated/0/Download"), &home_file("downloads")]);
                lock(&core).pages.apks = apks;
                let (rows, storage) = (adb_status(), crate::state::storage_ready());
                let mut c = lock(&core);
                c.pages.status = rows;
                c.pages.no_adb = !has_adb();
                c.pages.settings.storage = storage;
            }
        }
        lock(&core).repaint();
    });
}

pub fn has_adb() -> bool {
    termux_file("bin/adb").exists()
}

/// Свежие APK из этих папок, новые первыми.
fn apks(dirs: &[&Path]) -> Vec<(String, String)> {
    let mut all = vec![];
    for f in dirs.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten() {
        let path = f.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("apk")) {
            // `metadata` идёт по ссылке, сломанная сюда не попадёт.
            if let Some((m, name)) = fs::metadata(&path).ok().filter(|m| m.is_file()).zip(path.to_str()) {
                all.push((m.modified().ok(), m.len(), name.to_string()));
            }
        }
    }
    all.sort_by(|a, b| b.0.cmp(&a.0));
    all.truncate(6);
    all.into_iter().map(|(_, size, path)| {
        let name = path.rsplit('/').next().unwrap_or_default();
        let label = trf!("{name} · {} МБ", "{name} · {} MB", size.div_ceil(1 << 20));
        (path.clone(), label)
    }).collect()
}

/// Ждёт команду из `$PREFIX/bin`. Ошибка содержит весь её вывод.
pub fn output(argv: &[&str]) -> Result<String, String> {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let out = termux_command(&argv).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    if out.status.success() { Ok(text) } else { Err(text) }
}

fn append_output(core: &Shared, text: &str) {
    let mut c = lock(core);
    c.pages.output.push_str(text);
    c.pages.output.push('\n');
    let len = c.pages.output.len();
    if len > 65536 {
        let mut cut = len - 49152;
        while !c.pages.output.is_char_boundary(cut) {
            cut += 1;
        }
        c.pages.output.drain(..cut);
    }
    c.repaint();
}

/// Запускает команду из `$PREFIX/bin`, построчно выводя результат на страницу.
pub fn run_command(core: &Shared, title: String, argv: Vec<String>) {
    {
        let mut c = lock(core);
        if c.pages.running {
            c.pages.output = tr("Подождите: предыдущая команда ещё выполняется", "Please wait: the previous command is still running").to_string();
            c.repaint();
            return;
        }
        c.pages.running = true;
        c.pages.output = format!("$ {title}\n");
        c.repaint();
    }
    let core = core.clone();
    std::thread::spawn(move || {
        let mut cmd = termux_command(&["sh".to_string()]);
        cmd = {
            // Объединяем stderr со stdout через оболочку: `exec "$@" 2>&1`.
            let mut c = Command::new("/system/bin/sh");
            c.arg("-c").arg("exec \"$@\" 2>&1").arg("sh");
            let prog = if argv[0].starts_with('/') { argv[0].clone() } else { format!("{}/bin/{}", paths().prefix(), argv[0]) };
            c.arg(prog).args(&argv[1..]);
            for (k, v) in cmd.get_envs() {
                match v {
                    Some(v) => {
                        c.env(k, v);
                    }
                    None => {
                        c.env_remove(k);
                    }
                }
            }
            c.current_dir(paths().home.as_str());
            c
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
        let code = match cmd.spawn() {
            Ok(mut child) => {
                if let Some(out) = child.stdout.take() {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        append_output(&core, &line);
                    }
                }
                child.wait().ok().and_then(|s| s.code())
            }
            Err(e) => {
                append_output(&core, &trf!("Ошибка: {e}", "Error: {e}"));
                None
            }
        };
        append_output(&core, &trf!("— завершено, код {}", "— finished, code {}", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())));
        lock(&core).pages.running = false;
        refresh(&core);
    });
}

// These names can also be sent as a single shell argument to a new session.
fn valid_arch_package(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._+@-".contains(&c))
}

#[cfg(test)]
#[test]
fn fresh_apks_come_first() {
    let dir = std::env::temp_dir().join(format!("god-apks-{}", std::process::id()));
    fs::create_dir_all(dir.join("folder.apk")).unwrap();
    for (name, age) in [("old.apk", 50), ("новый файл.APK", 5), ("notes.txt", 1)] {
        let f = fs::File::create(dir.join(name)).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age)).unwrap();
    }
    let found = apks(&[&dir, Path::new("/no/such")]);
    let _ = fs::remove_dir_all(&dir);
    let names: Vec<_> = found.iter().map(|(p, _)| p.rsplit('/').next().unwrap()).collect();
    assert_eq!(names, ["новый файл.APK", "old.apk"]);
}

#[cfg(test)]
#[test]
fn arch_package_is_one_literal_argument() {
    for name in ["jq", "gcc-libs", "python-zope.interface", "libc++", "foo_bar"] {
        assert!(valid_arch_package(name));
    }
    for name in ["", "-Syu", "../x", "a b", "a;pwd", "a\necho", "$(id)", "x*"] {
        assert!(!valid_arch_package(name));
    }
}

/// Обрабатывает команду страницы. `Close` здесь не обрабатывается отдельно, он закрывает страницу.
pub fn handle(core: &Shared, cmd: PageCmd) -> PageEffect {
    let field = lock(core).pages.field.trim().to_string();
    match cmd {
        PageCmd::Ui(_) => {}
        PageCmd::ClearField => lock(core).pages.set_field(String::new()),
        PageCmd::Edit(command) => {
            let mut c = lock(core);
            let entered = !c.pages.field_focused && matches!(command, DraftCommand::Tap(_));
            c.pages.field_focused |= matches!(command, DraftCommand::Tap(_) | DraftCommand::Select(..));
            c.pages.edit(command);
            // Первое касание только ставит курсор, меню открывает второе.
            c.pages.field_menu &= !entered;
        }
        PageCmd::Blur => {
            let mut c = lock(core);
            (c.pages.field_focused, c.pages.field_menu) = (false, false);
            let at = c.pages.sel().1;
            c.pages.field_sel = (at, at);
        }
        PageCmd::KeysLook(look) => lock(core).ui.keys_look = look,
        PageCmd::Language(lang) => {
            crate::i18n::set(lang);
            lock(core).ui.language = lang;
        }
        PageCmd::Close => close(core),
        PageCmd::Refresh => refresh(core),
        // Прокрутку ведёт корневой вид, сюда доходит уже `FocusField`.
        PageCmd::ToSearch => {}
        PageCmd::FocusField => {
            lock(core).pages.field_focused = true;
        }
        PageCmd::Widgets(on) => match set_builtin_enabled(crate::widgets::MOD, on) {
            Ok(()) => {
                crate::widgets::set_enabled(on);
                lock(core).repaint();
            }
            Err(e) => crate::jni_bridge::toast(&trf!("Не удалось: {e}", "Failed: {e}")),
        },
        PageCmd::ModsLook => {
            crate::mods::look(core, true);
            refresh(core);
        }
        PageCmd::ModOpen(name) => {
            {
                let mut c = lock(core);
                c.mod_host.opened(&name);
                c.pages.mod_name = name;
                c.pages.mod_delete = false;
            }
            open(core, PageKind::Mod);
        }
        PageCmd::ModTurn(name, on) => crate::mods::turn(core, &name, on),
        PageCmd::ModGet { from, name } => crate::mods::install(core, &from, &name),
        PageCmd::RepoAdd => {
            let added = crate::mods::add_repo(core, &field);
            let mut c = lock(core);
            if added {
                c.pages.set_field(String::new());
                c.pages.field_focused = false;
                c.pages.output.clear();
            } else {
                c.pages.output = tr("Это не похоже на репозиторий. Пример: owner/mods", "This does not look like a repository. Example: owner/mods").into();
            }
            c.repaint();
        }
        PageCmd::RepoTurn(at, on) => crate::mods::change_repos(core, |all| all.iter_mut().filter(|r| r.at == at).for_each(|r| r.on = on)),
        PageCmd::RepoDrop(at) => crate::mods::change_repos(core, |all| all.retain(|r| r.at != at || r.at == crate::mods::OURS)),
        PageCmd::ModDrop(name) => {
            if !std::mem::replace(&mut lock(core).pages.mod_delete, true) {
                lock(core).repaint();
                return PageEffect::None;
            }
            crate::mods::delete(core, &name);
            close(core);
        }
        PageCmd::ModTell(name, event) => lock(core).mod_host.tell(&name, event),
        PageCmd::ShowWidget { name, on } => {
            if let Err(e) = crate::widgets::show(&name, on) {
                crate::jni_bridge::toast(&trf!("Не удалось: {e}", "Failed: {e}"));
            }
        }
        PageCmd::WidgetDocs(dir) => {
            let lang = if crate::i18n::english() { "en" } else { "ru" };
            run_command(core, format!("widget docs {dir}"), ["widget", "docs", &dir, "--lang", lang].map(String::from).into());
        }
        PageCmd::KeyboardGet(code) => crate::layouts::download(core, &code),
        PageCmd::KeyboardDrop(code) => crate::layouts::remove(&code),
        PageCmd::UpdateCheck => crate::update::check(core, true),
        PageCmd::UpdateLoad => crate::update::download(core, false),
        PageCmd::UpdateStop => crate::update::stop(),
        PageCmd::UpdateInstall => crate::update::install(),
        PageCmd::UpdateDsu => crate::update::download(core, true),
        PageCmd::UpdateAuto(on) => lock(core).ui.updates = on,
        PageCmd::Snow(on) => lock(core).ui.snow = on,
        PageCmd::OpenMod(kind) => open(core, kind),
        PageCmd::SavePrefix | PageCmd::ResetPrefix => {
            let files = lock(core).home.clone();
            if !paths().standalone() {
                return PageEffect::None;
            }
            let name = if matches!(cmd, PageCmd::ResetPrefix) { "usr" } else { &field };
            let result = crate::bootstrap::prefix::request(&files, name);
            let mut c = lock(core);
            c.pages.set_field(name.to_owned());
            c.pages.output = result.unwrap_or_else(|e| e.to_string());
        }
        PageCmd::AdbPair => {
            if field.len() != 6 || !field.chars().all(|c| c.is_ascii_digit()) {
                lock(core).pages.output = tr("Введите 6-значный код", "Enter the 6-digit code").to_string();
            } else {
                run_command(core, "dsu pair ******".to_string(), vec!["dsu".into(), "pair".into(), field]);
            }
        }
        PageCmd::AdbConnect => {
            let ep = fs::read_to_string(termux_file("tmp/adb-connect-port")).unwrap_or_default().trim().to_string();
            if ep.is_empty() {
                lock(core).pages.output = tr("Точка подключения не найдена: включите «Беспроводная отладка»", "Connection address not found: turn on “Wireless debugging”").to_string();
            } else {
                run_command(core, format!("adb connect {ep}"), vec!["adb".into(), "connect".into(), ep]);
            }
        }
        PageCmd::ApkInstall(path) => {
            let name = path.rsplit('/').next().unwrap_or_default().to_string();
            run_command(core, format!("dsu install {name}"), vec!["dsu".into(), "install".into(), path]);
        }
        PageCmd::AdbTest => run_command(core, "dsu -c id".to_string(), vec!["dsu".into(), "-c".into(), "id".into()]),
        PageCmd::AdbOpenTerminal => {
            if !termux_file("bin/dsu").exists() {
                lock(core).pages.output = tr("Команда dsu не найдена в $PREFIX/bin", "The dsu command was not found in $PREFIX/bin").to_string();
            } else {
                return PageEffect::NewSession(crate::pty::SessionKind::Termux, Some("dsu".into()));
            }
        }
        // Новому adb нужна libc++ свежее той, что в комплекте.
        PageCmd::AdbInstall => return PageEffect::NewSession(crate::pty::SessionKind::Termux, Some("pkg install libc++ android-tools".into())),
        PageCmd::AdbDevSettings => return PageEffect::OpenDevSettings,
        PageCmd::RequestStorage => return PageEffect::RequestStorage,
        PageCmd::RequestBackground => return PageEffect::RequestBackground,
        PageCmd::GlibcToggleShim => {
            let f = home_file(".termux/fhs.off");
            let msg = if f.exists() {
                let _ = fs::remove_file(&f);
                tr("Шим включён: действует в новых сессиях", "Shim is on: applies to new sessions")
            } else {
                let _ = fs::create_dir_all(f.parent().unwrap());
                let _ = fs::write(&f, b"");
                tr("Шим выключен: действует в новых сессиях", "Shim is off: applies to new sessions")
            };
            lock(core).pages.output = msg.to_string();
            refresh(core);
        }
        PageCmd::TermuxShell => return PageEffect::NewSession(crate::pty::SessionKind::Termux, None),
        PageCmd::RunCommand(c) => return PageEffect::NewSession(crate::pty::SessionKind::Default, Some(c)),
        PageCmd::ArchShell => return PageEffect::NewSession(crate::pty::SessionKind::Arch, None),
        PageCmd::ArchUpdate => return PageEffect::NewSession(crate::pty::SessionKind::Termux, Some("garch update".into())),
        PageCmd::ArchGpu(on) => {
            let command = format!("garch gpu {}", if on { "on" } else { "off" });
            return PageEffect::NewSession(crate::pty::SessionKind::Termux, Some(command));
        }
        PageCmd::ArchList => run_command(core, "garch list".into(), vec!["garch".into(), "list".into()]),
        PageCmd::ArchSearch | PageCmd::ArchInstall | PageCmd::ArchRemove => {
            if !valid_arch_package(&field) {
                lock(core).pages.output = tr("Введите корректное имя пакета Arch", "Enter a valid Arch package name").into();
            } else if matches!(cmd, PageCmd::ArchSearch) {
                run_command(core, format!("garch search {field}"), vec!["garch".into(), "search".into(), field]);
            } else {
                let action = if matches!(cmd, PageCmd::ArchInstall) { "install" } else { "remove" };
                return PageEffect::NewSession(crate::pty::SessionKind::Termux, Some(format!("garch {action} {field}")));
            }
        }
    }
    lock(core).repaint();
    PageEffect::None
}

// ---- отрисовка ----------------------------------------------------------------------------------

struct Pal {
    bg: Hsla,
    card: Hsla,
    text: Hsla,
    sub: Hsla,
    line: Hsla,
    accent: Hsla,
    on_accent: Hsla,
    ok: Hsla,
    warn: Hsla,
    err: Hsla,
    mono_bg: Hsla,
}

fn pal(dark: bool) -> Pal {
    if dark {
        Pal {
            bg: argb(0xFF121316),
            card: argb(0xFF1E2025),
            text: argb(0xFFEDEEF0),
            sub: argb(0xFF9AA0AA),
            line: argb(0xFF2C2F36),
            accent: argb(0xFF7AA7FF),
            on_accent: argb(0xFF0B1220),
            ok: argb(0xFF5BD68B),
            warn: argb(0xFFFFC266),
            err: argb(0xFFFF7A7A),
            mono_bg: argb(0xFF14161A),
        }
    } else {
        Pal {
            bg: argb(0xFFF3F4F7),
            card: argb(0xFFFFFFFF),
            text: argb(0xFF16181D),
            sub: argb(0xFF646B76),
            line: argb(0xFFE3E5EA),
            accent: argb(0xFF2F6BFF),
            on_accent: argb(0xFFFFFFFF),
            ok: argb(0xFF1E9E5A),
            warn: argb(0xFFD98200),
            err: argb(0xFFD93636),
            mono_bg: argb(0xFFF0F2F5),
        }
    }
}

impl Pal {
    fn tone(&self, t: Tone) -> Hsla {
        match t {
            Tone::Ok => self.ok,
            Tone::Warn => self.warn,
            Tone::Err => self.err,
            Tone::Sub => self.sub,
        }
    }
}

fn card(p: &Pal) -> gpui::Div {
    card_toned(p.card, p.line)
}

fn card_toned(bg: Hsla, line: Hsla) -> gpui::Div {
    // Оформление рисуется плоскими кусками (см. fastcard): так дешевле для GPU, чем один большой скруглённый квад.
    div()
        .relative()
        .w_full()
        .mt(px(10.0))
        .px(px(16.0))
        .py(px(14.0))
        .flex()
        .flex_col()
        .child(crate::fastcard::decor(bg, line, 16.0, 1.0))
}

fn label(text: impl Into<SharedString>, size: f32, color: Hsla, bold: bool) -> gpui::Div {
    let d = div().text_size(px(size)).text_color(color).child(text.into());
    if bold {
        d.font_weight(FontWeight::BOLD)
    } else {
        d
    }
}

fn button(
    id: impl Into<SharedString>,
    text: &str,
    primary: bool,
    p: &Pal,
    cmd: PageCmd,
    on: PageSink,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let b = div()
        .id(id)
        .w_full()
        .mt(px(8.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.0))
        .font_weight(FontWeight::BOLD)
        .active(|s| s.opacity(0.7))
        .on_click(move |_: &ClickEvent, w, cx| on(cmd.clone(), w, cx))
        .child(text.to_string());
    if primary {
        b.bg(p.accent).text_color(p.on_accent)
    } else {
        b.border_1().border_color(p.accent.opacity(0.4)).text_color(p.accent)
    }
}

fn status_row(p: &Pal, r: &StatusRow) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .py(px(5.0))
        .child(label("●", 12.0, p.tone(r.tone), false).mr(px(10.0)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(label(r.key.clone(), 12.0, p.sub, false))
                .child(label(r.value.clone(), 14.0, p.text, false)),
        )
}

fn mono(p: &Pal, text: &str) -> gpui::Div {
    div()
        .w_full()
        .mt(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(p.mono_bg)
        .font_family("Droid Sans Mono")
        .text_size(px(12.0))
        .text_color(p.text)
        .child(text.to_string())
}

/// Круглая кнопка над списком настроек, когда поиск уехал вверх.
fn to_search(p: &Pal, safe_bottom: Pixels, on: PageSink) -> impl IntoElement {
    let button = div()
        .id("page-find")
        .absolute()
        .right(px(18.0))
        .bottom(safe_bottom + px(18.0))
        .size(px(54.0))
        .rounded_full()
        .bg(p.accent)
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .active(|s| s.opacity(0.75))
        .on_click(move |_: &ClickEvent, w, cx| {
            cx.stop_propagation();
            on(PageCmd::ToSearch, w, cx);
        })
        .child(crate::icons::icon_control(crate::icons::Control::Lens, 26.0, p.bg));
    #[cfg(test)]
    let button = button.child(crate::macro_ui::spot("page-find".into()));
    button
}

const FIELD: f32 = 50.0;

/// Поле страницы. Курсор ставят и тянут пальцем, долгое нажатие выделяет и открывает меню под полем.
fn field(p: &Pal, d: &PageData, hint: &'static str, on: PageSink) -> gpui::Div {
    let look = draft_field::Look { id: "page-line", ink: p.text, accent: p.accent, font: px(16.0), line: px(24.0), hint: Some((hint, p.sub, px(16.0))) };
    let send = on.clone();
    let line = draft_field::line(&d.field, d.sel(), d.field_focused, look, move |command, w, cx| send(PageCmd::Edit(command), w, cx));
    let inside = div().size_full().overflow_hidden().child(line);
    #[cfg(test)]
    let inside = inside.relative().child(crate::macro_ui::spot("page-field".into()));
    // В настройках справа крестик, под него текст не заходит.
    let end = if d.kind == Some(PageKind::Settings) && !d.field.is_empty() { 46.0 } else { 6.0 };
    let frame = div().w_full().h(px(FIELD)).pl(px(6.0)).pr(px(end)).rounded(px(12.0)).bg(p.mono_bg).child(inside);
    let sel = d.sel();
    let menu = (d.field_menu && d.field_focused).then(|| {
        let state = (sel.0 != sel.1, !d.field.is_empty());
        draft_field::menu("page", state, p.accent, move |command, w, cx| on(PageCmd::Edit(command), w, cx)).pt(px(8.0))
    });
    div().w_full().mt(px(10.0)).child(frame).children(menu)
}

fn section(p: &Pal, text: &str) -> gpui::Div {
    label(text.to_string(), 12.0, p.sub, true).pt(px(22.0)).pl(px(4.0))
}

fn toggle_row(p: &Pal, id: impl Into<SharedString>, title: &str, sub: &str, on_state: bool, cmd: PageCmd, on: PageSink) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .py(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(label(title.to_string(), 15.0, p.text, true))
                .child(label(sub.to_string(), 12.0, p.sub, false)),
        )
        .child(switch(id.into(), on_state, p, cmd, on))
}

fn nav_row(p: &Pal, id: &'static str, title: &str, sub: &str, cmd: PageCmd, on: PageSink) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .py(px(10.0))
        .active(|s| s.opacity(0.65))
        .on_click(move |_: &ClickEvent, w, cx| on(cmd.clone(), w, cx))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(label(title.to_string(), 15.0, p.text, true))
                .child(label(sub.to_string(), 12.0, p.sub, false)),
        )
        .child(label("›", 20.0, p.sub, false))
}

fn chip(text: &str, color: Hsla) -> gpui::Div {
    div()
        .mt(px(6.0))
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .bg(color.opacity(0.15))
        .text_size(px(12.0))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .child(text.to_string())
}

fn switch(id: SharedString, on_state: bool, p: &Pal, cmd: PageCmd, on: PageSink) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .w(px(46.0))
        .h(px(26.0))
        .rounded_full()
        .flex()
        .items_center()
        .px(px(3.0))
        .bg(if on_state { p.accent } else { p.line })
        .when(on_state, |d| d.justify_end())
        .on_click(move |_: &ClickEvent, w, cx| on(cmd.clone(), w, cx))
        .child(div().w(px(20.0)).h(px(20.0)).rounded_full().bg(if on_state { p.on_accent } else { p.sub }))
}

/// Значок, название, описание и состояние мода.
fn mod_head(p: &Pal, icon: &str, title: &str, about: &str, status: Option<(&str, Hsla)>) -> gpui::Div {
    let icon = if icon.is_empty() { title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default() } else { icon.to_string() };
    div()
        .flex()
        .items_center()
        .child(
            div()
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(14.0))
                .bg(p.accent.opacity(0.13))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(20.0))
                .font_weight(FontWeight::BOLD)
                .text_color(p.accent)
                .child(icon),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .px(px(12.0))
                .child(label(title.to_string(), 16.0, p.text, true))
                .when(!about.is_empty(), |d| d.child(label(about.to_string(), 13.0, p.sub, false)))
                .when_some(status, |d, (text, color)| d.child(div().flex().child(chip(text, color)))),
        )
}

fn mod_status(p: &Pal, m: &crate::mods::Row) -> (&'static str, Hsla) {
    use crate::mods::State;
    match &m.state {
        _ if !m.it.broken.is_empty() => (tr("Не подходит", "Not supported"), p.err),
        _ if !m.on => (tr("Выключен", "Off"), p.sub),
        State::Running => (tr("Работает", "Running"), p.ok),
        State::Done => (tr("Закончил работу", "Finished"), p.sub),
        State::Failed(_) => (tr("Остановился с ошибкой", "Stopped with an error"), p.err),
        State::Off => (tr("Не запустился", "Did not start"), p.err),
    }
}

/// «Установить · 300 КБ» или то, что с загрузкой сейчас. `None`, если предложить нечего.
fn mod_get(p: &Pal, d: &PageData, from: &str, name: &str, title: &str, size: u64, on: &PageSink) -> gpui::AnyElement {
    if d.mods.busy.contains(name) {
        return label(tr("Скачивается…", "Downloading…"), 14.0, p.sub, true).pt(px(12.0)).into_any_element();
    }
    let size = size.div_ceil(1024);
    button(format!("mod-get-{from}{name}"), &trf!("{title} · {size} КБ", "{title} · {size} KB"), true, p, PageCmd::ModGet { from: from.into(), name: name.into() }, on.clone()).into_any_element()
}

fn mods_page(p: &Pal, d: &PageData, mut col: gpui::Div, on: PageSink) -> gpui::Div {
    use crate::mods::{title, List, OURS};
    let m = &d.mods;
    let error = |name: &str| m.errors.get(name).map(|e| label(e.clone(), 13.0, p.err, false).pt(px(8.0)));
    col = col.child(section(p, tr("УСТАНОВЛЕННЫЕ", "INSTALLED")));
    let widgets = crate::widgets::enabled();
    let status = if widgets { (tr("Работает", "Running"), p.ok) } else { (tr("Выключен", "Off"), p.sub) };
    col = col.child(
        card(p)
            .child(
                mod_head(p, "▤", tr("Виджеты", "Widgets"), tr("Полоска сверху: память, процессор, сеть, часы и свои виджеты из Linux", "A strip at the top: memory, processor, network, clock and your own widgets from Linux"), Some(status))
                    .child(switch("mod-sw-widgets".into(), widgets, p, PageCmd::Widgets(!widgets), on.clone())),
            )
            .child(button("mod-open-widgets", tr("Открыть", "Open"), false, p, PageCmd::OpenMod(PageKind::Widgets), on.clone())),
    );
    for row in &m.installed {
        let about = &row.it.about;
        let name = &about.name;
        let good = row.it.broken.is_empty();
        col = col.child(
            card(p)
                .child(
                    mod_head(p, &about.icon, about.title.text(), about.about.text(), Some(mod_status(p, row)))
                        .when(good, |h| h.child(switch(format!("mod-sw-{name}").into(), row.on, p, PageCmd::ModTurn(name.clone(), !row.on), on.clone()))),
                )
                .children(error(name))
                .child(button(format!("mod-open-{name}"), tr("Открыть", "Open"), false, p, PageCmd::ModOpen(name.clone()), on.clone()))
                .children(row.update.map(|size| mod_get(p, d, &row.it.from, name, tr("Обновить", "Update"), size, &on))),
        );
    }
    col = col.child(section(p, tr("КАТАЛОГ", "CATALOGUE")));
    for offer in &m.offers {
        let about = &offer.about;
        col = col.child(
            card(p)
                .child(mod_head(p, &about.icon, about.title.text(), about.about.text(), None))
                .when(offer.from != OURS, |c| c.child(div().flex().child(chip(&title(&offer.from), p.warn))))
                .children(error(&about.name))
                .child(mod_get(p, d, &offer.from, &about.name, tr("Установить", "Install"), offer.size(), &on)),
        );
    }
    let note = match &m.list {
        List::Unknown | List::Loading => Some(tr("Загружается…", "Loading…")),
        List::Ready if !m.repos.iter().any(|r| r.on) => Some(tr("Все репозитории выключены", "All repositories are off")),
        List::Ready if m.offers.is_empty() && m.silent.is_empty() => Some(tr("Все моды из каталога уже стоят", "All mods from the catalogue are installed")),
        List::Ready => None,
    };
    let silent = m.silent.iter().map(|(at, why)| label(format!("{}: {why}", title(at)), 13.0, p.err, false).pt(px(10.0)).pl(px(4.0)));
    col.children(note.map(|text| label(text, 14.0, p.sub, false).pt(px(10.0)).pl(px(4.0))))
        .children(silent)
        .child(button("mods-look", tr("Проверить каталог", "Check the catalogue"), false, p, PageCmd::ModsLook, on.clone()))
        .child(button("mods-repos", &trf!("Репозитории: {}", "Repositories: {}", m.repos.iter().filter(|r| r.on).count()), false, p, PageCmd::OpenMod(PageKind::Repos), on))
        .child(label(tr("Мод — обычная программа и работает с правами терминала: читает ваши файлы и может выполнять команды. Свой мод кладите папкой в ~/.termux/mods.", "A mod is an ordinary program with the rights of the terminal: it reads your files and can run commands. Put your own mod as a folder in ~/.termux/mods."), 12.0, p.sub, false).pt(px(12.0)).pl(px(4.0)))
}

fn repos_page(p: &Pal, d: &PageData, mut col: gpui::Div, on: PageSink) -> gpui::Div {
    use crate::mods::{title, OURS};
    for repo in &d.mods.repos {
        let at = &repo.at;
        let about = match d.mods.silent.get(at) {
            Some(why) if repo.on => trf!("Не отвечает. {why}", "No answer. {why}"),
            _ => at.clone(),
        };
        let mut one = card(p).child(toggle_row(p, format!("repo-{at}"), &title(at), &about, repo.on, PageCmd::RepoTurn(at.clone(), !repo.on), on.clone()));
        // Наш можно только выключить: адрес пришлось бы вспоминать.
        if at != OURS {
            one = one.child(button(format!("repo-drop-{at}"), tr("Убрать", "Remove"), false, p, PageCmd::RepoDrop(at.clone()), on.clone()));
        }
        col = col.child(one);
    }
    col.child(
        card(p)
            .child(label(tr("Добавить репозиторий", "Add a repository"), 15.0, p.text, true))
            .child(field(p, d, tr("owner/mods или https://…", "owner/mods or https://…"), on.clone()))
            .when(!d.output.is_empty(), |c| c.child(label(d.output.clone(), 13.0, p.err, false).pt(px(8.0))))
            .child(button("repo-add", tr("Добавить", "Add"), true, p, PageCmd::RepoAdd, on))
            .child(label(tr("Добавляйте только тех, кому доверяете: мод из репозитория получает доступ ко всем файлам терминала.", "Add only people you trust: a mod from a repository can reach all files of the terminal."), 13.0, p.warn, false).pt(px(10.0))),
    )
    .child(label(tr("Мод обновляется только из того репозитория, откуда поставлен. Если репозиторий убрать, его моды останутся. Как сделать свой: github.com/god-termux/mods.", "A mod is updated only from the repository it came from. Mods stay when their repository is removed. How to make your own: github.com/god-termux/mods."), 12.0, p.sub, false).pt(px(12.0)).pl(px(4.0)))
}

fn mod_page(p: &Pal, d: &PageData, row: &crate::mods::Row, mut col: gpui::Div, on: PageSink) -> gpui::Div {
    use crate::mods::{Item, State, Tone as Mood};
    let name = &row.it.about.name;
    let status = mod_status(p, row);
    let mut top = card(p);
    if row.it.broken.is_empty() {
        top = top.child(toggle_row(p, "mod-on", tr("Включить", "Turn on"), status.0, row.on, PageCmd::ModTurn(name.clone(), !row.on), on.clone()));
    } else {
        top = top.child(label(row.it.broken.clone(), 14.0, p.err, false));
    }
    if let State::Failed(log) = &row.state {
        top = top.child(mono(p, log));
    }
    top = top.children(d.mods.errors.get(name).map(|e| label(e.clone(), 13.0, p.err, false).pt(px(8.0))));
    col = col.child(top.children(row.update.map(|size| mod_get(p, d, &row.it.from, name, tr("Обновить", "Update"), size, &on))));
    for (i, items) in row.cards.iter().enumerate() {
        let mut body = card(p);
        for (j, item) in items.iter().enumerate() {
            let gap = px(if j == 0 { 0.0 } else { 8.0 });
            let tell = |event| PageCmd::ModTell(name.clone(), event);
            body = match item {
                Item::Title { text } => body.child(label(text.text().to_string(), 16.0, p.text, true).pt(if j == 0 { gap } else { px(14.0) })),
                Item::Text { text, tone } => {
                    let color = match tone {
                        Mood::Plain => p.sub,
                        Mood::Ok => p.ok,
                        Mood::Warn => p.warn,
                        Mood::Error => p.err,
                    };
                    body.child(label(text.text().to_string(), 13.0, color, false).pt(gap))
                }
                Item::Code { text } => body.child(mono(p, text)),
                Item::Button { id, text, main } => {
                    body.child(button(format!("mod-item-{i}-{j}"), text.text(), *main, p, tell(serde_json::json!({"button": id})), on.clone()))
                }
                Item::Switch { id, text, about, on: now } => {
                    body.child(toggle_row(p, format!("mod-item-{i}-{j}"), text.text(), about.text(), *now, tell(serde_json::json!({"switch": id, "on": !now})), on.clone()))
                }
            };
        }
        col = col.child(body);
    }
    let (ask, sure) = (tr("Удалить мод", "Delete the mod"), tr("Удалить вместе с настройками?", "Delete it with its settings?"));
    col.child(button("mod-drop", if d.mod_delete { sure } else { ask }, d.mod_delete, p, PageCmd::ModDrop(name.clone()), on).mt(px(20.0)))
        .child(label(trf!("Версия {} · {}", "Version {} · {}", row.it.about.version, if row.it.from.is_empty() { format!("~/.termux/mods/{name}") } else { crate::mods::title(&row.it.from) }), 12.0, p.sub, false).pt(px(12.0)).pl(px(4.0)))
}

/// Русский и английский текст. Поиск смотрит оба, какой бы язык ни был выбран.
type Both = (&'static str, &'static str);

struct Entry {
    id: &'static str,
    section: Both,
    title: Both,
    sub: Both,
    /// Чего нет в подписи, но по чему строку будут искать.
    words: &'static str,
}

const fn entry(id: &'static str, section: Both, title: Both, sub: Both, words: &'static str) -> Entry {
    Entry { id, section, title, sub, words }
}

const POWER: Both = ("ЭКРАН И ПИТАНИЕ", "SCREEN AND POWER");
const ACCESS: Both = ("ДОСТУП", "ACCESS");
const LOOK: Both = ("ВНЕШНИЙ ВИД", "APPEARANCE");
const TOOLS: Both = ("МОДЫ И ИНСТРУМЕНТЫ", "MODS AND TOOLS");
const GPU: Both = ("ВИДЕОКАРТА", "GPU");
const UPDATES: Both = ("ОБНОВЛЕНИЯ", "UPDATES");
const DIAGNOSTICS: Both = ("ДИАГНОСТИКА", "DIAGNOSTICS");
const OTHER: Both = ("ПРОЧЕЕ", "OTHER");

const ENTRIES: &[Entry] = &[
    entry("st-wake", POWER, ("Не усыплять процессор", "Keep the processor awake"),
        ("Wake lock: программы работают и при погашенном экране", "Wake lock: programs keep running while the screen is off"), "батарея сон battery sleep"),
    entry("st-keep", POWER, ("Не гасить экран", "Keep the screen on"), ("Пока приложение открыто", "While the app is open"), "подсветка сон display sleep"),
    entry("st-storage", ACCESS, ("Память телефона", "Phone storage"),
        ("Нет доступа. Нажмите, чтобы разрешить", "No access. Tap to allow"), "файлы папки разрешение хранилище files folders permission sdcard"),
    entry("st-background", ACCESS, ("Работа в фоне", "Background work"),
        ("Android может закрывать сеансы. Нажмите, чтобы разрешить", "Android may close sessions. Tap to allow"), "батарея разрешение battery permission"),
    entry("st-lang", LOOK, ("Язык", "Language"), ("Язык интерфейса", "Interface language"), "русский английский локализация перевод russian english locale translation"),
    entry("st-dark", LOOK, ("Тёмная тема", "Dark theme"), ("Оформление шторки, меню и страниц", "Style of the drawer, menus and pages"), "светлая ночная цвет light night color colour"),
    entry("st-status-bar", LOOK, ("Строка состояния Android", "Android status bar"),
        ("Время, связь и заряд сверху. Без неё виджеты встают на её место, свайп от края показывает её ненадолго", "Time, signal and battery at the top. Without it the widgets take its place, swipe from the edge to see it for a moment"),
        "панель верхняя полный экран спрятать скрыть часы батарея hide top panel full screen clock battery"),
    entry("st-glass", LOOK, ("Прозрачные клавиши", "See-through keys"),
        ("Терминал виден сквозь панель внизу. Если строка с курсором под клавишами, она повторяется наверху экрана", "The terminal shows through the bottom panel. When the cursor line is under the keys, it is repeated at the top of the screen"),
        "панель меню снизу прозрачность стекло transparent glass panel toolbar"),
    entry("st-own-keys", LOOK, ("Своя клавиатура", "Own keyboard"),
        ("Терминал под ней не сжимается. В окнах программ, настройках и макросах открывается тоже она. Долгое нажатие открывает варианты, палец по пробелу двигает курсор. Без неё откроется клавиатура Android", "The terminal does not shrink under it. It also opens in program windows, settings and macros. A long press opens variants, sliding on the space bar moves the cursor. Without it the Android keyboard opens"),
        "клавиатура экранная прозрачная ввод раскладка keyboard on-screen layout heliboard"),
    entry("st-keys-look", LOOK, ("Вид прозрачной клавиатуры", "Look of the see-through keyboard"), ("", ""),
        "неон контуры стекло свечение цвет neon outline glow glass colour color"),
    entry("st-langs", LOOK, ("Языки клавиатуры", "Keyboard languages"),
        ("Для своей клавиатуры: скачать украинский, немецкий, казахский и другие", "For the own keyboard: download Ukrainian, German, Kazakh and others"),
        "раскладка язык ввод скачать layout input language download heliboard"),
    entry("st-nav-bar", LOOK, ("Кнопки навигации Android", "Android navigation bar"),
        ("«Назад», «Домой» и «Недавние» снизу. Без них есть свайп от нижнего края", "Back, Home and Recents at the bottom. Without them swipe up from the bottom edge"),
        "панель нижняя полный экран спрятать скрыть hide bottom panel full screen gestures"),
    entry("st-nav", LOOK, ("Панель навигации тулбара", "Toolbar navigation"), ("Стрелки переключения страниц тулбара", "Arrows that switch toolbar pages"), "кнопки клавиши buttons keys"),
    entry("st-pane-titles", LOOK, ("Заголовки сплит-панелей", "Split pane titles"),
        ("Названия сеансов в мини-шапке панелей", "Session names in the small pane headers"), "разделение экрана окна window"),
    entry("st-font", LOOK, ("Размер шрифта", "Font size"), ("", ""), "текст буквы крупнее мельче text zoom"),
    entry("st-style", LOOK, ("Шрифт и тема (Style)", "Font and theme (Style)"), ("Размер шрифта и цветовая схема", "Font size and colour scheme"), "цвета оформление color"),
    entry("st-snow", LOOK, ("Снежинки на праздники", "Holiday snowflakes"),
        ("С 20 декабря по 14 января: при запуске терминала и на этой странице", "From 20 December to 14 January: when the terminal starts and on this page"), "снег новый год рождество анимация snow new year christmas animation"),
    entry("st-prefix", TOOLS, ("Путь окружения", "Environment path"), ("", ""), "prefix папка usr folder"),
    entry("st-rakit", TOOLS, ("Своя страница", "Custom page"),
        ("Экран на HTML и CSS из ~/.config/god-termux/rakit", "An HTML and CSS screen from ~/.config/god-termux/rakit"), "свой экран виджет widget"),
    entry("st-mods", TOOLS, ("Моды", "Mods"), ("Каталог дополнений: терминал в браузере и другие", "A catalogue of add-ons: a terminal in a browser and more"), "дополнения расширения плагины веб сервер компьютер пк удалённый доступ addons extensions plugins web server computer pc remote access"),
    entry("st-widgets", TOOLS, ("Виджеты", "Widgets"), ("Полоска сверху: память, процессор, сеть, часы", "A strip at the top: memory, processor, network, clock"),
        "панель статус мониторинг загрузка время ram cpu panel status bar monitor load time"),
    entry("st-adb", TOOLS, ("Привилегированный шелл", "Privileged shell"),
        ("Встроенный ADB вместо Shizuku (dsu)", "Built-in ADB instead of Shizuku (dsu)"), "беспроводная отладка сопряжение код gsh wireless debugging pairing code"),
    entry("st-arch", TOOLS, ("Arch Linux ARM", "Arch Linux ARM"), ("Оболочка и пакеты pacman", "Shell and pacman packages"),
        "арч линукс yay установить обновить видеокарта программы install update gpu programs"),
    entry("st-glibc", TOOLS, ("Совместимость Linux", "Linux compatibility"), ("glibc Arch и пути FHS", "Arch glibc and FHS paths"), "шим линукс shim"),
    entry("st-gpu", GPU, ("Драйвер PanVK", "PanVK driver"), ("", ""), "графика ускорение vulkan mali graphics acceleration"),
    entry("st-update", UPDATES, ("Обновление приложения", "App update"), ("Проверить на GitHub", "Check on GitHub"),
        "версия сборка номер скачать установить новая github version build download install new"),
    entry("st-update-auto", UPDATES, ("Проверять при запуске", "Check at launch"),
        ("Меньше 1 КБ. Сама сборка скачивается только по кнопке", "Under 1 KB. The build itself is downloaded only when you tap"), "автоматически самому обновления автообновление automatically auto update start"),
    entry("st-prof", DIAGNOSTICS, ("Профайлер", "Profiler"),
        ("Плавающее окошко: кадры, RAM и VRAM", "Floating window: frames, RAM and VRAM"), "память скорость fps memory performance"),
    entry("st-reload", OTHER, ("Перечитать ~/.termux конфиги", "Reload ~/.termux configs"),
        ("termux.properties, colors.properties, макросы, шрифт", "termux.properties, colors.properties, macros, font"), "настройки файлы config settings"),
    entry("st-help", OTHER, ("Справка", "Help"), ("Жесты и клавиши", "Gestures and keys"), "помощь управление controls"),
    entry("st-quit", OTHER, ("Выйти из приложения", "Quit the app"), ("", ""), "закрыть выход close exit"),
];

/// Буквы без регистра и без разницы между «е» и «ё».
fn letters(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase).map(|c| if c == 'ё' { 'е' } else { c })
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

impl Entry {
    /// Каждое слово запроса должно начинать какое-нибудь слово строки.
    /// Вызывается в каждом кадре, поэтому ничего не копирует.
    fn matches(&self, query: &str) -> bool {
        let all = [self.title.0, self.title.1, self.sub.0, self.sub.1, self.section.0, self.section.1, self.words];
        let starts = |text: &str, word: &str| {
            let mut text = letters(text);
            letters(word).all(|c| text.next() == Some(c))
        };
        words(query).all(|w| all.iter().any(|text| words(text).any(|t| starts(t, w))))
    }
}

/// Поле поиска над настройками.
fn search(p: &Pal, d: &PageData, on: PageSink) -> gpui::Div {
    let clear = on.clone();
    let row = div().relative().px(px(16.0)).pb(px(4.0));
    #[cfg(test)]
    let row = row.child(crate::macro_ui::spot("page-search".into()));
    row.child(field(p, d, tr("Поиск: шрифт, theme, adb…", "Search: font, тема, adb…"), on)).when(!d.field.is_empty(), |el| {
        el.child(
            div()
                .id("page-field-clear")
                .absolute()
                .right(px(20.0))
                .top_0()
                .h(px(FIELD))
                .w(px(44.0))
                .flex()
                .items_center()
                .justify_center()
                .active(|s| s.opacity(0.6))
                .on_click(move |_: &ClickEvent, w, cx| {
                    cx.stop_propagation();
                    clear(PageCmd::ClearField, w, cx)
                })
                .child(crate::icons::icon_control(crate::icons::Control::Close, 18.0, p.sub))
                .map(|el| {
                    #[cfg(test)]
                    let el = el.child(crate::macro_ui::spot("page-field-clear".into()));
                    el
                }),
        )
    })
}

fn settings(p: &Pal, d: &PageData, mut col: gpui::Div, on: PageSink) -> gpui::Div {
    let st = &d.settings;
    let say = |b: Both| tr(b.0, b.1);
    let update = crate::update::state();
    let mut group: Option<(Both, gpui::Div)> = None;
    let mut found = false;
    if d.field.trim().is_empty() {
        let theme = if st.dark { tr("тёмная", "dark") } else { tr("светлая", "light") };
        let line = trf!("Сеансов: {} • Шрифт: {:.0} pt • Тема: {}", "Sessions: {} • Font: {:.0} pt • Theme: {}", st.sessions, st.font_size, theme);
        col = col.child(card(p).child(label(line, 13.0, p.sub, false)));
        if let Some(news) = &update.news {
            let title = trf!("Вышла сборка {}", "Build {} is out", news.build);
            col = col.child(
                card_toned(p.accent.opacity(0.12), p.accent.opacity(0.4))
                    .child(label(title, 16.0, p.text, true))
                    .child(button("st-update-now", tr("Посмотреть и обновить", "See and update"), true, p, PageCmd::OpenMod(PageKind::Update), on.clone())),
            );
        }
    }
    for e in ENTRIES {
        let shown = match e.id {
            "st-storage" | "st-background" | "st-prefix" | "st-arch" => paths().standalone(),
            "st-gpu" => st.gpu_driver.is_some(),
            "st-snow" => crate::snow::holiday(),
            "st-update" | "st-update-auto" => crate::update::available(),
            _ => true,
        };
        if !shown || !e.matches(&d.field) {
            continue;
        }
        found = true;
        let (title, sub) = (say(e.title), say(e.sub));
        let toggle = |on_state: bool, cmd: UiCommand| toggle_row(p, e.id, title, sub, on_state, PageCmd::Ui(cmd), on.clone()).into_any_element();
        let nav = |sub: &str, cmd: PageCmd| nav_row(p, e.id, title, sub, cmd, on.clone()).into_any_element();
        let page = |kind: PageKind| nav(sub, PageCmd::OpenMod(kind));
        let choice = |all: &[(&'static str, &'static str, bool, PageCmd)]| {
            let all = all.iter().map(|(id, name, chosen, cmd)| {
                let button = button(*id, *name, *chosen, p, cmd.clone(), on.clone());
                div().flex_auto().child(button.px(px(8.0)).text_size(px(13.0)))
            });
            div().py(px(8.0)).child(label(title, 15.0, p.text, true)).child(div().flex().gap(px(8.0)).children(all)).into_any_element()
        };
        let row = match e.id {
            "st-wake" => toggle(st.wake_lock, UiCommand::ToggleWakeLock),
            "st-keep" => toggle(st.keep_screen, UiCommand::ToggleKeepScreenOn),
            "st-storage" => nav(if st.storage { tr("Доступ есть, папки в ~/storage", "Allowed, folders are in ~/storage") } else { sub }, PageCmd::RequestStorage),
            "st-background" => nav(if st.background { tr("Без ограничений", "No restrictions") } else { sub }, PageCmd::RequestBackground),
            // Названия языков пишутся на них самих, чтобы свой можно было найти.
            "st-lang" => choice(&[("lang-auto", tr("Как в телефоне", "As on the phone"), Lang::Auto), ("lang-ru", "Русский", Lang::Ru), ("lang-en", "English", Lang::En)]
                .map(|(id, name, lang)| (id, name, st.language == lang, PageCmd::Language(lang)))),
            "st-keys-look" => choice(&[("look-neon", tr("Неон", "Neon"), Look::Neon), ("look-outline", tr("Контуры", "Outline"), Look::Outline)]
                .map(|(id, name, look)| (id, name, st.keys_look == look, PageCmd::KeysLook(look)))),
            "st-dark" => toggle(st.dark, UiCommand::ToggleDarkTheme),
            "st-status-bar" => toggle(st.status_bar, UiCommand::ToggleStatusBar),
            "st-nav-bar" => toggle(st.nav_bar, UiCommand::ToggleNavBar),
            "st-glass" => toggle(st.glass_keys, UiCommand::ToggleGlassKeys),
            "st-own-keys" => toggle(st.own_keyboard, UiCommand::ToggleOwnKeyboard),
            "st-langs" => page(PageKind::Keyboard),
            "st-nav" => toggle(st.toolbar_nav, UiCommand::ToggleToolbarNav),
            "st-pane-titles" => toggle(st.show_pane_titles, UiCommand::TogglePaneTitles),
            "st-snow" => toggle_row(p, e.id, title, sub, st.snow, PageCmd::Snow(!st.snow), on.clone()).into_any_element(),
            "st-font" => {
                let step = |id: &'static str, text: &str, by: f32| {
                    div().w(px(56.0)).child(button(id, text, false, p, PageCmd::Ui(UiCommand::ChangeFontSize(by)), on.clone()))
                };
                div()
                    .flex()
                    .items_center()
                    .py(px(8.0))
                    .child(div().flex_1().child(label(title, 15.0, p.text, true)).child(label(format!("{:.0} pt", st.font_size), 13.0, p.sub, false)))
                    .child(step("st-font-minus", "−", -1.0))
                    .child(div().w(px(8.0)))
                    .child(step("st-font-plus", "+", 1.0))
                    .into_any_element()
            }
            "st-style" => nav(sub, PageCmd::Ui(UiCommand::OpenStyle)),
            "st-prefix" => nav(paths().prefix(), PageCmd::OpenMod(PageKind::Prefix)),
            "st-rakit" => page(PageKind::Rakit),
            "st-mods" => page(PageKind::Mods),
            "st-widgets" => page(PageKind::Widgets),
            "st-adb" => page(PageKind::Adb),
            "st-arch" => page(PageKind::Arch),
            "st-glibc" => page(PageKind::Glibc),
            "st-gpu" => {
                let Some((enabled, status)) = &st.gpu_driver else { continue };
                toggle_row(p, e.id, title, status, *enabled, PageCmd::Ui(UiCommand::ToggleGpuDriver), on.clone()).into_any_element()
            }
            "st-update" => match &update.news {
                Some(news) => nav(&trf!("Доступна сборка {}", "Build {} is available", news.build), PageCmd::OpenMod(PageKind::Update)),
                None => nav(&trf!("Установлена сборка {}", "Build {} is installed", crate::update::installed().0), PageCmd::OpenMod(PageKind::Update)),
            },
            "st-update-auto" => toggle_row(p, e.id, title, sub, st.updates, PageCmd::UpdateAuto(!st.updates), on.clone()).into_any_element(),
            "st-prof" => toggle(st.profiler, UiCommand::ToggleHud),
            "st-reload" => nav(sub, PageCmd::Ui(UiCommand::ReloadConfig)),
            "st-help" => nav(sub, PageCmd::Ui(UiCommand::OpenHelp)),
            _ => button(e.id, title, false, p, PageCmd::Ui(UiCommand::QuitApp), on.clone()).text_color(p.err).border_color(p.err.opacity(0.4)).into_any_element(),
        };
        let (_, rows) = match group.take() {
            Some(g) if g.0 == e.section => g,
            other => {
                col = close_group(p, col, other);
                (e.section, card(p))
            }
        };
        group = Some((e.section, rows.child(row)));
    }
    col = close_group(p, col, group);
    col.when(!found, |col| col.child(label(tr("Ничего не нашлось", "Nothing found"), 15.0, p.sub, false).pt(px(24.0)).pl(px(4.0))))
}

fn close_group(p: &Pal, col: gpui::Div, group: Option<(Both, gpui::Div)>) -> gpui::Div {
    match group {
        Some((title, rows)) => col.child(section(p, tr(title.0, title.1))).child(rows),
        None => col,
    }
}

pub fn render_page(d: &PageData, dark: bool, scroll: &ScrollHandle, edges: gpui::Edges<Pixels>, on: PageSink) -> Option<AnyElement> {
    // С вложенной страницы возвращаются в те же настройки, снег там не начинается заново.
    if d.kind.is_none() || (d.kind == Some(PageKind::Settings) && !d.settings.snow) {
        crate::snow::stop();
    }
    let snow = (d.kind == Some(PageKind::Settings) && d.settings.snow && crate::snow::holiday()).then(|| crate::snow::over_page(dark));
    let page = page(d, dark, scroll, edges.top, edges.bottom, on)?;
    // Телефон боком: по краям камера и кнопки Android.
    let inside = div().absolute().inset_0().left(edges.left).right(edges.right).child(page);
    Some(div().absolute().inset_0().bg(pal(dark).bg).occlude().child(inside).children(snow).into_any_element())
}

fn page(d: &PageData, dark: bool, scroll: &ScrollHandle, safe_top: Pixels, safe_bottom: Pixels, on: PageSink) -> Option<AnyElement> {
    let kind = d.kind?;
    let _p = crate::prof::scope("ui.page");
    let p = pal(dark);
    if kind == PageKind::Rakit {
        let look = crate::rakit_page::Look { bg: p.bg, text: p.text, accent: p.accent, err: p.err };
        let info = crate::rakit_page::Info { sessions: d.settings.sessions, font_size: d.settings.font_size, dark };
        return Some(crate::rakit_page::render(look, info, safe_top, safe_bottom, on));
    }
    if kind == PageKind::Update {
        use crate::news_view::Act;
        let auto = d.settings.updates;
        let act = std::rc::Rc::new(move |act: Act, w: &mut Window, cx: &mut App| {
            let cmd = match act {
                Act::Back => PageCmd::Close,
                Act::Check => PageCmd::UpdateCheck,
                Act::Load | Act::Update | Act::Skip => PageCmd::UpdateLoad,
                Act::Stop => PageCmd::UpdateStop,
                Act::Install => PageCmd::UpdateInstall,
                Act::Dsu => PageCmd::UpdateDsu,
                Act::Auto => PageCmd::UpdateAuto(!auto),
            };
            on(cmd, w, cx)
        });
        let page = div().absolute().inset_0().bg(p.bg).pt(safe_top).pb(safe_bottom).occlude();
        return Some(page.child(crate::news_view::render(None, dark, auto, act)).into_any_element());
    }
    let opened = d.mods.installed.iter().find(|r| r.it.about.name == d.mod_name);
    let (title, subtitle) = match kind {
        PageKind::Prefix => (tr("Путь окружения", "Environment path"), tr("Программы и библиотеки терминала", "Terminal programs and libraries")),
        PageKind::Settings => (tr("Настройки", "Settings"), tr("Интерфейс, режимы работы, моды и инструменты", "Interface, behaviour, mods and tools")),
        PageKind::Mods => (tr("Моды", "Mods"), tr("Дополнения из каталога и ваши", "Add-ons from the catalogue and your own")),
        PageKind::Adb => (tr("Привилегированный шелл", "Privileged shell"), tr("Встроенный ADB вместо Shizuku · команда gsh", "Built-in ADB instead of Shizuku · gsh command")),
        PageKind::Arch => ("Arch Linux ARM", tr("Оболочка по умолчанию и пакеты", "Default shell and packages")),
        PageKind::Glibc => (tr("Совместимость Linux", "Linux compatibility"), tr("glibc Arch Linux ARM и пути FHS", "Arch Linux ARM glibc and FHS paths")),
        PageKind::Widgets => (tr("Виджеты", "Widgets"), tr("Полоска над терминалом", "A strip above the terminal")),
        PageKind::Mod => match opened {
            Some(row) => (row.it.about.title.text(), row.it.about.about.text()),
            None => return None,
        },
        PageKind::Repos => (tr("Репозитории", "Repositories"), tr("Откуда приложение берёт моды", "Where the app gets mods from")),
        PageKind::Keyboard => (tr("Языки клавиатуры", "Keyboard languages"), tr("Глобус на клавиатуре переключает их по кругу", "The globe on the keyboard cycles through them")),
        PageKind::Update | PageKind::Rakit => return None,
    };
    // В настройках внизу место для кнопки поиска, иначе она накрыла бы последнюю строку.
    let end = if kind == PageKind::Settings { 88.0 } else { 32.0 };
    let mut col = div().flex().flex_col().px(px(16.0)).pb(safe_bottom + px(end));
    match kind {
        PageKind::Rakit | PageKind::Update => {}
        PageKind::Settings => {
            col = settings(&p, d, col, on.clone());
        }
        PageKind::Prefix => {
            col = col.child(card(&p)
                .child(label(tr("Текущий $PREFIX", "Current $PREFIX"), 14.0, p.sub, true))
                .child(mono(&p, paths().prefix()))
                .child(label(tr("Имя папки внутри files", "Folder name inside files"), 15.0, p.text, true).pt(px(12.0)))
                .child(field(&p, d, tr("Например, tools", "For example, tools"), on.clone()))
                .child(label(tr("Можно использовать латинские буквы, цифры, дефис, точку и подчёркивание. Папка должна быть свободна.", "Latin letters, digits, hyphens, dots and underscores are allowed. The folder must not exist yet."), 13.0, p.sub, false).pt(px(8.0)))
                .child(button("prefix-save", tr("Сохранить путь", "Save path"), true, &p, PageCmd::SavePrefix, on.clone()))
                .child(button("prefix-reset", tr("Вернуть files/usr", "Restore files/usr"), false, &p, PageCmd::ResetPrefix, on.clone()))
                .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output)))
                .child(label(tr("Перенос произойдёт после полного перезапуска приложения. Домашняя папка останется на месте. Старый адрес files/usr будет доступен для программ.", "The move happens after a full app restart. The home folder stays in place. The old files/usr address stays available to programs."), 13.0, p.sub, false).pt(px(12.0))));
        }
        PageKind::Mods => col = mods_page(&p, d, col, on.clone()),
        PageKind::Repos => col = repos_page(&p, d, col, on.clone()),
        PageKind::Mod => col = opened.into_iter().fold(col, |col, row| mod_page(&p, d, row, col, on.clone())),
        PageKind::Keyboard => {
            let state = crate::layouts::state();
            let english = crate::i18n::english();
            let find = d.field.trim().to_lowercase();
            col = col.child(field(&p, d, tr("Найти язык", "Find a language"), on.clone()));
            if !state.error.is_empty() {
                col = col.child(card_toned(p.err.opacity(0.13), p.err.opacity(0.4)).child(label(trf!("Не скачалось. {}", "Not downloaded. {}", state.error), 13.0, p.text, false)));
            }
            let line = |name: &str, about: &str, end: gpui::AnyElement| {
                div().flex().items_center().py(px(8.0)).child(
                    div().flex_1().min_w(px(0.0)).flex().flex_col()
                        .child(label(name.to_string(), 15.0, p.text, true))
                        .child(label(about.to_string(), 12.0, p.sub, false)),
                ).child(end)
            };
            let mut ready = card(&p);
            if find.is_empty() {
                for (name, about) in [("Русский", tr("встроен", "built in")), ("English", tr("встроен", "built in"))] {
                    ready = ready.child(line(name, about, div().into_any_element()));
                }
            }
            let (mut rest, mut some) = (card(&p), [find.is_empty(), false]);
            for item in crate::layouts::ITEMS {
                let about = if english { item.en } else { item.ru };
                if !find.is_empty() && ![item.name, item.ru, item.en, item.code].iter().any(|t| t.to_lowercase().contains(&find)) {
                    continue;
                }
                let have = crate::layouts::have(item.code);
                let end = if state.busy.contains(&item.code) {
                    label(tr("Скачивается…", "Downloading…"), 13.0, p.sub, false).into_any_element()
                } else {
                    let (text, cmd) = if have {
                        (tr("Удалить", "Remove"), PageCmd::KeyboardDrop(item.code.into()))
                    } else {
                        (tr("Скачать", "Download"), PageCmd::KeyboardGet(item.code.into()))
                    };
                    div().w(px(104.0)).child(button(format!("kb-{}", item.code), text, false, &p, cmd, on.clone()).mt(px(0.0)).py(px(7.0)).px(px(4.0)).text_size(px(13.0))).into_any_element()
                };
                let row = line(item.name, about, end);
                if have {
                    (ready, some[0]) = (ready.child(row), true);
                } else {
                    (rest, some[1]) = (rest.child(row), true);
                }
            }
            col = col
                .when(some[0], |c| c.child(section(&p, tr("НА КЛАВИАТУРЕ", "ON THE KEYBOARD"))).child(ready))
                .when(some[1], |c| c.child(section(&p, tr("МОЖНО СКАЧАТЬ", "AVAILABLE"))).child(rest))
                .when(some == [false; 2], |c| c.child(label(tr("Ничего не нашлось", "Nothing found"), 15.0, p.sub, false).pt(px(24.0)).pl(px(4.0))))
                .child(label(tr("Раскладки берутся с GitHub из проекта HeliBoard, один язык — несколько килобайт.", "Layouts come from the HeliBoard project on GitHub, a language is a few kilobytes."), 12.0, p.sub, false).pt(px(12.0)).pl(px(4.0)));
        }
        PageKind::Widgets => {
            let on_now = crate::widgets::enabled();
            let mut all = card(&p).child(toggle_row(
                &p,
                "wg-all",
                tr("Показывать полоску", "Show the strip"),
                tr("Касание раскрывает карточку, «Назад» закрывает", "Tap a widget to open its card, Back closes it"),
                on_now,
                PageCmd::Widgets(!on_now),
                on.clone(),
            ));
            if on_now {
                for w in crate::widgets::known() {
                    let cmd = PageCmd::ShowWidget { name: w.name.clone(), on: !w.on };
                    all = all.child(
                        div()
                            .flex()
                            .items_center()
                            .py(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .child(label(w.title.clone(), 15.0, p.text, true))
                                    .child(label(w.about, 12.0, p.sub, false)),
                            )
                            .child(switch(SharedString::from(format!("wg-{}", w.name)), w.on, &p, cmd, on.clone())),
                    );
                }
            }
            let home = paths().home.clone();
            let mut docs = card(&p)
                .child(label(tr("Описание для ИИ-агентов и для вас", "Guide for AI agents and for you"), 16.0, p.text, true))
                .child(label(tr("Кладёт в папку AGENTS.md и docs/god-terminal: команда widget, свой дизайн на HTML и CSS, Arch и ограничения Android. Ваши записи в AGENTS.md сохранятся.", "Puts AGENTS.md and docs/god-terminal into a folder: the widget command, your own HTML and CSS look, Arch and Android limits. Your own notes in AGENTS.md are kept."), 13.0, p.sub, false).pt(px(4.0)))
                .child(button("wg-docs-home", tr("Выгрузить в домашнюю папку ~", "Export to the home folder ~"), true, &p, PageCmd::WidgetDocs(home.clone()), on.clone()));
            if let Some(dir) = &d.folder {
                let short = dir.strip_prefix(&home).map_or(dir.clone(), |rest| format!("~{rest}"));
                docs = docs.child(button("wg-docs-here", &trf!("Выгрузить в {short}", "Export to {short}"), false, &p, PageCmd::WidgetDocs(dir.clone()), on.clone()));
            }
            if !d.output.is_empty() {
                docs = docs.child(mono(&p, &d.output));
            }
            let panel = card(&p)
                .child(label(tr("Своя полоска", "Your own strip"), 16.0, p.text, true))
                .child(label(tr("Полоска — это panel.html, в который входят файлы виджетов. Кнопка положит его и panel.css в ~/.config/god-termux/widgets. Меняйте порядок, высоту и цвета, правки видны сразу.", "The strip is panel.html, which includes the files of the widgets. The button puts it and panel.css into ~/.config/god-termux/widgets. Change the order, height and colours, edits show up at once."), 13.0, p.sub, false).pt(px(4.0)))
                .child(button("wg-panel", tr("Создать panel.html", "Create panel.html"), false, &p, PageCmd::RunCommand("widget panel".into()), on.clone()));
            let mut own = card(&p)
                .child(label(tr("Свой виджет", "Your own widget"), 16.0, p.text, true))
                .child(label(tr("Любая программа может добавить свой. Например, в терминале:", "Any program can add one. For example, in the terminal:"), 13.0, p.sub, false).pt(px(4.0)))
                .child(mono(&p, "widget set build --text \"73 %\" --progress 73"));
            for (key, about) in [
                ("--label, --text", tr("подпись и главный текст", "caption and main text")),
                ("--progress, --color", tr("полоска от 0 до 100 и её цвет", "bar from 0 to 100 and its colour")),
                ("--title, --body", tr("заголовок и текст карточки", "heading and text of the card")),
                ("--rows, --history", tr("таблица и график", "table and chart")),
                ("--button", tr("кнопка с командой", "button with a command")),
                ("--tap", tr("команда по касанию значка", "command run by a tap on the item")),
                ("widget new", tr("свой вид на HTML и CSS", "your own look in HTML and CSS")),
                ("widget remove", tr("убрать виджет", "remove the widget")),
            ] {
                own = own.child(status_row(&p, &row(key, about, Tone::Sub)));
            }
            own = own.child(button("wg-help", tr("Открыть справку widget", "Open widget help"), false, &p, PageCmd::RunCommand("widget help".into()), on.clone()));
            col = col.child(all).child(docs).child(panel).child(own);
        }
        PageKind::Adb => {
            let mut status = card(&p).child(label(tr("Статус", "Status"), 16.0, p.text, true));
            for r in &d.status {
                status = status.child(status_row(&p, r));
            }
            // Без adb не работает ни сопряжение, ни `dsu`.
            if d.no_adb {
                col = col.child(
                    card_toned(p.warn.opacity(0.13), p.warn.opacity(0.4))
                        .child(label(tr("Сначала установите adb", "Install adb first"), 15.0, p.warn, true))
                        .child(label(tr("Откроется сеанс Termux: пакет ставит pkg, в сеансе Arch он не нужен.", "A Termux session will open: pkg installs the package, it is not needed in Arch."), 13.0, p.text, false))
                        .child(button("adb-install", tr("Установить adb", "Install adb"), true, &p, PageCmd::AdbInstall, on.clone())),
                );
            }
            col = col.child(status).child(
                card(&p)
                    .child(label(tr("Сопряжение", "Pairing"), 16.0, p.text, true))
                    .child(label(
                        tr("Включите Wi‑Fi и откройте отладку в окошке. Там нажмите «Подключить устройство с помощью кода» и введите код сюда, окошко не закрывайте. Адрес найдётся сам.",
                            "Turn on Wi‑Fi and open debugging in a small window. There tap “Pair device with pairing code” and enter the code here, keeping the window open. The address is found automatically."),
                        13.0,
                        p.sub,
                        false,
                    ))
                    .child(button("adb-dev", tr("Беспроводная отладка в окошке", "Wireless debugging in a window"), false, &p, PageCmd::AdbDevSettings, on.clone()))
                    .child(field(&p, d, tr("Код из 6 цифр", "6-digit code"), on.clone()))
                    .child(button("adb-pair", tr("Сопрячь", "Pair"), true, &p, PageCmd::AdbPair, on.clone())),
            );
            col = col.child(
                card(&p)
                    .child(label(tr("Действия", "Actions"), 16.0, p.text, true))
                    .child(button("adb-connect", tr("Подключить", "Connect"), false, &p, PageCmd::AdbConnect, on.clone()))
                    .child(button("adb-test", tr("Проверить (shell id)", "Check (shell id)"), false, &p, PageCmd::AdbTest, on.clone()))
                    .child(button("adb-term", tr("Открыть привилегированный терминал", "Open a privileged terminal"), true, &p, PageCmd::AdbOpenTerminal, on.clone()))
                    .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output))),
            );
            if !d.no_adb {
                let mut apks = card(&p)
                    .child(label(tr("Поставить APK через dsu", "Install an APK through dsu"), 16.0, p.text, true))
                    .child(label(tr("Ставит сразу, без вопроса Android: выбирайте только те файлы, которым доверяете. Здесь свежие APK из Загрузок и ~/downloads.", "Installs at once, without a question from Android: pick only files you trust. These are the latest APKs from Downloads and ~/downloads."), 13.0, p.sub, false).pt(px(4.0)));
                for (i, (path, name)) in d.apks.iter().enumerate() {
                    apks = apks.child(button(SharedString::from(format!("apk-{i}")), name, false, &p, PageCmd::ApkInstall(path.clone()), on.clone()));
                }
                if !d.settings.storage {
                    apks = apks.child(button("apk-storage", tr("Открыть доступ к Загрузкам", "Allow access to Downloads"), false, &p, PageCmd::RequestStorage, on.clone()));
                } else if d.apks.is_empty() {
                    apks = apks.child(label(tr("Файлов APK там пока нет.", "There are no APK files there yet."), 13.0, p.sub, false).pt(px(8.0)));
                }
                col = col.child(apks);
            }
        }
        PageKind::Arch => {
            let mut status = card(&p);
            for r in &d.status {
                status = status.child(status_row(&p, r));
            }
            let ready = d.status.first().is_some_and(|r| matches!(r.tone, Tone::Ok));
            col = col.child(status).child(card(&p)
                .when(!ready && ARCH_READY, |c| c
                    .child(label(tr("Первая сессия автоматически скачает и установит Arch. Если загрузка прервалась, повторите её здесь.", "The first session downloads and installs Arch automatically. If the download was interrupted, repeat it here."), 13.0, p.sub, false))
                    .child(button("arch-init", tr("Установить и открыть Arch", "Install and open Arch"), true, &p, PageCmd::ArchShell, on.clone())))
                .child(button("termux-shell", tr("Открыть сессию Termux", "Open a Termux session"), false, &p, PageCmd::TermuxShell, on.clone()))
                .when(ready, |c| c
                    .child(button("arch-shell", tr("Открыть сессию Arch", "Open an Arch session"), true, &p, PageCmd::ArchShell, on.clone()))
                    .child(button("arch-update", tr("Обновить систему Arch", "Update Arch"), false, &p, PageCmd::ArchUpdate, on.clone()))
                    .children(arch_gpu().map(|gpu| {
                        let label = if gpu { tr("Выключить видеокарту", "Turn the GPU off") } else { tr("Включить видеокарту", "Turn the GPU on") };
                        button("arch-gpu", label, false, &p, PageCmd::ArchGpu(!gpu), on.clone())
                    }))
                    .child(button("arch-list", tr("Установленные пакеты", "Installed packages"), false, &p, PageCmd::ArchList, on.clone()))
                    .child(field(&p, d, tr("Имя пакета Arch", "Arch package name"), on.clone()))
                    .child(button("arch-search", tr("Найти пакет", "Find package"), false, &p, PageCmd::ArchSearch, on.clone()))
                    .child(button("arch-install", tr("Установить пакет", "Install package"), false, &p, PageCmd::ArchInstall, on.clone()))
                    .child(button("arch-remove", tr("Удалить пакет", "Remove package"), false, &p, PageCmd::ArchRemove, on.clone())))
                .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output))));
        }
        PageKind::Glibc => {
            let mut status = card(&p).child(label(tr("Состояние", "State"), 16.0, p.text, true));
            for r in &d.status {
                status = status.child(status_row(&p, r));
            }
            col = col
                .child(status)
                .child(
                    card(&p)
                        .child(label(tr("Совместимость", "Compatibility"), 16.0, p.text, true))
                        .child(label(
                            tr("Шим подменяет /lib, /usr, /bin, /etc и запуск glibc-бинарников. Применяется к новым сессиям.", "The shim redirects /lib, /usr, /bin, /etc and starts glibc programs. It applies to new sessions."),
                            13.0,
                            p.sub,
                            false,
                        ))
                        .child(button(
                            "glibc-shim",
                            if d.shim_off { tr("Включить шим для новых сессий", "Turn the shim on for new sessions") } else { tr("Выключить шим для новых сессий", "Turn the shim off for new sessions") },
                            false,
                            &p,
                            PageCmd::GlibcToggleShim,
                            on.clone(),
                        )),
                );
        }
    }
    let leave = d.field_focused.then(|| on.clone());
    Some(
        div()
            .id("page")
            // Касание мимо поля убирает клавиатуру.
            .when_some(leave, |el, on| el.on_click(move |_: &ClickEvent, w, cx| on(PageCmd::Blur, w, cx)))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.bg)
            .flex()
            .flex_col()
            .occlude()
            .child(
                div()
                    .pt(safe_top + px(12.0))
                    .px(px(16.0))
                    .child(
                        div()
                            .id("page-back")
                            .py(px(6.0))
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.accent)
                            .on_click({
                                let on = on.clone();
                                move |_: &ClickEvent, w, cx| on(PageCmd::Close, w, cx)
                            })
                            .child(tr("‹ Назад", "‹ Back")),
                    )
                    .child(label(title.to_string(), 26.0, p.text, true))
                    .child(label(subtitle.to_string(), 13.0, p.sub, false).pb(px(6.0))),
            )
            .child(
                // Поиск лежит внутри прокрутки и уходит вверх вместе со списком.
                div()
                    .id(("page-scroll", kind as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(kind == PageKind::Settings, |el| el.track_scroll(scroll))
                    .children((kind == PageKind::Settings).then(|| search(&p, d, on.clone())))
                    .child(col),
            )
            .children((kind == PageKind::Settings && scroll.offset().y < px(-72.0)).then(|| to_search(&p, safe_bottom, on)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn disabled_list_is_parsed() {
        let off = disabled_builtins("wlcomp\n\n  gldemo \n");
        assert!(off.contains("wlcomp") && off.contains("gldemo") && off.len() == 2);
    }
}

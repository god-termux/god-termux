//! Страницы god-модов на GPUI: «Моды», «Привилегированный шелл», «Совместимость Linux»
//! (`modsmgr.ModsScreen`, `adbfind.AdbScreen`, `glibcrt.GlibcScreen` форка).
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
    config::{parse_relaxed_json, JsonValue},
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
    /// Терминал в браузере.
    Browser,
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

#[derive(Clone, Debug)]
pub struct ModItem {
    pub name: String,
    pub title: String,
    pub desc: String,
    pub icon: String,
    pub builtin: bool,
    pub toggleable: bool,
    pub enabled: bool,
    pub loaded: bool,
    pub openable: Option<PageKind>,
    pub note: Option<String>,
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
    pub mods: Vec<ModItem>,
    pub changed: HashSet<String>,
    pub shim_off: bool,
    pub no_adb: bool,
    /// Свежие APK из Загрузок: путь и подпись.
    pub apks: Vec<(String, String)>,
    /// Папка, в которой стоит активный сеанс, если это не домашняя.
    pub folder: Option<String>,
    /// Терминал в браузере: настройки, сколько страниц открыто и почему не запустился.
    pub browser: (crate::remote::Settings, usize, String),
}

impl PageData {
    /// Выделение могло остаться от прежнего текста.
    fn sel(&self) -> talk::Sel {
        let fit = |at| self.field.floor_char_boundary(at);
        (fit(self.field_sel.0), fit(self.field_sel.1))
    }
    fn set_field(&mut self, text: String) {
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
    ToggleMod { name: String, builtin: bool, on: bool },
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
    Browser(crate::remote::Act),
    OpenMod(PageKind),
    CopyModsPath,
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

type Builtin = (&'static str, &'static str, &'static str, &'static str, bool, Option<PageKind>, Option<&'static str>);

fn builtins() -> [Builtin; 7] {
    [
    ("modsmgr", tr("М", "M"), tr("Моды", "Mods"), tr("Список модов, включение и выключение, папка с модами", "List of mods, turning them on and off, the mods folder"), false, Some(PageKind::Mods), None),
    (crate::widgets::MOD, "▤", tr("Виджеты", "Widgets"), tr("Полоска сверху: память, процессор, сеть, часы и свои виджеты из Linux", "A strip at the top: memory, processor, network, clock and your own widgets from Linux"), true, Some(PageKind::Widgets), None),
    (crate::remote::MOD, "@", tr("Терминал в браузере", "Terminal in a browser"), tr("Вкладки, клавиши и макросы на странице, открытой на этом телефоне или на компьютере", "Tabs, keys and macros on a page opened on this phone or on a computer"), true, Some(PageKind::Browser), None),
    ("adbfind", "A", tr("Привилегированный шелл", "Privileged shell"), tr("Встроенный ADB вместо Shizuku (команда gsh)", "Built-in ADB instead of Shizuku (gsh command)"), true, Some(PageKind::Adb), None),
    ("glibcrt", "G", tr("Совместимость Linux", "Linux compatibility"), tr("Запуск Linux-программ с glibc Arch, пути FHS", "Running Linux programs with Arch glibc, FHS paths"), true, Some(PageKind::Glibc), None),
    ("gldemo", "GL", "GL demo", tr("Окно с EGL-контекстом на GPU", "A window with an EGL context on the GPU"), true, None, Some(tr("В версии на GPUI пока нет", "Not in the GPUI version yet"))),
    ("wlcomp", "W", tr("Wayland-композитор", "Wayland compositor"), tr("Окна программ Linux открываются вкладками рядом с терминалом", "Linux program windows open as tabs next to the terminal"), true, None, Some(tr("Включён всегда: запустите программу в терминале", "Always on: start a program in the terminal"))),
    ]
}

/// Имена выключенных встроенных модов из `~/.termux/builtin-mods.disabled`.
pub fn disabled_builtins(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// Результат загрузки модов из `$PREFIX/tmp/god-mods.log`: `builtin NAME ok` / `external NAME ok`.
pub fn loaded_from_log(text: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 3 && parts[2] == "ok" && (parts[0] == "builtin" || parts[0] == "external") {
            set.insert(format!("{}:{}", parts[0], parts[1]));
        }
    }
    set
}

fn json_field(obj: &[(String, JsonValue)], key: &str) -> Option<JsonValue> {
    obj.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn load_mods(browser: bool) -> Vec<ModItem> {
    let off = disabled_builtins(&fs::read_to_string(home_file(".termux/builtin-mods.disabled")).unwrap_or_default());
    let log = loaded_from_log(&fs::read_to_string(termux_file("tmp/god-mods.log")).unwrap_or_default());
    let mut out = Vec::new();
    for (name, icon, title, desc, toggleable, open, note) in builtins() {
        out.push(ModItem {
            name: name.to_string(),
            title: title.to_string(),
            desc: desc.to_string(),
            icon: icon.to_string(),
            builtin: true,
            toggleable,
            // Браузер выключен, пока его не включат сами, и записан среди настроек.
            enabled: if name == crate::remote::MOD { browser } else { !off.contains(name) },
            // Виджеты и браузер включаются сразу, без перезапуска.
            loaded: [crate::widgets::MOD, crate::remote::MOD].contains(&name) || log.contains(&format!("builtin:{name}")),
            openable: open,
            note: note.map(str::to_string),
        });
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(home_file(".termux/mods"))
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    for d in dirs {
        let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if !d.is_dir() || name.starts_with('.') || builtins().iter().any(|b| b.0 == name) {
            continue;
        }
        let (mut title, mut desc, mut icon) = (name.clone(), String::new(), name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default());
        if let Ok(JsonValue::Object(o)) = parse_relaxed_json(&fs::read_to_string(d.join("mod.json")).unwrap_or_default()) {
            let s = |k: &str| json_field(&o, k).and_then(|v| v.as_scalar_string());
            title = s("title").unwrap_or(title);
            desc = s("description").unwrap_or_default();
            icon = s("icon").unwrap_or(icon);
        }
        out.push(ModItem {
            title,
            desc,
            icon,
            builtin: false,
            toggleable: true,
            enabled: !d.join("disabled").exists(),
            loaded: log.contains(&format!("external:{name}")),
            openable: None,
            note: None,
            name,
        });
    }
    out
}

pub fn builtin_enabled(name: &str) -> bool {
    !disabled_builtins(&fs::read_to_string(home_file(".termux/builtin-mods.disabled")).unwrap_or_default()).contains(name)
}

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

fn set_external_enabled(name: &str, on: bool) -> std::io::Result<()> {
    let f = home_file(&format!(".termux/mods/{name}/disabled"));
    if on {
        let _ = fs::remove_file(f);
        Ok(())
    } else {
        fs::write(f, b"")
    }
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
    let parent = {
        let mut c = lock(core);
        let parent = c.pages.parent.take();
        c.pages.kind = None;
        c.pages.field_focused = false;
        // Вывод команд доходит до 64 КБ, после закрытия он не нужен.
        c.pages.output = String::new();
        c.pages.status = Vec::new();
        c.repaint();
        parent
    };
    match parent {
        Some(p) => open(core, p),
        None => crate::wifi_adb::watch(false),
    }
}

pub fn refresh(core: &Shared) {
    let Some(kind) = lock(core).pages.kind else { return };
    let core = core.clone();
    std::thread::spawn(move || {
        let _p = crate::prof::scope("page.load");
        match kind {
            PageKind::Prefix | PageKind::Keyboard | PageKind::Browser => {}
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
                let browser = lock(&core).ui.web.on;
                let mods = load_mods(browser);
                let mut c = lock(&core);
                c.pages.mods = mods;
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
        PageCmd::ToggleMod { name, builtin: true, on } if name == crate::remote::MOD => {
            crate::remote::handle(core, crate::remote::Act::On(on));
            refresh(core);
        }
        PageCmd::ToggleMod { name, builtin, on } => {
            let r = if builtin { set_builtin_enabled(&name, on) } else { set_external_enabled(&name, on) };
            let mut c = lock(core);
            match r {
                Ok(()) if builtin && name == crate::widgets::MOD => crate::widgets::set_enabled(on),
                Ok(()) => {
                    c.pages.changed.insert(format!("{}{name}", if builtin { "builtin:" } else { "" }));
                }
                Err(e) => c.pages.output = trf!("Не удалось: {e}", "Failed: {e}"),
            }
            drop(c);
            refresh(core);
        }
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
        PageCmd::Browser(act) => crate::remote::handle(core, act),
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
        PageCmd::CopyModsPath => {
            crate::android::set_clipboard(&format!("{}/mods", paths().config));
            lock(core).pages.output = trf!("Путь скопирован: {}/mods", "Path copied: {}/mods", paths().config);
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

fn toggle_row(p: &Pal, id: &'static str, title: &str, sub: &str, on_state: bool, cmd: PageCmd, on: PageSink) -> gpui::Div {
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
        .child(switch(SharedString::from(id), on_state, p, cmd, on))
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

fn mod_card(p: &Pal, m: &ModItem, changed: &HashSet<String>, on: PageSink) -> gpui::Div {
    let key = format!("{}{}", if m.builtin { "builtin:" } else { "" }, m.name);
    let (status, color) = if let Some(n) = m.note.as_ref().filter(|n| !n.is_empty()) {
        (n.clone(), p.accent)
    } else if !m.enabled {
        if changed.contains(&key) { (tr("Выключится после перезапуска Termux", "Turns off after Termux restarts").to_string(), p.warn) } else { (tr("Выключен", "Off").to_string(), p.sub) }
    } else if m.loaded {
        (tr("Работает", "Running").to_string(), p.ok)
    } else if changed.contains(&key) {
        (tr("Включится после перезапуска Termux", "Turns on after Termux restarts").to_string(), p.warn)
    } else {
        (tr("Ждёт перезапуска Termux", "Waiting for a Termux restart").to_string(), p.warn)
    };
    let mut top = div()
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
                .child(m.icon.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .px(px(12.0))
                .child(label(m.title.clone(), 16.0, p.text, true))
                .when(!m.desc.is_empty(), |d| d.child(label(m.desc.clone(), 13.0, p.sub, false)))
                .child(div().flex().child(chip(&status, color))),
        );
    if m.toggleable && m.note.as_ref().is_none_or(|n| n.is_empty()) {
        top = top.child(switch(
            SharedString::from(format!("mod-sw-{key}")),
            m.enabled,
            p,
            PageCmd::ToggleMod { name: m.name.clone(), builtin: m.builtin, on: !m.enabled },
            on.clone(),
        ));
    }
    let mut c = card(p).child(top);
    if let (Some(kind), true) = (m.openable, m.enabled) {
        c = c.child(button(format!("mod-open-{key}"), tr("Открыть", "Open"), true, p, PageCmd::OpenMod(kind), on));
    }
    c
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
    entry("st-mods", TOOLS, ("Моды", "Mods"), ("Встроенные модули и ваши плагины", "Built-in modules and your plugins"), "дополнения расширения addons extensions wayland"),
    entry("st-widgets", TOOLS, ("Виджеты", "Widgets"), ("Полоска сверху: память, процессор, сеть, часы", "A strip at the top: memory, processor, network, clock"),
        "панель статус мониторинг загрузка время ram cpu panel status bar monitor load time"),
    entry("st-browser", TOOLS, ("Терминал в браузере", "Terminal in a browser"),
        ("Сервер на телефоне, по умолчанию выключен", "A server on the phone, off by default"), "веб сервер компьютер пк удалённый доступ сеть localhost web server computer pc remote access network"),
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
            "st-browser" => page(PageKind::Browser),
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
    let (title, subtitle) = match kind {
        PageKind::Prefix => (tr("Путь окружения", "Environment path"), tr("Программы и библиотеки терминала", "Terminal programs and libraries")),
        PageKind::Settings => (tr("Настройки", "Settings"), tr("Интерфейс, режимы работы, моды и инструменты", "Interface, behaviour, mods and tools")),
        PageKind::Mods => (tr("Моды", "Mods"), tr("Встроенные модули и ваши плагины", "Built-in modules and your plugins")),
        PageKind::Adb => (tr("Привилегированный шелл", "Privileged shell"), tr("Встроенный ADB вместо Shizuku · команда gsh", "Built-in ADB instead of Shizuku · gsh command")),
        PageKind::Arch => ("Arch Linux ARM", tr("Оболочка по умолчанию и пакеты", "Default shell and packages")),
        PageKind::Glibc => (tr("Совместимость Linux", "Linux compatibility"), tr("glibc Arch Linux ARM и пути FHS", "Arch Linux ARM glibc and FHS paths")),
        PageKind::Widgets => (tr("Виджеты", "Widgets"), tr("Полоска над терминалом", "A strip above the terminal")),
        PageKind::Browser => (tr("Терминал в браузере", "Terminal in a browser"), tr("Страница с вашими сеансами", "A page with your sessions")),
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
        PageKind::Mods => {
            col = col
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(div().flex_1().child(button("mods-path", tr("Копировать путь", "Copy path"), false, &p, PageCmd::CopyModsPath, on.clone())))
                        .child(div().flex_1().child(button("mods-refresh", tr("Обновить", "Refresh"), false, &p, PageCmd::Refresh, on.clone()))),
                );
            if !d.changed.is_empty() {
                col = col.child(
                    card_toned(p.warn.opacity(0.13), p.warn.opacity(0.4))
                        .child(label(tr("Есть изменения", "There are changes"), 15.0, p.warn, true))
                        .child(label(tr("Они вступят в силу после перезапуска Termux.", "They take effect after Termux restarts."), 13.0, p.text, false)),
                );
            }
            col = col.child(label(tr("ВСТРОЕННЫЕ", "BUILT-IN"), 12.0, p.sub, true).pt(px(22.0)).pl(px(4.0)));
            // modsmgr — это сама эта страница: карточка открывала бы себя же.
            for m in d.mods.iter().filter(|m| m.builtin && m.name != "modsmgr") {
                col = col.child(mod_card(&p, m, &d.changed, on.clone()));
            }
            col = col.child(label(tr("СВОИ МОДЫ", "YOUR MODS"), 12.0, p.sub, true).pt(px(22.0)).pl(px(4.0)));
            let ext: Vec<_> = d.mods.iter().filter(|m| !m.builtin).collect();
            for m in &ext {
                col = col.child(mod_card(&p, m, &d.changed, on.clone()));
            }
            if ext.is_empty() {
                col = col.child(
                    card(&p)
                        .items_center()
                        .child(label(tr("Своих модов пока нет", "You have no mods yet"), 15.0, p.text, true))
                        .child(label(
                            tr("Положите папку с модом (mod.json, classes.dex, lib/) в ~/.termux/mods и перезапустите Termux.", "Put a mod folder (mod.json, classes.dex, lib/) in ~/.termux/mods and restart Termux."),
                            13.0,
                            p.sub,
                            false,
                        )),
                );
            }
        }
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
        PageKind::Browser => {
            use crate::remote::{address, addresses, Act};
            let (web, pages, error) = &d.browser;
            let act = |id: &'static str, title: &str, main: bool, act: Act| button(id, title, main, &p, PageCmd::Browser(act), on.clone());
            let toggle = |id: &'static str, title: &str, sub: &str, now: bool, act: Act| toggle_row(&p, id, title, sub, now, PageCmd::Browser(act), on.clone());
            let note = |text: &'static str| label(text, 13.0, p.sub, false).pt(px(8.0));
            col = col.child(
                card(&p)
                    .child(toggle("web-on", tr("Включить", "Turn on"), tr("Пока выключено, сервер не запущен", "While it is off, no server is running"), web.on, Act::On(!web.on)))
                    .when(!error.is_empty(), |c| c.child(label(trf!("Не запустился: {error}", "Could not start: {error}"), 13.0, p.err, false))),
            );
            if web.on && error.is_empty() {
                let mut ips = vec![std::net::Ipv4Addr::LOCALHOST];
                if web.wifi {
                    ips.extend(addresses());
                }
                let lonely = web.wifi && ips.len() == 1;
                let mut open = card(&p).child(label(tr("Адрес", "Address"), 16.0, p.text, true));
                for ip in ips {
                    open = open.child(mono(&p, &address(ip, web.port)));
                }
                col = col.child(
                    open.when(lonely, |c| c.child(note(tr("Телефон сейчас не подключён к Wi‑Fi.", "The phone is not connected to Wi‑Fi now."))))
                        .child(label(tr("Ключ", "Key"), 16.0, p.text, true).pt(px(12.0)))
                        .child(mono(&p, &web.key))
                        .child(note(tr("С ключом можно выполнить любую команду от вашего имени. Никому его не отправляйте.", "With the key anyone can run any command as you. Do not send it to anyone.")))
                        .child(act("web-open", tr("Открыть на этом телефоне", "Open on this phone"), true, Act::Open))
                        .child(act("web-copy", tr("Скопировать ссылку с ключом", "Copy the link with the key"), false, Act::Copy))
                        .child(act("web-renew", tr("Новый адрес и ключ", "New address and key"), false, Act::Renew))
                        .child(note(tr("Новый ключ отключает все открытые страницы.", "A new key disconnects all open pages.")))
                        .when(*pages > 0, |c| c.child(label(trf!("Открыто страниц: {pages}", "Pages open: {pages}"), 13.0, p.ok, true).pt(px(8.0)))),
                );
                col = col.child(
                    card(&p)
                        .child(toggle("web-wifi", tr("Доступ по Wi‑Fi", "Access over Wi‑Fi"), tr("Страницу смогут открыть устройства из той же сети", "Devices on the same network can open the page"), web.wifi, Act::Wifi(!web.wifi)))
                        .child(note(tr("Соединение не шифруется: в чужой сети ключ и всё на экране могут подсмотреть. Включайте только дома.", "The connection is not encrypted: on someone else's network the key and the screen can be seen by others. Use it only at home.")))
                        .child(note(tr("Без Wi‑Fi страницу открывает и компьютер, подключённый по USB с отладкой. На нём выполните:", "Without Wi‑Fi a computer connected by USB with debugging can open the page too. Run on it:")))
                        .child(mono(&p, &format!("adb forward tcp:{0} tcp:{0}", web.port)))
                        .child(note(tr("Чтобы телефон не засыпал, включите в настройках «Не усыплять процессор».", "To stop the phone from falling asleep, turn on “Keep the processor awake” in Settings."))),
                );
            }
        }
        PageKind::Widgets => {
            let on_now = crate::widgets::enabled();
            let mut all = card(&p).child(toggle_row(
                &p,
                "wg-all",
                tr("Показывать полоску", "Show the strip"),
                tr("Касание раскрывает карточку, «Назад» закрывает", "Tap a widget to open its card, Back closes it"),
                on_now,
                PageCmd::ToggleMod { name: crate::widgets::MOD.into(), builtin: true, on: !on_now },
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
                    .child(label(title, 26.0, p.text, true))
                    .child(label(subtitle, 13.0, p.sub, false).pb(px(6.0))),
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
    fn disabled_list_and_log_are_parsed() {
        let off = disabled_builtins("wlcomp\n\n  gldemo \n");
        assert!(off.contains("wlcomp") && off.contains("gldemo") && off.len() == 2);
        let log = loaded_from_log("builtin adbfind ok\nbuiltin wlcomp FAILED: x\nexternal foo ok\nnoise\n");
        assert!(log.contains("builtin:adbfind") && log.contains("external:foo"));
        assert!(!log.contains("builtin:wlcomp"));
    }
}

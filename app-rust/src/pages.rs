//! Страницы god-модов на GPUI: «Моды», «Привилегированный шелл», «glibc и Debian»
//! (`modsmgr.ModsScreen`, `adbfind.AdbScreen`, `glibcrt.GlibcScreen` форка).
//! Данные собираются в фоновых потоках, рисуется снимок `PageData`.

use std::{
    collections::HashSet,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, UNIX_EPOCH},
};

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, FontWeight, Hsla, Pixels, SharedString,
    Window,
};

use crate::{
    config::{parse_relaxed_json, JsonValue},
    ui_chrome::UiCommand,
    jni_bridge, lock,
    paths::paths,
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
    pub toolbar_nav: bool,
    pub show_pane_titles: bool,
    pub profiler: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PageData {
    pub kind: Option<PageKind>,
    pub parent: Option<PageKind>,
    pub settings: SettingsInfo,
    pub field: String,
    pub field_focused: bool,
    pub output: String,
    pub running: bool,
    pub status: Vec<StatusRow>,
    pub mods: Vec<ModItem>,
    pub changed: HashSet<String>,
    pub shim_off: bool,
}

#[derive(Clone, Debug)]
pub enum PageCmd {
    /// Команда общего интерфейса (переключатели, диалоги): выполняет корневой вид.
    Ui(UiCommand),
    Close,
    Refresh,
    FocusField,
    ToggleMod { name: String, builtin: bool, on: bool },
    OpenMod(PageKind),
    CopyModsPath,
    SavePrefix,
    ResetPrefix,
    AdbPair,
    AdbConnect,
    AdbTest,
    AdbOpenTerminal,
    AdbDevSettings,
    GlibcToggleShim,
    ArchInit,
    ArchShell,
    ArchUpdate,
    ArchList,
    ArchSearch,
    ArchInstall,
    ArchRemove,
    DaptInit,
    DaptUpdate,
    DaptList,
    DaptSearch,
    DaptInstall,
    DaptRemove,
}

/// Действие, которое страница просит выполнить корневой вид.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageEffect {
    None,
    NewSessionWith(String),
    OpenDevSettings,
}

pub type PageSink = Rc<dyn Fn(PageCmd, &mut Window, &mut App)>;

// ---- данные и файлы ---------------------------------------------------------------------------

fn termux_file(rel: &str) -> PathBuf {
    Path::new(paths().prefix()).join(rel)
}

fn home_file(rel: &str) -> PathBuf {
    Path::new(paths().home.as_str()).join(rel)
}

const BUILTINS: &[(&str, &str, &str, &str, bool, Option<PageKind>, Option<&str>)] = &[
    ("modsmgr", "М", "Моды", "Список модов, включение и выключение, папка с модами", false, Some(PageKind::Mods), None),
    ("adbfind", "A", "Привилегированный шелл", "Встроенный ADB вместо Shizuku (команда gsh)", true, Some(PageKind::Adb), None),
    ("glibcrt", "G", "glibc и Debian", "Запуск glibc-программ, FHS-пути, apt для Debian (команда dapt)", true, Some(PageKind::Glibc), None),
    ("gldemo", "GL", "GL demo", "Окно с EGL-контекстом на GPU", true, None, Some("В версии на GPUI пока нет")),
    ("wlcomp", "W", "Wayland-композитор", "GTK-программы в окне на GPU без X11 и VNC (команда wlrun)", true, None, Some("В версии на GPUI пока нет")),
];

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

fn load_mods() -> Vec<ModItem> {
    let off = disabled_builtins(&fs::read_to_string(home_file(".termux/builtin-mods.disabled")).unwrap_or_default());
    let log = loaded_from_log(&fs::read_to_string(termux_file("tmp/god-mods.log")).unwrap_or_default());
    let mut out = Vec::new();
    for (name, icon, title, desc, toggleable, open, note) in BUILTINS {
        out.push(ModItem {
            name: name.to_string(),
            title: title.to_string(),
            desc: desc.to_string(),
            icon: icon.to_string(),
            builtin: true,
            toggleable: *toggleable,
            enabled: !off.contains(*name),
            loaded: log.contains(&format!("builtin:{name}")),
            openable: *open,
            note: note.map(str::to_string),
        });
    }
    let mut dirs: Vec<PathBuf> = fs::read_dir(home_file(".termux/mods"))
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    for d in dirs {
        let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if !d.is_dir() || name.starts_with('.') || BUILTINS.iter().any(|b| b.0 == name) {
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
fn termux_command(argv: &[String]) -> Command {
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

const MONTHS: [&str; 12] = ["янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"];

/// `d MMM yyyy, HH:mm` по местному времени.
pub fn format_time(secs: i64) -> String {
    // SAFETY: `tm` обнуляется и заполняется `localtime_r` из корректного `time_t`.
    let tm = unsafe {
        let t: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    format!(
        "{} {} {}, {:02}:{:02}",
        tm.tm_mday,
        MONTHS[(tm.tm_mon.clamp(0, 11)) as usize],
        tm.tm_year + 1900,
        tm.tm_hour,
        tm.tm_min
    )
}

fn row(key: &str, value: impl Into<String>, tone: Tone) -> StatusRow {
    StatusRow { key: key.to_string(), value: value.into(), tone }
}

fn arch_status() -> Vec<StatusRow> {
    let root = termux_file("arch");
    let ready = root.join(".garch-ready").is_file() && root.join("usr/bin/bash").is_file();
    let deps = ["bin/gpg", "lib/libarchive.so", "lib/libgpgme.so", "lib/libandroid-glob.so", "lib/libnettle.so.8"]
        .iter().all(|name| termux_file(name).is_file());
    let count = fs::read_dir(root.join("var/lib/pacman/local")).map(|entries| {
        entries.flatten().filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir())).count()
    }).unwrap_or(0);
    vec![
        row("Arch Linux ARM", if ready { format!("Установлено пакетов: {count}") }
            else { "Требуется установка".into() }, if ready { Tone::Ok } else { Tone::Warn }),
        row("Зависимости pacman", if deps { "Готовы" } else { "Устанавливаются через pkg" },
            if deps { Tone::Ok } else { Tone::Warn }),
    ]
}

fn glibc_status() -> (Vec<StatusRow>, bool) {
    let shim_dir = termux_file("glibc/shim");
    let sums = shim_dir.join("SHA256SUMS");
    let shim = if !sums.exists() {
        row("Шим (запуск и пути)", "не установлен", Tone::Err)
    } else {
        let n = fs::read_to_string(&sums).map(|t| t.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
        let mut c = termux_command(&["sha256sum".into(), "-c".into(), "--quiet".into(), "SHA256SUMS".into()]);
        c.current_dir(&shim_dir).stdin(Stdio::null());
        match c.output() {
            Ok(o) if o.status.success() && n > 0 => row("Шим (запуск и пути)", format!("установлен, хэши совпадают ({n} файла)"), Tone::Ok),
            Ok(o) => row(
                "Шим (запуск и пути)",
                format!("хэши не совпали: {}", String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("?")),
                Tone::Err,
            ),
            Err(e) => row("Шим (запуск и пути)", format!("не проверен: {e}"), Tone::Warn),
        }
    };
    let off = home_file(".termux/fhs.off").exists();
    let profile = termux_file("etc/profile.d/glibc-fhs.sh").exists();
    let glibc = termux_file("glibc/lib/libc.so.6").exists();
    let debian = termux_file("debian");
    let init = debian.join("etc/apt/apt.conf").exists();
    let np = if init {
        fs::read_to_string(debian.join("var/lib/dpkg/status"))
            .map(|t| t.lines().filter(|l| l.starts_with("Package: ")).count())
            .unwrap_or(0)
    } else {
        0
    };
    let age = if init {
        fs::read_dir(debian.join("var/lib/apt/lists"))
            .ok()
            .and_then(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().contains("Packages"))
                    .filter_map(|e| e.metadata().ok()?.modified().ok())
                    .max()
            })
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| format_time(d.as_secs() as i64))
    } else {
        None
    };
    let rows = vec![
        row(
            "glibc",
            if glibc { "найден ($PREFIX/glibc/lib)" } else { "не найден: pkg install glibc-repo glibc" },
            if glibc { Tone::Ok } else { Tone::Err },
        ),
        shim,
        row(
            "Автоподключение",
            if !profile { "нет profile.d-скрипта" } else if off { "выключено" } else { "включено для новых сессий" },
            if !profile { Tone::Err } else if off { Tone::Warn } else { Tone::Ok },
        ),
        row(
            "Debian",
            if init { format!("{np} пакетов (arm64)") } else { "не инициализирован".to_string() },
            if init { Tone::Ok } else { Tone::Warn },
        ),
        row(
            "Индексы Debian",
            match &age {
                Some(a) => format!("обновлены {a}"),
                None => "нет — нажмите «Обновить индексы»".to_string(),
            },
            if age.is_some() { Tone::Ok } else { Tone::Warn },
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
                ("Подключено (shell, uid 2000)".to_string(), Tone::Ok)
            } else {
                ("Не подключено — нужно сопряжение".to_string(), Tone::Warn)
            }
        }
        None => ("—".to_string(), Tone::Sub),
    };
    vec![
        row(
            "Точка подключения",
            ep.clone().unwrap_or_else(|| "не найдена — включите «Беспроводная отладка»".to_string()),
            if ep.is_some() { Tone::Ok } else { Tone::Err },
        ),
        row(
            "Окно сопряжения",
            pair.as_ref().map(|p| format!("открыто ({p})")).unwrap_or_else(|| "закрыто".to_string()),
            if pair.is_some() { Tone::Ok } else { Tone::Sub },
        ),
        row("ADB", state, tone),
        row("Команда в терминале", "dsu  (dsu --tab - в новой вкладке)", Tone::Sub),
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
        c.pages.field.clear();
        if kind == PageKind::Prefix {
            let prefix = crate::bootstrap::prefix::pending(&c.home);
            c.pages.field = prefix.ok().flatten()
                .unwrap_or_else(|| paths().prefix().rsplit('/').next().unwrap_or("usr").into());
            c.pages.output = crate::bootstrap::prefix::notice().unwrap_or_default().into();
            if !paths().prefix().ends_with(&format!("/{}", c.pages.field)) && c.pages.output.is_empty() {
                c.pages.output = format!("После перезапуска — files/{}", c.pages.field);
            }
        }
        c.pages.field_focused = false;
        c.pages.status.clear();
        c.repaint();
    }
    refresh(core);
}

pub fn close(core: &Shared) {
    let parent = {
        let mut c = lock(core);
        let parent = c.pages.parent.take();
        c.pages.kind = None;
        c.pages.field_focused = false;
        c.repaint();
        parent
    };
    if let Some(p) = parent {
        open(core, p);
    }
}

pub fn refresh(core: &Shared) {
    let Some(kind) = lock(core).pages.kind else { return };
    let core = core.clone();
    std::thread::spawn(move || {
        let _p = crate::prof::scope("page.load");
        match kind {
            PageKind::Settings | PageKind::Prefix => {}
            PageKind::Mods => {
                let mods = load_mods();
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
                let rows = adb_status();
                lock(&core).pages.status = rows;
            }
        }
        lock(&core).repaint();
    });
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
            c.pages.output = "Подождите: предыдущая команда ещё выполняется".to_string();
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
                append_output(&core, &format!("Ошибка: {e}"));
                None
            }
        };
        append_output(&core, &format!("— завершено, код {}", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())));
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
fn arch_package_is_one_literal_argument() {
    for name in ["jq", "gcc-libs", "python-zope.interface", "libc++", "foo_bar"] {
        assert!(valid_arch_package(name));
    }
    for name in ["", "-Syu", "../x", "a b", "a;pwd", "a\necho", "$(id)", "x*"] {
        assert!(!valid_arch_package(name));
    }
}

fn valid_package(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || ".+-:".contains(c))
}

/// Обрабатывает команду страницы. `Close` здесь не обрабатывается отдельно, он закрывает страницу.
pub fn handle(core: &Shared, cmd: PageCmd) -> PageEffect {
    let field = lock(core).pages.field.trim().to_string();
    match cmd {
        PageCmd::Ui(_) => {}
        PageCmd::Close => close(core),
        PageCmd::Refresh => refresh(core),
        PageCmd::FocusField => {
            lock(core).pages.field_focused = true;
        }
        PageCmd::ToggleMod { name, builtin, on } => {
            let r = if builtin { set_builtin_enabled(&name, on) } else { set_external_enabled(&name, on) };
            let mut c = lock(core);
            match r {
                Ok(()) => {
                    c.pages.changed.insert(format!("{}{name}", if builtin { "builtin:" } else { "" }));
                }
                Err(e) => c.pages.output = format!("Не удалось: {e}"),
            }
            drop(c);
            refresh(core);
        }
        PageCmd::OpenMod(kind) => open(core, kind),
        PageCmd::SavePrefix | PageCmd::ResetPrefix => {
            let files = lock(core).home.clone();
            if !paths().standalone() {
                return PageEffect::None;
            }
            let name = if matches!(cmd, PageCmd::ResetPrefix) { "usr" } else { &field };
            let result = crate::bootstrap::prefix::request(&files, name);
            let mut c = lock(core);
            c.pages.field = name.to_owned();
            c.pages.output = result.unwrap_or_else(|e| e.to_string());
        }
        PageCmd::CopyModsPath => {
            jni_bridge::set_clipboard(&format!("{}/mods", paths().config));
            lock(core).pages.output = format!("Путь скопирован: {}/mods", paths().config);
        }
        PageCmd::AdbPair => {
            if field.len() != 6 || !field.chars().all(|c| c.is_ascii_digit()) {
                lock(core).pages.output = "Введите 6-значный код".to_string();
            } else {
                run_command(core, "dsu pair ******".to_string(), vec!["dsu".into(), "pair".into(), field]);
            }
        }
        PageCmd::AdbConnect => {
            let ep = fs::read_to_string(termux_file("tmp/adb-connect-port")).unwrap_or_default().trim().to_string();
            if ep.is_empty() {
                lock(core).pages.output = "Точка подключения не найдена: включите «Беспроводная отладка»".to_string();
            } else {
                run_command(core, format!("adb connect {ep}"), vec!["adb".into(), "connect".into(), ep]);
            }
        }
        PageCmd::AdbTest => run_command(core, "dsu -c id".to_string(), vec!["dsu".into(), "-c".into(), "id".into()]),
        PageCmd::AdbOpenTerminal => {
            if !termux_file("bin/dsu").exists() {
                lock(core).pages.output = "Команда dsu не найдена в $PREFIX/bin".to_string();
            } else {
                return PageEffect::NewSessionWith("dsu".to_string());
            }
        }
        PageCmd::AdbDevSettings => return PageEffect::OpenDevSettings,
        PageCmd::GlibcToggleShim => {
            let f = home_file(".termux/fhs.off");
            let msg = if f.exists() {
                let _ = fs::remove_file(&f);
                "Шим включён: действует в новых сессиях"
            } else {
                let _ = fs::create_dir_all(f.parent().unwrap());
                let _ = fs::write(&f, b"");
                "Шим выключен: действует в новых сессиях"
            };
            lock(core).pages.output = msg.to_string();
            refresh(core);
        }
        PageCmd::ArchInit => return PageEffect::NewSessionWith(
            "pkg install gpgme libarchive libandroid-glob && garch init".into()),
        PageCmd::ArchShell => return PageEffect::NewSessionWith("garch shell".into()),
        PageCmd::ArchUpdate => return PageEffect::NewSessionWith("garch update".into()),
        PageCmd::ArchList => run_command(core, "garch list".into(), vec!["garch".into(), "list".into()]),
        PageCmd::ArchSearch | PageCmd::ArchInstall | PageCmd::ArchRemove => {
            if !valid_arch_package(&field) {
                lock(core).pages.output = "Введите корректное имя пакета Arch".into();
            } else if matches!(cmd, PageCmd::ArchSearch) {
                run_command(core, format!("garch search {field}"), vec!["garch".into(), "search".into(), field]);
            } else {
                let action = if matches!(cmd, PageCmd::ArchInstall) { "install" } else { "remove" };
                return PageEffect::NewSessionWith(format!("garch {action} {field}"));
            }
        }
        PageCmd::DaptInit => run_command(core, "dapt init".into(), vec!["dapt".into(), "init".into()]),
        PageCmd::DaptUpdate => run_command(core, "dapt update".into(), vec!["dapt".into(), "update".into()]),
        PageCmd::DaptList => run_command(core, "dapt list".into(), vec!["dapt".into(), "list".into(), "--installed".into()]),
        PageCmd::DaptSearch | PageCmd::DaptInstall | PageCmd::DaptRemove => {
            if !valid_package(&field) {
                lock(core).pages.output = "Введите корректное имя пакета".to_string();
            } else {
                let (verb, extra): (&str, &[&str]) = match cmd {
                    PageCmd::DaptSearch => ("search", &[]),
                    PageCmd::DaptInstall => ("install", &["-y"]),
                    _ => ("remove", &["-y"]),
                };
                let mut argv = vec!["dapt".to_string(), verb.to_string()];
                argv.extend(extra.iter().map(|s| s.to_string()));
                argv.push(field.clone());
                run_command(core, format!("dapt {verb} {field}"), argv);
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

fn field(p: &Pal, d: &PageData, hint: &str, on: PageSink) -> gpui::Stateful<gpui::Div> {
    let shown = if d.field.is_empty() && !d.field_focused { hint.to_string() } else if d.field_focused { format!("{}▏", d.field) } else { d.field.clone() };
    div()
        .id("page-field")
        .w_full()
        .mt(px(10.0))
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(12.0))
        .bg(p.mono_bg)
        .text_size(px(16.0))
        .text_color(if d.field.is_empty() && !d.field_focused { p.sub } else { p.text })
        .on_click(move |_: &ClickEvent, w, cx| on(PageCmd::FocusField, w, cx))
        .child(shown)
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
        if changed.contains(&key) { ("Выключится после перезапуска Termux".to_string(), p.warn) } else { ("Выключен".to_string(), p.sub) }
    } else if m.loaded {
        ("Работает".to_string(), p.ok)
    } else if changed.contains(&key) {
        ("Включится после перезапуска Termux".to_string(), p.warn)
    } else {
        ("Ждёт перезапуска Termux".to_string(), p.warn)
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
        c = c.child(button(format!("mod-open-{key}"), "Открыть", true, p, PageCmd::OpenMod(kind), on));
    }
    c
}

pub fn render_page(
    d: &PageData,
    dark: bool,
    safe_top: Pixels,
    safe_bottom: Pixels,
    on: PageSink,
) -> Option<AnyElement> {
    let kind = d.kind?;
    let _p = crate::prof::scope("ui.page");
    let p = pal(dark);
    let (title, subtitle) = match kind {
        PageKind::Prefix => ("Путь окружения", "Программы и библиотеки терминала"),
        PageKind::Settings => ("Настройки", "Интерфейс, режимы работы, моды и инструменты"),
        PageKind::Mods => ("Моды", "Встроенные модули и ваши плагины"),
        PageKind::Adb => ("Привилегированный шелл", "Встроенный ADB вместо Shizuku · команда gsh"),
        PageKind::Arch => ("Arch Linux ARM", "Отдельное окружение в $PREFIX/arch"),
        PageKind::Glibc => ("glibc и Debian", "Запуск glibc-программ без runner'ов · apt для Debian (arm64)"),
    };
    let mut col = div().flex().flex_col().px(px(16.0)).pb(safe_bottom + px(32.0));
    match kind {
        PageKind::Settings => {
            let st = &d.settings;
            let ui = |c: UiCommand| PageCmd::Ui(c);
            col = col
                .child(
                    card(&p).child(label(
                        format!(
                            "Сеансов: {} • Шрифт: {:.0} pt • Тема: {}",
                            st.sessions,
                            st.font_size,
                            if st.dark { "тёмная" } else { "светлая" }
                        ),
                        13.0,
                        p.sub,
                        false,
                    )),
                )
                .child(section(&p, "ЭКРАН И ПИТАНИЕ"))
                .child(
                    card(&p)
                        .child(toggle_row(&p, "st-wake", "Wake lock", "Не давать процессору засыпать", st.wake_lock, ui(UiCommand::ToggleWakeLock), on.clone()))
                        .child(toggle_row(&p, "st-keep", "Keep screen on", "Не гасить экран", st.keep_screen, ui(UiCommand::ToggleKeepScreenOn), on.clone())),
                )
                .child(section(&p, "ВНЕШНИЙ ВИД"))
                .child(
                    card(&p)
                        .child(toggle_row(&p, "st-dark", "Тёмная тема", "Оформление шторки, меню и страниц", st.dark, ui(UiCommand::ToggleDarkTheme), on.clone()))
                        .child(toggle_row(&p, "st-nav", "Панель навигации тулбара", "Стрелки переключения страниц тулбара", st.toolbar_nav, ui(UiCommand::ToggleToolbarNav), on.clone()))
                        .child(toggle_row(&p, "st-pane-titles", "Заголовки сплит-панелей", "Названия сеансов в мини-шапке панелей", st.show_pane_titles, ui(UiCommand::TogglePaneTitles), on.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .py(px(8.0))
                                .child(div().flex_1().child(label("Размер шрифта", 15.0, p.text, true)).child(label(format!("{:.0} pt", st.font_size), 13.0, p.sub, false)))
                                .child(div().w(px(56.0)).child(button("st-font-minus", "−", false, &p, ui(UiCommand::ChangeFontSize(-1.0)), on.clone())))
                                .child(div().w(px(8.0)))
                                .child(div().w(px(56.0)).child(button("st-font-plus", "+", false, &p, ui(UiCommand::ChangeFontSize(1.0)), on.clone()))),
                        )
                        .child(nav_row(&p, "st-style", "Шрифт и тема (Style)", "Размер шрифта и цветовая схема", ui(UiCommand::OpenStyle), on.clone())),
                )
                .child(section(&p, "МОДЫ И ИНСТРУМЕНТЫ"))
                .child(
                    card(&p)
                        .when(paths().standalone(), |c| c.child(
                            nav_row(&p, "st-prefix", "Путь окружения", paths().prefix(),
                                PageCmd::OpenMod(PageKind::Prefix), on.clone())))
                        .child(nav_row(&p, "st-mods", "Моды", "Встроенные модули и ваши плагины", PageCmd::OpenMod(PageKind::Mods), on.clone()))
                        .child(nav_row(&p, "st-adb", "Привилегированный шелл", "Встроенный ADB вместо Shizuku (dsu)", PageCmd::OpenMod(PageKind::Adb), on.clone()))
                        .when(paths().standalone(), |c| c.child(
                            nav_row(&p, "st-arch", "Arch Linux ARM", "Оболочка и пакеты pacman", PageCmd::OpenMod(PageKind::Arch), on.clone())))
                        .child(nav_row(&p, "st-glibc", "glibc и Debian", "Шим, dapt, пакеты Debian", PageCmd::OpenMod(PageKind::Glibc), on.clone())),
                )
                .child(section(&p, "ДИАГНОСТИКА"))
                .child(
                    card(&p)
                        .child(toggle_row(&p, "st-prof", "Профайлер", "Панель замеров: время кадра и узкие места", st.profiler, ui(UiCommand::ToggleHud), on.clone())),
                )
                .child(section(&p, "ПРОЧЕЕ"))
                .child(
                    card(&p)
                        .child(nav_row(&p, "st-reload", "Перечитать ~/.termux конфиги", "termux.properties, colors.properties, макросы, шрифт", ui(UiCommand::ReloadConfig), on.clone()))
                        .child(nav_row(&p, "st-help", "Справка", "Жесты и клавиши", ui(UiCommand::OpenHelp), on.clone())),
                )
                .child(button("st-quit", "Выйти из приложения", false, &p, ui(UiCommand::QuitApp), on.clone()).text_color(p.err).border_color(p.err.opacity(0.4)));
        }
        PageKind::Prefix => {
            col = col.child(card(&p)
                .child(label("Текущий $PREFIX", 14.0, p.sub, true))
                .child(mono(&p, paths().prefix()))
                .child(label("Имя папки внутри files", 15.0, p.text, true).pt(px(12.0)))
                .child(field(&p, d, "Например, tools", on.clone()))
                .child(label("Можно использовать латинские буквы, цифры, дефис, точку и подчёркивание. Папка должна быть свободна.", 13.0, p.sub, false).pt(px(8.0)))
                .child(button("prefix-save", "Сохранить путь", true, &p, PageCmd::SavePrefix, on.clone()))
                .child(button("prefix-reset", "Вернуть files/usr", false, &p, PageCmd::ResetPrefix, on.clone()))
                .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output)))
                .child(label("Перенос произойдёт после полного перезапуска приложения. Домашняя папка останется на месте. Старый адрес files/usr будет доступен для программ.", 13.0, p.sub, false).pt(px(12.0))));
        }
        PageKind::Mods => {
            col = col
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(div().flex_1().child(button("mods-path", "Копировать путь", false, &p, PageCmd::CopyModsPath, on.clone())))
                        .child(div().flex_1().child(button("mods-refresh", "Обновить", false, &p, PageCmd::Refresh, on.clone()))),
                );
            if !d.changed.is_empty() {
                col = col.child(
                    card_toned(p.warn.opacity(0.13), p.warn.opacity(0.4))
                        .child(label("Есть изменения", 15.0, p.warn, true))
                        .child(label("Они вступят в силу после перезапуска Termux.", 13.0, p.text, false)),
                );
            }
            col = col.child(label("ВСТРОЕННЫЕ", 12.0, p.sub, true).pt(px(22.0)).pl(px(4.0)));
            // modsmgr — это сама эта страница: карточка открывала бы себя же.
            for m in d.mods.iter().filter(|m| m.builtin && m.name != "modsmgr") {
                col = col.child(mod_card(&p, m, &d.changed, on.clone()));
            }
            col = col.child(label("СВОИ МОДЫ", 12.0, p.sub, true).pt(px(22.0)).pl(px(4.0)));
            let ext: Vec<_> = d.mods.iter().filter(|m| !m.builtin).collect();
            for m in &ext {
                col = col.child(mod_card(&p, m, &d.changed, on.clone()));
            }
            if ext.is_empty() {
                col = col.child(
                    card(&p)
                        .items_center()
                        .child(label("Своих модов пока нет", 15.0, p.text, true))
                        .child(label(
                            "Положите папку с модом (mod.json, classes.dex, lib/) в ~/.termux/mods и перезапустите Termux.",
                            13.0,
                            p.sub,
                            false,
                        )),
                );
            }
        }
        PageKind::Adb => {
            let mut status = card(&p).child(label("Статус", 16.0, p.text, true));
            for r in &d.status {
                status = status.child(status_row(&p, r));
            }
            col = col.child(status).child(
                card(&p)
                    .child(label("Сопряжение", 16.0, p.text, true))
                    .child(label(
                        "Откройте «Беспроводная отладка → Подключить устройство с помощью кода» и введите код.",
                        13.0,
                        p.sub,
                        false,
                    ))
                    .child(field(&p, d, "Код из 6 цифр", on.clone()))
                    .child(button("adb-pair", "Сопрячь", true, &p, PageCmd::AdbPair, on.clone())),
            );
            col = col.child(
                card(&p)
                    .child(label("Действия", 16.0, p.text, true))
                    .child(button("adb-connect", "Подключить", false, &p, PageCmd::AdbConnect, on.clone()))
                    .child(button("adb-test", "Проверить (shell id)", false, &p, PageCmd::AdbTest, on.clone()))
                    .child(button("adb-term", "Открыть привилегированный терминал", true, &p, PageCmd::AdbOpenTerminal, on.clone()))
                    .child(button("adb-dev", "Открыть «Для разработчиков»", false, &p, PageCmd::AdbDevSettings, on.clone()))
                    .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output))),
            );
        }
        PageKind::Arch => {
            let mut status = card(&p);
            for r in &d.status {
                status = status.child(status_row(&p, r));
            }
            let ready = d.status.first().is_some_and(|r| matches!(r.tone, Tone::Ok));
            col = col.child(status).child(card(&p)
                .when(!ready, |c| c
                    .child(label("Установит библиотеки через pkg и загрузит базовые пакеты Arch. Подтвердите установку в новой сессии.", 13.0, p.sub, false))
                    .child(button("arch-init", "Установить Arch Linux ARM", true, &p, PageCmd::ArchInit, on.clone())))
                .when(ready, |c| c
                    .child(button("arch-shell", "Открыть сессию Arch", true, &p, PageCmd::ArchShell, on.clone()))
                    .child(button("arch-update", "Обновить систему Arch", false, &p, PageCmd::ArchUpdate, on.clone()))
                    .child(button("arch-list", "Установленные пакеты", false, &p, PageCmd::ArchList, on.clone()))
                    .child(field(&p, d, "Имя пакета Arch", on.clone()))
                    .child(button("arch-search", "Найти пакет", false, &p, PageCmd::ArchSearch, on.clone()))
                    .child(button("arch-install", "Установить пакет", false, &p, PageCmd::ArchInstall, on.clone()))
                    .child(button("arch-remove", "Удалить пакет", false, &p, PageCmd::ArchRemove, on.clone())))
                .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output))));
        }
        PageKind::Glibc => {
            let mut status = card(&p).child(label("Состояние", 16.0, p.text, true));
            for r in &d.status {
                status = status.child(status_row(&p, r));
            }
            col = col
                .child(status)
                .child(
                    card(&p)
                        .child(label("Совместимость", 16.0, p.text, true))
                        .child(label(
                            "Шим подменяет /lib, /usr, /bin, /etc и запуск glibc-бинарников. Применяется к новым сессиям.",
                            13.0,
                            p.sub,
                            false,
                        ))
                        .child(button(
                            "glibc-shim",
                            if d.shim_off { "Включить шим для новых сессий" } else { "Выключить шим для новых сессий" },
                            false,
                            &p,
                            PageCmd::GlibcToggleShim,
                            on.clone(),
                        )),
                )
                .child(
                    card(&p)
                        .child(label("Debian (apt)", 16.0, p.text, true))
                        .child(label("Отдельное окружение $PREFIX/debian, не затрагивает пакеты Termux. Команда: dapt.", 13.0, p.sub, false))
                        .child(button("dapt-init", "Инициализировать", true, &p, PageCmd::DaptInit, on.clone()))
                        .child(button("dapt-update", "Обновить индексы", false, &p, PageCmd::DaptUpdate, on.clone()))
                        .child(button("dapt-list", "Установленные пакеты", false, &p, PageCmd::DaptList, on.clone()))
                        .child(field(&p, d, "Имя пакета (например jq)", on.clone()))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(div().flex_1().child(button("dapt-search", "Поиск", false, &p, PageCmd::DaptSearch, on.clone())))
                                .child(div().flex_1().child(button("dapt-install", "Установить", true, &p, PageCmd::DaptInstall, on.clone())))
                                .child(div().flex_1().child(button("dapt-remove", "Удалить", false, &p, PageCmd::DaptRemove, on.clone()))),
                        )
                        .when(!d.output.is_empty(), |c| c.child(mono(&p, &d.output))),
                );
        }
    }
    let _ = Duration::from_secs(0);
    Some(
        div()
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
                            .child("‹ Назад"),
                    )
                    .child(label(title, 26.0, p.text, true))
                    .child(label(subtitle, 13.0, p.sub, false).pb(px(6.0))),
            )
            .child(div().id("page-scroll").flex_1().min_h_0().overflow_y_scroll().child(col))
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

    #[::core::prelude::v1::test]
    fn package_names_are_validated() {
        assert!(valid_package("jq"));
        assert!(valid_package("libc6:arm64"));
        assert!(valid_package("g++"));
        assert!(!valid_package(""));
        assert!(!valid_package("-rf"));
        assert!(!valid_package("a b"));
        assert!(!valid_package("a;b"));
    }

    #[::core::prelude::v1::test]
    fn time_is_formatted_in_russian() {
        let s = format_time(1_700_000_000);
        assert!(s.contains("2023"), "{s}");
        assert!(MONTHS.iter().any(|m| s.contains(m)), "{s}");
    }
}

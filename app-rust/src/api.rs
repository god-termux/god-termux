//! То, через что моды управляют терминалом. У каждого мода свой сокет, путь к нему лежит в `GOD_API`.
//!
//! На сокете обычный HTTP, поэтому годится и `curl --unix-socket "$GOD_API" http://god/api/do -d …`:
//! - `GET /api/stream` — поток строк JSON: вкладки, оформление и изменившиеся строки экрана;
//! - `POST /api/do` — нажатия и команды для вкладки;
//! - `GET /api/font` — шрифт терминала, если он свой;
//! - `POST /api/app` — страница мода в приложении, ссылка, буфер обмена;
//! - `GET /api/events` — что нажали на странице мода. Конец потока значит, что мод выключают.
//!
//! Сокеты лежат в папке, куда другим приложениям Android хода нет, поэтому ключа здесь не нужно.
mod http;
mod screen;
#[cfg(test)]
mod test;

use crate::{
    config::TermuxConfig,
    encode_key_combo, encode_named_key,
    i18n::tr,
    keymap::{KeyOutput, ModState, ModifiersState},
    lock, macro_player,
    mods::Card,
    pty::SessionKind,
    session::{MouseReportKind, Session},
    spawn_session_inner,
    theme::ThemePalette,
    Core, Shared,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, BufReader},
    os::{fd::AsRawFd, unix::{fs::DirBuilderExt, net::{UnixListener, UnixStream}}},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_CONNECTIONS: usize = 32;
/// Пока на экране тихо, столько ждём, прежде чем проверить, не закрыта ли страница.
const QUIET: Duration = Duration::from_secs(3);
/// Вывод, пришедший подряд, уходит одним куском.
const GATHER: Duration = Duration::from_millis(12);
/// Пока нажимать нечего, мод не должен будить процессор.
const LONG: Duration = Duration::from_secs(120);
/// Столько нажатий ждут мод, который ещё не начал их слушать.
const MAX_EVENTS: usize = 32;
/// Номера просмотров общие для всех модов: по номеру сеанс помнит, кто держит его размер.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Один просмотр: вкладка, которую показывает мод.
#[derive(Default)]
struct View {
    tab: u64,
    /// На сколько строк отмотана история и какой длины она была.
    offset: usize,
    history: usize,
    /// Сколько строк и колонок у мода есть места.
    size: Option<(u16, u16)>,
}

#[derive(Default)]
struct Hub {
    /// Растёт при каждом изменении в приложении.
    change: u64,
    stopped: bool,
    views: HashMap<u64, View>,
    streams: HashMap<u64, UnixStream>,
    events: VecDeque<String>,
}

/// Порядок блокировок: сначала `Core`, потом `hub`.
pub struct Server {
    /// Имя мода.
    name: String,
    path: PathBuf,
    listener: UnixListener,
    hub: Mutex<Hub>,
    changed: Condvar,
    views: AtomicUsize,
}

/// Закрывает сеанс. Последний закрыл бы приложение, а с ним и мод, который на него смотрит, поэтому вместо него открывается новый.
pub fn close(core: &Shared, id: u64) {
    let last = {
        let c = lock(core);
        c.mod_host.watched() && c.sessions.session_ids() == [id]
    };
    if last {
        spawn_session_inner(core, 24, 80, true, SessionKind::Default);
    }
    lock(core).close_session(id);
}

// ---- соединения -------------------------------------------------------------------------------

impl Server {
    /// Открывает сокет `path` для мода `name`.
    pub fn start(core: &Shared, name: &str, path: &Path) -> io::Result<Arc<Self>> {
        if let Some(dir) = path.parent().filter(|d| !d.is_dir()) {
            fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        // Остался от прошлого запуска.
        _ = fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        let server = Arc::new(Server { name: name.into(), path: path.into(), listener, hub: Default::default(), changed: Condvar::new(), views: AtomicUsize::new(0) });
        let (own, core) = (server.clone(), core.clone());
        thread::Builder::new().name("mod-api".into()).spawn(move || own.accept(&core))?;
        Ok(server)
    }

    /// Сокет, на котором никто не отвечает: для снимков страниц.
    #[cfg(test)]
    pub fn quiet(name: &str, path: &Path) -> io::Result<Arc<Self>> {
        _ = fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        Ok(Arc::new(Server { name: name.into(), path: path.into(), listener, hub: Default::default(), changed: Condvar::new(), views: AtomicUsize::new(0) }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Что-то изменилось. Пока на терминал никто не смотрит, это одна проверка.
    pub fn poke(&self) {
        if self.watched() {
            self.hub().change += 1;
            self.changed.notify_all();
        }
    }

    pub fn watched(&self) -> bool {
        self.views.load(Relaxed) > 0
    }

    /// Говорит моду, что нажали на его странице.
    pub fn tell(&self, event: Value) {
        let mut hub = self.hub();
        if hub.events.len() == MAX_EVENTS {
            hub.events.pop_front();
        }
        hub.events.push_back(format!("{event}\n"));
        self.changed.notify_all();
    }

    pub fn stopped(&self) -> bool {
        self.hub().stopped
    }

    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn stop(&self) {
        {
            let mut hub = self.hub();
            hub.stopped = true;
            for stream in hub.streams.values() {
                _ = stream.shutdown(std::net::Shutdown::Both);
            }
            self.changed.notify_all();
        }
        // Слушающий поток спит, пока к нему не подключатся.
        _ = UnixStream::connect(&self.path);
        _ = fs::remove_file(&self.path);
    }

    fn accept(self: Arc<Self>, core: &Shared) {
        for (id, stream) in (0u64..).zip(self.listener.incoming()) {
            if self.stopped() {
                return;
            }
            let Ok(stream) = stream else {
                // Например, кончились дескрипторы.
                thread::sleep(Duration::from_millis(200));
                continue;
            };
            {
                let mut hub = self.hub();
                let Some(copy) = stream.try_clone().ok().filter(|_| !hub.stopped && hub.streams.len() < MAX_CONNECTIONS) else { continue };
                hub.streams.insert(id, copy);
            }
            let (server, core) = (self.clone(), core.clone());
            let started = thread::Builder::new().name("mod-api".into()).spawn(move || {
                _ = server.serve(&core, stream);
                server.hub().streams.remove(&id);
            });
            if started.is_err() {
                self.hub().streams.remove(&id);
            }
        }
    }

    fn serve(&self, core: &Shared, mut out: UnixStream) -> io::Result<()> {
        out.set_read_timeout(Some(Duration::from_secs(60)))?;
        out.set_write_timeout(Some(Duration::from_secs(20)))?;
        let mut input = BufReader::new(out.try_clone()?);
        const TEXT: &str = "text/plain; charset=utf-8";
        const JSON: &str = "application/json";
        while let Some(request) = http::read(&mut input)? {
            let body = request.body(&mut input)?;
            let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
            match (path, request.get) {
                ("/api/stream", true) => return self.stream(core, out, query.strip_prefix("tab=").and_then(|t| t.parse().ok())),
                ("/api/events", true) => return self.events(out),
                ("/api/font", true) => {
                    let font = lock(core).config.custom_font.clone();
                    match font {
                        Some(font) => http::reply(&mut out, "200 OK", "font/ttf", &font)?,
                        None => http::reply(&mut out, "404 Not Found", TEXT, b"")?,
                    }
                }
                ("/api/do", false) => match serde_json::from_slice::<Order>(&body) {
                    Ok(order) => http::reply(&mut out, "200 OK", JSON, self.obey(core, order).to_string().as_bytes())?,
                    Err(e) => http::reply(&mut out, "400 Bad Request", TEXT, e.to_string().as_bytes())?,
                },
                ("/api/app", false) => match serde_json::from_slice::<Ask>(&body) {
                    Ok(ask) => {
                        self.help(core, ask);
                        http::reply(&mut out, "200 OK", JSON, b"{}")?;
                    }
                    Err(e) => http::reply(&mut out, "400 Bad Request", TEXT, e.to_string().as_bytes())?,
                },
                _ => http::reply(&mut out, "404 Not Found", TEXT, b"")?,
            }
        }
        Ok(())
    }

    /// Просьбы мода к самому приложению.
    fn help(&self, core: &Shared, ask: Ask) {
        match ask {
            Ask::Page { cards } => {
                let mut c = lock(core);
                c.mod_host.show(self, cards);
                c.repaint();
            }
            // Другие схемы открывали бы чужие приложения с чужими данными.
            Ask::Url { url } if url.starts_with("http://") || url.starts_with("https://") => crate::android::open_url(&url),
            Ask::Url { .. } => {}
            Ask::Clipboard { text } => crate::android::set_clipboard(&text),
            Ask::Toast { text } => crate::jni_bridge::toast(&text),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn events(&self, mut out: UnixStream) -> io::Result<()> {
        http::open(&mut out)?;
        loop {
            let hub = self.hub();
            let (mut hub, _) = self
                .changed
                .wait_timeout_while(hub, LONG, |hub| hub.events.is_empty() && !hub.stopped)
                .unwrap_or_else(|e| e.into_inner());
            if hub.stopped || gone(&out) {
                return Ok(());
            }
            let all: String = hub.events.drain(..).collect();
            drop(hub);
            if !all.is_empty() {
                http::chunk(&mut out, &all)?;
            }
        }
    }

    /// Держит мод в курсе, пока он не закроет соединение.
    fn stream(&self, core: &Shared, mut out: UnixStream, tab: Option<u64>) -> io::Result<()> {
        http::open(&mut out)?;
        let id = {
            let c = lock(core);
            let tab = tab.or_else(|| c.sessions.active().map(|s| s.id)).unwrap_or(0);
            let mut hub = self.hub();
            let id = NEXT.fetch_add(1, Relaxed);
            hub.views.insert(id, View { tab, ..Default::default() });
            self.views.store(hub.views.len(), Relaxed);
            drop(hub);
            c.repaint();
            id
        };
        let result = self.feed(core, &mut out, id);
        self.leave(core, id);
        result
    }

    fn leave(&self, core: &Shared, id: u64) {
        let mut c = lock(core);
        let mut hub = self.hub();
        hub.views.remove(&id);
        self.views.store(hub.views.len(), Relaxed);
        drop(hub);
        release(&mut c, id);
        c.repaint();
    }

    fn feed(&self, core: &Shared, out: &mut UnixStream, id: u64) -> io::Result<()> {
        http::chunk(out, &format!("{{\"view\":{id}}}\n"))?;
        let mut sent = Sent::default();
        let mut seen;
        loop {
            {
                let hub = self.hub();
                if hub.stopped || !hub.views.contains_key(&id) {
                    return Ok(());
                }
                seen = hub.change;
            }
            if let Some(news) = self.news(core, id, &mut sent) {
                http::chunk(out, &news)?;
            }
            thread::sleep(GATHER);
            let hub = self.hub();
            let (hub, quiet) = self
                .changed
                .wait_timeout_while(hub, QUIET, |hub| hub.change == seen && !hub.stopped)
                .unwrap_or_else(|e| e.into_inner());
            drop(hub);
            if quiet.timed_out() && gone(out) {
                return Ok(());
            }
        }
    }

    /// Чем экран, вкладки и оформление отличаются от уже отправленного.
    fn news(&self, core: &Shared, id: u64, sent: &mut Sent) -> Option<String> {
        let _p = crate::prof::scope("api.news");
        let now = Instant::now();
        let old = |at: &mut Option<Instant>, age: u64| {
            let old = at.is_none_or(|at| now - at >= Duration::from_secs(age));
            if old {
                *at = Some(now);
            }
            old
        };
        let (tabs, look, grid) = {
            let mut c = lock(core);
            let c = &mut *c;
            if old(&mut sent.about_at, 2) {
                c.sessions.iter_mut().for_each(Session::describe);
            }
            let first = c.sessions.active().map_or(0, |s| s.id);
            let mut hub = self.hub();
            let view = hub.views.get_mut(&id)?;
            if c.sessions.by_id(view.tab).is_none() {
                // Вкладку закрыли здесь или на телефоне.
                (view.tab, view.offset) = (first, 0);
                if let Some(s) = c.sessions.by_id_mut(first) {
                    claim(s, id, view.size);
                }
            }
            let tabs = tabs(c);
            let look = old(&mut sent.look_at, 1).then(|| look(c));
            let grid = c.sessions.by_id_mut(view.tab).map(|s| {
                if s.window.is_some() {
                    return screen::Grid { session: s.id, ..Default::default() };
                }
                let history = s.scrollback_metrics().1;
                if view.offset > 0 {
                    // Новые строки не должны сдвигать то, что читают.
                    view.offset = (view.offset + history.saturating_sub(view.history)).min(history);
                }
                view.history = history;
                screen::read(s, view.offset, &c.config.palette, c.config.cursor_style)
            });
            (tabs, look, grid.unwrap_or_default())
        };
        let mut parts = Vec::new();
        if tabs != sent.tabs {
            parts.push(format!("\"tabs\":{tabs}"));
            sent.tabs = tabs;
        }
        if let Some(look) = look.filter(|look| *look != sent.look) {
            parts.push(format!("\"look\":{look}"));
            sent.look = look;
        }
        if sent.grid.as_ref() != Some(&grid) {
            let same = sent.grid.as_ref().filter(|g| g.session == grid.session && g.size == grid.size);
            let lines = grid.lines.iter().enumerate();
            let lines = lines.filter(|(i, line)| same.is_none_or(|g| g.lines[*i] != **line));
            let lines = lines.map(|(i, line)| format!("\"{i}\":{line}")).collect::<Vec<_>>().join(",");
            let rest = if grid.rest.is_empty() { "null" } else { &grid.rest };
            let (rows, cols) = grid.size;
            parts.push(format!("\"screen\":{{\"tab\":{},\"rows\":{rows},\"cols\":{cols},\"all\":{},\"lines\":{{{lines}}},\"rest\":{rest}}}", grid.session, same.is_none()));
            sent.grid = Some(grid);
        }
        (!parts.is_empty()).then(|| format!("{{{}}}\n", parts.join(",")))
    }
}

/// Закрыл ли собеседник соединение. По потоку он ничего не присылает.
fn gone(stream: &UnixStream) -> bool {
    let mut byte = 0u8;
    // SAFETY: один байт пишется в живую переменную, дескриптор принадлежит `stream`.
    unsafe { libc::recv(stream.as_raw_fd(), (&raw mut byte).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) == 0 }
}

#[derive(Default)]
struct Sent {
    tabs: String,
    look: String,
    grid: Option<screen::Grid>,
    about_at: Option<Instant>,
    look_at: Option<Instant>,
}

fn tabs(c: &Core) -> String {
    let all = c.sessions.views().into_iter();
    Value::from_iter(all.map(|s| json!({"id": s.id, "name": s.name, "about": s.about, "window": s.window, "busy": c.sessions.by_id(s.id).is_some_and(Session::command_running)}))).to_string()
}

fn look(c: &Core) -> String {
    let theme = ThemePalette::for_mode(c.ui.dark);
    let css = |color: gpui::Hsla| {
        let c = gpui::Rgba::from(color);
        let byte = |v: f32| (v * 255.0).round() as u8;
        format!("rgba({},{},{},{:.3})", byte(c.r), byte(c.g), byte(c.b), c.a)
    };
    let TermuxConfig { palette, extra_keys, macros, custom_font, .. } = &c.config;
    let keys = extra_keys.iter().map(|row| {
        Value::from_iter(row.iter().map(|k| json!({"key": k.key, "text": k.display, "combo": k.macro_seq})))
    });
    json!({
        "english": crate::i18n::english(),
        "dark": c.ui.dark,
        "colors": {
            "bg": css(theme.bg), "surface": css(theme.surface), "surface2": css(theme.surface2), "outline": css(theme.outline),
            "text": css(theme.text), "text2": css(theme.text2), "accent": css(theme.accent), "on-accent": css(theme.on_accent),
            "accent-soft": css(theme.accent_soft), "danger": css(theme.danger),
            "term-fg": format!("#{:06x}", palette.fg), "term-bg": format!("#{:06x}", palette.bg), "cursor": format!("#{:06x}", palette.cursor),
        },
        "font": custom_font.is_some(),
        "keys": Value::from_iter(keys),
        "macros": Value::from_iter(macros.items.iter().enumerate().map(|(i, m)| json!({"name": m.name, "on": c.player.active(i)}))),
        "arch": crate::paths::paths().standalone(),
    })
    .to_string()
}

// ---- команды мода -----------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
enum Ask {
    /// Что показать на странице мода в приложении.
    Page { cards: Vec<Card> },
    Url { url: String },
    Clipboard { text: String },
    Toast { text: String },
}

#[derive(Deserialize)]
struct Order {
    /// Номер просмотра из потока. Без него команды идут во вкладку `tab`, а если и её нет, в открытую.
    #[serde(default)]
    view: u64,
    tab: Option<u64>,
    all: Vec<Op>,
}

#[derive(Deserialize, Clone, Copy, Default)]
#[serde(default)]
struct Mods {
    ctrl: bool,
    alt: bool,
    shift: bool,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Mouse {
    Down,
    Drag,
    Up,
    Move,
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
enum Op {
    /// Набранный текст.
    Text { text: String },
    /// Клавиша по имени или знак с Ctrl и Alt.
    Key {
        key: String,
        #[serde(flatten)]
        mods: Mods,
    },
    /// Последовательность из файла настроек, например `CTRL+B D`.
    Combo { keys: String },
    Paste { text: String },
    Mouse {
        what: Mouse,
        #[serde(default)]
        button: u8,
        row: u16,
        col: u16,
        #[serde(flatten)]
        mods: Mods,
    },
    /// Колесо, вверх — больше нуля.
    Wheel {
        lines: i32,
        row: u16,
        col: u16,
        #[serde(flatten)]
        mods: Mods,
    },
    Scroll { offset: usize },
    Size { rows: u16, cols: u16 },
    Open { tab: u64 },
    New { kind: String },
    Close { tab: u64 },
    Rename { tab: u64, name: String },
    Macro { index: usize },
    /// Ссылка под указателем.
    Link { row: u16, col: u16 },
    /// Весь текст сеанса.
    Copy,
    Clear,
    Kill,
    /// Просмотр закрывают.
    Bye,
}

/// Занимает размер сеанса: пока печатают через мод, терминал того размера, который ему нужен.
fn claim(s: &mut Session, id: u64, size: Option<(u16, u16)>) {
    if let Some((rows, cols)) = size.filter(|_| s.window.is_none()) {
        s.held = Some(id);
        s.resize(rows, cols);
    }
}

/// Возвращает телефону сеансы, размер которых держал этот просмотр.
fn release(c: &mut Core, id: u64) {
    c.sessions.iter_mut().filter(|s| s.held == Some(id)).for_each(|s| s.held = None);
}

impl Server {
    fn obey(&self, core: &Shared, order: Order) -> Value {
        let mut answer = json!({});
        for op in order.all {
            match self.one(core, order.view, order.tab, op) {
                Some(Ok(value)) => answer = value,
                Some(Err(text)) => return json!({"error": text}),
                None => {}
            }
        }
        answer
    }

    fn one(&self, core: &Shared, id: u64, tab: Option<u64>, op: Op) -> Option<Result<Value, String>> {
        let refuse = |text: &str| Some(Err(text.to_string()));
        let (tab, size, offset) = if id == 0 {
            (tab.or_else(|| lock(core).sessions.active().map(|s| s.id))?, None, 0)
        } else {
            let hub = self.hub();
            let Some(view) = hub.views.get(&id) else { return refuse("view") };
            (view.tab, view.size, view.offset)
        };
        let scroll = |to: usize| {
            if let Some(view) = self.hub().views.get_mut(&id) {
                view.offset = to.min(view.history);
            }
        };
        let show = |c: &mut Core, tab: u64| {
            let Some(s) = c.sessions.by_id(tab).map(|s| s.id) else { return };
            release(c, id);
            if let Some(view) = self.hub().views.get_mut(&id) {
                (view.tab, view.offset) = (s, 0);
            }
            if let Some(s) = c.sessions.by_id_mut(s) {
                claim(s, id, size);
            }
        };
        match op {
            Op::New { kind } => {
                let kind = match kind.as_str() {
                    "arch" => SessionKind::Arch,
                    "termux" => SessionKind::Termux,
                    _ => SessionKind::Default,
                };
                let (rows, cols) = size.unwrap_or((24, 80));
                let Some(new) = spawn_session_inner(core, rows, cols, false, kind) else {
                    return refuse(tr("Открыто слишком много сеансов", "Too many sessions are open"));
                };
                let mut c = lock(core);
                show(&mut c, new);
                c.repaint();
                return None;
            }
            Op::Close { tab } => {
                close(core, tab);
                return None;
            }
            Op::Macro { index } => {
                macro_player::start_in(core, tab, index, macro_player::Trigger::Tap);
                return None;
            }
            Op::Bye => {
                self.hub().views.remove(&id);
                lock(core).repaint();
                return None;
            }
            _ => {}
        }
        let mut c = lock(core);
        if let Op::Open { tab } = op {
            show(&mut c, tab);
            c.repaint();
            return None;
        }
        if let Op::Rename { tab, name } = op {
            let s = c.sessions.by_id_mut(tab)?;
            s.custom_name = Some(name.trim().chars().take(60).collect()).filter(|n: &String| !n.is_empty());
            c.repaint();
            return None;
        }
        let s = c.sessions.by_id_mut(tab)?;
        let mut answer = None;
        // Печатают здесь, значит и размер должен быть здешним.
        if matches!(op, Op::Text { .. } | Op::Key { .. } | Op::Combo { .. } | Op::Paste { .. } | Op::Mouse { what: Mouse::Down, .. }) {
            claim(s, id, size);
            scroll(0);
        }
        match op {
            Op::Text { text } => {
                let bytes = text.replace('\n', "\r").into_bytes();
                if !s.running && bytes.contains(&b'\r') {
                    drop(c);
                    close(core, tab);
                    return None;
                }
                s.send_bytes(&bytes);
            }
            Op::Key { key, mods } => {
                if !s.running && key == "ENTER" {
                    drop(c);
                    close(core, tab);
                    return None;
                }
                let on = |on: bool| if on { ModState::OneShot } else { ModState::Off };
                let mut mods = ModifiersState { ctrl: on(mods.ctrl), alt: on(mods.alt), shift: on(mods.shift), ..Default::default() };
                if let KeyOutput::Bytes(bytes) = encode_named_key(&key, &mut mods, s.parser.screen().application_cursor()) {
                    s.send_bytes(&bytes);
                }
            }
            Op::Combo { keys } => {
                for out in encode_key_combo(&keys, s.parser.screen().application_cursor()) {
                    if let KeyOutput::Bytes(bytes) = out {
                        s.send_bytes(&bytes);
                    }
                }
            }
            Op::Paste { text } => s.paste_text(&text),
            Op::Mouse { what, button, row, col, mods } => {
                let button = button.min(2);
                let kind = match what {
                    Mouse::Down => MouseReportKind::Down(button),
                    Mouse::Drag => MouseReportKind::Drag(button),
                    Mouse::Up => MouseReportKind::Up(button),
                    Mouse::Move => MouseReportKind::Hover,
                };
                s.report_mouse(kind, bits(mods), row, col);
            }
            Op::Wheel { lines, row, col, mods } => {
                let lines = lines.clamp(-200, 200);
                if s.mouse_reporting_active() || s.parser.screen().alternate_screen() {
                    s.wheel(lines as f32, bits(mods), row, col);
                } else {
                    scroll(offset.saturating_add_signed(lines as isize));
                }
            }
            Op::Scroll { offset } => scroll(offset),
            // Без просмотра размер некому было бы вернуть.
            Op::Size { .. } if id == 0 => {}
            Op::Size { rows, cols } => {
                let size = (rows.clamp(2, 240), cols.clamp(2, 320));
                if let Some(view) = self.hub().views.get_mut(&id) {
                    view.size = Some(size);
                }
                claim(s, id, Some(size));
            }
            Op::Link { row, col } => {
                let (rows, cols) = s.parser.screen().size();
                let url = (row < rows && col < cols)
                    .then(|| screen::at(s, offset, |s| s.url_at_cell(usize::from(row) * usize::from(cols) + usize::from(col))))
                    .flatten();
                answer = Some(Ok(json!({"url": url})));
            }
            Op::Copy => answer = Some(Ok(json!({"text": s.extract_transcript()}))),
            Op::Clear => s.reset_terminal(),
            Op::Kill => s.kill_process(),
            Op::New { .. } | Op::Close { .. } | Op::Macro { .. } | Op::Bye | Op::Open { .. } | Op::Rename { .. } => {}
        }
        c.repaint();
        answer
    }
}

/// Как модификаторы стоят в событии мыши.
fn bits(mods: Mods) -> u8 {
    u8::from(mods.shift) << 2 | u8::from(mods.alt) << 3 | u8::from(mods.ctrl) << 4
}

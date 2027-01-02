//! Терминал в браузере: мод, который поднимает маленький веб-сервер. По умолчанию выключен.
//!
//! Страница получает поток строк JSON (`/api/stream`): вкладки, оформление и изменившиеся строки экрана.
//! Нажатия и команды она присылает на `/api/do`. Экран разбирает тот же `vt100`, что рисует приложение,
//! поэтому страница ничего не знает об управляющих последовательностях.
//!
//! До 127.0.0.1 может достучаться любое приложение телефона, поэтому без ключа сервер отдаёт только
//! саму страницу. Ключ идёт заголовком, а не cookie: чужая страница такой запрос отправить не может.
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
    pty::SessionKind,
    session::{MouseReportKind, Session},
    spawn_session_inner,
    theme::ThemePalette,
    Core, Shared,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufReader, Read},
    net::{IpAddr, Ipv4Addr, TcpListener, TcpStream},
    os::fd::AsRawFd,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};

/// Имя в списке модов.
pub const MOD: &str = "browser";
/// Одна страница держит поток и ещё одно-два соединения.
const MAX_CONNECTIONS: usize = 32;
/// Пока на экране тихо, столько ждём, прежде чем проверить, не закрыта ли страница.
const QUIET: Duration = Duration::from_secs(3);
/// Вывод, пришедший подряд, уходит одним куском.
const GATHER: Duration = Duration::from_millis(12);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    /// Пускать и устройства из той же сети, а не только этот телефон.
    pub wifi: bool,
    pub port: u16,
    pub key: String,
}

impl Settings {
    /// Порт тоже случайный: на известном чужое приложение могло бы подставить свою страницу.
    fn renew(&mut self) -> io::Result<()> {
        // Без похожих друг на друга знаков, ключ могут вводить руками.
        const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        let mut random = [0u8; 14];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        self.port = 20000 + u16::from_le_bytes([random[12], random[13]]) % 20000;
        let letters: Vec<char> = random[..12].iter().map(|b| char::from(LETTERS[usize::from(b & 31)])).collect();
        self.key = letters.chunks(4).map(String::from_iter).collect::<Vec<_>>().join("-");
        Ok(())
    }

    fn opens(&self, key: &str) -> bool {
        let clean = |k: &str| k.bytes().filter(u8::is_ascii_alphanumeric).map(|b| b.to_ascii_lowercase()).collect::<Vec<_>>();
        let (ours, theirs) = (clean(&self.key), clean(key));
        // Время сравнения не должно выдавать, сколько знаков угадано.
        !ours.is_empty() && ours.len() == theirs.len() && ours.iter().zip(&theirs).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
    }
}

/// Одна открытая страница.
#[derive(Default)]
struct View {
    tab: u64,
    /// На сколько строк отмотана история и какой длины она была.
    offset: usize,
    history: usize,
    /// Сколько строк и колонок помещается в окне браузера.
    size: Option<(u16, u16)>,
}

#[derive(Default)]
struct Hub {
    /// Растёт при каждом изменении в приложении.
    change: u64,
    stopped: bool,
    views: HashMap<u64, View>,
    streams: HashMap<u64, TcpStream>,
    next: u64,
}

/// Порядок блокировок: сначала `Core`, потом `hub`.
pub struct Server {
    settings: Settings,
    listener: TcpListener,
    hub: Mutex<Hub>,
    changed: Condvar,
    views: AtomicUsize,
}

/// Место сервера в общем состоянии приложения.
#[derive(Default)]
pub struct Slot {
    server: Option<Arc<Server>>,
    error: String,
}

impl Slot {
    /// Что-то изменилось. Пока браузер не открыт, это одна проверка.
    pub fn poke(&self) {
        if let Some(server) = self.server.as_ref().filter(|s| s.views.load(Relaxed) > 0) {
            server.hub().change += 1;
            server.changed.notify_all();
        }
    }

    pub fn watched(&self) -> bool {
        self.pages() > 0
    }

    pub fn pages(&self) -> usize {
        self.server.as_ref().map_or(0, |s| s.views.load(Relaxed))
    }

    pub fn error(&self) -> &str {
        &self.error
    }
}

// ---- включение --------------------------------------------------------------------------------

/// Что нажали на странице мода.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    On(bool),
    Wifi(bool),
    Renew,
    Copy,
    Open,
}

pub fn handle(core: &Shared, act: Act) {
    {
        let mut c = lock(core);
        let web = &mut c.ui.web;
        match act {
            Act::On(on) => web.on = on,
            Act::Wifi(on) => web.wifi = on,
            Act::Renew => web.key.clear(),
            Act::Copy | Act::Open => {
                let (web, wifi) = (web.clone(), web.wifi);
                drop(c);
                let link = |ip: Ipv4Addr| format!("{}#{}", address(ip, web.port), web.key);
                if act == Act::Open {
                    return crate::android::open_url(&link(Ipv4Addr::LOCALHOST));
                }
                let ip = addresses().first().copied().filter(|_| wifi).unwrap_or(Ipv4Addr::LOCALHOST);
                return crate::android::set_clipboard(&link(ip));
            }
        }
    }
    apply(core);
}

pub fn address(ip: Ipv4Addr, port: u16) -> String {
    format!("http://{ip}:{port}/")
}

/// Запускает сервер, если он включён и ещё не работает.
pub fn start(core: &Shared) {
    let needed = {
        let c = lock(core);
        c.ui.web.on && c.remote.server.is_none()
    };
    if needed {
        apply(core);
    }
}

/// Приводит сервер к настройкам. Открытые страницы при этом отключаются.
fn apply(core: &Shared) {
    let old = lock(core).remote.server.take();
    if let Some(old) = old {
        old.stop();
    }
    let mut error = String::new();
    let settings = {
        let mut c = lock(core);
        for s in c.sessions.iter_mut() {
            s.held = None;
        }
        if c.ui.web.on && c.ui.web.key.is_empty() {
            if let Err(e) = c.ui.web.renew() {
                error = e.to_string();
            }
        }
        c.ui.web.clone()
    };
    let mut server = None;
    if settings.on && error.is_empty() {
        match Server::start(core, settings) {
            Ok(s) => server = Some(s),
            Err(e) => error = e.to_string(),
        }
    }
    let mut c = lock(core);
    c.remote = Slot { server, error };
    c.save_state();
    c.repaint();
}

/// Адреса телефона в сетях, которые он раздаёт или к которым подключён. Мобильной сети и VPN здесь нет.
pub fn addresses() -> Vec<Ipv4Addr> {
    const LOCAL: [&str; 8] = ["wlan", "ap", "swlan", "softap", "eth", "rndis", "usb", "bt-pan"];
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` отдаёт список, который живёт до `freeifaddrs`. Адрес читается как
    // `sockaddr_in`, только если семейство AF_INET.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut item = list;
        while let Some(i) = item.as_ref() {
            item = i.ifa_next;
            let name = std::ffi::CStr::from_ptr(i.ifa_name).to_string_lossy();
            if i.ifa_addr.is_null() || i32::from((*i.ifa_addr).sa_family) != libc::AF_INET || !LOCAL.iter().any(|l| name.starts_with(l)) {
                continue;
            }
            let address = std::ptr::read_unaligned(i.ifa_addr.cast::<libc::sockaddr_in>());
            found.push(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)));
        }
        libc::freeifaddrs(list);
    }
    found
}

/// Закрывает сеанс. Последний закрыл бы приложение, а с ним и страницу, поэтому вместо него открывается новый.
pub fn close(core: &Shared, id: u64) {
    let last = {
        let c = lock(core);
        c.remote.watched() && c.sessions.session_ids() == [id]
    };
    if last {
        spawn_session_inner(core, 24, 80, true, SessionKind::Default);
    }
    lock(core).close_session(id);
}

// ---- соединения -------------------------------------------------------------------------------

impl Server {
    fn start(core: &Shared, settings: Settings) -> io::Result<Arc<Self>> {
        let ip = if settings.wifi { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
        let listener = TcpListener::bind((ip, settings.port))?;
        let server = Arc::new(Server { settings, listener, hub: Default::default(), changed: Condvar::new(), views: AtomicUsize::new(0) });
        let (own, core) = (server.clone(), core.clone());
        thread::Builder::new().name("web".into()).spawn(move || own.accept(&core))?;
        Ok(server)
    }

    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stop(&self) {
        let mut hub = self.hub();
        hub.stopped = true;
        // SAFETY: дескриптор слушающего сокета жив, пока жив `self`. Вызов будит `accept` и освобождает порт.
        unsafe { libc::shutdown(self.listener.as_raw_fd(), libc::SHUT_RDWR) };
        for stream in hub.streams.values() {
            _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.changed.notify_all();
    }

    fn accept(self: Arc<Self>, core: &Shared) {
        for stream in self.listener.incoming() {
            if self.hub().stopped {
                return;
            }
            let Ok(stream) = stream else {
                // Например, кончились дескрипторы.
                thread::sleep(Duration::from_millis(200));
                continue;
            };
            if !self.welcome(&stream) {
                continue;
            }
            let id = {
                let mut hub = self.hub();
                let Some(copy) = stream.try_clone().ok().filter(|_| !hub.stopped && hub.streams.len() < MAX_CONNECTIONS) else { continue };
                hub.next += 1;
                let id = hub.next;
                hub.streams.insert(id, copy);
                id
            };
            let (server, core) = (self.clone(), core.clone());
            let started = thread::Builder::new().name("web".into()).spawn(move || {
                _ = server.serve(&core, stream);
                server.hub().streams.remove(&id);
            });
            if started.is_err() {
                self.hub().streams.remove(&id);
            }
        }
    }

    /// Сам телефон или соседи по Wi‑Fi. Из мобильной сети не пускаем, даже когда слушаем все адреса.
    fn welcome(&self, stream: &TcpStream) -> bool {
        let (Ok(from), Ok(to)) = (stream.peer_addr(), stream.local_addr()) else { return false };
        let near = |ip: IpAddr| matches!(ip, IpAddr::V4(ip) if addresses().contains(&ip));
        (from.ip().is_loopback() && to.ip().is_loopback()) || (self.settings.wifi && near(to.ip()))
    }

    fn serve(&self, core: &Shared, mut out: TcpStream) -> io::Result<()> {
        out.set_read_timeout(Some(Duration::from_secs(60)))?;
        out.set_write_timeout(Some(Duration::from_secs(20)))?;
        out.set_nodelay(true)?;
        let mut input = BufReader::new(out.try_clone()?);
        const TEXT: &str = "text/plain; charset=utf-8";
        while let Some(request) = http::read(&mut input)? {
            if !request.is_ours() {
                return http::reply(&mut out, "403 Forbidden", TEXT, b"address");
            }
            let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
            let file: Option<(&str, &[u8])> = match path {
                "/" => Some(("text/html; charset=utf-8", include_bytes!("remote/page.html"))),
                "/page.js" => Some(("text/javascript; charset=utf-8", include_bytes!("remote/page.js"))),
                "/page.css" => Some(("text/css; charset=utf-8", include_bytes!("remote/page.css"))),
                _ => None,
            };
            if let (Some((kind, body)), true, 0) = (file, request.get, request.length) {
                http::reply(&mut out, "200 OK", kind, body)?;
                continue;
            }
            if !self.settings.opens(&request.key) {
                // Подбирать ключ должно быть долго.
                thread::sleep(Duration::from_millis(500));
                return http::reply(&mut out, "401 Unauthorized", TEXT, b"key");
            }
            match (path, request.get) {
                ("/api/stream", true) => return self.stream(core, out, query.strip_prefix("tab=").and_then(|t| t.parse().ok())),
                ("/font", true) => {
                    let font = lock(core).config.custom_font.clone();
                    match font {
                        Some(font) => http::reply(&mut out, "200 OK", "font/ttf", &font)?,
                        None => http::reply(&mut out, "404 Not Found", TEXT, b"")?,
                    }
                }
                ("/api/do", false) => match serde_json::from_slice::<Order>(&request.body(&mut input)?) {
                    Ok(order) => http::reply(&mut out, "200 OK", "application/json", self.obey(core, order).to_string().as_bytes())?,
                    Err(e) => return http::reply(&mut out, "400 Bad Request", TEXT, e.to_string().as_bytes()),
                },
                _ => return http::reply(&mut out, "404 Not Found", TEXT, b""),
            }
        }
        Ok(())
    }

    /// Держит страницу в курсе, пока её не закроют.
    fn stream(&self, core: &Shared, mut out: TcpStream, tab: Option<u64>) -> io::Result<()> {
        http::open(&mut out)?;
        let id = {
            let c = lock(core);
            let tab = tab.or_else(|| c.sessions.active().map(|s| s.id)).unwrap_or(0);
            let mut hub = self.hub();
            hub.next += 1;
            let id = hub.next;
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

    fn feed(&self, core: &Shared, out: &mut TcpStream, id: u64) -> io::Result<()> {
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
        let _p = crate::prof::scope("web.news");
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
                let home = c.home.clone();
                c.sessions.iter_mut().for_each(|s| s.describe(&home));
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

/// Закрыл ли собеседник соединение. Страница по потоку ничего не присылает.
fn gone(stream: &TcpStream) -> bool {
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

// ---- команды страницы -------------------------------------------------------------------------

#[derive(Deserialize)]
struct Order {
    view: u64,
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
    /// Страницу закрывают.
    Bye,
}

/// Занимает размер сеанса: пока печатают в браузере, терминал шириной с его окно.
fn claim(s: &mut Session, id: u64, size: Option<(u16, u16)>) {
    if let Some((rows, cols)) = size.filter(|_| s.window.is_none()) {
        s.held = Some(id);
        s.resize(rows, cols);
    }
}

/// Возвращает телефону сеансы, размер которых держала эта страница.
fn release(c: &mut Core, id: u64) {
    c.sessions.iter_mut().filter(|s| s.held == Some(id)).for_each(|s| s.held = None);
}

impl Server {
    fn obey(&self, core: &Shared, order: Order) -> Value {
        let mut answer = json!({});
        for op in order.all {
            match self.one(core, order.view, op) {
                Some(Ok(value)) => answer = value,
                Some(Err(text)) => return json!({"error": text}),
                None => {}
            }
        }
        answer
    }

    fn one(&self, core: &Shared, id: u64, op: Op) -> Option<Result<Value, String>> {
        let refuse = |text: &str| Some(Err(text.to_string()));
        let (tab, size, offset) = {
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

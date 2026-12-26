//! Страница на HTML и CSS: рисует документ `rakit` средствами GPUI и передаёт
//! ему касания и клавиши. Файлы лежат в `~/.config/god-termux/rakit`, без них
//! показывается встроенный пример.
use crate::i18n::tr;
use crate::pages::{PageCmd, PageSink};
use gpui::*;
use crate::rakit_view::{self, Slot, View};
use rakit::{
    expr::Value,
    fonts::FileFonts,
    input::Key,
    nav::Dir,
    ui::{DocId, Ui},
};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

const HTML: &str = include_str!("rakit_demo/index.html");
const CSS: &str = include_str!("rakit_demo/style.css");

/// Ввод приходит из потока Android и ждёт ближайшего кадра.
enum Event {
    Text(String),
    Key { code: i32, ch: Option<char>, ctrl: bool, shift: bool },
}
static QUEUE: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// Что приложение сообщает странице.
#[derive(Clone, Copy, PartialEq)]
pub struct Info {
    pub sessions: usize,
    pub font_size: f32,
    pub dark: bool,
}

pub(crate) struct State {
    view: View,
    doc: Option<DocId>,
    info: Option<Info>,
    errors: Vec<String>,
    /// Пробовали ли прочесть страницу после последней правки файлов.
    tried: bool,
    /// Было ли поле с фокусом в прошлом кадре.
    typing: bool,
    /// Что показано в шапке.
    told: (bool, Vec<String>),
}
impl std::ops::Deref for State {
    type Target = View;
    fn deref(&self) -> &View {
        &self.view
    }
}
impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut View {
        &mut self.view
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn dir() -> PathBuf {
    PathBuf::from(&crate::paths::paths().home).join(".config/god-termux/rakit")
}
fn load(path: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(path).or_else(|e| match path.rsplit('/').next() {
        // Своей страницы нет: обе части берутся из примера.
        Some("index.html") if !dir().join("index.html").exists() => Ok(HTML.into()),
        Some("style.css") if !dir().join("index.html").exists() => Ok(CSS.into()),
        _ => Err(e),
    })
}
/// Кладёт пример в папку страницы, не трогая то, что там уже есть.
fn create_files() -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir())?;
    // Страница пишется последней: по ней видно, что папка готова.
    for (name, text) in [("style.css", CSS), ("index.html", HTML)] {
        match std::fs::File::create_new(dir().join(name)) {
            Ok(mut f) => f.write_all(text.as_bytes())?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn text(text: &str) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(Event::Text(text.into()));
    }
}
/// `false`, если клавиша странице не нужна.
pub fn hardware_key(code: i32, unicode: i32, ctrl: bool, shift: bool) -> bool {
    let ch = u32::try_from(unicode).ok().and_then(char::from_u32).filter(|c| *c != '\0');
    let known = ch.is_some() || matches!(code, 4 | 19..=23 | 61 | 62 | 66 | 67 | 96 | 97 | 111 | 112 | 122 | 123 | 160);
    if known {
        if let Ok(mut q) = QUEUE.lock() {
            q.push(Event::Key { code, ch, ctrl, shift });
        }
    }
    known
}

impl State {
    fn new() -> State {
        let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
        ui.set_loader(Box::new(load));
        ui.set_default_font("sans-serif");
        ui.set("app", "level", 40.0);
        // Вечная анимация не даёт экрану отдыхать, поэтому включается вручную.
        ui.set("app", "motion", false);
        ui.set("app", "command", "uname -a");
        ui.set("app", "path", dir().to_string_lossy().as_ref());
        let list = ["pkg", "arch", "adb", "wayland", "gpu", "макросы", "сеансы"].map(Value::from);
        ui.set("app", "list", Value::List(Arc::new(list.into())));
        State { view: View::new(ui), doc: None, info: None, errors: vec![], tried: false, typing: false, told: Default::default() }
    }

    fn key(&mut self, code: i32, ch: Option<char>, ctrl: bool, shift: bool) -> Vec<Order> {
        let ui = &mut self.ui;
        let field = ui.focused_field().is_some();
        let pick = |plain: Key, select: Key| if shift { select } else { plain };
        match (code, ch) {
            (_, Some('a' | 'A')) if ctrl => drop(ui.key(Key::SelectAll)),
            (_, Some(c @ ('c' | 'C' | 'x' | 'X'))) if ctrl => {
                copy(ui);
                if field && c.eq_ignore_ascii_case(&'x') && ui.has_selected_text() {
                    ui.key(Key::Delete);
                }
            }
            (_, Some('v' | 'V')) if ctrl => drop(ui.text_input(&crate::android::get_clipboard())),
            (21, _) if field => drop(ui.key(pick(Key::Left, Key::SelectLeft))),
            (22, _) if field => drop(ui.key(pick(Key::Right, Key::SelectRight))),
            (122, _) => drop(ui.key(pick(Key::Home, Key::SelectHome))),
            (123, _) => drop(ui.key(pick(Key::End, Key::SelectEnd))),
            (67, _) => drop(ui.key(Key::Backspace)),
            (112, _) => drop(ui.key(Key::Delete)),
            (19, _) => drop(ui.navigate(Dir::Up)),
            (20, _) => drop(ui.navigate(Dir::Down)),
            (21, _) => drop(ui.navigate(Dir::Left)),
            (22, _) => drop(ui.navigate(Dir::Right)),
            (61, _) => drop(ui.navigate_order(!shift)),
            (111, _) => drop(ui.back()),
            // «Назад» системы и геймпада: если странице она не нужна, то закрывает её.
            (4 | 97, _) => {
                if !ui.back() {
                    return vec![Order::Close];
                }
            }
            (66 | 160, _) if field => drop(ui.key(Key::Enter)),
            (23 | 96, _) => press(ui),
            (66 | 62 | 160, _) if !field => press(ui),
            (_, Some(c)) if !ctrl => drop(ui.text_input(c.encode_utf8(&mut [0; 4]))),
            _ => {}
        }
        vec![]
    }
    fn typed(&mut self, text: &str) {
        // Enter и пробел обычной клавиатуры приходят текстом. Без поля они
        // нажимают то, что в фокусе.
        if self.ui.focused_field().is_none() {
            if matches!(text, "\n" | "\r" | "\r\n" | " ") {
                press(&mut self.ui);
            }
            return;
        }
        let text = &text.replace("\r\n", "\n");
        for part in text.split_inclusive(['\u{8}', '\u{7f}', '\n', '\r']) {
            let plain = part.trim_end_matches(['\u{8}', '\u{7f}', '\n', '\r']);
            if !plain.is_empty() {
                self.ui.text_input(plain);
            }
            match part[plain.len()..].chars().next() {
                Some('\u{8}' | '\u{7f}') => drop(self.ui.key(Key::Backspace)),
                Some(_) => drop(self.ui.key(Key::Enter)),
                None => {}
            }
        }
    }

    /// Перечитывает то, что изменилось в папке страницы.
    fn reload(&mut self) {
        self.tried = false;
        if self.doc.is_none() {
            self.errors.clear();
            return;
        }
        self.ui.forget_images();
        if !self.ui.load_language(&dir().join("lang.txt").to_string_lossy()) {
            self.ui.clear_localize();
        }
        if self.ui.check_files() {
            self.errors.clear();
        }
        // О картинках сообщается заново, об остальном только после чтения.
        self.errors.retain(|e| !e.contains("cannot read the image"));
        self.redraw();
    }

    /// Двигает время и готовит кадр размером `size`.
    fn frame(&mut self, size: Size<Pixels>, k: f32, info: Info) -> Vec<Order> {
        if RELOAD.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.reload();
        }
        // Экран и данные известны до чтения файла, иначе страница
        // раскладывается дважды: сначала для чужого размера.
        let resized = self.resize(size, k);
        if self.info != Some(info) {
            self.info = Some(info);
            self.ui.set("app", "sessions", info.sessions as f64);
            self.ui.set("app", "font_size", info.font_size as f64);
            self.ui.set("app", "dark", info.dark);
        }
        if self.doc.is_none() && !std::mem::replace(&mut self.tried, true) {
            self.ui.load_language(&dir().join("lang.txt").to_string_lossy());
            self.doc = self.ui.load(&dir().join("index.html").to_string_lossy());
        }
        let mut orders = Vec::new();
        for e in QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default() {
            match e {
                Event::Text(t) => self.typed(&t),
                Event::Key { code, ch, ctrl, shift } => orders.extend(self.key(code, ch, ctrl, shift)),
            }
        }
        if self.long_press() {
            crate::jni_bridge::haptic(1);
            if self.ui.over_field() && self.ui.focused_field().is_some() {
                orders.push(Order::Keyboard(true));
            }
        }
        let changed = self.advance() | resized;
        if resized {
            // Клавиатура могла закрыть поле, в котором печатают.
            if let Some(e) = self.ui.focused_element() {
                self.ui.show(e);
                self.ui.update(0.0);
            }
        }
        for a in self.ui.take_actions() {
            let arg = a.args.first().map(|v| v.to_string()).unwrap_or_default();
            match &*a.name {
                "run" => orders.push(Order::Run(arg)),
                "settings" => orders.push(Order::Settings),
                "close" => orders.push(Order::Close),
                "copy" => crate::android::set_clipboard(&arg),
                "toast" => crate::jni_bridge::toast(&arg),
                "create" => {
                    let text = match create_files() {
                        Ok(()) => trf!("Файлы лежат в {}", "The files are in {}", dir().display()),
                        Err(e) => trf!("Не удалось создать файлы: {e}", "Could not create the files: {e}"),
                    };
                    crate::jni_bridge::toast(&text);
                }
                other => self.report(trf!("неизвестная функция {other}()", "unknown function {other}()")),
            }
        }
        self.ui.take_events();
        self.ui.take_sounds();
        for d in self.ui.take_diagnostics() {
            log::warn!("rakit: {d}");
            self.report(d.to_string());
        }
        // Поле с фокусом исчезло со страницы: печатать больше некуда.
        let typing = self.ui.focused_field().is_some();
        if std::mem::replace(&mut self.typing, typing) && !typing {
            orders.push(Order::Keyboard(false));
        }
        let extra = self.errors.len().saturating_sub(3);
        self.errors.drain(..extra);
        self.compose(changed);
        orders
    }
    fn report(&mut self, text: String) {
        if !self.errors.contains(&text) {
            self.errors.push(text);
        }
    }
    /// Что показывает шапка: есть ли выделение и какие ошибки.
    fn head(&self) -> (bool, Vec<String>) {
        (self.ui.has_selected_text(), self.errors.clone())
    }
}

/// Кнопка с фокусом нажата и отпущена.
fn press(ui: &mut Ui) {
    ui.accept(true);
    ui.accept(false);
}

/// Просьбы страницы к приложению.
enum Order {
    Run(String),
    Settings,
    Close,
    Keyboard(bool),
}

fn copy(ui: &Ui) {
    let text = ui.selected_text();
    if !text.is_empty() {
        crate::android::set_clipboard(&text);
        crate::jni_bridge::toast(tr("Скопировано", "Copied"));
    }
}

/// Состояние страницы для проверок: документ и его место в окне.
#[cfg(test)]
pub fn probe<T>(f: impl FnOnce(&mut Ui, DocId, Point<Pixels>) -> T) -> T {
    with(|s| f(&mut s.view.ui, s.doc.expect("страница загружена"), s.view.at)).expect("страница открыта")
}

/// Сколько команд отдали кнопки страницы.
#[cfg(test)]
pub static ORDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Открывает для проверки страницу из строки вместо файлов.
#[cfg(test)]
pub fn open(own: Option<(String, String)>) {
    let mut s = State::new();
    if let Some((html, css)) = own {
        s.ui.set_loader(Box::new(move |p| Ok(if p.ends_with(".html") { &html } else { &css }.clone().into())));
    }
    STATE.with(|old| *old.borrow_mut() = Some(s));
}
/// Заказан ли кадр ради новой шапки.
#[cfg(test)]
pub static STALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
pub fn told() -> (bool, Vec<String>) {
    with(|s| s.told.clone()).unwrap()
}
/// Для замеров: сколько плиток живёт, сколько нарисовано в этом кадре и нужен ли следующий.
#[cfg(test)]
pub fn load_now() -> (usize, usize, bool) {
    with(|s| {
        // В замерах таймеры GPUI не идут: их заменяют часы.
        s.asleep = s.asleep.filter(|a| std::time::Instant::now() < a.0);
        (s.tiles.len(), std::mem::take(&mut s.tiles.fresh), s.asleep.is_none() && (s.ui.animating() || s.hold.is_some()))
    })
    .unwrap()
}

#[cfg(test)]
pub fn awake() -> bool {
    with(|s| s.asleep.is_none()).unwrap()
}

pub(crate) fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

pub fn free(window: &mut Window, cx: &mut App) {
    rakit_view::free(Slot::Page, window, cx);
}

/// Будит страницу, чтобы она заметила правку своих файлов.
pub fn watch(core: crate::Shared) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ON: AtomicBool = AtomicBool::new(false);
    // Файлы могли измениться, пока страница была закрыта.
    RELOAD.store(true, Ordering::Relaxed);
    if ON.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let stamp = || {
            // Картинки и стили бывают и во вложенных папках.
            let (mut all, mut dirs) = (vec![], vec![(dir(), 0)]);
            while let Some((d, depth)) = dirs.pop() {
                for e in std::fs::read_dir(d).into_iter().flatten().flatten().take(1000 - all.len().min(1000)) {
                    let Ok(m) = e.metadata() else { continue };
                    if m.is_dir() && depth < 4 {
                        dirs.push((e.path(), depth + 1));
                    }
                    all.push((e.path(), m.modified().ok(), m.len()));
                }
            }
            all.sort();
            all
        };
        let mut old = stamp();
        while crate::lock(&core).pages.kind == Some(crate::pages::PageKind::Rakit) {
            std::thread::sleep(Duration::from_millis(400));
            let now = stamp();
            if now != old {
                old = now;
                RELOAD.store(true, Ordering::Relaxed);
                crate::lock(&core).repaint();
            }
        }
        ON.store(false, Ordering::Relaxed);
    });
}
static RELOAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Цвета шапки приходят от остальных страниц.
pub struct Look {
    pub bg: Hsla,
    pub text: Hsla,
    pub accent: Hsla,
    pub err: Hsla,
}

pub fn render(look: Look, info: Info, top: Pixels, bottom: Pixels, on: PageSink) -> AnyElement {
    STATE.with(|s| {
        s.borrow_mut().get_or_insert_with(State::new);
    });
    let (picked, errors) = with(|s| {
        s.told = s.head();
        s.told.clone()
    })
    .unwrap_or_default();
    let link = |id: &'static str, text: &'static str| {
        div().id(id).whitespace_nowrap().px(px(8.0)).py(px(8.0)).text_size(px(15.0)).font_weight(FontWeight::BOLD).text_color(look.accent).child(text)
    };
    let close = on.clone();
    let head = div()
        .pt(top + px(4.0))
        .px(px(8.0))
        .flex()
        .justify_between()
        .child(link("rakit-back", tr("‹ Назад", "‹ Back")).on_click(move |_: &ClickEvent, w, cx| {
            free(w, cx);
            close(PageCmd::Close, w, cx);
        }))
        .children(picked.then(|| {
            link("rakit-copy", tr("Копировать", "Copy")).on_click(|_: &ClickEvent, w, _| {
                with(|s| {
                    copy(&s.ui);
                    s.ui.clear_selection();
                });
                w.refresh();
            })
        }));
    let sink = on.clone();
    let field = on.clone();
    let typing = Rc::new(move |on: bool, window: &mut Window, cx: &mut App| match on {
        true => field(PageCmd::FocusField, window, cx),
        false => gpui_mobile::hide_keyboard(),
    });
    let body = rakit_view::surface(Slot::Page, typing, move |size, k, window, cx| {
        let (orders, stale) = with(|s| {
            let orders = s.frame(size, k, info);
            (orders, s.told != s.head())
        })
        .unwrap_or_default();
        #[cfg(test)]
        STALE.store(stale, std::sync::atomic::Ordering::Relaxed);
        #[cfg(test)]
        ORDERS.fetch_add(orders.len(), std::sync::atomic::Ordering::Relaxed);
        if !orders.is_empty() {
            window.defer(cx, move |window, cx| {
                for o in orders {
                    // Второе «Назад» до кадра закрыло бы и страницу под этой.
                    let last = matches!(o, Order::Close);
                    let cmd = match o {
                        Order::Run(c) => PageCmd::RunCommand(c),
                        Order::Settings => PageCmd::OpenMod(crate::pages::PageKind::Settings),
                        Order::Close => PageCmd::Close,
                        Order::Keyboard(true) => PageCmd::FocusField,
                        Order::Keyboard(false) => {
                            gpui_mobile::hide_keyboard();
                            continue;
                        }
                    };
                    sink(cmd, window, cx);
                    if last {
                        break;
                    }
                }
            });
        }
        // Шапка собрана до кадра и ещё не знает про новую ошибку.
        stale
    })
    .flex_1()
    .min_h_0()
    .w_full();
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .pb(bottom)
        .bg(look.bg)
        .text_color(look.text)
        .flex()
        .flex_col()
        .occlude()
        .child(head)
        .children(errors.into_iter().map(|e| div().px(px(16.0)).pb(px(4.0)).text_size(px(12.0)).text_color(look.err).child(e)))
        .child(body)
        .into_any_element()
}

//! Страница на HTML и CSS: рисует документ `rakit` средствами GPUI и передаёт
//! ему касания и клавиши. Файлы лежат в `~/.config/god-termux/rakit`, без них
//! показывается встроенный пример.
use crate::i18n::tr;
use crate::pages::{PageCmd, PageSink};
use gpui::*;
use rakit::{
    expr::Value,
    fonts::FileFonts,
    input::{Button, Key},
    layout::R,
    nav::Dir,
    tiles::{Op, Tiles},
    ui::{DocId, Ui},
    value::Rgba as Color,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const HOLD: Duration = Duration::from_millis(500);
const SLOP: f32 = 10.0;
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

struct State {
    ui: Ui,
    doc: Option<DocId>,
    tiles: Tiles<Arc<RenderImage>>,
    ops: Vec<Op<Arc<RenderImage>>>,
    last: Instant,
    /// Касание: начало и место, пока оно не стало протяжкой.
    hold: Option<(Instant, Point<Pixels>)>,
    info: Option<Info>,
    errors: Vec<String>,
    /// Где страница стоит в окне.
    at: Point<Pixels>,
    /// Сколько кадров подряд анимация ничего не меняет на экране.
    still: u32,
    /// До какого времени страница ждёт таймер вместо следующего кадра.
    asleep: Option<(Instant, u64)>,
    naps: u64,
    /// Пробовали ли прочесть страницу после последней правки файлов.
    tried: bool,
    /// Было ли поле с фокусом в прошлом кадре.
    typing: bool,
    /// Что показано в шапке.
    told: (bool, Vec<String>),
    /// Когда кадр менялся, ждёт ли уборка своего часа и есть ли что убирать.
    drawn: Instant,
    sweeping: bool,
    spare: bool,
}

/// Анимацию за краем экрана страница проверяет редко, а не каждый кадр.
const STILL: u32 = 10;
const NAP: Duration = Duration::from_millis(100);
/// Столько страница стоит, прежде чем убрать лишние плитки.
const REST: Duration = Duration::from_millis(900);
/// Бесконечной анимации хватает 60 кадров в секунду. Меньше 16 мс, чтобы
/// успеть к своему кадру экрана.
const CALM: Duration = Duration::from_millis(12);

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
        State { ui, doc: None, tiles: Tiles::default(), ops: vec![], last: Instant::now(), hold: None, info: None, errors: vec![], at: Point::default(), still: 0, asleep: None, naps: 0, tried: false, typing: false, told: Default::default(), drawn: Instant::now(), sweeping: false, spare: false }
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
        self.tiles.clear();
        self.ops.clear();
    }

    /// Двигает время и готовит кадр размером `size`.
    fn frame(&mut self, size: Size<Pixels>, k: f32, info: Info) -> Vec<Order> {
        if RELOAD.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.reload();
        }
        // Экран и данные известны до чтения файла, иначе страница
        // раскладывается дважды: сначала для чужого размера.
        let (w, h) = (size.width.as_f32(), size.height.as_f32());
        let old = self.ui.viewport();
        let resized = (old.width, old.height, old.ratio) != (w, h, k);
        self.ui.set_viewport(w, h, k);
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
        if self.hold.is_some_and(|h| h.0.elapsed() >= HOLD) {
            self.hold = None;
            self.ui.set_pointer(1, true);
            if self.ui.long_press() {
                crate::jni_bridge::haptic(1);
                if self.ui.over_field() && self.ui.focused_field().is_some() {
                    orders.push(Order::Keyboard(true));
                }
            }
        }
        // После простоя время не прыгает.
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        let mut changed = self.ui.update(dt) | resized;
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
        changed |= self.ops.is_empty();
        if changed {
            // Клавиатура меняет только высоту, плитки от неё не зависят.
            if old.ratio != k {
                self.tiles.clear();
            }
            let ops = self.ui.compose(&mut self.tiles, &mut image);
            let idle = ops == self.ops && self.ui.animating() && !self.ui.moving_by_hand();
            self.still = if idle { self.still + 1 } else { 0 };
            self.ops = ops;
            (self.drawn, self.spare) = (Instant::now(), true);
        }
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
    /// Страница постояла без кадров: плитки, которых не видно, больше не
    /// нужны. `None`, если ждать надо ещё.
    fn sweep(&mut self) -> Option<Vec<Arc<RenderImage>>> {
        if self.drawn.elapsed() < REST && !self.ui.animating() {
            return None;
        }
        self.sweeping = false;
        if self.ui.animating() {
            return Some(vec![]);
        }
        self.spare = false;
        self.tiles.trim();
        Some(self.tiles.take_gone())
    }
}

/// Кнопка с фокусом нажата и отпущена.
fn press(ui: &mut Ui) {
    ui.accept(true);
    ui.accept(false);
}

impl State {
    /// Номер нового таймера, если он нужен. Второй рядом с первым не ставится,
    /// иначе кадры пойдут вдвое чаще. Потерянный таймер ждут недолго.
    fn sleep(&mut self, nap: Duration) -> Option<u64> {
        const LOST: Duration = Duration::from_millis(500);
        let now = Instant::now();
        if self.asleep.is_some_and(|(t, _)| now < t + LOST && t <= now + nap) {
            return None;
        }
        self.naps += 1;
        self.asleep = Some((now + nap, self.naps));
        Some(self.naps)
    }
    /// Сработал таймер. Заменённый другим ничего не делает.
    fn wake(&mut self, id: u64) -> bool {
        let mine = self.asleep.is_some_and(|a| a.1 == id);
        if mine {
            self.asleep = None;
        }
        mine
    }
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

/// Плитка в виде, который ждёт GPUI: BGRA без умножения на прозрачность.
fn image(pix: rakit::raster::Pixmap) -> Arc<RenderImage> {
    let (w, h) = (pix.width(), pix.height());
    let mut data = pix.take();
    for p in data.chunks_exact_mut(4) {
        p.swap(0, 2);
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(w, h, data).unwrap_or_default();
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

fn color(c: Color) -> Hsla {
    Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into()
}

fn paint(s: &mut State, at: Point<Pixels>, window: &mut Window) {
    let place = |r: &R| Bounds { origin: point(at.x + px(r.x), at.y + px(r.y)), size: size(px(r.w), px(r.h)) };
    for op in &s.ops {
        let mask = match op {
            Op::Quad { mask, .. } | Op::Tile { mask, .. } => ContentMask { bounds: place(mask) },
        };
        window.with_content_mask(Some(mask), |window| match op {
            Op::Quad { rect, radii, color: fill, borders, border, .. } => window.paint_quad(quad(
                place(rect),
                Corners { top_left: px(radii[0]), top_right: px(radii[1]), bottom_right: px(radii[2]), bottom_left: px(radii[3]) },
                color(*fill),
                Edges { top: px(borders[0]), right: px(borders[1]), bottom: px(borders[2]), left: px(borders[3]) },
                color(*border),
                BorderStyle::Solid,
            )),
            Op::Tile { rect, image, .. } => {
                let b = place(rect);
                if let Err(e) = window.paint_image(b, b, Corners::default(), image.clone(), 0, false) {
                    log::warn!("rakit: {e}");
                }
            }
        });
    }
}

/// Состояние страницы для проверок: документ и его место в окне.
#[cfg(test)]
pub fn probe<T>(f: impl FnOnce(&mut Ui, DocId, Point<Pixels>) -> T) -> T {
    with(|s| f(&mut s.ui, s.doc.expect("страница загружена"), s.at)).expect("страница открыта")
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
        s.asleep = s.asleep.filter(|a| Instant::now() < a.0);
        (s.tiles.len(), std::mem::take(&mut s.tiles.fresh), s.asleep.is_none() && (s.ui.animating() || s.hold.is_some()))
    })
    .unwrap()
}

#[cfg(test)]
pub fn awake() -> bool {
    with(|s| s.asleep.is_none()).unwrap()
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn listen(hitbox: Hitbox, at: Point<Pixels>, on: PageSink, window: &mut Window) {
    let local = move |p: Point<Pixels>| ((p.x - at.x).as_f32(), (p.y - at.y).as_f32());
    let area = hitbox.clone();
    window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let held = with(|s| s.ui.pointer_held(1)).unwrap_or(false);
        if ev.phase == TouchPhase::Started {
            if window.default_prevented() || !area.is_hovered(window) {
                return;
            }
            window.prevent_default();
        } else if !held {
            return;
        }
        cx.stop_propagation();
        let (x, y) = local(ev.position);
        let typing = with(|s| {
            s.ui.set_pointer(1, true);
            match ev.phase {
                TouchPhase::Started => {
                    s.ui.pointer_move(x, y);
                    s.ui.pointer_button(Button::Primary, true);
                    s.hold = Some((Instant::now(), ev.position));
                    None
                }
                TouchPhase::Moved => {
                    s.ui.pointer_move(x, y);
                    let far = |p: Point<Pixels>| (p.x - ev.position.x).as_f32().hypot((p.y - ev.position.y).as_f32()) > SLOP;
                    s.hold = s.hold.filter(|h| !far(h.1));
                    None
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    let before = s.ui.focused_field().is_some();
                    let tap = s.hold.take().is_some();
                    if ev.phase == TouchPhase::Ended {
                        s.ui.pointer_move(x, y);
                        s.ui.pointer_button(Button::Primary, false);
                    } else {
                        s.ui.pointer_cancel();
                    }
                    let now = s.ui.focused_field().is_some();
                    (now != before || (now && tap)).then_some(now)
                }
            }
        })
        .flatten();
        match typing {
            Some(true) => on(PageCmd::FocusField, window, cx),
            Some(false) => gpui_mobile::hide_keyboard(),
            None => {}
        }
        window.refresh();
    });
    let area = hitbox.clone();
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            let d = ev.delta.pixel_delta(px(20.0));
            let (x, y) = local(ev.position);
            with(|s| {
                s.ui.set_pointer(0, false);
                s.ui.pointer_move(x, y);
                s.ui.wheel(-d.x.as_f32(), -d.y.as_f32());
            });
            cx.stop_propagation();
            window.refresh();
        }
    });
    let mouse = move |p: Point<Pixels>, press: Option<(MouseButton, bool, usize)>, window: &mut Window| {
        let (x, y) = local(p);
        with(|s| {
            s.ui.set_pointer(0, false);
            s.ui.pointer_move(x, y);
            let Some((button, down, count)) = press else { return };
            let button = match button {
                MouseButton::Left => Button::Primary,
                MouseButton::Right => Button::Secondary,
                MouseButton::Middle => Button::Middle,
                _ => return,
            };
            s.ui.pointer_clicks(button, down, count as u32);
        });
        window.refresh();
    };
    let area = hitbox.clone();
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            mouse(ev.position, Some((ev.button, true, ev.click_count)), window);
        }
    });
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && with(|s| s.ui.pointer_held(0)).unwrap_or(false) {
            mouse(ev.position, Some((ev.button, false, ev.click_count)), window);
        }
    });
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && (hitbox.is_hovered(window) || with(|s| s.ui.pointer_held(0)).unwrap_or(false)) {
            mouse(ev.position, None, window);
        }
    });
}

/// Плитки занимают видеопамять, закрытой странице они не нужны.
pub fn free(window: &mut Window, cx: &mut App) {
    let gone = with(|s| {
        s.hold = None;
        // Отпускание пальца до закрытой страницы не дойдёт.
        for n in 0..2 {
            if s.ui.pointer_held(n) {
                s.ui.set_pointer(n, n == 1);
                s.ui.pointer_cancel();
            }
        }
        if s.tiles.is_empty() {
            return vec![];
        }
        s.ops.clear();
        s.tiles.clear();
        s.tiles.take_gone()
    });
    gone.into_iter().flatten().for_each(|i| cx.drop_image(i, Some(window)));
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
    let body = canvas(
        move |bounds, window, cx| {
            let k = window.scale_factor();
            let (orders, gone, more, nap, stale, sweep) = with(|s| {
                let orders = s.frame(bounds.size, k, info);
                let nap = if s.hold.is_some() || s.ui.moving_by_hand() {
                    None
                } else if s.still >= STILL {
                    Some(NAP)
                } else {
                    s.ui.only_endless().then_some(CALM)
                };
                let more = s.ui.animating() || s.hold.is_some();
                let sweep = !more && s.spare && !std::mem::replace(&mut s.sweeping, true);
                (orders, s.tiles.take_gone(), more, nap, s.told != s.head(), sweep)
            })
            .unwrap_or_default();
            gone.into_iter().for_each(|i| cx.drop_image(i, Some(window)));
            if sweep {
                window
                    .spawn(cx, async move |cx| loop {
                        cx.background_executor().timer(REST).await;
                        if let Some(gone) = with(|s| s.sweep()).unwrap_or(Some(vec![])) {
                            let _ = cx.update(|window, cx| gone.into_iter().for_each(|i| cx.drop_image(i, Some(window))));
                            break;
                        }
                    })
                    .detach();
            }
            // Шапка собрана до кадра и ещё не знает про новую ошибку.
            if stale {
                window.request_animation_frame();
            }
            if let (true, None) = (more, nap) {
                window.request_animation_frame();
            } else if let (true, Some(nap)) = (more, nap) {
                if let Some(id) = with(|s| s.sleep(nap)).flatten() {
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(nap).await;
                            if with(|s| s.wake(id)).unwrap_or(false) {
                                let _ = cx.update(|window, _| window.refresh());
                            }
                        })
                        .detach();
                }
            }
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
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        },
        move |bounds, hitbox, window, _| {
            let k = window.scale_factor();
            let fit = |v: Pixels| px((v.as_f32() * k).round() / k);
            let at = point(fit(bounds.origin.x), fit(bounds.origin.y));
            with(|s| {
                s.at = at;
                paint(s, at, window);
            });
            listen(hitbox, at, on, window);
        },
    )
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

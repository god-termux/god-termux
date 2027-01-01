//! Вид редактора макросов: блоки-пазлы, которые защёлкиваются друг в друга.
use crate::i18n::tr;
use crate::{
    draft_field::{self, DraftCommand, Look},
    icons::{icon_chevron_left, icon_control, Control},
    macro_editor::{depths, span, Action as A, Carry, Editor, Field, Kind, Page, Row, Sheet},
    macros::{self, Book, Mode, MAX_DELAY, MAX_REPEAT},
    theme::{argb, ThemePalette},
    ui_chrome::{CommandSink, UiCommand},
};
use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, Bounds, Div, FontWeight, HitboxBehavior, Hsla, LongPressEvent,
    PathBuilder, Pixels, Point, ScrollHandle, SharedString, Stateful, TouchDragEvent, TouchPhase,
};
use serde_json::Value;
use std::{borrow::Cow, cell::{Cell, RefCell}, rc::Rc};

/// То, что живёт между кадрами, но к самому макросу не относится.
#[derive(Default)]
pub struct View {
    pub scroll: ScrollHandle,
    dragging: Rc<Cell<bool>>,
    hand: Rc<Hand>,
    bottom: Cell<Pixels>,
}

/// Палец в редакторе: что он взял и где сейчас.
#[derive(Default)]
struct Hand {
    held: Cell<Option<Held>>,
    /// Отсчёт от угла редактора.
    start: Cell<Point<Pixels>>,
    at: Cell<Point<Pixels>>,
    /// Левый верхний угол блока относительно пальца.
    corner: Cell<Point<Pixels>>,
    over: Cell<Option<usize>>,
    rolling: Cell<bool>,
    /// Где нарисованы блоки набора.
    set: RefCell<Vec<(Kind, Bounds<Pixels>)>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Held {
    /// Палец ещё не сдвинулся: это может быть и нажатие.
    Row(usize),
    New(Kind),
    /// Нижний край повтора.
    End,
    Carried,
}

const GAP: f32 = 2.;
const HAT: f32 = 92.;
const BLOCK: f32 = 46.;
const END: f32 = 26.;
/// Просвет в повторе, пока внутри пусто.
const EMPTY: f32 = 20.;
const CARD: f32 = 70.;
/// Ширина скобки повтора и места, за которое блок тащат.
const ARM: f32 = 14.;
const GRIP: f32 = 40.;
const RADIUS: f32 = 8.;
/// Середина выступа от левого края блока.
const KNOB: f32 = 58.;

/// Цвета приглушённые и одной яркости, текст на них везде почти белый: контраст не ниже 5,5.
const WHITE: u32 = 0xFFF2F3F7;
fn hue(kind: Kind) -> Hsla {
    argb(paint_of(kind))
}
fn paint_of(kind: Kind) -> u32 {
    match kind {
        Kind::Text => 0xFF44607F,
        Kind::Keys => 0xFF63567B,
        Kind::Delay | Kind::Prompt => 0xFF595E68,
        Kind::Repeat => 0xFF7F4E4F,
        Kind::Clip => 0xFF32676D,
        Kind::Call => 0xFF755068,
    }
}
const HAT_COLOR: u32 = 0xFF3E6852;
const PRIMARY: u32 = 0xFF445D8B;

fn kind(step: &Value) -> Option<Kind> {
    Some(match step["t"].as_str().unwrap_or("key") {
        "text" => Kind::Text,
        "key" | "combo" | "hold" => Kind::Keys,
        "delay" => Kind::Delay,
        "prompt" => Kind::Prompt,
        "clip" => Kind::Clip,
        "macro" => Kind::Call,
        "repeat" => Kind::Repeat,
        _ => return None,
    })
}
fn verb(step: &Value) -> &'static str {
    match (kind(step), step["a"].as_str()) {
        (Some(Kind::Keys), Some("down")) => tr("Зажать", "Hold down"),
        (Some(Kind::Keys), Some("up")) => tr("Отпустить", "Release"),
        (Some(k), _) => title(k),
        (None, _) => tr("Неизвестный блок", "Unknown block"),
    }
}
fn title(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => tr("Напечатать", "Type"),
        Kind::Keys => tr("Нажать", "Press"),
        Kind::Delay => tr("Ждать", "Wait"),
        Kind::Repeat => tr("Повторить", "Repeat"),
        Kind::Prompt => tr("Ждать конца команды", "Wait for command to end"),
        Kind::Clip => tr("Вставить буфер", "Paste clipboard"),
        Kind::Call => tr("Выполнить", "Run"),
    }
}
/// Значение блока коротко: `Ctrl+C`, `git pull↵`, `500 мс`.
pub fn value(book: &Book, step: &Value) -> String {
    match kind(step) {
        Some(Kind::Text) => step["s"].as_str().unwrap_or("").replace("\r\n", "↵").replace(['\n', '\r'], "↵"),
        Some(Kind::Keys) => {
            let mods = step["mods"].as_str().unwrap_or("").split('+').filter(|m| !m.is_empty());
            let key = step["k"].as_str().unwrap_or("");
            mods.chain([key]).map(key_name).collect::<Vec<_>>().join("+")
        }
        Some(Kind::Delay) => time(step["ms"].as_u64().unwrap_or(100)),
        Some(Kind::Call) => {
            let target = book.items.iter().find(|b| step["s"] == b.id);
            target.map_or(tr("удалён", "deleted").into(), |b| if b.name.is_empty() { tr("Макрос", "Macro").into() } else { b.name.clone() })
        }
        Some(Kind::Clip) => tr("Буфер", "Clipboard").into(),
        Some(Kind::Prompt) => tr("Конец команды", "Command end").into(),
        Some(Kind::Repeat) | None => String::new(),
    }
}
fn time(ms: u64) -> String {
    match (ms / 1000, ms % 1000) {
        (0, ms) => trf!("{ms} мс", "{ms} ms"),
        (s, 0) => trf!("{s} с", "{s} s"),
        (s, ms) => trf!("{s},{} с", "{s}.{} s", format!("{ms:03}").trim_end_matches('0')),
    }
}
fn times(n: u32) -> &'static str {
    if crate::i18n::english() {
        if n == 1 { "time" } else { "times" }
    } else if matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14) {
        "раза"
    } else {
        "раз"
    }
}
fn key_name(key: &str) -> &str {
    match key {
        "CTRL" => "Ctrl",
        "ALT" => "Alt",
        "SHIFT" => "Shift",
        "ESC" => "Esc",
        "TAB" => "Tab",
        "ENTER" => "Enter",
        "SPACE" => tr("Пробел", "Space"),
        "BACKSPACE" => "⌫",
        "DELETE" => "Del",
        "INSERT" => "Ins",
        "UP" => "↑",
        "DOWN" => "↓",
        "LEFT" => "←",
        "RIGHT" => "→",
        "HOME" => "Home",
        "END" => "End",
        "PGUP" => "PgUp",
        "PGDN" => "PgDn",
        key => key,
    }
}

/// Контур детали пазла.
#[derive(Clone, Copy, Default)]
struct Piece {
    /// Середина выемки сверху и выступа снизу.
    notch: Option<f32>,
    tab: Option<f32>,
    /// Горбик сверху, как у блока запуска.
    hat: bool,
    /// Углы, к которым примыкает скобка повтора, не скругляются.
    square_top: bool,
    square_bottom: bool,
}
impl Piece {
    fn trace(self, pen: &mut PathBuilder, b: Bounds<Pixels>) {
        let (x0, x1) = (b.origin.x.as_f32(), b.right().as_f32());
        let (y0, y1) = (b.origin.y.as_f32() + if self.hat { 12. } else { 0. }, b.bottom().as_f32());
        let at = |x: f32, y: f32| point(px(x), px(y));
        // Замок пазла: узкая шейка и круглая головка вниз от линии `y`.
        let knob = |pen: &mut PathBuilder, c: f32, y: f32, way: f32| {
            let side = |dx: f32, dy: f32| at(c + dx * way, y + dy);
            pen.line_to(side(-10., 0.));
            pen.cubic_bezier_to(side(-5.5, 3.5), side(-4., 0.), side(-4., 1.5));
            pen.cubic_bezier_to(side(5.5, 3.5), side(-11., 10.5), side(11., 10.5));
            pen.cubic_bezier_to(side(10., 0.), side(4., 1.5), side(4., 0.));
        };
        let top = if self.square_top { 0. } else { RADIUS };
        let bottom = if self.square_bottom { 0. } else { RADIUS };
        pen.move_to(at(x0, y0 + top));
        if self.hat {
            pen.line_to(at(x0, y0));
            pen.cubic_bezier_to(at(x0 + 110., y0), at(x0 + 22., y0 - 16.), at(x0 + 88., y0 - 16.));
        } else {
            pen.curve_to(at(x0 + top, y0), at(x0, y0));
        }
        if let Some(c) = self.notch {
            knob(pen, x0 + c, y0, 1.);
        }
        pen.line_to(at(x1 - RADIUS, y0));
        pen.curve_to(at(x1, y0 + RADIUS), at(x1, y0));
        pen.line_to(at(x1, y1 - RADIUS));
        pen.curve_to(at(x1 - RADIUS, y1), at(x1, y1));
        if let Some(c) = self.tab {
            knob(pen, x0 + c, y1, -1.);
        }
        pen.line_to(at(x0 + bottom, y1));
        pen.curve_to(at(x0, y1 - bottom), at(x0, y1));
        pen.close();
    }
    /// Деталь на всю площадь родителя; `line` обводит выбранную.
    fn paint(self, fill: Hsla, line: Option<Hsla>) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let mut pen = PathBuilder::fill();
                self.trace(&mut pen, bounds);
                if let Ok(path) = pen.build() {
                    window.paint_path(path, fill);
                }
                if let Some(line) = line {
                    let mut pen = PathBuilder::stroke(px(2.));
                    self.trace(&mut pen, bounds);
                    if let Ok(path) = pen.build() {
                        window.paint_path(path, line);
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

/// Блок до строки `to`, если палец на высоте `y` уже прошёл её середину.
fn target(heights: &[f32], from: usize, len: usize, y: f32) -> Option<usize> {
    let mut top = 0.;
    let mut found = None;
    for (i, h) in heights.iter().enumerate() {
        let middle = top + h / 2.;
        if i < from && y < middle {
            return Some(i);
        }
        if i >= from + len && y > middle {
            found = Some(i + 1 - len);
        }
        top += h;
    }
    found
}

/// Конец повтора, в котором ещё нет блоков.
fn hollow(rows: &[Row], i: usize) -> bool {
    i > 0 && rows[i] == Row::End && matches!(rows[i - 1], Row::Open(_))
}
fn height(rows: &[Row], i: usize) -> f32 {
    match rows[i] {
        Row::End if hollow(rows, i) => END + EMPTY,
        Row::End => END,
        _ => BLOCK,
    }
}

/// Граница между блоками, ближайшая к верху того, что держат на высоте `y`.
fn slot(heights: &[f32], y: f32) -> usize {
    let mut top = 0.;
    for (i, h) in heights.iter().enumerate() {
        if y < top + h / 2. {
            return i;
        }
        top += h;
    }
    heights.len()
}

/// Прозрачный слой над редактором. Блок берут за левый край, после долгого нажатия,
/// а если прокручивать нечего, то за любое место. Блок из набора берут сразу.
fn carrier(view: &View, rows: &[Row], starts: Vec<f32>, drag: Option<(usize, usize)>, carrying: bool, sink: CommandSink) -> gpui::Canvas<gpui::Hitbox> {
    let heights: Rc<Vec<f32>> = Rc::new((0..rows.len()).map(|i| height(rows, i)).collect());
    let ends: Rc<Vec<bool>> = Rc::new(rows.iter().map(|r| *r == Row::End).collect());
    let (scroll, hand) = (view.scroll.clone(), view.hand.clone());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let owner = window.use_keyed_state("macro-carrier", cx, |_, _| ());
            let send = {
                let sink = sink.clone();
                move |a: A, w: &mut gpui::Window, cx: &mut gpui::App| sink(UiCommand::EditMacros(a), w, cx)
            };
            // Высота точки внутри алгоритма.
            let inside = {
                let scroll = scroll.clone();
                move |y: Pixels| (y - scroll.bounds().origin.y - scroll.offset().y).as_f32() - HAT
            };
            // Что лежит под пальцем.
            let find = {
                let (scroll, hand, heights, inside) = (scroll.clone(), hand.clone(), heights.clone(), inside.clone());
                move |at: Point<Pixels>, long: bool| -> Option<Held> {
                    if let Some((kind, b)) = hand.set.borrow().iter().find(|(_, b)| b.contains(&at)) {
                        hand.corner.set(point(px(-48.), b.origin.y - at.y));
                        return Some(Held::New(*kind));
                    }
                    let area = scroll.bounds();
                    let (x, y) = ((at.x - area.origin.x).as_f32(), inside(at.y));
                    let still = scroll.max_offset().y.as_f32().abs() < 1.;
                    // Справа у блока крестик, он остаётся кнопкой.
                    if !area.contains(&at) || y < 0. || !(long || x < GRIP || still && x < area.size.width.as_f32() - 52.) {
                        return None;
                    }
                    let mut top = 0.;
                    let i = heights.iter().position(|h| {
                        top += h;
                        y < top
                    })?;
                    hand.corner.set(point(px(starts[i] - 8. - x), px(top - heights[i] - y)));
                    Some(Held::Row(i))
                }
            };
            // Куда встанет блок, который несут. Ниже алгоритма начинается набор.
            let over = {
                let (scroll, hand, heights, inside) = (scroll.clone(), hand.clone(), heights.clone(), inside.clone());
                move || {
                    let at = hand.at.get() + bounds.origin;
                    (at.y < scroll.bounds().bottom()).then(|| slot(&heights, inside(at.y + hand.corner.get().y)))
                }
            };
            let lift = {
                let (hand, ends, send) = (hand.clone(), ends.clone(), send.clone());
                move |held: Held, w: &mut gpui::Window, cx: &mut gpui::App| {
                    crate::jni_bridge::haptic(1);
                    let (next, action) = match held {
                        Held::Row(i) if ends[i] => (Held::End, A::Grab(i)),
                        Held::Row(i) => (Held::Carried, A::Lift(i)),
                        Held::New(kind) => (Held::Carried, A::Take(kind)),
                        other => return hand.held.set(Some(other)),
                    };
                    hand.over.set(None);
                    hand.held.set(Some(next));
                    send(action, w, cx);
                }
            };
            let step = {
                let (hand, over, send, lift) = (hand.clone(), over.clone(), send.clone(), lift.clone());
                Rc::new(move |phase: TouchPhase, at: Point<Pixels>, w: &mut gpui::Window, cx: &mut gpui::App| {
                    let Some(held) = hand.held.get() else { return };
                    hand.at.set(at - bounds.origin);
                    let free = matches!(held, Held::Carried | Held::End);
                    match phase {
                        TouchPhase::Started => {}
                        TouchPhase::Moved if !free => {
                            if (hand.at.get() - hand.start.get()).magnitude() > 8. {
                                lift(held, w, cx);
                            }
                        }
                        TouchPhase::Moved if held == Held::End => {
                            if let Some(to) = drag.and_then(|(from, len)| target(&heights, from, len, inside(at.y))) {
                                send(A::Drag(to), w, cx);
                            }
                        }
                        TouchPhase::Moved => {
                            let to = over();
                            if to != hand.over.replace(to) {
                                crate::jni_bridge::haptic(0);
                            }
                            send(A::Over(to), w, cx);
                        }
                        TouchPhase::Ended | TouchPhase::Cancelled => {
                            hand.held.set(None);
                            let action = match held {
                                Held::Carried if phase == TouchPhase::Cancelled => A::Return,
                                Held::Carried | Held::End => A::Drop,
                                _ if phase == TouchPhase::Cancelled => return,
                                // Палец не сдвинулся, значит это нажатие.
                                Held::Row(i) => A::Row(i),
                                Held::New(kind) => A::Add(kind),
                            };
                            send(action, w, cx);
                        }
                    }
                })
            };
            // У края алгоритм прокручивается сам, пока там держат блок.
            if carrying && hand.held.get() == Some(Held::Carried) && !hand.rolling.get() {
                let (area, y) = (scroll.bounds(), hand.at.get().y + bounds.origin.y);
                let pull = (area.origin.y + px(48.) - y).max(px(0.)) - (y - area.bottom() + px(48.)).max(px(0.));
                let pull = if y > area.bottom() { px(0.) } else { pull.clamp(px(-48.), px(48.)) * 0.2 };
                let old = scroll.offset();
                let y = (old.y + pull).clamp(-scroll.max_offset().y.abs(), px(0.));
                if (y - old.y).abs() > px(0.1) {
                    hand.rolling.set(true);
                    let (hand, scroll, over, send) = (hand.clone(), scroll.clone(), over.clone(), send.clone());
                    window.on_next_frame(move |w, cx| {
                        hand.rolling.set(false);
                        if hand.held.get() == Some(Held::Carried) {
                            scroll.set_offset(point(old.x, y));
                            send(A::Over(over()), w, cx);
                        }
                    });
                }
            }
            let (go, area, look, hold) = (step.clone(), hitbox.clone(), find.clone(), hand.clone());
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if window.default_prevented() || !area.is_hovered(window) {
                        return;
                    }
                    let Some(held) = look(ev.start_position, false) else { return };
                    window.prevent_default();
                    hold.held.set(Some(held));
                    hold.start.set(ev.start_position - bounds.origin);
                } else if hold.held.get().is_none() {
                    return;
                }
                go(ev.phase, ev.position, window, cx);
                cx.stop_propagation();
            });
            window.on_mouse_event(move |ev: &LongPressEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if window.default_prevented() || !hitbox.is_hovered(window) {
                        return;
                    }
                    let Some(held) = find(ev.start_position, true) else { return };
                    window.capture_long_press(&owner);
                    window.prevent_default();
                    hand.start.set(ev.start_position - bounds.origin);
                    hand.at.set(ev.position - bounds.origin);
                    lift(held, window, cx);
                } else if !window.has_long_press_capture(&owner) {
                    return;
                }
                step(ev.phase, ev.position, window, cx);
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Прозрачный слой над списком. Блок тащат сразу за левый край или за любое место
/// после долгого нажатия.
fn mover(view: &View, heights: Vec<f32>, drag: Option<(usize, usize)>, sink: CommandSink) -> gpui::Canvas<gpui::Hitbox> {
    let total: f32 = heights.iter().sum();
    let dragging = view.dragging.clone();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let owner = window.use_keyed_state("macro-mover", cx, |_, _| ());
            let heights = Rc::new(heights);
            let step = Rc::new(move |phase: TouchPhase, at: Point<Pixels>, window: &mut gpui::Window, cx: &mut gpui::App| {
                let y = (at.y - bounds.origin.y).as_f32();
                let action = match phase {
                    TouchPhase::Started => {
                        let mut top = 0.;
                        let Some(i) = heights.iter().position(|h| {
                            top += h;
                            y < top
                        }) else { return };
                        crate::jni_bridge::haptic(1);
                        A::Grab(i)
                    }
                    TouchPhase::Moved => {
                        let Some(to) = drag.and_then(|(from, len)| target(&heights, from, len, y)) else { return };
                        A::Drag(to)
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => A::Drop,
                };
                sink(UiCommand::EditMacros(action), window, cx);
            });
            let (go, area) = (step.clone(), hitbox.clone());
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    let near = (ev.start_position.x - bounds.origin.x).as_f32() < GRIP;
                    if !near || window.default_prevented() || !area.is_hovered(window) {
                        return;
                    }
                    window.prevent_default();
                    dragging.set(true);
                    go(ev.phase, ev.start_position, window, cx);
                } else if dragging.get() {
                    dragging.set(ev.phase == TouchPhase::Moved);
                    go(ev.phase, ev.position, window, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            });
            window.on_mouse_event(move |ev: &LongPressEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                if ev.phase == TouchPhase::Started {
                    if window.default_prevented() || !hitbox.is_hovered(window) {
                        return;
                    }
                    window.capture_long_press(&owner);
                    window.prevent_default();
                } else if !window.has_long_press_capture(&owner) {
                    return;
                }
                step(ev.phase, ev.position, window, cx);
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .left_0()
    .right_0()
    .h(px(total))
}

// Для проверок без экрана: где нарисован элемент.
#[cfg(test)]
thread_local! {
    pub static PLACES: std::cell::RefCell<std::collections::HashMap<String, Bounds<Pixels>>> = Default::default();
}

#[cfg(test)]
pub fn spot(id: String) -> impl IntoElement {
    canvas(|_, _, _| (), move |b, _, _, _| PLACES.with(|p| drop(p.borrow_mut().insert(id, b)))).absolute().inset_0()
}

struct Ui<'a> {
    t: &'a ThemePalette,
    sink: CommandSink,
}
impl Ui<'_> {
    fn tap(&self, id: impl Into<SharedString>, cmd: A) -> Stateful<Div> {
        let send = self.sink.clone();
        let id: SharedString = id.into();
        let el = div().id(id.clone()).relative().flex_shrink_0().active(|s| s.opacity(0.65)).on_click(move |_, w, cx| {
            cx.stop_propagation();
            send(UiCommand::EditMacros(cmd), w, cx);
        });
        #[cfg(test)]
        let el = el.child(spot(id.to_string()));
        el
    }
    fn button(&self, id: impl Into<SharedString>, label: impl Into<SharedString>, cmd: A, bg: Hsla, fg: Hsla) -> Stateful<Div> {
        self.tap(id, cmd)
            .h(px(38.))
            .px(px(14.))
            .rounded(px(12.))
            .bg(bg)
            .text_color(fg)
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .justify_center()
            .child(div().truncate().child(label.into()))
    }
    fn plain(&self, id: impl Into<SharedString>, label: impl Into<SharedString>, cmd: A) -> Stateful<Div> {
        self.button(id, label, cmd, self.t.surface2, self.t.text)
    }
    fn primary(&self, id: impl Into<SharedString>, label: impl Into<SharedString>, cmd: A) -> Stateful<Div> {
        self.button(id, label, cmd, argb(PRIMARY), argb(WHITE))
    }
    fn choice(&self, id: impl Into<SharedString>, label: impl Into<SharedString>, cmd: A, on: bool) -> Stateful<Div> {
        if on { self.primary(id, label, cmd) } else { self.plain(id, label, cmd) }
    }
    fn icon(&self, id: impl Into<SharedString>, icon: Control, color: Hsla, cmd: A) -> Stateful<Div> {
        self.tap(id, cmd).size(px(40.)).rounded(px(12.)).flex().items_center().justify_center().child(icon_control(icon, 20., color))
    }
    /// Касания открытого поля.
    fn typed(&self) -> impl Fn(DraftCommand, &mut gpui::Window, &mut gpui::App) + Clone + 'static {
        let send = self.sink.clone();
        move |command, w: &mut gpui::Window, cx: &mut gpui::App| send(UiCommand::EditMacros(A::Edit(command)), w, cx)
    }
    fn hint(&self, text: impl Into<SharedString>) -> Div {
        div().text_color(self.t.text2).text_size(px(13.)).child(text.into())
    }

    fn head(&self, title: impl IntoElement) -> Div {
        div().h(px(48.)).px(px(6.)).flex().flex_shrink_0().items_center().gap(px(2.)).child(
            self.tap("back", A::Back).size(px(40.)).flex().items_center().justify_center().child(icon_chevron_left(22., 2., self.t.text)),
        )
        .child(div().flex_1().min_w_0().truncate().text_size(px(18.)).font_weight(FontWeight::BOLD).child(title))
    }

    fn list(&self, e: &Editor, view: &View) -> Div {
        let t = self.t;
        let mut body = div().id("macro-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&view.scroll).relative().flex().flex_col();
        for (i, b) in e.book.items.iter().enumerate() {
            let mut chain = div().flex().gap(px(3.)).overflow_hidden();
            let mut rows = 0;
            mini(&e.book, &b.steps, &mut rows, &mut chain);
            let mode = match b.mode {
                Mode::Once => None,
                Mode::Hold => Some(Control::Hold),
                Mode::Loop => Some(Control::Loop),
            };
            let card = self
                .tap(format!("macro-{i}"), A::Open(i))
                .h_full()
                .rounded(px(14.))
                .bg(if e.drag == Some(i) { t.surface2 } else { t.surface })
                .when(e.drag == Some(i), |el| el.border_1().border_color(t.accent))
                .flex()
                .items_center()
                .child(div().w(px(GRIP - 8.)).flex().flex_shrink_0().justify_center().child(icon_control(Control::Grip, 18., t.text2)))
                .child(
                    div().flex_1().min_w_0().flex().flex_col().gap(px(5.)).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(b.name.clone()))
                            .children(mode.map(|m| icon_control(m, 14., t.accent))),
                    )
                    .child(chain),
                )
                .child(self.icon(format!("run-{i}"), Control::Play, t.accent, A::Run(i)).size(px(46.)).ml(px(4.)));
            body = body.child(div().h(px(CARD)).pb(px(6.)).px(px(8.)).flex_shrink_0().child(card));
        }
        if e.book.items.is_empty() {
            body = body.child(self.hint(tr("Макросов пока нет.", "No macros yet.")).p(px(16.)));
        }
        let heights = vec![CARD; e.book.items.len()];
        body = body.child(mover(view, heights, e.drag.map(|i| (i, 1)), self.sink.clone()).top_0());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.head(if e.windows { tr("Макросы окон", "Window macros") } else { tr("Макросы", "Macros") }))
            .child(body)
            .child(div().p(px(8.)).child(self.primary("new", tr("Новый макрос", "New macro"), A::New).h(px(46.)).text_size(px(15.))))
    }

    fn hat(&self, e: &Editor) -> AnyElement {
        let white = argb(WHITE);
        let b = e.button();
        let typing = e.focused(Field::Name);
        let name = match (b.name.is_empty(), typing) {
            (_, true) => {
                let look = Look { id: "name-line", ink: white, accent: white, font: px(15.), line: px(20.), hint: None };
                draft_field::line(&b.name, e.sel(), true, look, self.typed())
            }
            (false, false) => b.name.clone().into_any_element(),
            (true, false) => e.auto_name().into_any_element(),
        };
        let mut modes = div().flex().gap(px(4.));
        for (id, label, m) in [("mode-once", tr("один раз", "once"), Mode::Once), ("mode-hold", tr("пока держу", "while held"), Mode::Hold), ("mode-loop", tr("по кругу", "in a loop"), Mode::Loop)] {
            modes = modes.child(
                self.tap(id, A::Mode(m))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .text_size(px(12.5))
                    .map(|el| if b.mode == m { el.bg(argb(0x80000000)).border_1().border_color(white) } else { el.bg(argb(0x30000000)) })
                    .child(label),
            );
        }
        div()
            .h(px(HAT))
            .px(px(8.))
            .pb(px(GAP))
            .flex_shrink_0()
            .child(
                self.tap("hat", A::Top)
                    .size_full()
                    .active(|s| s)
                    .text_color(white)
                    .child(Piece { tab: Some(KNOB), hat: true, ..Default::default() }.paint(argb(HAT_COLOR), None))
                    .child(
                        div().relative().size_full().pt(px(17.)).px(px(12.)).flex().flex_col().gap(px(7.)).child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(15.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr("Когда нажата", "When pressed"))
                                .child(
                                    self.tap("name", A::Name)
                                        .flex_shrink(1.)
                                        .min_w(px(60.))
                                        .h(px(28.))
                                        .rounded_full()
                                        .bg(argb(0x59000000))
                                        .map(|el| {
                                            if typing {
                                                return el.flex_1().px(px(4.)).border_1().border_color(white).child(div().size_full().overflow_hidden().child(name));
                                            }
                                            el.px(px(12.)).flex().items_center().child(div().truncate().when(b.name.is_empty(), |d| d.opacity(0.75)).child(name))
                                        }),
                                ),
                        )
                        .child(modes),
                    ),
            )
            .into_any_element()
    }

    /// Строка алгоритма. `name` отличает блок в руке и его тень от стоящих на месте.
    fn block(&self, e: &Editor, name: &str, rows: &[Row], i: usize, depth: usize, opacity: f32) -> AnyElement {
        let row = &rows[i];
        let line = (e.cur == Some(i) || e.drag == Some(i)).then(|| argb(0xD9F2F3F7));
        let white = argb(WHITE);
        let pill = |text: String| {
            div().min_w(px(28.)).h(px(28.)).px(px(11.)).rounded_full().bg(argb(0x40000000)).flex().items_center().justify_center().child(div().truncate().child(text))
        };
        let inside = Some(KNOB + ARM);
        let (piece, color, content) = match row {
            Row::Step(s) => {
                let value = match kind(s) {
                    Some(Kind::Clip | Kind::Prompt | Kind::Repeat) | None => None,
                    Some(Kind::Text) if e.cur == Some(i) => Some(format!("{}{}", e.text().0.replace('\n', "↵"), if e.text().1 { "↵" } else { "" })),
                    _ => Some(value(&e.book, s)),
                };
                let content = div().flex().flex_1().min_w_0().items_center().gap(px(8.)).child(div().flex_shrink_0().child(verb(s))).children(value.map(pill));
                let piece = Piece { notch: Some(KNOB), tab: Some(KNOB), ..Default::default() };
                (piece, kind(s).map_or(self.t.outline, hue), content)
            }
            Row::Open(n) => {
                let content = div().flex().flex_1().items_center().gap(px(8.)).child(title(Kind::Repeat)).child(pill(n.to_string())).child(times(*n));
                (Piece { notch: Some(KNOB), tab: inside, square_bottom: true, ..Default::default() }, hue(Kind::Repeat), content)
            }
            Row::End => (Piece { notch: inside, tab: Some(KNOB), square_top: true, ..Default::default() }, hue(Kind::Repeat), div().flex_1()),
        };
        let end = *row == Row::End;
        let mouth = if hollow(rows, i) { EMPTY } else { 0. };
        let left = 8. + depth as f32 * ARM;
        let mut whole = div().relative().h(px(height(rows, i))).opacity(opacity).pt(px(mouth)).pl(px(left)).pr(px(8.)).pb(px(GAP)).flex_shrink_0();
        // Скобки повторов, внутри которых стоит блок. Они заходят на щель выше и ниже.
        for d in 0..depth + usize::from(mouth > 0.) {
            let bottom = if d == depth { END - 1. } else { -0.5 };
            whole = whole.child(
                div().absolute().left(px(8. + d as f32 * ARM)).top(px(-GAP - 0.5)).bottom(px(bottom)).w(px(ARM - GAP)).bg(hue(Kind::Repeat)),
            );
        }
        whole
            .child(
                self.tap(format!("{name}-{i}"), A::Row(i))
                    .size_full()
                    .text_color(white)
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(piece.paint(color, line))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .flex()
                            .items_center()
                            .child(div().w(px(30.)).flex().flex_shrink_0().justify_center().child(icon_control(Control::Grip, if end { 14. } else { 16. }, white.opacity(0.7))))
                            .child(content)
                            .when(!end, |el| el.child(self.icon(format!("{name}-remove-{i}"), Control::Close, white.opacity(0.85), A::Remove(i)))),
                    ),
            )
            .into_any_element()
    }

    fn edit(&self, e: &Editor, view: &View) -> Div {
        let t = self.t;
        view.hand.set.borrow_mut().clear();
        // Место, куда встанет блок из руки, занимает его тень.
        let mut rows = Cow::Borrowed(e.rows.as_slice());
        let mut ghost = 0..0;
        if let Some(Carry { part, to: Some(to), .. }) = &e.carry {
            rows.to_mut().splice(to..to, part.iter().cloned());
            ghost = *to..to + part.len();
        }
        let levels = |rows: &[Row]| depths(rows).unwrap_or_else(|| vec![0; rows.len()]);
        let depth = levels(&rows);
        let heights: Vec<f32> = (0..rows.len()).map(|i| height(&rows, i)).collect();
        let drag = e.drag.map(|i| (i, span(&e.rows, i)));
        let mut body = div()
            .id("macro-blocks")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&view.scroll)
            .relative()
            .flex()
            .flex_col()
            .child(self.hat(e));
        for i in 0..rows.len() {
            let held = drag.is_some_and(|(from, len)| (from..from + len).contains(&i));
            let opacity = if ghost.contains(&i) { 0.35 } else if held { 0.85 } else { 1. };
            body = body.child(self.block(e, "row", &rows, i, depth[i], opacity));
        }
        body = body.child(if rows.is_empty() {
            self.hint(tr("Перетащите сюда блок снизу или нажмите на него.", "Drag a block here from below, or tap it.")).pt(px(18.)).px(px(16.))
        } else {
            div().h(px(20.)).flex_shrink_0()
        });
        // Куда встанет следующий блок, если не в конец.
        if e.at < e.rows.len() && e.drag.is_none() && e.carry.is_none() && matches!(e.sheet, Sheet::None | Sheet::Keys | Sheet::Call) && e.cur.is_none() {
            let top = HAT + heights[..e.at].iter().sum::<f32>() + if hollow(&e.rows, e.at) { EMPTY / 2. } else { 0. };
            let left = 8. + ARM * (depth[e.at] + usize::from(e.rows[e.at] == Row::End)) as f32;
            body = body.child(div().absolute().top(px(top - 3.5)).left(px(left)).right(px(8.)).h(px(5.)).rounded_full().bg(argb(WHITE)));
        }
        let starts = levels(&e.rows).iter().map(|d| 8. + *d as f32 * ARM).collect();
        let carrier = carrier(view, &e.rows, starts, drag, e.carry.is_some(), self.sink.clone());
        let flying = e.carry.as_ref().map(|c| {
            let at = view.hand.at.get() + view.hand.corner.get();
            let depth = levels(&c.part);
            let mut all = div().absolute().left(at.x).top(at.y).flex().flex_col();
            // Блок из набора ещё не в алгоритме, во всю ширину он встанет там.
            all = if c.home.is_some() { all.w_full() } else { all.w(px(250.)) };
            all.children((0..c.part.len()).map(|i| self.block(e, "hand", &c.part, i, depth[i], if c.to.is_some() { 0.95 } else { 0.7 })))
        });
        let ready = e.dirty() && !e.rows.is_empty();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(
                self.head(tr("Макрос", "Macro"))
                    .child(self.icon("copy", Control::Copy, t.text2, A::Copy))
                    .child(self.icon("delete", Control::Trash, t.text2, A::Delete))
                    .child(self.primary("save", tr("Сохранить", "Save"), A::Save).ml(px(4.)).when(!ready, |el| el.bg(t.surface2).text_color(t.text2))),
            )
            .child(body)
            .child(self.sheet(e, view))
            .children(flying)
            .child(carrier)
    }

    /// Набор блоков или настройка одного из них.
    fn sheet(&self, e: &Editor, view: &View) -> Div {
        let t = self.t;
        let top = |title: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().truncate().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(title))
        };
        let done = |label: &'static str| self.primary("done", label, A::Done);
        let wrap = || div().flex().flex_wrap().gap(px(6.));
        let body = match e.sheet {
            Sheet::None => {
                let mut set = wrap().gap_y(px(12.)).pb(px(8.));
                for k in [Kind::Text, Kind::Keys, Kind::Delay, Kind::Repeat, Kind::Prompt, Kind::Clip, Kind::Call] {
                    // У окна нет оболочки, ждать там нечего.
                    if (k == Kind::Prompt && e.windows) || (k == Kind::Call && e.book.items.len() < 2) {
                        continue;
                    }
                    let piece = Piece { notch: Some(24.), tab: Some(24.), ..Default::default() };
                    let hand = view.hand.clone();
                    set = set.child(
                        self.tap(format!("add-{k:?}"), A::Add(k))
                            .h(px(40.))
                            .px(px(13.))
                            .text_color(argb(WHITE))
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(piece.paint(hue(k), None))
                            .child(canvas(|_, _, _| (), move |b, _, _, _| hand.set.borrow_mut().push((k, b))).absolute().inset_0())
                            .child(div().relative().h_full().flex().items_center().pt(px(3.)).child(title(k))),
                    );
                }
                let bin = e.carry.as_ref().filter(|c| c.home.is_some()).map(|c| {
                    let color = if c.to.is_none() { t.danger } else { t.text2 };
                    let label = div().text_size(px(14.)).text_color(color).child(tr("Чтобы удалить блок, отпустите его здесь", "Release the block here to delete it"));
                    div().absolute().inset_0().bottom(px(-10.)).bg(t.surface).flex().flex_col().items_center().justify_center().gap(px(8.)).child(icon_control(Control::Trash, 28., color)).child(label)
                });
                div().relative().child(set).children(bin)
            }
            Sheet::Text => {
                let (text, enter) = e.text();
                let hint = tr("например, git pull", "for example, git pull");
                let look = Look { id: "text-line", ink: t.text.into(), accent: t.accent.into(), font: px(16.), line: px(22.), hint: Some((hint, t.text2.into(), px(16.))) };
                let star = e.starred().is_some();
                let mut ready = div().id("snippets").flex().gap(px(6.)).overflow_x_scroll();
                for (i, s) in e.book.snippets.iter().enumerate() {
                    ready = ready.child(self.plain(format!("snippet-{i}"), s.name.clone(), A::Snippet(i)).h(px(32.)).px(px(11.)).text_size(px(13.)));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        top(tr("Что напечатать", "What to type"))
                            .child(self.icon("star", Control::Star, if star { t.accent } else { t.text2 }, A::Star).when(star, |el| el.bg(t.accent_soft)))
                            .child(done(tr("Готово", "Done"))),
                    )
                    .child(
                        self.tap("field", A::Edit(DraftCommand::Tap(text.len())))
                            .active(|s| s)
                            .p(px(12.))
                            .rounded(px(12.))
                            .bg(t.bg)
                            .border_1()
                            .border_color(t.accent)
                            .child(draft_field::area(text, e.sel(), e.typing(), look, px(88.), self.typed())),
                    )
                    .child(ready)
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(self.choice("enter-on", tr("Нажать Enter", "Press Enter"), A::Enter(true), enter).flex_1())
                            .child(self.choice("enter-off", tr("Только текст", "Text only"), A::Enter(false), !enter).flex_1()),
                    )
            }
            Sheet::Keys => {
                let mut all = div().flex().flex_col().gap(px(5.)).child(
                    top(if e.cur.is_some() { tr("Заменить клавишу", "Replace the key") } else { tr("Нажимайте по порядку", "Tap keys in order") }).child(done(tr("Готово", "Done"))),
                );
                let line = || div().flex().gap(px(4.));
                let mut mods = line();
                for m in ["CTRL", "ALT", "SHIFT"] {
                    mods = mods.child(self.choice(format!("mod-{m}"), key_name(m).to_owned(), A::Mod(m), e.mods.contains(&m)).flex_1());
                }
                all = all.child(mods);
                for keys in KEYS {
                    let mut row = line();
                    for &k in *keys {
                        row = row.child(
                            self.plain(format!("key-{k}"), key_name(k).to_owned(), A::Key(k)).h(px(34.)).px(px(0.)).flex_1().min_w_0().rounded(px(9.)).text_size(px(if keys.len() > 8 { 14. } else { 13. })),
                        );
                    }
                    all = all.child(row);
                }
                all
            }
            Sheet::Delay => {
                let ms = match e.cur.and_then(|i| e.rows.get(i)) {
                    Some(Row::Step(s)) => s["ms"].as_u64().unwrap_or(100).min(MAX_DELAY) as u32,
                    _ => 0,
                };
                let step = |up: bool| match ms {
                    0..1000 if up => 100,
                    0..=1000 => 100,
                    1001..=10_000 if !up => 500,
                    0..10_000 => 500,
                    _ => 5000,
                };
                let mut chips = wrap();
                for v in [100, 300, 500, 1000, 2000, 5000, 10_000, 30_000, 60_000] {
                    chips = chips.child(self.choice(format!("ms-{v}"), time(v.into()), A::Ms(v), ms == v));
                }
                let (less, more) = (A::Ms(ms.saturating_sub(step(false))), A::Ms(ms + step(true)));
                div().flex().flex_col().gap(px(10.)).child(top(tr("Сколько ждать", "How long to wait")).child(done(tr("Готово", "Done")))).child(self.stepper(time(ms.into()), less, more)).child(chips)
            }
            Sheet::Count => {
                let n = match e.cur.and_then(|i| e.rows.get(i)) {
                    Some(Row::Open(n)) => *n,
                    _ => 1,
                };
                let mut chips = wrap();
                for v in [2, 3, 5, 10, 20, 50, MAX_REPEAT] {
                    chips = chips.child(self.choice(format!("count-{v}"), v.to_string(), A::Count(v), n == v).px(px(11.)).min_w(px(42.)));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(top(tr("Сколько раз повторить", "How many times to repeat")).child(done(tr("Готово", "Done"))))
                    .child(self.stepper(format!("{n} {}", times(n)), A::Count(n - 1), A::Count(n + 1)))
                    .child(chips)
            }
            Sheet::Call => {
                let mut chips = wrap().id("calls").max_h(px(220.)).overflow_y_scroll();
                for (i, b) in e.book.items.iter().enumerate().filter(|(i, _)| *i != e.index) {
                    chips = chips.child(self.plain(format!("call-{i}"), b.name.clone(), A::Call(i)).max_w_full());
                }
                div().flex().flex_col().gap(px(10.)).child(top(tr("Какой макрос выполнить", "Which macro to run")).child(self.plain("done", tr("Отмена", "Cancel"), A::Done))).child(chips)
            }
            Sheet::Delete | Sheet::Leave => {
                let delete = e.sheet == Sheet::Delete;
                let (question, no, no_cmd, yes, yes_cmd) = if delete {
                    (tr("Удалить этот макрос?", "Delete this macro?"), tr("Отмена", "Cancel"), A::Done, tr("Удалить", "Delete"), A::ConfirmDelete)
                } else {
                    (tr("Сохранить изменения?", "Save changes?"), tr("Не сохранять", "Don't save"), A::Discard, tr("Сохранить", "Save"), A::Save)
                };
                let yes = if delete { self.button("yes", yes, yes_cmd, t.danger, argb(WHITE)) } else { self.primary("yes", yes, yes_cmd) };
                div().flex().flex_col().gap(px(12.)).child(top(question)).child(div().flex().gap(px(8.)).child(self.plain("no", no, no_cmd).flex_1()).child(yes.flex_1()))
            }
        };
        div()
            .flex_shrink_0()
            .p(px(12.))
            .bg(t.surface)
            .rounded_t(px(18.))
            .when(!e.error.is_empty(), |el| el.child(div().pb(px(8.)).text_size(px(13.)).text_color(t.danger).child(e.error.clone())))
            .children((e.menu && e.typing()).then(|| draft_field::menu("macro", e.marked(), t.accent.into(), self.typed()).pb(px(8.))))
            .child(body)
    }

    fn stepper(&self, text: String, less: A, more: A) -> Div {
        let side = |id: &'static str, icon, cmd| self.icon(id, icon, self.t.text, cmd).size(px(48.)).bg(self.t.surface2);
        div()
            .flex()
            .items_center()
            .child(side("less", Control::Minus, less))
            .child(div().flex_1().flex().justify_center().text_size(px(24.)).font_weight(FontWeight::BOLD).child(text))
            .child(side("more", Control::Plus, more))
    }
}

const KEYS: &[&[&str]] = &[
    &["ESC", "TAB", "ENTER", "BACKSPACE", "DELETE", "INSERT"],
    &["LEFT", "UP", "DOWN", "RIGHT", "HOME", "END", "PGUP", "PGDN"],
    &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
    &["A", "S", "D", "F", "G", "H", "J", "K", "L", "/"],
    &["Z", "X", "C", "V", "B", "N", "M", ",", ".", "-"],
    &["F1", "F2", "F3", "F4", "F5", "F6"],
    &["F7", "F8", "F9", "F10", "F11", "F12"],
    &["SPACE"],
];

/// Первые блоки макроса мелко, для списка.
fn mini(book: &Book, steps: &[Value], shown: &mut usize, out: &mut Div) {
    for s in steps {
        if *shown == 8 {
            return;
        }
        *shown += 1;
        let text = if s["t"] == "repeat" { format!("×{}", macros::count(s)) } else { value(book, s) };
        let text: String = text.chars().take(22).collect();
        let chip = div()
            .h(px(20.))
            .px(px(7.))
            .rounded(px(6.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .whitespace_nowrap()
            .bg(kind(s).map_or(argb(0xFF4A4D55), hue))
            .text_color(argb(WHITE))
            .text_size(px(11.))
            .child(if text.is_empty() { verb(s).to_owned() } else { text });
        *out = std::mem::replace(out, div()).child(chip);
        mini(book, macros::inner(s), shown, out);
    }
}

pub fn render(e: &Editor, view: &View, t: &ThemePalette, top: Pixels, bottom: Pixels, sink: CommandSink) -> AnyElement {
    let ui = Ui { t, sink };
    // Клавиатура закрыла часть экрана: блок, который правят, остаётся на виду.
    if view.bottom.replace(bottom) != bottom {
        if let Some(i) = e.cur {
            view.scroll.scroll_to_item(i + 1);
        }
    }
    let page = match e.page {
        Page::List => ui.list(e, view),
        Page::Edit => ui.edit(e, view),
        Page::Error => div().size_full().child(ui.head(tr("Макросы", "Macros"))),
    };
    div()
        .size_full()
        .bg(t.bg)
        .text_color(t.text)
        .pt(top)
        .flex()
        .flex_col()
        .child(div().flex_1().min_h_0().child(page))
        .when(e.page != Page::Edit && !e.error.is_empty(), |el| {
            el.child(div().p(px(12.)).text_size(px(13.)).text_color(t.danger).child(e.error.clone()))
        })
        .child(div().h(bottom).flex_shrink_0().when(e.page == Page::Edit, |el| el.bg(t.surface)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_like_a_sentence() {
        assert_eq!([time(300), time(1500), time(60_000), time(1050)], ["300 мс", "1,5 с", "60 с", "1,05 с"]);
        assert_eq!([1, 2, 5, 12, 21, 23].map(times), ["раз", "раза", "раз", "раз", "раз", "раза"]);
    }

    #[test]
    fn white_text_is_readable_on_every_block() {
        let light = |c: u32| {
            let one = |shift: u32| {
                let v = (c >> shift & 255) as f32 / 255.;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * one(16) + 0.7152 * one(8) + 0.0722 * one(0)
        };
        let kinds = [Kind::Text, Kind::Keys, Kind::Delay, Kind::Repeat, Kind::Prompt, Kind::Clip, Kind::Call];
        for color in kinds.map(paint_of).into_iter().chain([HAT_COLOR, PRIMARY]) {
            let contrast = (light(WHITE) + 0.05) / (light(color) + 0.05);
            assert!(contrast > 5.5, "{color:x}: {contrast}");
        }
    }

    #[test]
    fn a_carried_block_goes_to_the_nearest_joint() {
        let h = [46., 46., 26.];
        let at = [-50., 10., 30., 60., 80., 104., 106., 500.].map(|y| slot(&h, y));
        assert_eq!(at, [0, 0, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn finger_passes_the_middle_before_a_block_moves() {
        let h = [46., 46., 26., 46.];
        assert_eq!(target(&h, 0, 1, 40.), None);
        assert_eq!(target(&h, 0, 1, 68.), None);
        assert_eq!(target(&h, 0, 1, 70.), Some(1));
        // Повтор из двух строк перешагивает через блок целиком.
        assert_eq!(target(&h, 1, 2, 150.), Some(2));
        assert_eq!(target(&h, 3, 1, 10.), Some(0));
        assert_eq!(target(&h, 3, 1, 100.), Some(2));
    }
}

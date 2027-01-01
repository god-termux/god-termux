//! Строка ввода с касаниями, как у полей Android: курсор под пальцем, выделение, меню правки.
//! На странице «Ввод текста» текст правит невидимое поле Android (`editor.rs`), а в панельке своей
//! клавиатуры — `talk`. Здесь только вид и касания.
use crate::{
    caret,
    theme::ThemePalette,
    ui_chrome::{CommandSink, UiCommand},
};
use gpui::{
    canvas, div, fill, point, prelude::*, px, size, AnyElement, App, Bounds, DispatchPhase, HitboxBehavior, Hsla, LongPressEvent, Pixels,
    ShapedLine, TextAlign, TextRun, TouchDragEvent, TouchPhase, Window,
};
use std::{ops::Range, time::{Duration, Instant}};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DraftCommand {
    /// Касание: курсор сюда и клавиатура.
    Tap(usize),
    /// Курсор тянут пальцем.
    Caret(usize),
    /// Долгое нажатие: выделение (или пустое место) и меню. Второе место — под пальцем, оно бывает левее.
    Select(usize, usize),
    /// Пункт меню правки Android.
    Menu(i32),
}

/// `android.R.id`: эти действия поле Android умеет само.
pub const SELECT_ALL: i32 = 0x0102_001f;
pub const CUT: i32 = 0x0102_0020;
pub const COPY: i32 = 0x0102_0021;
pub const PASTE: i32 = 0x0102_0022;

/// Насколько близко к курсору или краю выделения палец их берёт.
const GRAB: Pixels = px(22.);
/// Палец, взявший курсор, до этого сдвига ещё касается, а не тянет.
const SLOP: Pixels = px(6.);
const PAD: Pixels = px(8.);
const HOLD: Duration = Duration::from_millis(400);

/// Android считает символы в UTF-16, Rust в байтах.
pub fn to_bytes(text: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= units {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}

pub fn to_units(text: &str, byte: usize) -> usize {
    text.char_indices().take_while(|(i, _)| *i < byte).map(|(_, c)| c.len_utf16()).sum()
}

/// Слово под пальцем. На пробеле и в пустом поле выделять нечего.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let part = |c: &char| c.is_alphanumeric() || *c == '_';
    let left: usize = text[..at].chars().rev().take_while(part).map(char::len_utf8).sum();
    let right: usize = text[at..].chars().take_while(part).map(char::len_utf8).sum();
    at - left..at + right
}

/// Сдвиг строки: курсор остаётся на виду, а короткий текст стоит у левого края.
fn scroll_to(scroll: Pixels, caret: Pixels, text: Pixels, field: Pixels) -> Pixels {
    let edge = px(2.);
    let seen = scroll.min(caret).max(caret + edge - field);
    seen.min((text + edge - field).max(px(0.))).max(px(0.))
}

/// Что палец ведёт.
#[derive(Clone, Copy)]
enum Hold {
    Caret,
    /// Край выделения, здесь другой его край.
    Edge(usize),
    /// Длинную строку, здесь её сдвиг в начале.
    Scroll(Pixels),
}
/// Палец на строке.
struct Pull {
    hold: Hold,
    /// Насколько палец промахнулся: край не прыгает под него.
    miss: Pixels,
    since: Instant,
    moved: bool,
}

/// Что нарисовано в поле сейчас: по этому касание находит букву.
#[derive(Default)]
struct Place {
    line: ShapedLine,
    left: Pixels,
    width: Pixels,
    scroll: Pixels,
    /// Последние текст и выделение: пока они прежние, строку листает палец.
    seen: Option<(String, (usize, usize))>,
    /// Слово, с которого началось выделение.
    word: Option<Range<usize>>,
    pull: Option<Pull>,
}

impl Place {
    fn index(&self, x: Pixels) -> usize {
        self.line.closest_index_for_x(x - self.left)
    }
    fn limit(&self) -> Pixels {
        (self.line.width() + px(2.) - self.width).max(px(0.))
    }
}

/// Вид строки.
pub struct Look {
    pub id: &'static str,
    pub ink: Hsla,
    pub accent: Hsla,
    pub font: Pixels,
    pub line: Pixels,
    /// Подсказка в пустой строке.
    pub hint: Option<(&'static str, Hsla, Pixels)>,
}

/// Строка целиком: `sel` — откуда и докуда выделено, курсор стоит на втором месте.
pub fn line(text: &str, sel: (usize, usize), focused: bool, look: Look, sink: impl Fn(DraftCommand, &mut Window, &mut App) + Clone + 'static) -> AnyElement {
    let shown = text.to_owned();
    caret::blink((text, sel), move |on, window, cx| {
        let Look { id, ink, accent, font, line: high, hint } = look;
        let place = window.use_keyed_state(id, cx, |_, _| Place::default());
        let (tapped, tap) = (place.clone(), sink.clone());
        let paper = canvas(
            // Вместе с отступом: иначе курсор в начале строки не взять.
            |b, window, _| window.insert_hitbox(Bounds::new(point(b.left() - PAD, b.top()), size(b.size.width + PAD * 2., b.size.height)), HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let shape = |text: &str, size: Pixels, color: Hsla, window: &mut Window| {
                    let run = TextRun { len: text.len(), font: window.text_style().font(), color, background_color: None, underline: None, strikethrough: None };
                    window.text_system().shape_line(text.to_owned().into(), size, &[run], None)
                };
                let line = if shown.is_empty() { ShapedLine::default() } else { shape(&shown, font, ink, window) };
                let (from, to) = (line.x_for_index(sel.0), line.x_for_index(sel.1));
                let left = place.update(cx, |p, _| {
                    let width = bounds.size.width;
                    let now = Some((shown.clone(), sel));
                    if p.seen != now || p.width != width {
                        p.scroll = scroll_to(p.scroll, to, line.width(), width);
                        p.seen = now;
                    }
                    (p.line, p.left, p.width) = (line.clone(), bounds.left() - p.scroll, width);
                    p.left
                });
                let top = bounds.top() + (bounds.size.height - high) / 2.;
                let strip = |x: Pixels, w: Pixels| Bounds::new(point(left + x, top), size(w, high));
                if sel.0 != sel.1 {
                    window.paint_quad(fill(strip(from.min(to), (to - from).abs()), accent.opacity(0.4)));
                }
                if let (true, Some((hint, color, font))) = (shown.is_empty(), hint) {
                    let hint = shape(hint, font, color, window);
                    let _ = hint.paint(point(left + px(5.), top), high, TextAlign::Left, None, window, cx);
                }
                if !shown.is_empty() {
                    let _ = line.paint(point(left, top), high, TextAlign::Left, None, window, cx);
                }
                if focused && on && sel.0 == sel.1 {
                    window.paint_quad(fill(strip(to, px(2.)), ink));
                }
                if sel.0 != sel.1 {
                    // За эти точки выделение тянут.
                    for x in [from, to] {
                        let dot = Bounds::new(point(left + x - px(4.), top + high - px(4.)), size(px(8.), px(8.)));
                        window.paint_quad(fill(dot, accent.alpha(1.)).corner_radii(px(4.)));
                    }
                }

                let area = hitbox.clone();
                let (mover, pull, held) = (place.clone(), sink.clone(), shown.clone());
                window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let (mut send, mut grabbed) = (None, None);
                    let handled = mover.update(cx, |p, cx| {
                        if e.phase == TouchPhase::Started {
                            if window.default_prevented() || !area.is_hovered(window) {
                                return false;
                            }
                            let far = |x: Pixels| (e.start_position.x - p.left - x).abs();
                            let (edge, other) = if far(from) < far(to) { (from, sel.1) } else { (to, sel.0) };
                            let hold = if far(edge) < GRAB && p.line.width() > px(0.) {
                                if sel.0 == sel.1 { Hold::Caret } else { Hold::Edge(other) }
                            } else if p.limit() > px(0.) {
                                Hold::Scroll(p.scroll)
                            } else {
                                return false;
                            };
                            let since = Instant::now();
                            p.pull = Some(Pull { hold, miss: p.left + edge - e.start_position.x, since, moved: false });
                            grabbed = Some(since);
                        }
                        let Some(mut pull) = p.pull.take() else { return false };
                        let gone = e.position.x - e.start_position.x;
                        pull.moved |= gone.abs() > SLOP;
                        let at = p.index(e.position.x + pull.miss);
                        send = match pull.hold {
                            // Палец не сдвинулся: это касание.
                            _ if !pull.moved => (e.phase == TouchPhase::Ended).then(|| DraftCommand::Tap(p.index(e.start_position.x))),
                            Hold::Caret if sel != (at, at) => Some(DraftCommand::Caret(at)),
                            // Край не переходит через другой: пустого выделения не бывает.
                            Hold::Edge(other) if at != other && sel != (other, at) => Some(DraftCommand::Select(other, at)),
                            Hold::Scroll(start) => {
                                p.scroll = (start - gone).max(px(0.)).min(p.limit());
                                None
                            }
                            _ => None,
                        };
                        if !matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                            p.pull = Some(pull);
                        }
                        cx.notify();
                        true
                    });
                    if let Some(command) = send {
                        pull(command, window, cx);
                    }
                    if let Some(since) = grabbed {
                        // Строка забрала касание себе, поэтому долгое нажатие считаем сами.
                        let (place, text, pull, x) = (mover.downgrade(), held.clone(), pull.clone(), e.start_position.x);
                        window
                            .spawn(cx, async move |cx| {
                                cx.background_executor().timer(HOLD).await;
                                let _ = cx.update(move |window, cx| {
                                    let word = place.update(cx, |p, _| {
                                        p.pull.take_if(|p| p.since == since && !p.moved)?;
                                        Some(word_at(&text, p.index(x)))
                                    });
                                    if let Ok(Some(word)) = word {
                                        crate::jni_bridge::haptic(1);
                                        pull(DraftCommand::Select(word.start, word.end), window, cx);
                                    }
                                });
                            })
                            .detach();
                    }
                    if handled {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                });
                window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if e.phase == TouchPhase::Started {
                        if window.default_prevented() || !hitbox.is_hovered(window) {
                            return;
                        }
                        window.capture_long_press(&place);
                        window.prevent_default();
                        crate::jni_bridge::haptic(1);
                        let word = place.update(cx, |p, _| {
                            let word = word_at(&shown, p.index(e.start_position.x));
                            p.word = Some(word.clone());
                            word
                        });
                        sink(DraftCommand::Select(word.start, word.end), window, cx);
                    } else if window.has_long_press_capture(&place) {
                        // Не отрывая палец, выделение тянут дальше слова.
                        let p = place.read(cx);
                        if let Some(word) = p.word.clone().filter(|w| e.phase == TouchPhase::Moved && !w.is_empty()) {
                            let at = p.index(e.position.x);
                            let next = (word.start.min(at), word.end.max(at));
                            if next != sel {
                                sink(DraftCommand::Select(next.0, next.1), window, cx);
                            }
                        }
                    } else {
                        return;
                    }
                    cx.stop_propagation();
                });
            },
        )
        .size_full();
        div()
            .id(id)
            .size_full()
            // Отступ внутри: касание у самого края тоже ставит курсор.
            .px(PAD)
            .on_click(move |e, window, cx| {
                cx.stop_propagation();
                let at = tapped.read(cx).index(e.position().x);
                tap(DraftCommand::Tap(at), window, cx);
            })
            .child(paper)
            .into_any_element()
    })
}

/// Страница «Ввод текста» на нижней панели.
pub fn render(text: &str, sel: (usize, usize), focused: bool, height: f32, theme: &ThemePalette, sink: CommandSink) -> AnyElement {
    let rule = if focused { theme.accent } else { theme.text2 };
    let look = Look { id: "draft-line", ink: theme.text.into(), accent: theme.accent.into(), font: px(18.), line: px(24.), hint: None };
    let field = line(text, sel, focused, look, move |command, window, cx| sink(UiCommand::Draft(command), window, cx));
    div()
        .id("toolbar-text-input-field")
        .relative()
        .w_full()
        .h(px(height))
        .bg(theme.toolbar_bg)
        .overflow_hidden()
        .child(field)
        .child(div().absolute().left(px(4.)).right(px(4.)).bottom(px(4.)).h(px(if focused { 2. } else { 1. })).bg(rule))
        .into_any_element()
}

#[test]
fn draft_positions_words_and_scroll() {
    let text = "при🙂 git_x";
    for (units, byte) in [(0, 0), (3, 6), (5, 10), (6, 11), (99, text.len())] {
        assert_eq!(to_bytes(text, units), byte);
    }
    assert_eq!((to_units(text, 10), to_units(text, text.len())), (5, 11));
    assert_eq!(word_at(text, 2), 0..6);
    assert_eq!(word_at(text, 13), 11..16);
    assert!(word_at("a  b", 2).is_empty() && word_at("", 0).is_empty());
    let to = |scroll, caret, text| scroll_to(px(scroll), px(caret), px(text), px(100.)).as_f32();
    assert_eq!(to(0., 50., 50.), 0.);
    assert_eq!(to(0., 300., 300.), 202.);
    assert_eq!(to(202., 250., 300.), 202.);
    assert_eq!(to(202., 40., 300.), 40.);
    assert_eq!(to(202., 60., 60.), 0.);
}

//! Строка ввода с касаниями, как у полей Android: курсор под пальцем, выделение, меню правки.
//! На странице «Ввод текста» текст правит невидимое поле Android (`editor.rs`), а в панельке своей
//! клавиатуры — `talk`. Здесь только вид и касания.
use crate::{
    caret,
    i18n::tr,
    theme::ThemePalette,
    ui_chrome::{CommandSink, UiCommand},
};
use gpui::{
    canvas, div, fill, point, prelude::*, px, size, AnyElement, App, Bounds, ClickEvent, DispatchPhase, Div, HighlightStyle, HitboxBehavior, Hsla,
    LongPressEvent, Pixels, Point, ScrollHandle, ShapedLine, SharedString, StyledText, TextAlign, TextLayout, TextRun, TouchDragEvent, TouchPhase, Window,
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

/// Буква под пальцем в тексте из нескольких строк: ближний к касанию промежуток между буквами.
fn place_in(layout: &TextLayout, text: &str, at: Point<Pixels>) -> usize {
    let (Ok(i) | Err(i)) = layout.index_for_position(at);
    let i = text.floor_char_boundary(i);
    let next = i + text[i..].chars().next().filter(|c| *c != '\n').map_or(0, char::len_utf8);
    match (layout.position_for_index(i), layout.position_for_index(next)) {
        (Some(a), Some(b)) if a.y == b.y && (b.x - at.x).abs() < (a.x - at.x).abs() => next,
        _ => i,
    }
}

/// То же поле, но с переносом строк: растёт до `most`, дальше прокручивается за курсором.
pub fn area(text: &str, sel: (usize, usize), focused: bool, look: Look, most: Pixels, sink: impl Fn(DraftCommand, &mut Window, &mut App) + Clone + 'static) -> AnyElement {
    let shown = text.to_owned();
    caret::blink((text, sel), move |on, window, cx| {
        let Look { id, ink, accent, font, line: high, hint } = look;
        // Последние текст и выделение: пока они прежние, поле листает палец. И слово, с которого началось выделение.
        type Seen = (Option<(String, (usize, usize))>, Option<Range<usize>>);
        let scroll = window.use_keyed_state((id, 0usize), cx, |_, _| ScrollHandle::new()).read(cx).clone();
        let seen = window.use_keyed_state((id, 1usize), cx, |_, _| Seen::default());
        let (from, to) = (sel.0.min(sel.1), sel.0.max(sel.1));
        let (words, color) = match hint {
            Some((hint, color, _)) if shown.is_empty() => (StyledText::new(hint), color),
            _ => (StyledText::new(shown.clone()), ink),
        };
        let marked = (from < to).then(|| (from..to, HighlightStyle { background_color: Some(accent.opacity(0.4)), ..Default::default() }));
        let words = words.with_highlights(marked);
        let layout = words.layout().clone();
        let (tapped, tap, held) = (layout.clone(), sink.clone(), shown.clone());
        let view = scroll.clone();
        let paper = canvas(
            |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |_, hitbox, window, cx| {
                let Some(at) = layout.position_for_index(sel.1.min(layout.len())) else { return };
                if focused && on && from == to {
                    window.paint_quad(fill(Bounds::new(at, size(px(2.), high)), ink));
                }
                let now = Some((shown.clone(), sel));
                if seen.read(cx).0 != now {
                    seen.update(cx, |s, _| s.0 = now);
                    let (area, offset) = (view.bounds(), view.offset());
                    let hidden = (area.top() - at.y).max(px(0.)) - (at.y + high - area.bottom()).max(px(0.));
                    if hidden != px(0.) {
                        view.set_offset(point(offset.x, offset.y + hidden));
                        window.request_animation_frame();
                    }
                }
                window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if e.phase == TouchPhase::Started {
                        if window.default_prevented() || !hitbox.is_hovered(window) {
                            return;
                        }
                        window.capture_long_press(&seen);
                        window.prevent_default();
                        crate::jni_bridge::haptic(1);
                        let word = if shown.is_empty() { 0..0 } else { word_at(&shown, place_in(&layout, &shown, e.start_position)) };
                        seen.update(cx, |s, _| s.1 = Some(word.clone()));
                        sink(DraftCommand::Select(word.start, word.end), window, cx);
                    } else if window.has_long_press_capture(&seen) {
                        let word = seen.read(cx).1.clone().filter(|w| e.phase == TouchPhase::Moved && !w.is_empty());
                        if let Some(word) = word {
                            let at = place_in(&layout, &shown, e.position);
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
        );
        div()
            .id(id)
            .w_full()
            .max_h(most)
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .text_size(font)
            .line_height(high)
            .text_color(color)
            .on_click(move |e: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let at = if held.is_empty() { 0 } else { place_in(&tapped, &held, e.position()) };
                tap(DraftCommand::Tap(at), window, cx);
            })
            // Справа место для курсора в конце полной строки.
            .child(div().relative().w_full().pr(px(2.)).child(words).child(paper.absolute().inset_0()))
            .into_any_element()
    })
}

/// Меню правки: пункты в ряд. `state` — есть ли выделенное и есть ли что выделять.
pub fn menu(id: &'static str, (marked, any): (bool, bool), accent: Hsla, sink: impl Fn(DraftCommand, &mut Window, &mut App) + Clone + 'static) -> Div {
    let items = [
        ("cut", tr("Вырезать", "Cut"), CUT, marked),
        ("copy", tr("Копировать", "Copy"), COPY, marked),
        ("paste", tr("Вставить", "Paste"), PASTE, true),
        ("all", tr("Всё", "All"), SELECT_ALL, any),
    ];
    div().flex().flex_wrap().gap(px(6.)).children(items.into_iter().filter(|i| i.3).map(|(name, text, item, _)| {
        let (sink, id) = (sink.clone(), SharedString::from(format!("{id}-{name}")));
        let chip = div().id(id.clone()).relative().px(px(8.)).py(px(9.)).rounded(px(12.)).bg(accent.opacity(0.16)).text_size(px(13.)).text_color(accent).active(|s| s.opacity(0.6));
        #[cfg(test)]
        let chip = chip.child(crate::macro_ui::spot(id.to_string()));
        chip.child(text).on_click(move |_: &ClickEvent, window, cx| {
            cx.stop_propagation();
            sink(DraftCommand::Menu(item), window, cx)
        })
    }))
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

//! Строки: обработка пробелов, переносы, выравнивание, базовые линии,
//! строчные рамки, inline-block и float внутри текста.
use crate::dom::{Id, Kind, NONE};
use crate::layout::{build_element, generated_box, inline_level, is_absolute, ix, resolve_calc, BoxKind, Input, Part, Tree};
use crate::style::*;
use crate::text::{line_height, FontId, FontMetrics, Glyph};
use std::sync::Arc;
use taffy::prelude::{AvailableSpace, NodeId, Size};
use taffy::{
    AxisStaticEdge, AxisStaticPosition, Baselines, BlockContext, BlockFormattingContext, LayoutInput, LayoutOutput,
    LayoutPartialTree, Line as TLine, OofCandidate, OofCandidates, OofPositioningArea, Point, RequestedAxis, ResolveOrZero,
    RunMode, SizingMode,
};

const BREAK: u8 = 1;
const SPACE: u8 = 2;
const COLLAPSE: u8 = 4;
const TAB: u8 = 8;
const WRAPS: u8 = 16;
const TAB_SPACES: f32 = 8.0;
pub const NO_SPAN: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    /// Глиф: номер текста и номер глифа в нём.
    Glyph(u32, u32),
    Open(u32),
    Close(u32),
    /// Коробка в строке; второе поле это строчный родитель.
    Atomic(usize, u32),
    /// Перенос; у `br` есть своя рамка.
    Break(u32),
    Float(usize),
    Abs(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub what: What,
    pub adv: f32,
    flags: u8,
}

/// Строчный элемент, который может занять несколько строк.
pub struct Span {
    pub node: Id,
    pub parent: u32,
    pub css: Arc<Style>,
    pub metrics: FontMetrics,
    margin: [f32; 4],
    pub border: [f32; 4],
    pub padding: [f32; 4],
}

/// Обработанный текст одного узла.
pub struct Text {
    pub node: Id,
    pub span: u32,
    pub css: Arc<Style>,
    pub text: String,
    pub glyphs: Vec<(FontId, Glyph)>,
    pub metrics: FontMetrics,
    /// Наибольшие размеры всех его шрифтов.
    tall: (f32, f32),
}

/// Кусок текста на одной строке, в координатах коробки.
#[derive(Clone, Copy, Debug)]
pub struct TextPart {
    pub text: u32,
    /// Глифы `from..to` и место первого из них в `Flow::xs`.
    pub from: u32,
    pub to: u32,
    pub first: u32,
    pub x: f32,
    pub w: f32,
    pub baseline: f32,
    pub line: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct SpanPart {
    pub span: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub first: bool,
    pub last: bool,
    pub line: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
    pub from: u32,
    pub to: u32,
}

pub struct Flow {
    pub css: Arc<Style>,
    metrics: FontMetrics,
    pub units: Vec<Unit>,
    pub spans: Vec<Span>,
    pub texts: Vec<Text>,
    // Итог последней раскладки.
    pub parts: Vec<TextPart>,
    pub span_parts: Vec<SpanPart>,
    pub lines: Vec<Line>,
    /// Левый край каждой единицы.
    pub xs: Vec<f32>,
    /// Стили коробок по номеру единицы.
    atomics: std::collections::HashMap<usize, Arc<Style>>,
    /// Элементы, чьё начало перешло на следующую строку.
    pending: Vec<u32>,
    /// Прошлый итог: ширина, начало и размеры. Taffy меряет одно и то же
    /// по нескольку раз.
    same: Option<(f32, (f32, f32), Lines)>,
    /// Самая широкая и самая узкая ширина содержимого.
    widths: [Option<f32>; 2],
}

impl Flow {
    /// Только текст: итог зависит от одной ширины.
    fn is_plain(&self) -> bool {
        !self.units.iter().any(|u| matches!(u.what, What::Atomic(..) | What::Float(_) | What::Abs(_)))
    }
    pub(crate) fn restyle(&mut self, fix: &dyn Fn(&mut Arc<Style>)) {
        fix(&mut self.css);
        self.spans.iter_mut().for_each(|s| fix(&mut s.css));
        self.texts.iter_mut().for_each(|t| fix(&mut t.css));
        self.atomics.values_mut().for_each(fix);
    }
}

// ---------------------------------------------------------------- сборка

pub struct FlowBuilder<'t, 'a, 'i> {
    t: &'t mut Tree<'a>,
    input: &'i Input<'i>,
    flow: Flow,
    last_space: bool,
    line_start: bool,
}

fn keeps_spaces(w: WhiteSpace) -> bool {
    matches!(w, WhiteSpace::Pre | WhiteSpace::PreWrap)
}
fn keeps_newlines(w: WhiteSpace) -> bool {
    keeps_spaces(w) || w == WhiteSpace::PreLine
}

fn letter_spacing(s: &Style) -> f32 {
    s.letter_spacing.or0(0.0)
}

fn transform(text: &str, how: TextTransform, start: bool) -> String {
    match how {
        TextTransform::None => text.to_string(),
        TextTransform::Uppercase => text.to_uppercase(),
        TextTransform::Lowercase => text.to_lowercase(),
        TextTransform::Capitalize => {
            let mut out = String::with_capacity(text.len());
            let mut start = start;
            for c in text.chars() {
                if start && c.is_alphanumeric() {
                    out.extend(c.to_uppercase());
                    start = false;
                } else {
                    out.push(c);
                    if c.is_whitespace() || c == '-' {
                        start = true;
                    }
                }
            }
            out
        }
    }
}

impl<'t, 'a, 'i> FlowBuilder<'t, 'a, 'i> {
    fn new(t: &'t mut Tree<'a>, input: &'i Input<'i>, css: &Arc<Style>) -> Self {
        let metrics = t.shaper.metrics(css);
        let flow = Flow {
            css: css.clone(),
            metrics,
            units: vec![],
            spans: vec![],
            texts: vec![],
            parts: vec![],
            span_parts: vec![],
            lines: vec![],
            xs: vec![],
            atomics: Default::default(),
            pending: vec![],
            same: None,
            widths: [None; 2],
        };
        FlowBuilder { t, input, flow, last_space: false, line_start: true }
    }

    /// Строки из подряд идущих строчных узлов контейнера `css`.
    pub fn run(t: &'t mut Tree<'a>, input: &'i Input<'i>, css: &Arc<Style>, parts: Vec<Part>) -> Flow {
        let mut b = Self::new(t, input, css);
        for p in parts {
            b.part(p, NO_SPAN);
        }
        b.flow
    }
    pub fn text(t: &'t mut Tree<'a>, input: &'i Input<'i>, css: &Arc<Style>, text: &str) -> Flow {
        let mut b = Self::new(t, input, css);
        b.add_text(NONE, css, NO_SPAN, text);
        b.flow
    }

    fn part(&mut self, p: Part, span: u32) {
        match p {
            Part::Child(id) => match &self.input.dom.node(id).kind {
                Kind::Text(text) => {
                    let parent = self.input.dom.node(id).parent;
                    let css = self.input.dom.elem(parent).map_or_else(|| self.flow.css.clone(), |e| e.style.clone());
                    self.add_text(id, &css, span, &text.text);
                }
                Kind::Element(e) => self.element(id, &e.style, &e.tag, span),
                _ => {}
            },
            Part::Generated(css, before) => {
                let Content::Text(text) = &css.content else { return };
                if is_absolute(css) || css.float != FloatSide::None || css.display != Display::Inline {
                    let b = generated_box(self.t, self.input, css, before);
                    self.boxed(b, css, span);
                } else {
                    let s = self.open(NONE, css, span);
                    self.add_text(NONE, css, s, text);
                    self.push(What::Close(s), css);
                }
            }
        }
    }

    fn element(&mut self, id: Id, css: &Arc<Style>, tag: &str, span: u32) {
        let loose = is_absolute(css) || css.float != FloatSide::None;
        let replaced = matches!(tag, "img" | "input" | "button");
        if loose || replaced || !inline_level(css) || css.display != Display::Inline {
            if let Some(b) = build_element(self.t, self.input, id, false) {
                self.boxed(b, css, span);
            }
            return;
        }
        if tag == "br" {
            let s = self.span(id, css, span);
            self.last_space = false;
            self.line_start = true;
            self.push(What::Break(s), css);
            return;
        }
        let s = self.open(id, css, span);
        let mut list = Vec::new();
        crate::layout::parts(self.input.dom, id, &mut list);
        for p in list {
            self.part(p, s);
        }
        self.push(What::Close(s), css);
    }

    fn boxed(&mut self, b: usize, css: &Arc<Style>, span: u32) {
        if is_absolute(css) {
            self.push(What::Abs(b), css);
        } else if css.float != FloatSide::None {
            self.push(What::Float(b), css);
        } else {
            let ts = Arc::make_mut(&mut self.t.boxes[b].ts);
            if ts.display == taffy::Display::Block {
                ts.display = taffy::Display::FlowRoot;
            }
            self.last_space = false;
            self.line_start = false;
            // Перенос рядом с коробкой решает строка вокруг неё.
            let around = if span == NO_SPAN { self.flow.css.clone() } else { self.flow.spans[span as usize].css.clone() };
            self.push(What::Atomic(b, span), &around);
        }
    }

    fn span(&mut self, node: Id, css: &Arc<Style>, parent: u32) -> u32 {
        let metrics = self.t.shaper.metrics(css);
        self.flow.spans.push(Span { node, parent, css: css.clone(), metrics, margin: [0.0; 4], border: css.borders(), padding: [0.0; 4] });
        self.flow.spans.len() as u32 - 1
    }
    fn open(&mut self, node: Id, css: &Arc<Style>, parent: u32) -> u32 {
        let s = self.span(node, css, parent);
        self.push(What::Open(s), css);
        s
    }
    fn push(&mut self, what: What, css: &Style) {
        let flags = if css.wraps() { WRAPS } else { 0 };
        self.flow.units.push(Unit { what, adv: 0.0, flags });
    }

    fn add_text(&mut self, node: Id, css: &Arc<Style>, span: u32, raw: &str) {
        let mode = css.white_space;
        let mut out = String::with_capacity(raw.len());
        for c in raw.chars() {
            if c == '\n' && keeps_newlines(mode) {
                if !keeps_spaces(mode) && out.ends_with(' ') {
                    out.pop();
                }
                self.flush(node, css, span, &mut out);
                self.last_space = false;
                self.line_start = true;
                self.push(What::Break(NO_SPAN), css);
                continue;
            }
            if keeps_spaces(mode) {
                self.last_space = false;
                self.line_start = false;
                if c != '\r' {
                    out.push(c);
                }
            } else if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                if !self.last_space && !self.line_start {
                    out.push(' ');
                    self.last_space = true;
                }
            } else {
                self.last_space = false;
                self.line_start = false;
                out.push(c);
            }
        }
        self.flush(node, css, span, &mut out);
    }

    fn flush(&mut self, node: Id, css: &Arc<Style>, span: u32, out: &mut String) {
        if out.is_empty() {
            return;
        }
        let first = !matches!(self.flow.units.iter().rev().find(|u| !matches!(u.what, What::Open(_) | What::Close(_))),
            Some(Unit { what: What::Glyph(..), flags, .. }) if flags & SPACE == 0);
        let text = transform(&std::mem::take(out), css.text_transform, first);
        let collapses = !keeps_spaces(css.white_space);
        let shaper = &mut self.t.shaper;
        let metrics = shaper.metrics(css);
        let mut tall = (metrics.ascent, metrics.descent);
        let gap = letter_spacing(css);
        let index = self.flow.texts.len() as u32;
        let wraps = if css.wraps() { WRAPS } else { 0 };
        let tab = if text.contains('\t') { shaper.width(css, " ") * TAB_SPACES } else { 0.0 };
        let mut glyphs: Vec<(FontId, Glyph)> = Vec::new();
        for run in shaper.shape(css, &text) {
            let m = shaper.font_metrics(run.font, css.fs());
            tall = (tall.0.max(m.ascent), tall.1.max(m.descent));
            glyphs.extend(run.glyphs.iter().map(|g| (run.font, Glyph { start: g.start + run.start as u32, ..*g })));
        }
        for i in 0..glyphs.len() {
            let start = glyphs[i].1.start as usize;
            let end = glyphs.get(i + 1).map_or(text.len(), |g| g.1.start as usize);
            let g = &mut glyphs[i].1;
            let mut flags = wraps;
            // Перенос и разрядка идут после последнего глифа кластера.
            if end > start {
                let mut chars = text[start..end].chars();
                let last = chars.next_back().unwrap_or(' ');
                let before = chars.next_back().or_else(|| text[..start].chars().next_back());
                let after = text[end..].chars().next();
                match last {
                    ' ' => flags |= SPACE | BREAK | if collapses { COLLAPSE } else { 0 },
                    '\t' => flags |= SPACE | BREAK | TAB,
                    '\u{200b}' => flags |= BREAK,
                    '-' | '\u{2010}' => {
                        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric());
                        if word(before) && word(after) && !after.is_some_and(|c| c.is_ascii_digit()) {
                            flags |= BREAK;
                        }
                    }
                    // Иероглифы переносятся в любом месте.
                    c if ideograph(c) && after.is_some_and(|a| !closing(a)) => flags |= BREAK,
                    _ if after.is_some_and(ideograph) => flags |= BREAK,
                    _ => {}
                }
                match last {
                    '\t' => g.advance = tab,
                    '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' => g.advance = 0.0,
                    _ => g.advance += gap,
                }
            }
            if wraps == 0 {
                flags &= !BREAK;
            }
            self.flow.units.push(Unit { what: What::Glyph(index, i as u32), adv: g.advance, flags });
        }
        self.flow.texts.push(Text { node, span, css: css.clone(), text, glyphs, metrics, tall });
    }
}

fn ideograph(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x2fff | 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x3ffff)
}
fn closing(c: char) -> bool {
    matches!(c, '、' | '。' | '，' | '．' | '！' | '？' | '：' | '；' | '）' | '」' | '』' | '】' | '》' | '〉' | '〕' | 'ー'
        | ',' | '.' | '!' | '?' | ':' | ';' | ')' | ']' | '}' | '%' | '»' | '”' | '’')
}

// ---------------------------------------------------------------- раскладка

#[derive(Clone, Copy)]
struct Extent {
    ascent: f32,
    descent: f32,
}

/// Базовая линия с половинами межстрочного промежутка: меньшая сверху.
fn leading(ascent: f32, descent: f32, gap: f32, css: &Style) -> Extent {
    let height = match css.line_height {
        LineHeight::Normal => ascent + descent + gap,
        _ => line_height(css, &FontMetrics::default()),
    };
    let top = ((height - ascent - descent) * 0.5).floor();
    Extent { ascent: ascent + top, descent: height - ascent - top }
}

/// Размеры коробки внутри строки.
#[derive(Clone, Copy, Default)]
struct Placed {
    size: Size<f32>,
    margin: [f32; 4],
    baseline: f32,
    shift: (f32, f32),
}

struct Work<'f> {
    f: &'f mut Flow,
    /// Коробки по номеру единицы.
    placed: std::collections::HashMap<usize, Placed>,
    extent: Extent,
    width: Option<f32>,
}

struct Found {
    end: usize,
    width: f32,
    forced: bool,
}

impl Flow {
    /// В строках нет ничего, что занимает место.
    pub fn is_blank(&self) -> bool {
        self.units.iter().all(|u| match u.what {
            What::Glyph(..) => u.flags & COLLAPSE != 0,
            What::Float(_) | What::Abs(_) => true,
            _ => false,
        })
    }
    pub fn has_boxes(&self) -> bool {
        self.units.iter().any(|u| matches!(u.what, What::Float(_) | What::Abs(_)))
    }
    pub fn loose_boxes(&self) -> Vec<usize> {
        self.boxes()
    }
    pub fn boxes(&self) -> Vec<usize> {
        self.units
            .iter()
            .filter_map(|u| match u.what {
                What::Float(b) | What::Abs(b) | What::Atomic(b, _) => Some(b),
                _ => None,
            })
            .collect()
    }

    fn span_css(&self, s: u32) -> (&Style, FontMetrics) {
        match self.spans.get(s as usize) {
            Some(s) => (&s.css, s.metrics),
            None => (&self.css, self.metrics),
        }
    }

    /// Насколько ниже базовой линии строки стоит элемент, и сдвиг `relative`.
    fn shift(&self, span: u32, line: Extent, width: f32) -> (f32, f32) {
        let mut at = (0.0, 0.0);
        let mut s = span;
        while let Some(sp) = self.spans.get(s as usize) {
            let (outer, around) = self.span_css(sp.parent);
            let own = Extent { ascent: sp.metrics.ascent, descent: sp.metrics.descent };
            let rel = relative(&sp.css, width);
            at.0 += rel.0;
            let (dy, stop) = align_shift(&sp.css, own, outer, around, line);
            at.1 += dy + rel.1;
            if stop {
                return at;
            }
            s = sp.parent;
        }
        at
    }
}

/// Сдвиг `position: relative`.
pub fn relative(css: &Style, width: f32) -> (f32, f32) {
    if css.position != Position::Relative {
        return (0.0, 0.0);
    }
    let pick = |a: &crate::value::Len, b: &crate::value::Len, base| a.get(base).or_else(|| b.get(base).map(|v| -v)).unwrap_or(0.0);
    (pick(&css.left, &css.right, width), pick(&css.top, &css.bottom, 0.0))
}

fn align_shift(css: &Style, own: Extent, outer: &Style, around: FontMetrics, line: Extent) -> (f32, bool) {
    let dy = match css.vertical_align {
        VerticalAlign::Baseline => 0.0,
        VerticalAlign::Sub => outer.fs() / 5.0 + 1.0,
        VerticalAlign::Super => -(outer.fs() / 3.0 + 1.0),
        VerticalAlign::Middle => (own.ascent - own.descent) * 0.5 - around.x_height * 0.5,
        VerticalAlign::TextTop => own.ascent - around.ascent,
        VerticalAlign::TextBottom => around.descent - own.descent,
        VerticalAlign::Raise(px, pct) => {
            let h = match css.line_height {
                LineHeight::Normal => own.ascent + own.descent,
                _ => line_height(css, &FontMetrics::default()),
            };
            -(px + h * pct / 100.0)
        }
        VerticalAlign::RaiseEm(e) => -e * css.fs(),
        VerticalAlign::Top => return (own.ascent - line.ascent, true),
        VerticalAlign::Bottom => return (line.descent - own.descent, true),
    };
    (dy, false)
}

impl Work<'_> {
    fn unit(&self, i: usize) -> Unit {
        self.f.units[i]
    }
    fn adv(&self, i: usize, at: f32) -> f32 {
        let u = self.unit(i);
        match u.what {
            What::Glyph(..) if u.flags & TAB != 0 && u.adv > 0.0 => {
                let w = ((at / u.adv).floor() + 1.0) * u.adv - at;
                if w < u.adv / TAB_SPACES * 0.5 { w + u.adv } else { w }
            }
            What::Glyph(..) => u.adv,
            What::Open(s) => {
                let s = &self.f.spans[s as usize];
                s.margin[3] + s.border[3] + s.padding[3]
            }
            What::Close(s) => {
                let s = &self.f.spans[s as usize];
                s.margin[1] + s.border[1] + s.padding[1]
            }
            What::Atomic(..) => self.placed.get(&i).map_or(0.0, |p| p.size.width + p.margin[1] + p.margin[3]),
            _ => 0.0,
        }
    }
    fn hangs(&self, u: Unit) -> bool {
        matches!(u.what, What::Glyph(..)) && u.flags & (SPACE | WRAPS) == SPACE | WRAPS
    }
    fn solid(&self, u: Unit) -> bool {
        matches!(u.what, What::Glyph(..) | What::Atomic(..)) && !self.hangs(u)
    }
    fn edge(u: Unit) -> bool {
        matches!(u.what, What::Open(_) | What::Close(_))
    }

    /// Конец строки: последний перенос, до которого всё помещается.
    fn find_line(&self, start: usize, available: f32) -> Found {
        // Ширины идут с шагом 1/64, поэтому сравнение с тем же допуском.
        let available = available + 1.0 / 64.0;
        let end = self.f.units.len();
        let (mut width, mut solid) = (0.0f32, 0.0f32);
        let mut best: Option<Found> = None;
        let mut has_solid = false;
        for i in start..end {
            let u = self.unit(i);
            if matches!(u.what, What::Break(_)) {
                return Found { end: i + 1, width: solid, forced: true };
            }
            let atomic = matches!(u.what, What::Atomic(..)) && u.flags & WRAPS != 0;
            if atomic && has_solid {
                best = Some(Found { end: i, width: solid, forced: false });
            }
            let w = self.adv(i, width);
            width += w;
            if self.solid(u) {
                solid = width;
                has_solid = true;
                if solid > available {
                    if let Some(b) = best {
                        return b;
                    }
                }
            } else if Self::edge(u) {
                solid += w;
            }
            if u.flags & BREAK != 0 && matches!(u.what, What::Glyph(..)) || atomic {
                best = Some(self.take_edges(Found { end: i + 1, width: solid, forced: false }));
            }
        }
        Found { end, width: solid, forced: false }
    }

    /// Закрывающие края и пустые элементы остаются на строке.
    fn take_edges(&self, mut line: Found) -> Found {
        let mut open = 0u32;
        let mut width = line.width;
        for i in line.end..self.f.units.len() {
            match self.unit(i).what {
                What::Open(_) => open += 1,
                What::Close(_) => open = open.saturating_sub(1),
                _ => break,
            }
            width += self.adv(i, 0.0);
            if open == 0 {
                line = Found { end: i + 1, width, forced: false };
            }
        }
        line
    }

    fn measure_line(&self, from: usize, to: usize, open: &[u32]) -> (Extent, bool) {
        let f = &self.f;
        let mut e = leading(f.metrics.ascent, f.metrics.descent, f.metrics.line_gap, &f.css);
        let (mut top, mut bottom) = (0.0f32, 0.0f32);
        let mut has_solid = false;
        let mut add = |kind: VerticalAlign, dy: f32, b: Extent| match kind {
            VerticalAlign::Top => top = top.max(b.ascent + b.descent),
            VerticalAlign::Bottom => bottom = bottom.max(b.ascent + b.descent),
            _ => {
                e.ascent = e.ascent.max(b.ascent - dy);
                e.descent = e.descent.max(b.descent + dy);
            }
        };
        let zero = Extent { ascent: 0.0, descent: 0.0 };
        // Выравнивание по краю строки может быть у предка.
        let span_kind = |mut s: u32| {
            while let Some(sp) = f.spans.get(s as usize) {
                if matches!(sp.css.vertical_align, VerticalAlign::Top | VerticalAlign::Bottom) {
                    return sp.css.vertical_align;
                }
                s = sp.parent;
            }
            VerticalAlign::Baseline
        };
        let mut span = |s: u32, tall: Option<(f32, f32)>| {
            let (css, m) = f.span_css(s);
            let (mut a, mut d) = (m.ascent, m.descent);
            if let (Some(t), LineHeight::Normal) = (tall, &css.line_height) {
                (a, d) = (a.max(t.0), d.max(t.1));
            }
            let rel: f32 = {
                // Сдвиг relative не меняет высоту строки.
                let mut r = 0.0;
                let mut s = s;
                while let Some(sp) = f.spans.get(s as usize) {
                    r += relative(&sp.css, 0.0).1;
                    s = sp.parent;
                }
                r
            };
            add(span_kind(s), f.shift(s, zero, 0.0).1 - rel, leading(a, d, m.line_gap, css));
        };
        for s in open {
            span(*s, None);
        }
        // Глифы одного текста дают строке одно и то же.
        let mut seen = None;
        for i in from..to {
            let u = self.unit(i);
            match u.what {
                What::Glyph(n, _) => {
                    let t = &f.texts[n as usize];
                    if seen != Some(n) {
                        seen = Some(n);
                        span(t.span, Some(t.tall));
                    }
                    has_solid |= !self.hangs(u);
                }
                What::Open(s) | What::Close(s) => {
                    span(s, None);
                    has_solid |= self.adv(i, 0.0) != 0.0;
                }
                What::Break(s) => span(s, None),
                _ => {}
            }
        }
        for i in from..to {
            if let What::Atomic(_, s) = self.unit(i).what {
                has_solid = true;
                let Some(p) = self.placed.get(&i) else { continue };
                let own = self.atomic_extent(p);
                let css = self.atomic_css(i);
                let kind = if matches!(css.vertical_align, VerticalAlign::Top | VerticalAlign::Bottom) {
                    css.vertical_align
                } else {
                    span_kind(s)
                };
                let dy = self.atomic_shift(i, own, s, zero);
                match kind {
                    VerticalAlign::Top => top = top.max(own.ascent + own.descent),
                    VerticalAlign::Bottom => bottom = bottom.max(own.ascent + own.descent),
                    _ => {
                        e.ascent = e.ascent.max(own.ascent - dy);
                        e.descent = e.descent.max(own.descent + dy);
                    }
                }
            }
        }
        e.descent = e.descent.max(top - e.ascent);
        e.ascent = e.ascent.max(bottom - e.descent);
        (e, has_solid)
    }

    fn atomic_css(&self, i: usize) -> Arc<Style> {
        self.f.atomics.get(&i).cloned().unwrap_or_else(|| self.f.css.clone())
    }
    fn atomic_extent(&self, p: &Placed) -> Extent {
        let ascent = p.margin[0] + p.baseline;
        Extent { ascent, descent: p.margin[0] + p.size.height + p.margin[2] - ascent }
    }
    fn atomic_shift(&self, i: usize, own: Extent, span: u32, line: Extent) -> f32 {
        let css = self.atomic_css(i);
        let (outer, around) = self.f.span_css(span);
        let (dy, stop) = align_shift(&css, own, outer, around, line);
        if stop { dy } else { dy + self.f.shift(span, line, self.width.unwrap_or(0.0)).1 }
    }

    /// Ширина без переносов или самая широкая неделимая часть.
    fn intrinsic(&self, max: bool) -> f32 {
        let (mut best, mut width, mut solid) = (0.0f32, 0.0f32, 0.0f32);
        let mut floats = 0.0f32;
        let mut start = true;
        for i in 0..self.f.units.len() {
            let u = self.unit(i);
            let atomic = matches!(u.what, What::Atomic(..)) && u.flags & WRAPS != 0;
            match u.what {
                What::Break(_) => {
                    best = best.max(solid + floats);
                    (width, solid, start, floats) = (0.0, 0.0, true, 0.0);
                    continue;
                }
                What::Float(_) => {
                    let w = self.placed.get(&i).map_or(0.0, |p| p.size.width + p.margin[1] + p.margin[3]);
                    if max { floats += w.max(0.0) } else { best = best.max(w) }
                    continue;
                }
                What::Abs(_) => continue,
                _ => {}
            }
            if start && u.flags & COLLAPSE != 0 {
                continue;
            }
            if !max && atomic {
                best = best.max(solid);
                (width, solid) = (0.0, 0.0);
            }
            width += self.adv(i, width);
            if !self.hangs(u) {
                solid = width;
                start = false;
            }
            if !max && (u.flags & BREAK != 0 || atomic) {
                best = best.max(solid);
                (width, solid, start) = (0.0, 0.0, true);
            }
        }
        best.max(solid + floats)
    }
}

fn edges(css: &Style, width: f32) -> ([f32; 4], [f32; 4]) {
    let m = |l: &crate::value::Len| l.get(width).unwrap_or(0.0);
    (
        [m(&css.margin_top), m(&css.margin_right), m(&css.margin_bottom), m(&css.margin_left)],
        [m(&css.padding_top), m(&css.padding_right), m(&css.padding_bottom), m(&css.padding_left)],
    )
}

struct Lines {
    height: f32,
    /// Правый и нижний край содержимого от начала содержимого.
    over: (f32, f32),
    first: Option<f32>,
    last: Option<f32>,
    oof: OofCandidates,
}

/// Раскладка коробки со строками.
pub fn compute(t: &mut Tree, node: NodeId, inputs: LayoutInput, ctx: Option<&mut BlockContext<'_>>) -> LayoutOutput {
    let b = &t.boxes[ix(node)];
    let BoxKind::Lines(flow) = &b.kind else { return LayoutOutput::HIDDEN };
    let scrolls = b.ts.overflow.x.is_scroll_container() || b.ts.overflow.y.is_scroll_container();
    let has_floats = flow.units.iter().any(|u| matches!(u.what, What::Float(_)));
    match ctx {
        Some(c) if !scrolls => run_box(t, node, inputs, Some(c), false),
        _ if has_floats => run_box(t, node, inputs, Some(&mut BlockFormattingContext::new().root_block_context()), true),
        _ => run_box(t, node, inputs, None, false),
    }
}

/// `contains`: float не выходят за эту коробку.
fn run_box(t: &mut Tree, node: NodeId, inputs: LayoutInput, mut ctx: Option<&mut BlockContext<'_>>, contains: bool) -> LayoutOutput {
    let me = ix(node);
    let BoxKind::Lines(mut flow) = std::mem::replace(&mut t.boxes[me].kind, BoxKind::Block) else {
        return LayoutOutput::HIDDEN;
    };
    let ts = t.boxes[me].ts.clone();
    let base = inputs.parent_size.width;
    let pad = ts.padding.resolve_or_zero(base, resolve_calc);
    let bor = ts.border.resolve_or_zero(base, resolve_calc);
    let (left, top) = (pad.left + bor.left, pad.top + bor.top);
    let (right, bottom) = (pad.right + bor.right, pad.bottom + bor.bottom);
    let scrolls = ts.overflow.x.is_scroll_container() || ts.overflow.y.is_scroll_container();
    if let Some(c) = &mut ctx {
        c.apply_content_box_inset([left, right]);
    }
    let mut result: Option<Lines> = None;
    let plain = flow.is_plain();
    // Высота в процентах внутри строк считается от заданной высоты коробки.
    let known_height = inputs.known_dimensions.height.or_else(|| ts.size.height.into_option()).map(|h| (h - top - bottom).max(0.0));
    let mut out = taffy::compute_leaf_layout(inputs, &&*ts, resolve_calc, |known, space| {
        if only_width(&inputs, known) {
            let w = shrink(t, &mut flow, space.width, known_height);
            return Size { width: w, height: 0.0 };
        }
        let width = match space.width {
            AvailableSpace::Definite(w) if inputs.known_dimensions.width.is_some() || definite(&ts, base) => w,
            other => shrink(t, &mut flow, other, known_height),
        }
        .max(0.0);
        if contains {
            if let Some(c) = &mut ctx {
                c.set_width(width + left + right);
                c.apply_content_box_inset([left, right]);
            }
        }
        let free = plain && ctx.as_ref().is_none_or(|c| !c.has_active_floats(top));
        let lines = match flow.same.take().filter(|s| free && s.0 == width && s.1 == (left, top)) {
            Some((.., lines)) => {
                // Между расчётами `shrink` ставит края для нулевой ширины.
                set_edges(&mut flow, width);
                lines
            }
            None => layout_lines(t, &mut flow, width, known_height, (left, top), &mut ctx, inputs.run_mode == RunMode::PerformLayout),
        };
        if free {
            let copy = Lines { height: lines.height, over: lines.over, first: lines.first, last: lines.last, oof: OofCandidates::new() };
            flow.same = Some((width, (left, top), copy));
        }
        let size = Size { width, height: lines.height };
        result = Some(lines);
        size
    });
    if let Some(mut l) = result {
        // Свой контекст держит float внутри себя.
        if contains && inputs.known_dimensions.height.is_none() && ts.size.height.is_auto() {
            if let Some(c) = &ctx {
                let floats = c.floated_content_height_contribution() + bottom;
                if floats > out.size.height {
                    out.size.height = floats;
                }
            }
        }
        out.baselines = Baselines { first: l.first, last: l.last };
        if inputs.run_mode == RunMode::PerformLayout {
            let end = if scrolls { (pad.right, pad.bottom) } else { (0.0, 0.0) };
            let o = &mut out.scrollable_overflow_rect;
            o.right = pad.left + l.over.0 + end.0;
            o.bottom = pad.top + l.over.1 + end.1;
            out.oof_candidates = l.oof.take();
            out.oof_positioning_area = Some(OofPositioningArea {
                size: Size { width: out.size.width - bor.left - bor.right, height: out.size.height - bor.top - bor.bottom },
                offset: Point { x: bor.left, y: bor.top },
            });
        }
        if !l.lines_are_empty() || l.height > 0.0 {
            out.margins_can_collapse_through = false;
        }
    }
    t.boxes[me].kind = BoxKind::Lines(flow);
    out
}

impl Lines {
    fn lines_are_empty(&self) -> bool {
        self.first.is_none()
    }
}

fn only_width(i: &LayoutInput, known: Size<Option<f32>>) -> bool {
    i.run_mode == RunMode::ComputeSize && i.axis == RequestedAxis::Horizontal && known.width.is_none()
}
fn definite(ts: &crate::layout::TStyle, base: Option<f32>) -> bool {
    use taffy::MaybeResolve;
    let w: Option<f32> = ts.size.width.maybe_resolve(base, resolve_calc);
    w.is_some()
}

/// Ширина по содержимому: fit-content в доступном месте.
fn shrink(t: &mut Tree, flow: &mut Flow, space: AvailableSpace, height: Option<f32>) -> f32 {
    let plain = flow.is_plain();
    let mut measure = |t: &mut Tree, max: bool| {
        if let Some(w) = flow.widths[max as usize].filter(|_| plain) {
            return w;
        }
        set_edges(flow, 0.0);
        let mut placed = std::collections::HashMap::new();
        for i in 0..flow.units.len() {
            if let What::Atomic(b, _) | What::Float(b) = flow.units[i].what {
                let css = t.boxes[b].css.clone();
                let mode = if max { AvailableSpace::MaxContent } else { AvailableSpace::MinContent };
                let size = Size { width: measure_width(t, b, mode, None, height), height: 0.0 };
                placed.insert(i, Placed { size, margin: edges(&css, 0.0).0, ..Default::default() });
            }
        }
        let w = Work { f: flow, placed, extent: Extent { ascent: 0.0, descent: 0.0 }, width: None }.intrinsic(max);
        flow.widths[max as usize] = Some(w);
        w
    };
    // Вверх до 1/64: посчитанная ширина обязана вместить свой же текст.
    let up = |w: f32| (w * 64.0).ceil() / 64.0;
    match space {
        AvailableSpace::MaxContent => up(measure(t, true)),
        AvailableSpace::MinContent => up(measure(t, false)),
        AvailableSpace::Definite(w) => {
            let max = up(measure(t, true));
            if max <= w { max } else { up(measure(t, false)).max(w).min(max) }
        }
    }
}

fn set_edges(flow: &mut Flow, width: f32) {
    for s in &mut flow.spans {
        (s.margin, s.padding) = edges(&s.css, width);
    }
}

fn child_input(run: RunMode, axis: RequestedAxis, known: Size<Option<f32>>, parent: Size<Option<f32>>, space: AvailableSpace) -> LayoutInput {
    LayoutInput {
        run_mode: run,
        sizing_mode: SizingMode::InherentSize,
        axis,
        known_dimensions: known,
        known_dimensions_are_definite: Size { width: true, height: true },
        parent_size: parent,
        available_space: Size { width: space, height: AvailableSpace::MaxContent },
        vertical_margins_are_collapsible: TLine { start: false, end: false },
    }
}

fn measure_width(t: &mut Tree, b: usize, space: AvailableSpace, parent: Option<f32>, height: Option<f32>) -> f32 {
    let input = child_input(RunMode::ComputeSize, RequestedAxis::Horizontal, Size::NONE, Size { width: parent, height }, space);
    t.compute_child_layout(NodeId::from(b), input).size.width
}

/// Размер inline-block или float: своя ширина или по содержимому.
fn size_box(t: &mut Tree, b: usize, width: f32, height: Option<f32>, run: RunMode) -> (LayoutOutput, Placed) {
    let css = t.boxes[b].css.clone();
    let ts = t.boxes[b].ts.clone();
    let parent = Size { width: Some(width), height };
    let margin = edges(&css, width).0;
    let room = (width - margin[1] - margin[3]).max(0.0);
    let known = if definite(&ts, Some(width)) || matches!(t.boxes[b].kind, BoxKind::Image(..) | BoxKind::Control(..)) {
        None
    } else {
        let max = measure_width(t, b, AvailableSpace::MaxContent, Some(width), height);
        Some(if max <= room { max } else { measure_width(t, b, AvailableSpace::MinContent, Some(width), height).max(room).min(max) })
    };
    let space = AvailableSpace::Definite(known.unwrap_or(room));
    let input = child_input(run, RequestedAxis::Both, Size { width: known, height: None }, parent, space);
    let out = t.compute_child_layout(NodeId::from(b), input);
    let clips = !matches!(css.overflow_x, Overflow::Visible) || !matches!(css.overflow_y, Overflow::Visible);
    let control = matches!(t.boxes[b].kind, BoxKind::Control(..));
    let own = match css.display {
        Display::InlineFlex | Display::InlineGrid => out.baselines.first,
        _ => t.last_baseline(b),
    };
    let baseline = match own {
        Some(y) if !clips || control => y,
        _ => out.size.height + margin[2],
    };
    let placed = Placed { size: out.size, margin, baseline, shift: relative(&css, width) };
    (out, placed)
}

fn commit(t: &mut Tree, b: usize, order: usize, out: &LayoutOutput, p: &Placed, width: f32, x: f32, y: f32) {
    let ts = t.boxes[b].ts.clone();
    let layout = taffy::Layout {
        order: order as u32,
        location: Point { x, y },
        size: p.size,
        scrollable_overflow_rect: out.scrollable_overflow_rect,
        scrollbar_size: Size::ZERO,
        border: ts.border.resolve_or_zero(Some(width), resolve_calc),
        padding: ts.padding.resolve_or_zero(Some(width), resolve_calc),
        margin: taffy::Rect { top: p.margin[0], right: p.margin[1], bottom: p.margin[2], left: p.margin[3] },
    };
    t.set_unrounded_layout(NodeId::from(b), &layout);
}

fn float_side(css: &Style) -> taffy::FloatDirection {
    if css.float == FloatSide::Right { taffy::FloatDirection::Right } else { taffy::FloatDirection::Left }
}

fn layout_lines(
    t: &mut Tree, flow: &mut Flow, width: f32, height: Option<f32>, origin: (f32, f32), ctx: &mut Option<&mut BlockContext<'_>>, last: bool,
) -> Lines {
    set_edges(flow, width);
    let run = if last { RunMode::PerformLayout } else { RunMode::ComputeSize };
    let mut placed = std::collections::HashMap::new();
    let mut outs = std::collections::HashMap::new();
    flow.atomics.clear();
    for i in 0..flow.units.len() {
        if let What::Atomic(b, _) | What::Float(b) = flow.units[i].what {
            // Базовая линия нужна и при измерении высоты.
            let is_atomic = matches!(flow.units[i].what, What::Atomic(..));
            let (out, p) = size_box(t, b, width, height, if is_atomic { RunMode::PerformLayout } else { run });
            flow.atomics.insert(i, t.boxes[b].css.clone());
            placed.insert(i, p);
            outs.insert(i, out);
        }
    }
    let strut = leading(flow.metrics.ascent, flow.metrics.descent, flow.metrics.line_gap, &flow.css);
    let strut = strut.ascent + strut.descent;
    let total = flow.units.len();
    flow.parts.clear();
    flow.span_parts.clear();
    flow.lines.clear();
    flow.xs.clear();
    flow.pending.clear();
    flow.xs.resize(total, 0.0);
    let mut res = Lines { height: 0.0, over: (0.0, 0.0), first: None, last: None, oof: OofCandidates::new() };
    let mut w = Work { f: flow, placed, extent: Extent { ascent: 0.0, descent: 0.0 }, width: Some(width) };
    let mut y = origin.1;
    let mut at = 0;
    let mut open: Vec<u32> = Vec::new();
    let mut floats_done = vec![false; total];
    while at < total {
        // Пробел в начале строки пропадает, float и абсолютные ставятся сразу.
        let u = w.unit(at);
        match u.what {
            What::Glyph(..) if u.flags & COLLAPSE != 0 => {
                w.f.xs[at] = origin.0;
                at += 1;
                continue;
            }
            What::Float(b) => {
                if !floats_done[at] {
                    place_float(t, &w, &outs, ctx, at, b, width, y, last, &mut res, origin);
                }
                at += 1;
                continue;
            }
            What::Abs(b) => {
                static_place(t, &mut res, at, b, origin.0, y);
                at += 1;
                continue;
            }
            _ => {}
        }
        let mut found;
        let (mut x, mut room, mut line_y) = line_room(ctx, y, origin.0, width, strut, first_width(&w, at));
        loop {
            found = w.find_line(at, room);
            // Float посреди строки встаёт рядом с ней, если помещается.
            let next = (at..found.end).find(|i| matches!(w.unit(*i).what, What::Float(_)) && !floats_done[*i]);
            let Some(i) = next else { break };
            floats_done[i] = true;
            let What::Float(b) = w.unit(i).what else { break };
            let p = w.placed[&i];
            let mut before = 0.0;
            for k in at..i {
                before += w.adv(k, before);
            }
            let fits = before + p.size.width + p.margin[1] + p.margin[3] <= room;
            let min_y = if fits { line_y } else { line_y + strut };
            place_float(t, &w, &outs, ctx, i, b, width, min_y, last, &mut res, origin);
            if fits {
                (x, room, line_y) = line_room(ctx, line_y, origin.0, width, strut, first_width(&w, at));
            }
        }
        y = line_y;
        let (extent, has_solid) = w.measure_line(at, found.end, &open);
        w.extent = extent;
        let has_content = has_solid || found.forced;
        let line_height = if has_content { extent.ascent + extent.descent } else { 0.0 };
        let baseline = y + if has_content { extent.ascent } else { 0.0 };
        let end_x = place_line(t, &mut w, at, &found, room, x, y, baseline, has_solid, &mut open, &outs, last, &mut res);
        if has_content {
            res.first.get_or_insert(baseline);
            res.last = Some(baseline);
            res.over.0 = res.over.0.max(end_x - origin.0);
        }
        w.f.lines.push(Line { top: y, height: line_height, baseline, from: at as u32, to: found.end as u32 });
        y += line_height;
        at = found.end;
    }
    res.height = y - origin.1;
    res.over.1 = res.over.1.max(res.height);
    // Элемент без частей получает пустую рамку в начале.
    for (i, s) in w.f.spans.iter().enumerate() {
        if s.node != NONE && !w.f.span_parts.iter().any(|p| p.span == i as u32) {
            w.f.span_parts.push(SpanPart { span: i as u32, x: origin.0, y: origin.1, w: 0.0, h: 0.0, first: true, last: true, line: 0 });
        }
    }
    res
}

/// Ширина первой неделимой части: из-за неё строка уходит под float.
fn first_width(w: &Work, at: usize) -> f32 {
    let mut width = 0.0;
    for i in at..w.f.units.len() {
        let u = w.unit(i);
        if matches!(u.what, What::Break(_)) || w.hangs(u) {
            break;
        }
        if matches!(u.what, What::Atomic(..)) && width > 0.0 {
            break;
        }
        width += w.adv(i, width);
        if u.flags & BREAK != 0 || matches!(u.what, What::Atomic(..)) {
            break;
        }
    }
    width
}

fn line_room(ctx: &Option<&mut BlockContext<'_>>, y: f32, x: f32, width: f32, height: f32, needed: f32) -> (f32, f32, f32) {
    let Some(c) = ctx else { return (x, width, y) };
    if !c.has_active_floats(y) {
        return (x, width, y);
    }
    let mut after = None;
    loop {
        let slot = c.find_content_slot(y, taffy::Clear::None, after);
        let Some(id) = slot.segment_id else { return (slot.x, slot.width, slot.y) };
        let (mut l, mut r) = (slot.x, slot.x + slot.width);
        // Строка задевает и следующие отрезки, если те начинаются выше её низа.
        let mut next = Some(id);
        while let Some(n) = next {
            let s = c.find_content_slot(y, taffy::Clear::None, Some(n));
            if s.segment_id.is_none() || s.y >= slot.y + height {
                break;
            }
            l = l.max(s.x);
            r = r.min(s.x + s.width);
            next = s.segment_id;
        }
        if needed <= r - l + 1.0 / 64.0 || (l <= x && r >= x + width) {
            return (l, (r - l).max(0.0), slot.y);
        }
        after = Some(id);
    }
}

#[allow(clippy::too_many_arguments)]
fn place_float(
    t: &mut Tree, w: &Work, outs: &std::collections::HashMap<usize, LayoutOutput>, ctx: &mut Option<&mut BlockContext<'_>>, i: usize,
    b: usize, width: f32, y: f32, last: bool, res: &mut Lines, origin: (f32, f32),
) {
    let (Some(c), Some(p), Some(out)) = (ctx.as_mut(), w.placed.get(&i), outs.get(&i)) else { return };
    let size = Size { width: p.size.width + p.margin[1] + p.margin[3], height: p.size.height + p.margin[0] + p.margin[2] };
    let css = t.boxes[b].css.clone();
    let clear = t.boxes[b].ts.clear;
    let at = c.place_floated_box(size, y, float_side(&css), clear, false);
    if last {
        let (x, y) = (at.x + p.margin[3] + p.shift.0, at.y + p.margin[0] + p.shift.1);
        commit(t, b, i, out, p, width, x, y);
        res.over.0 = res.over.0.max(x + p.size.width - origin.0);
        res.over.1 = res.over.1.max(y + p.size.height - origin.1);
        let mut oof = out.oof_candidates.clone();
        oof.translate(Point { x, y });
        res.oof.append(&mut oof);
    }
}

fn static_place(t: &Tree, res: &mut Lines, order: usize, b: usize, x: f32, y: f32) {
    res.oof.push(OofCandidate {
        node: NodeId::from(b),
        order: order as u32,
        position: t.boxes[b].ts.position,
        static_position: Point {
            x: AxisStaticPosition::from_edge(x, AxisStaticEdge::Start),
            y: AxisStaticPosition::from_edge(y, AxisStaticEdge::Start),
        },
    });
}

/// Ставит единицы одной строки и возвращает правый край видимого.
#[allow(clippy::too_many_arguments)]
fn place_line(
    t: &mut Tree, w: &mut Work, from: usize, line: &Found, room: f32, left: f32, top: f32, baseline: f32, has_solid: bool, open: &mut Vec<u32>,
    outs: &std::collections::HashMap<usize, LayoutOutput>, last: bool, res: &mut Lines,
) -> f32 {
    let width = w.width.unwrap_or(0.0);
    let total = w.f.units.len();
    let free = room - line.width;
    let start = left
        + match w.f.css.text_align {
            _ if free <= 0.0 => 0.0,
            TextAlign::End | TextAlign::Right => free,
            TextAlign::Center => free * 0.5,
            _ => 0.0,
        };
    let last_solid = (from..line.end).rev().find(|i| w.solid(w.unit(*i)));
    let mut stretch = 0.0;
    if w.f.css.text_align == TextAlign::Justify && !line.forced && free > 0.0 && line.end < total {
        let spaces = (from..last_solid.unwrap_or(from)).filter(|i| w.hangs(w.unit(*i))).count();
        if spaces > 0 {
            stretch = free / spaces as f32;
        }
    }
    // Открытые элементы: начало части, первая ли она, началась ли до конца текста.
    let mut live: Vec<(u32, f32, bool, bool)> = open.iter().map(|s| (*s, start, false, has_solid)).collect();
    let mut pen = start;
    let mut solid_end = start;
    let mut before = has_solid;
    let mut hanging = false;
    let empty_break = !has_solid && line.forced;
    let extent = w.extent;
    let mut parts: Vec<SpanPart> = Vec::new();
    let line_number = w.f.lines.len() as u32;
    let part = |f: &Flow, s: u32, x0: f32, x1: f32, first: bool, last: bool| {
        let sp = &f.spans[s as usize];
        let (dx, dy) = f.shift(s, extent, width);
        let y = baseline + dy - sp.metrics.ascent - sp.padding[0] - sp.border[0];
        let h = sp.metrics.ascent + sp.metrics.descent + sp.padding[0] + sp.padding[2] + sp.border[0] + sp.border[2];
        SpanPart { span: s, x: x0 + dx, y, w: (x1 - x0).max(0.0), h, first, last, line: line_number }
    };
    for i in from..line.end {
        let u = w.unit(i);
        let adv = w.adv(i, pen - start);
        let place = if hanging && !empty_break { solid_end } else { pen };
        match u.what {
            What::Open(s) => {
                live.push((s, place + w.f.spans[s as usize].margin[3], true, before || empty_break));
                if hanging && !empty_break {
                    solid_end = place + adv;
                }
            }
            What::Close(s) => {
                if let Some(k) = live.iter().rposition(|l| l.0 == s) {
                    let (_, x0, first, _) = live.remove(k);
                    let sp = &w.f.spans[s as usize];
                    let x1 = place + sp.padding[1] + sp.border[1];
                    if has_solid || empty_break {
                        parts.push(part(w.f, s, x0, x1, first, true));
                    }
                }
                solid_end = place + adv;
            }
            What::Break(s) => {
                if s != NO_SPAN {
                    parts.push(part(w.f, s, place, place, true, true));
                }
            }
            What::Glyph(tx, g) => {
                let span = w.f.texts[tx as usize].span;
                let (dx, dy) = w.f.shift(span, extent, width);
                w.f.xs[i] = pen + dx;
                let base = baseline + dy;
                let number = w.f.lines.len() as u32;
                match w.f.parts.last_mut() {
                    Some(p) if p.text == tx && p.line == number && p.to == g => {
                        p.to = g + 1;
                        // Пробел в конце строки в ширину не входит.
                        if before {
                            p.w = pen + dx + adv - p.x;
                        }
                    }
                    _ => {
                        let w1 = if before { adv } else { 0.0 };
                        w.f.parts.push(TextPart { text: tx, from: g, to: g + 1, first: i as u32, x: pen + dx, w: w1, baseline: base, line: number })
                    }
                }
            }
            What::Atomic(b, s) => {
                let p = w.placed[&i];
                let own = w.atomic_extent(&p);
                let dy = w.atomic_shift(i, own, s, extent);
                let dx = w.f.shift(s, extent, width).0;
                let x = pen + p.margin[3] + dx + p.shift.0;
                let y = baseline + dy - p.baseline + p.shift.1;
                w.f.xs[i] = x;
                if last {
                    let out = &outs[&i];
                    commit(t, b, i, out, &p, width, x, y);
                    let mut oof = out.oof_candidates.clone();
                    oof.translate(Point { x, y });
                    res.oof.append(&mut oof);
                }
            }
            What::Abs(b) => {
                // Блочный элемент встал бы на новую строку.
                let inline = inline_level(&t.boxes[b].css);
                let (x, y) = if inline { (place, top) } else { (left, top + if has_solid { extent.ascent + extent.descent } else { 0.0 }) };
                static_place(t, res, i, b, x, y);
            }
            What::Float(_) => {}
        }
        pen += adv;
        let space = w.hangs(u);
        if before && space {
            pen += stretch;
        }
        if before && w.solid(u) || matches!(u.what, What::Open(_)) && before {
            solid_end = pen;
        }
        hanging |= !before && space;
        if Some(i) == last_solid {
            before = false;
        }
    }
    open.clear();
    for (s, x0, first, shown) in live {
        // Элемент, открытый после последнего текста, начнётся на новой строке.
        if shown && has_solid {
            parts.push(part(w.f, s, x0, solid_end, first, false));
        } else if first && !(shown && has_solid) {
            w.f.pending.push(s);
        }
        open.push(s);
    }
    // Начало, отложенное с прошлой строки, теперь здесь.
    for p in &mut parts {
        if let Some(k) = w.f.pending.iter().position(|s| *s == p.span) {
            if !p.first {
                p.first = true;
                w.f.pending.swap_remove(k);
            }
        }
    }
    w.f.span_parts.extend(parts);
    solid_end
}

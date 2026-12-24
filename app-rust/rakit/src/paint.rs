//! Порядок рисования, список того, что рисовать, и поиск элемента под точкой.
use crate::dom::{Dom, Id, Kind, NONE};
use crate::form::{Control, Range, THUMB};
use crate::inline::{Flow, What, NO_SPAN};
use crate::layout::{BoxKind, Layout, NO_BOX, R};
use crate::style::*;
use crate::text::{FontId, Shaper};
use crate::value::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Радиусы углов: левый верхний, правый верхний, правый нижний, левый нижний.
pub type Radii = [(f32, f32); 4];

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub rect: R,
    pub radii: Radii,
    pub m: Affine,
    pub outer: Option<Arc<Clip>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphAt {
    pub id: u32,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Linear { from: (f32, f32), to: (f32, f32), stops: Vec<(f32, Rgba)> },
    Radial { at: (f32, f32), radius: (f32, f32), stops: Vec<(f32, Rgba)> },
    Image { path: Arc<str>, alpha: f32, brightness: f32, grayscale: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    /// Прямоугольник с заливкой и рамками: верх, право, низ, лево.
    Box { rect: R, radii: Radii, color: Rgba, borders: [f32; 4], colors: [Rgba; 4], styles: [BorderStyle; 4] },
    /// Градиент или картинка: одна копия занимает `tile`.
    Fill { rect: R, radii: Radii, fill: Fill, tile: R, repeat: Repeat },
    /// Картинка из девяти частей; `cuts` это её отступы, они же ширины рамки.
    Nine { rect: R, path: Arc<str>, cuts: [f32; 4], alpha: f32 },
    /// Тень `rect`. Внешняя рисуется снаружи `hole`, внутренняя внутри него.
    Shadow { rect: R, radii: Radii, sigma: f32, color: Rgba, hole: R, hole_radii: Radii, inset: bool },
    Text { font: FontId, size: f32, color: Rgba, blur: f32, glyphs: Vec<GlyphAt> },
    /// Галочка в квадрате.
    Check { rect: R, color: Rgba },
}

/// Один шаг рисования в координатах своей коробки.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub m: Affine,
    pub clip: Option<Arc<Clip>>,
    pub draw: Draw,
}

pub const NO_RADII: Radii = [(0.0, 0.0); 4];

// ---------------------------------------------------------------- порядок

#[derive(Clone, Copy, Debug, PartialEq)]
enum What2 {
    Box,
    Lines,
    /// После содержимого коробки.
    End,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    what: What2,
    b: usize,
    alpha: f32,
    tone: Filter,
}

#[derive(Clone)]
struct Space {
    m: Affine,
    /// Обрезка самой коробки и её содержимого.
    clip: Option<Arc<Clip>>,
    inside: Option<Arc<Clip>>,
}

/// Порядок рисования документа и положение каждой коробки.
pub struct Scene {
    steps: Vec<Step>,
    /// Есть только у коробок, до которых дошёл обход.
    /// Номер места коробки в `spaces` плюс один: ноль, если его не считали.
    space_of: Vec<u32>,
    spaces: Vec<Space>,
}

fn tone(a: Filter, b: &Filter) -> Filter {
    Filter { opacity: 1.0, brightness: a.brightness * b.brightness, grayscale: 1.0 - (1.0 - a.grayscale) * (1.0 - b.grayscale) }
}

/// Радиусы в пикселях; если углы не помещаются, все уменьшаются вместе.
pub fn radii(s: &Style, r: &R) -> Radii {
    let one = |c: &(Len, Len)| {
        let (x, y) = (c.0.or0(r.w).max(0.0), c.1.or0(r.h).max(0.0));
        if x > 0.0 && y > 0.0 { (x, y) } else { (0.0, 0.0) }
    };
    let mut c = [one(&s.radius_tl), one(&s.radius_tr), one(&s.radius_br), one(&s.radius_bl)];
    let sums = [(r.w, c[0].0 + c[1].0), (r.h, c[1].1 + c[2].1), (r.w, c[2].0 + c[3].0), (r.h, c[3].1 + c[0].1)];
    let k = sums.iter().filter(|(_, s)| *s > 0.0).map(|(side, s)| side / s).fold(1.0f32, f32::min);
    for c in &mut c {
        *c = (c.0 * k, c.1 * k);
    }
    c
}
/// Радиусы внутреннего края: верх, право, низ, лево.
pub fn shrink(c: &Radii, e: [f32; 4]) -> Radii {
    let one = |r: (f32, f32), x: f32, y: f32| {
        let r = (r.0 - x, r.1 - y);
        if r.0 > 0.0 && r.1 > 0.0 { r } else { (0.0, 0.0) }
    };
    [one(c[0], e[3], e[0]), one(c[1], e[1], e[0]), one(c[2], e[1], e[2]), one(c[3], e[3], e[2])]
}
/// Радиусы тени, которая больше коробки на `by`: острый угол остаётся острым.
fn spread(c: &Radii, by: f32) -> Radii {
    let one = |r: f32| {
        if r <= 0.0 {
            return 0.0;
        }
        let k = if r < by.abs() { 1.0 + (r / by.abs() - 1.0).powi(3) } else { 1.0 };
        (r + by * k).max(0.0)
    };
    c.map(|r| (one(r.0), one(r.1)))
}
/// Точка внутри прямоугольника с круглыми углами.
pub fn inside(r: &R, c: &Radii, x: f32, y: f32) -> bool {
    if !r.has(x, y) {
        return false;
    }
    let (l, t, rr, b) = (x - r.x, y - r.y, r.right() - x, r.bottom() - y);
    [(l, t, c[0]), (rr, t, c[1]), (rr, b, c[2]), (l, b, c[3])]
        .iter()
        .all(|(dx, dy, (rx, ry))| *dx >= *rx || *dy >= *ry || ((rx - dx) / rx).powi(2) + ((ry - dy) / ry).powi(2) <= 1.0)
}

pub fn matrix(s: &Style, r: &R) -> Affine {
    let (ox, oy) = (r.x + s.transform_origin.0.or0(r.w), r.y + s.transform_origin.1.or0(r.h));
    Affine::shift(ox, oy).then(&Affine::of(&s.transform, r.w, r.h)).then(&Affine::shift(-ox, -oy))
}

struct Walk<'a> {
    l: &'a Layout,
    steps: Vec<Step>,
}

/// Видимое место: что целиком за ним, обход пропускает. `None`: брать всё.
type Seen = Option<R>;

struct Layer {
    z: i32,
    b: usize,
    alpha: f32,
    tone: Filter,
    context: bool,
    seen: Seen,
}

impl<'a> Walk<'a> {
    fn hidden(&self, b: usize, seen: Seen) -> bool {
        let (Some(s), Some(r)) = (seen, self.l.ink(b)) else { return false };
        r.x >= s.right() || r.y >= s.bottom() || r.right() <= s.x || r.bottom() <= s.y
    }
    fn children(&self, b: usize, seen: Seen) -> &'a [usize] {
        match seen {
            Some(s) => self.l.between(b, s.y, s.bottom()),
            None => &self.l.boxes[b].children,
        }
    }
    /// Видимое место внутри коробки.
    fn within(&self, b: usize, seen: Seen) -> Seen {
        let css = &self.l.boxes[b].css;
        if !css.transform.is_empty() {
            return None;
        }
        seen.map(|s| if css.scrolls() { s.cut(&self.l.border_box(b)) } else { s })
    }
    fn is_item(&self, parent: usize) -> bool {
        parent != NO_BOX && matches!(self.l.boxes[parent].kind, BoxKind::Flex | BoxKind::Grid)
    }
    fn makes_context(&self, b: usize, parent: usize) -> bool {
        let s = &self.l.boxes[b].css;
        (s.z_index.is_some() && (s.position != Position::Static || self.is_item(parent)))
            || matches!(s.position, Position::Fixed | Position::Sticky)
            || s.opacity < 1.0
            || s.filter != Filter::NONE
            || !s.transform.is_empty()
    }
    fn is_layer(&self, b: usize, parent: usize) -> bool {
        let s = &self.l.boxes[b].css;
        s.position != Position::Static || s.float != FloatSide::None || self.makes_context(b, parent)
    }
    /// Прозрачность строчных элементов вокруг коробки в строке.
    fn around(&self, b: usize, c: usize, alpha: f32, t: Filter) -> (f32, Filter) {
        let BoxKind::Lines(f) = &self.l.boxes[b].kind else { return (alpha, t) };
        let span = f.units.iter().find_map(|u| match u.what {
            What::Atomic(x, s) if x == c => Some(s),
            _ => None,
        });
        span_look(f, span.unwrap_or(NO_SPAN), alpha, t)
    }
    fn collect(&self, b: usize, alpha: f32, t: Filter, seen: Seen, out: &mut Vec<Layer>) {
        let seen = self.within(b, seen);
        for &c in self.children(b, seen).iter().filter(|c| !self.hidden(**c, seen)) {
            let (alpha, t) = self.around(b, c, alpha, t);
            if self.is_layer(c, b) {
                let s = &self.l.boxes[c].css;
                let context = self.makes_context(c, b);
                let z = if s.position != Position::Static || self.is_item(b) { s.z_index.unwrap_or(0) } else { 0 };
                out.push(Layer { z, b: c, alpha, tone: t, context, seen });
                if context {
                    continue;
                }
            }
            self.collect(c, alpha, t, seen, out);
        }
    }
    fn context(&mut self, b: usize, alpha: f32, t: Filter, seen: Seen) {
        let s = &self.l.boxes[b].css;
        let alpha = alpha * s.opacity * s.filter.opacity;
        let t = tone(t, &s.filter);
        let mut layers = Vec::new();
        self.collect(b, alpha, t, seen, &mut layers);
        layers.sort_by_key(|l| (l.z, l.b));
        self.steps.push(Step { what: What2::Box, b, alpha, tone: t });
        let split = layers.partition_point(|l| l.z < 0);
        layers[..split].iter().for_each(|l| self.layer(l));
        self.flow(b, alpha, t, seen);
        layers[split..].iter().for_each(|l| self.layer(l));
    }
    fn layer(&mut self, l: &Layer) {
        if l.context {
            self.context(l.b, l.alpha, l.tone, l.seen);
        } else {
            self.steps.push(Step { what: What2::Box, b: l.b, alpha: l.alpha, tone: l.tone });
            self.flow(l.b, l.alpha, l.tone, l.seen);
        }
    }
    fn flow(&mut self, b: usize, alpha: f32, t: Filter, seen: Seen) {
        if matches!(self.l.boxes[b].kind, BoxKind::Lines(_)) {
            self.steps.push(Step { what: What2::Lines, b, alpha, tone: t });
        }
        let seen = self.within(b, seen);
        for &c in self.children(b, seen) {
            if !self.hidden(c, seen) && !self.is_layer(c, b) {
                let (alpha, tone) = self.around(b, c, alpha, t);
                self.steps.push(Step { what: What2::Box, b: c, alpha, tone });
                self.flow(c, alpha, tone, seen);
            }
        }
        let css = &self.l.boxes[b].css;
        if css.outline_style != BorderStyle::None && css.outline_width.or0(0.0) > 0.0 {
            self.steps.push(Step { what: What2::End, b, alpha, tone: t });
        }
    }
}

fn span_look(f: &Flow, mut s: u32, mut alpha: f32, mut t: Filter) -> (f32, Filter) {
    while s != NO_SPAN {
        let css = &f.spans[s as usize].css;
        alpha *= css.opacity * css.filter.opacity;
        t = tone(t, &css.filter);
        s = f.spans[s as usize].parent;
    }
    (alpha, t)
}

/// Оси, по которым коробка обрезает содержимое.
fn clip_axes(l: &Layout, b: usize) -> (bool, bool) {
    let b = &l.boxes[b];
    match b.kind {
        BoxKind::Control(..) => (true, true),
        BoxKind::Lines(_) | BoxKind::Image(..) => (false, false),
        _ if b.css.scrolls() => (true, true),
        _ => (b.css.overflow_x == Overflow::Clip, b.css.overflow_y == Overflow::Clip),
    }
}

impl Scene {
    /// Сцена документа; с `seen` только то, что может быть видно в этом месте.
    pub fn new(l: &Layout, ratio: f32, seen: Option<R>) -> Scene {
        let mut out = Scene { steps: vec![], space_of: vec![0; l.boxes.len()], spaces: vec![] };
        if l.is_empty() {
            return out;
        }
        let mut w = Walk { l, steps: vec![] };
        w.context(l.root, 1.0, Filter::NONE, seen);
        out.steps = w.steps;
        if seen.is_none() {
            (0..l.boxes.len()).for_each(|b| out.settle(l, b, ratio));
        } else {
            for i in 0..out.steps.len() {
                out.settle(l, out.steps[i].b, ratio);
            }
        }
        out
    }
    fn space(&self, b: usize) -> Option<&Space> {
        self.spaces.get((*self.space_of.get(b)?).checked_sub(1)? as usize)
    }
    /// Считает место коробки и всех, на ком она стоит.
    fn settle(&mut self, l: &Layout, b: usize, ratio: f32) {
        if self.space_of[b] > 0 {
            return;
        }
        let mut chain = vec![b];
        while let Some(&top) = chain.last() {
            let a = l.boxes[top].anchor;
            if a == NO_BOX || self.space_of[a] > 0 {
                break;
            }
            chain.push(a);
        }
        const TOP: Space = Space { m: Affine::ONE, clip: None, inside: None };
        while let Some(b) = chain.pop() {
            let outer = self.space(l.boxes[b].anchor);
            let own = space(l, b, outer.unwrap_or(&TOP), ratio);
            self.spaces.push(own);
            self.space_of[b] = self.spaces.len() as u32;
        }
    }

    /// Точка экрана в координатах коробки; `None` у вырожденного `transform`.
    pub fn local(&self, b: usize, x: f32, y: f32) -> Option<(f32, f32)> {
        Some(self.space(b)?.m.invert()?.at(x, y))
    }

    /// Матрица коробки на экране.
    pub fn matrix(&self, b: usize) -> Affine {
        self.space(b).map_or(Affine::ONE, |s| s.m)
    }

    /// Верхний элемент под точкой.
    pub fn hit(&self, l: &Layout, dom: &Dom, x: f32, y: f32) -> Option<Id> {
        let seen = |s: &Style| s.pointer_events != PointerEvents::None && s.visibility == Visibility::Visible;
        self.steps.iter().rev().find_map(|step| {
            if step.what == What2::End {
                return None;
            }
            let b = &l.boxes[step.b];
            let space = self.space(step.b)?;
            let (lx, ly) = space.m.invert()?.at(x, y);
            let mut hits = match &b.kind {
                BoxKind::Lines(f) if step.what == What2::Lines => {
                    let hit = f.span_parts.iter().rev().find(|p| {
                        let s = &f.spans[p.span as usize];
                        s.node != NONE && seen(&s.css) && R { x: b.inner.0 + p.x, y: b.inner.1 + p.y, w: p.w, h: p.h }.has(lx, ly)
                    });
                    hit.map(|p| f.spans[p.span as usize].node)
                }
                _ => {
                    let r = l.border_box(step.b);
                    (b.node != NONE && seen(&b.css) && inside(&r, &radii(&b.css, &r), lx, ly)).then_some(b.node)
                }
            };
            hits = hits.filter(|h| dom.elem(*h).is_some());
            let mut clip = space.clip.as_ref();
            while let (Some(c), Some(_)) = (clip, hits) {
                let ok = c.m.invert().is_some_and(|m| {
                    let p = m.at(x, y);
                    inside(&c.rect, &c.radii, p.0, p.1)
                });
                if !ok {
                    hits = None;
                }
                clip = c.outer.as_ref();
            }
            hits
        })
    }
}

fn space(l: &Layout, b: usize, outer: &Space, ratio: f32) -> Space {
    let css = &l.boxes[b].css;
    let r = l.border_box(b);
    let m = if css.transform.is_empty() { outer.m } else { outer.m.then(&matrix(css, &r)) };
    let (cx, cy) = clip_axes(l, b);
    let mut inside = outer.inside.clone();
    if cx || cy {
        const FAR: f32 = 1.0e6;
        let e = &l.boxes[b].layout.border;
        let e = [e.top, e.right, e.bottom, e.left];
        let r = snap(&r, ratio);
        let mut rect = r.inset(e);
        let mut corners = shrink(&radii(css, &r), e);
        if !(cx && cy) {
            corners = NO_RADII;
        }
        if !cx {
            (rect.x, rect.w) = (-FAR, 2.0 * FAR);
        }
        if !cy {
            (rect.y, rect.h) = (-FAR, 2.0 * FAR);
        }
        inside = Some(Arc::new(Clip { rect, radii: corners, m, outer: inside }));
    }
    Space { m, clip: outer.inside.clone(), inside }
}

/// Края на целых точках экрана.
fn snap(r: &R, ratio: f32) -> R {
    let f = |v: f32| (v * ratio + 0.5).floor() / ratio;
    let (x, y) = (f(r.x), f(r.y));
    // Линия тоньше точки экрана остаётся видна.
    let size = |v: f32, own: f32| if own > 0.0 { v.max(1.0 / ratio) } else { v };
    R { x, y, w: size(f(r.right()) - x, r.w), h: size(f(r.bottom()) - y, r.h) }
}

// ---------------------------------------------------------------- рисование

/// Выделение на странице: номера глифов по порядку документа.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marked {
    pub from: u32,
    pub to: u32,
}

pub struct Painter<'a> {
    pub dom: &'a Dom,
    pub l: &'a Layout,
    pub scene: &'a Scene,
    pub shaper: &'a mut Shaper,
    pub ratio: f32,
    pub screen: R,
    /// Размеры картинок по пути.
    pub images: &'a HashMap<Arc<str>, Option<(f32, f32)>>,
    /// Папка документа для `src`.
    pub dir: &'a str,
    pub missing: Vec<Arc<str>>,
    pub focus: Option<Id>,
    pub focus_visible: bool,
    pub marked: Option<Marked>,
    pub out: Vec<Item>,
}

struct Pen<'s> {
    space: &'s Space,
    alpha: f32,
    tone: Filter,
}

const SELECTION: Rgba = Rgba { r: 0.0, g: 117.0 / 255.0, b: 1.0, a: 110.0 / 255.0 };
const ACCENT: Rgba = Rgba::hex(0x0075ffff);
const ACCENT_PRESSED: Rgba = Rgba::hex(0x3793ffff);
const WHITE: Rgba = Rgba::hex(0xffffffff);

impl Painter<'_> {
    pub fn run(mut self) -> (Vec<Item>, Vec<Arc<str>>) {
        let scene = self.scene;
        let canvas = self.canvas();
        if let Some(b) = canvas {
            let c = self.l.boxes[b].css.background_color.get(self.l.boxes[b].css.text_color());
            self.out.push(Item { m: Affine::ONE, clip: None, draw: solid(self.screen, c) });
        }
        // Номера глифов нужны только выделению.
        let bases = if self.marked.is_some() { glyph_bases(self.l) } else { HashMap::new() };
        for step in &scene.steps {
            let Some(space) = scene.space(step.b).filter(|s| step.alpha > 0.0 && self.on_screen(step.b, s)) else { continue };
            let pen = Pen { space, alpha: step.alpha, tone: step.tone };
            let css = self.l.boxes[step.b].css.clone();
            match step.what {
                What2::Box if css.visibility == Visibility::Visible => self.decor(&pen, step.b, &css, canvas == Some(step.b)),
                What2::Lines => self.lines(&pen, step.b, &bases),
                What2::End if css.visibility == Visibility::Visible => {
                    let r = snap(&self.l.border_box(step.b), self.ratio);
                    self.outline(&pen, &r, &css);
                }
                _ => {}
            }
        }
        (self.out, self.missing)
    }

    /// Может ли коробка оставить след на экране. Ошибается только в сторону «да».
    fn on_screen(&self, b: usize, space: &Space) -> bool {
        let at = crate::layout::bounds(&space.m, &self.l.own_ink(b));
        let mut seen = self.screen.cut(&at);
        let mut clip = space.clip.as_ref();
        while let Some(c) = clip.filter(|_| !seen.is_empty()) {
            seen = seen.cut(&crate::layout::bounds(&c.m, &c.rect));
            clip = c.outer.as_ref();
        }
        !seen.is_empty()
    }

    /// Фон корня, а без него фон `body`, закрывает весь экран.
    fn canvas(&self) -> Option<usize> {
        let filled = |b: usize| {
            let s = &self.l.boxes[b].css;
            s.visibility == Visibility::Visible && (s.background_color.get(s.text_color()).a > 0.0)
        };
        let root = self.l.root;
        if self.l.is_empty() || filled(root) {
            return (!self.l.is_empty()).then_some(root);
        }
        let node = self.l.boxes[root].node;
        let body = (node != NONE).then(|| self.dom.node(node).children.iter().copied())?.find(|c| self.dom.elem(*c).is_some_and(|e| &*e.tag == "body"))?;
        self.l.of.get(body as usize).copied().filter(|b| *b != NO_BOX && filled(*b))
    }

    fn put(&mut self, pen: &Pen, inside: bool, draw: Draw) {
        let clip = if inside { &pen.space.inside } else { &pen.space.clip };
        self.out.push(Item { m: pen.space.m, clip: clip.clone(), draw });
    }
    fn image_size(&mut self, path: &Arc<str>) -> Option<(f32, f32)> {
        match self.images.get(path) {
            Some(s) => *s,
            None => {
                if !self.missing.contains(path) {
                    self.missing.push(path.clone());
                }
                None
            }
        }
    }

    fn decor(&mut self, pen: &Pen, b: usize, css: &Style, canvas: bool) {
        let l = self.l;
        let r = snap(&l.border_box(b), self.ratio);
        self.background(pen, &r, css, canvas, [true; 2]);
        let node = l.boxes[b].node;
        match &l.boxes[b].kind {
            BoxKind::Image(..) => self.picture(pen, b, &r, css),
            BoxKind::Control(..) => match self.dom.elem(node).and_then(|e| e.control.as_ref()) {
                Some(Control::Check { on, .. }) => self.checkbox(pen, node, &r, css, *on),
                Some(Control::Range { value, .. }) => self.range(pen, node, &r, css, *value),
                Some(Control::Text(_)) => self.field(pen, b, node, css),
                _ => {}
            },
            _ => {}
        }
    }

    /// Тени, фон и рамка. `ends`: есть ли левый и правый край у куска строки.
    fn background(&mut self, pen: &Pen, r: &R, css: &Style, canvas: bool, ends: [bool; 2]) {
        if r.is_empty() {
            return;
        }
        let ink = css.text_color();
        let look = |c: Rgba| pen.tone.apply(c).fade(pen.alpha);
        let mut corners = radii(css, r);
        let mut widths = css.borders();
        if !ends[0] {
            (corners[0], corners[3], widths[3]) = ((0.0, 0.0), (0.0, 0.0), 0.0);
        }
        if !ends[1] {
            (corners[1], corners[2], widths[1]) = ((0.0, 0.0), (0.0, 0.0), 0.0);
        }
        self.shadows(pen, r, css, &corners, widths, false);
        let color = if canvas { Rgba::CLEAR } else { look(css.background_color.get(ink)) };
        let frame = css.nine_slice.clone().and_then(|n| Some((self.image_size(&n.image)?, n)));
        let has_border = frame.is_none() && widths.iter().any(|w| *w > 0.0);
        let inner = !matches!(*css.background_image, Image::None) || css.box_shadow.iter().any(|s| s.inset);
        let border = |color| Draw::Box {
            rect: *r,
            radii: corners,
            color,
            borders: widths,
            colors: css.border_colors().map(look),
            styles: [css.border_top_style, css.border_right_style, css.border_bottom_style, css.border_left_style],
        };
        if has_border && !inner {
            self.put(pen, false, border(color));
        } else {
            if color.a > 0.0 {
                self.put(pen, false, rounded(*r, corners, color));
            }
            if inner {
                self.background_image(pen, r, css, &corners, widths);
                self.shadows(pen, r, css, &corners, widths, true);
                if has_border {
                    self.put(pen, false, border(Rgba::CLEAR));
                }
            }
        }
        if let Some((_, n)) = frame {
            self.put(pen, false, Draw::Nine { rect: *r, path: n.image.clone(), cuts: n.insets, alpha: pen.alpha });
        }
    }

    fn shadows(&mut self, pen: &Pen, r: &R, css: &Style, corners: &Radii, widths: [f32; 4], inset: bool) {
        for s in css.box_shadow.iter().rev().filter(|s| s.inset == inset) {
            let color = pen.tone.apply(s.color.get(css.text_color())).fade(pen.alpha);
            let (x, y, grow) = (s.x.or0(0.0), s.y.or0(0.0), s.spread.or0(0.0));
            let (hole, hole_radii, by) = if inset { (r.inset(widths), shrink(corners, widths), -grow) } else { (*r, *corners, grow) };
            let rect = R { x: hole.x + x - by, y: hole.y + y - by, w: hole.w + 2.0 * by, h: hole.h + 2.0 * by };
            if color.a <= 0.0 || hole.is_empty() || (!inset && rect.is_empty()) {
                continue;
            }
            let rect = R { w: rect.w.max(0.0), h: rect.h.max(0.0), ..rect };
            let sigma = s.blur.or0(0.0).max(0.0) / 2.0;
            self.put(pen, false, Draw::Shadow { rect, radii: spread(&hole_radii, by), sigma, color, hole, hole_radii, inset });
        }
    }

    fn background_image(&mut self, pen: &Pen, r: &R, css: &Style, corners: &Radii, widths: [f32; 4]) {
        let area = r.inset(widths);
        let natural = match &*css.background_image {
            Image::None => return,
            Image::Url(path) => match self.image_size(path) {
                Some(s) => Some(s),
                None => return,
            },
            _ => None,
        };
        let (nw, nh) = natural.unwrap_or((area.w, area.h));
        let (w, h) = match &css.background_size {
            BgSize::Cover | BgSize::Contain if nw > 0.0 && nh > 0.0 && natural.is_some() => {
                let (a, b) = (area.w / nw, area.h / nh);
                let k = if css.background_size == BgSize::Cover { a.max(b) } else { a.min(b) };
                (nw * k, nh * k)
            }
            BgSize::Size(w, h) => match (w.get(area.w), h.get(area.h)) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) if natural.is_some() && nw > 0.0 => (w, w * nh / nw),
                (None, Some(h)) if natural.is_some() && nh > 0.0 => (h * nw / nh, h),
                (w, h) => (w.unwrap_or(nw), h.unwrap_or(nh)),
            },
            _ => (nw, nh),
        };
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let at = &css.background_position;
        let tile = R { x: area.x + at.0.or0(area.w - w), y: area.y + at.1.or0(area.h - h), w, h };
        let look = |c: Rgba| pen.tone.apply(c).fade(pen.alpha);
        let fill = match &*css.background_image {
            Image::Url(path) => self.photo(pen, path),
            image => match gradient(image, &tile, css.text_color(), &look) {
                Some(f) => f,
                None => return,
            },
        };
        self.put(pen, false, Draw::Fill { rect: *r, radii: *corners, fill, tile, repeat: css.background_repeat });
    }
    fn photo(&self, pen: &Pen, path: &Arc<str>) -> Fill {
        Fill::Image { path: path.clone(), alpha: pen.alpha, brightness: pen.tone.brightness, grayscale: pen.tone.grayscale }
    }

    fn picture(&mut self, pen: &Pen, b: usize, r: &R, css: &Style) {
        let Some(src) = self.dom.elem(self.l.boxes[b].node).and_then(|e| e.attr("src")) else { return };
        let path: Arc<str> = crate::token::join_path(self.dir, src).into();
        let Some((w, h)) = self.image_size(&path) else { return };
        let (bo, pa) = (&self.l.boxes[b].layout.border, &self.l.boxes[b].layout.padding);
        let e = [bo.top + pa.top, bo.right + pa.right, bo.bottom + pa.bottom, bo.left + pa.left];
        let area = r.inset(e);
        if area.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let fit = (area.w / w).min(area.h / h);
        let k = match css.object_fit {
            ObjectFit::Fill => None,
            ObjectFit::Contain => Some(fit),
            ObjectFit::Cover => Some((area.w / w).max(area.h / h)),
            ObjectFit::None => Some(1.0),
            ObjectFit::ScaleDown => Some(fit.min(1.0)),
        };
        let tile = k.map_or(area, |k| {
            let (w, h) = (w * k, h * k);
            R { x: area.x + (area.w - w) / 2.0, y: area.y + (area.h - h) / 2.0, w, h }
        });
        let fill = self.photo(pen, &path);
        let corners = shrink(&radii(css, r), e);
        self.put(pen, false, Draw::Fill { rect: area, radii: corners, fill, tile, repeat: Repeat { x: false, y: false } });
    }

    fn outline(&mut self, pen: &Pen, r: &R, css: &Style) {
        let w = css.outline_width.or0(0.0);
        if css.outline_style == BorderStyle::None || w <= 0.0 || r.is_empty() {
            return;
        }
        let out = css.outline_offset.or0(0.0) + w;
        let color = pen.tone.apply(css.outline_color.get(css.text_color())).fade(pen.alpha);
        let corners = radii(css, r).map(|c| if c.0 > 0.0 { ((c.0 + out).max(0.0), (c.1 + out).max(0.0)) } else { c });
        let rect = grow(r, out);
        self.put(pen, false, Draw::Box { rect, radii: corners, color: Rgba::CLEAR, borders: [w; 4], colors: [color; 4], styles: [css.outline_style; 4] });
    }

    // ------------------------------------------------------------ текст

    fn lines(&mut self, pen: &Pen, b: usize, bases: &HashMap<(usize, u32), u32>) {
        let l = self.l;
        let BoxKind::Lines(f) = &l.boxes[b].kind else { return };
        let (ox, oy) = l.boxes[b].inner;
        let cuts = self.cuts(b, f);
        let visible = |s: &Style| s.visibility == Visibility::Visible;
        // Части по строкам: перебор всех частей для каждой строки у длинного
        // текста занимает секунды.
        let sorted = |lines: Vec<u32>| {
            let mut all: Vec<usize> = (0..lines.len()).collect();
            all.sort_by_key(|i| lines[*i]);
            let ends: Vec<usize> = (0..=f.lines.len()).map(|n| all.partition_point(|i| (lines[*i] as usize) < n)).collect();
            (all, ends)
        };
        let (texts, text_ends) = sorted(f.parts.iter().map(|p| p.line).collect());
        let (frames, frame_ends) = sorted(f.span_parts.iter().map(|p| p.line).collect());
        // У длинного текста видны лишь несколько строк. Запас тот же, что у коробки.
        // Сдвинутый элемент может оказаться где угодно, с ним рисуется всё.
        let far = (f.lines.len() > 30).then(|| (l.own_ink(b), l.border_box(b).y));
        let far = far.filter(|(ink, top)| {
            !f.spans.iter().any(|s| s.css.position == Position::Relative || s.padding[0].max(s.padding[2]) > top - ink.y)
        });
        for n in 0..f.lines.len() {
            if let Some((ink, top)) = &far {
                let by = top - ink.y;
                let r = R { x: ink.x, y: oy + f.lines[n].top - by, w: ink.w, h: f.lines[n].height + 2.0 * by };
                if self.screen.cut(&crate::layout::bounds(&pen.space.m, &r)).is_empty() {
                    continue;
                }
            }
            // Фон строчных элементов под текстом своей строки, внешние снизу.
            let mut spans: Vec<_> = frames[frame_ends[n]..frame_ends[n + 1]].iter().map(|i| &f.span_parts[*i]).collect();
            spans.sort_by_key(|p| p.span);
            for p in spans {
                let s = &f.spans[p.span as usize];
                if !visible(&s.css) {
                    continue;
                }
                let (alpha, tone) = span_look(f, p.span, pen.alpha, pen.tone);
                let pen = Pen { space: pen.space, alpha, tone };
                let r = snap(&R { x: ox + p.x, y: oy + p.y, w: p.w, h: p.h }, self.ratio);
                self.background(&pen, &r, &s.css.clone(), false, [p.first, p.last]);
                self.outline(&pen, &r, &s.css.clone());
            }
            for p in texts[text_ends[n]..text_ends[n + 1]].iter().map(|i| &f.parts[*i]) {
                let t = &f.texts[p.text as usize];
                if !visible(&t.css) {
                    continue;
                }
                let (alpha, tone) = span_look(f, t.span, pen.alpha, pen.tone);
                let pen = Pen { space: pen.space, alpha, tone };
                let cut = cuts.get(&n).map(|c| c.0);
                let glyphs = || {
                    (p.from..p.to).filter_map(|g| {
                        let (font, glyph) = &t.glyphs[g as usize];
                        let x = f.xs[(p.first + g - p.from) as usize];
                        (cut.is_none_or(|c| x + glyph.advance <= c + 0.01)).then_some((g, *font, glyph, x))
                    })
                };
                if let (Some(m), Some(base)) = (self.marked, bases.get(&(b, p.text))) {
                    if can_select(self.dom, t.node, &t.css) {
                        let mut ends: Option<(f32, f32)> = None;
                        for (_, _, glyph, x) in glyphs().filter(|g| (m.from..m.to).contains(&(base + g.0))) {
                            let e = ends.get_or_insert((x, x));
                            *e = (e.0.min(x), e.1.max(x + glyph.advance));
                        }
                        if let Some((x0, x1)) = ends {
                            let r = R { x: ox + x0, y: oy + p.baseline - t.metrics.ascent, w: x1 - x0, h: t.metrics.ascent + t.metrics.descent };
                            self.put(&pen, false, solid(snap(&r, self.ratio), SELECTION.fade(alpha)));
                        }
                    }
                }
                let ink = t.css.text_color();
                let size = t.css.fs();
                let base = ((oy + p.baseline) * self.ratio + 0.5).floor() / self.ratio;
                let mut runs: Vec<(FontId, Vec<GlyphAt>)> = Vec::new();
                for (_, font, g, x) in glyphs() {
                    let at = GlyphAt { id: g.id, x: ox + x + g.dx, y: base - g.dy };
                    match runs.last_mut() {
                        Some((last, list)) if *last == font => list.push(at),
                        _ => runs.push((font, vec![at])),
                    }
                }
                for s in t.css.text_shadow.iter().rev() {
                    let color = tone.apply(s.color.get(ink)).fade(alpha);
                    let (dx, dy) = (s.x.or0(0.0), s.y.or0(0.0));
                    for (font, list) in &runs {
                        let glyphs = list.iter().map(|g| GlyphAt { x: g.x + dx, y: g.y + dy, ..*g }).collect();
                        self.put(&pen, false, Draw::Text { font: *font, size, color, blur: s.blur.or0(0.0).max(0.0) / 2.0, glyphs });
                    }
                }
                let color = tone.apply(ink).fade(alpha);
                let lines = self.decorations(b, t.node, t.span, f, &t.css);
                let right = glyphs().map(|g| g.3 + g.2.advance).fold(p.x, f32::max);
                let rule = |me: &mut Self, up: f32, c: Rgba| {
                    let thick = (size / 16.0).round().max(1.0);
                    let r = R { x: ox + p.x, y: (oy + p.baseline + up * size).round(), w: right - p.x, h: thick };
                    if r.w > 0.0 {
                        me.put(&pen, false, solid(r, tone.apply(c).fade(alpha)));
                    }
                };
                for (d, c) in &lines {
                    if d.under {
                        rule(self, 0.12, *c);
                    }
                    if d.over {
                        rule(self, -0.85, *c);
                    }
                }
                for (font, glyphs) in runs {
                    self.put(&pen, false, Draw::Text { font, size, color, blur: 0.0, glyphs });
                }
                for (_, c) in lines.iter().filter(|d| d.0.through) {
                    rule(self, -0.3, *c);
                }
            }
            if let Some((_, x)) = cuts.get(&n) {
                let css = f.css.clone();
                let y = ((oy + f.lines[n].baseline) * self.ratio + 0.5).floor() / self.ratio;
                self.text(pen, false, &css, "…", ox + x, y, css.text_color());
            }
        }
    }

    /// Подчёркивания предков доходят до текста внутри них.
    fn decorations(&self, b: usize, node: Id, span: u32, f: &Flow, css: &Style) -> Vec<(TextDecoration, Rgba)> {
        let mut out = Vec::new();
        let mut add = |s: &Style| {
            let d = s.text_decoration;
            if d.under || d.over || d.through {
                out.push((d, s.text_color()));
            }
        };
        let mut at = if node != NONE { self.dom.node(node).parent } else { NONE };
        if node == NONE {
            add(css);
            let mut s = if span == NO_SPAN { NO_SPAN } else { f.spans[span as usize].parent };
            while s != NO_SPAN && f.spans[s as usize].node == NONE {
                s = f.spans[s as usize].parent;
            }
            at = if s != NO_SPAN { f.spans[s as usize].node } else { NONE };
            let mut up = b;
            while at == NONE && up != NO_BOX {
                at = self.l.boxes[up].node;
                up = self.l.boxes[up].anchor;
            }
        }
        while let Some(e) = self.dom.elem(at) {
            let s = &e.style;
            add(s);
            let apart = s.float != FloatSide::None || crate::layout::is_absolute(s);
            if apart || matches!(s.display, Display::InlineBlock | Display::InlineFlex | Display::InlineGrid) || &*e.tag == "button" {
                break;
            }
            at = self.dom.node(at).parent;
        }
        out
    }

    /// Строки, которым нужно многоточие: где резать и где его ставить.
    fn cuts(&mut self, b: usize, f: &Flow) -> HashMap<usize, (f32, f32)> {
        let mut out = HashMap::new();
        let css = &f.css;
        if css.text_overflow != TextOverflow::Ellipsis || !css.clips() {
            return out;
        }
        let area = self.l.content_box(b);
        let left = area.x - self.l.boxes[b].x;
        let limit = left + area.w;
        let dots = self.shaper.width(css, "…");
        let ends = |p: &crate::inline::TextPart| {
            let t = &f.texts[p.text as usize];
            (p.from..p.to)
                .map(|g| {
                    let glyph = &t.glyphs[g as usize].1;
                    let space = t.text.as_bytes().get(glyph.start as usize) == Some(&b' ');
                    (f.xs[(p.first + g - p.from) as usize] + glyph.advance, space)
                })
                .collect::<Vec<_>>()
        };
        let mut lines: Vec<Vec<(f32, bool)>> = vec![vec![]; f.lines.len()];
        for p in &f.parts {
            if let Some(l) = lines.get_mut(p.line as usize) {
                l.extend(ends(p));
            }
        }
        for (n, all) in lines.iter().enumerate() {
            if all.iter().any(|(x, space)| !space && *x > limit + 0.01) {
                let cut = limit - dots;
                let at = all.iter().map(|e| e.0).filter(|x| *x <= cut + 0.01).fold(left, f32::max);
                out.insert(n, (cut, at));
            }
        }
        out
    }

    /// Простой текст в одну строку.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, pen: &Pen, inside: bool, css: &Style, text: &str, x: f32, y: f32, color: Rgba) {
        let color = pen.tone.apply(color).fade(pen.alpha);
        let gap = css.letter_spacing.or0(0.0);
        let mut x = x;
        for run in self.shaper.shape(css, text) {
            let mut glyphs = Vec::with_capacity(run.glyphs.len());
            for g in run.glyphs.iter() {
                glyphs.push(GlyphAt { id: g.id, x: x + g.dx, y: y - g.dy });
                x += g.advance + gap;
            }
            self.put(pen, inside, Draw::Text { font: run.font, size: css.fs(), color, blur: 0.0, glyphs });
        }
    }

    // ------------------------------------------------------------ формы

    fn state(&self, node: Id, css: &Style) -> usize {
        let Some(e) = self.dom.elem(node) else { return 0 };
        if e.disabled() {
            2
        } else if e.state.active && css.accent_color.is_none() {
            1
        } else {
            0
        }
    }
    fn look(&mut self, pen: &Pen, rect: R, radius: f32, fill: Rgba, width: f32, border: Rgba) {
        let f = |c: Rgba| pen.tone.apply(c).fade(pen.alpha);
        let draw = Draw::Box { rect, radii: [(radius, radius); 4], color: f(fill), borders: [width; 4], colors: [f(border); 4], styles: [BorderStyle::Solid; 4] };
        self.put(pen, false, draw);
    }
    fn focus_ring(&mut self, pen: &Pen, node: Id, r: &R, out: f32, radius: f32) {
        if self.focus == Some(node) && self.focus_visible {
            self.look(pen, grow(r, out + 1.0), radius + 1.0, Rgba::CLEAR, 1.0, WHITE);
            self.look(pen, grow(r, out), radius, Rgba::CLEAR, 2.0, Rgba::hex(0x101010ff));
        }
    }
    fn checkbox(&mut self, pen: &Pen, node: Id, r: &R, css: &Style, on: bool) {
        let state = self.state(node, css);
        let size = r.w.min(r.h);
        let square = R { x: r.x + (r.w - size) / 2.0, y: r.y + (r.h - size) / 2.0, w: size, h: size };
        if on {
            let mut fill = accent(css);
            let mut mark = if low_contrast(fill, WHITE) { Rgba::hex(0x3b3b3bff) } else { WHITE };
            match state {
                1 => fill = ACCENT_PRESSED,
                2 => (fill, mark) = (Rgba::hex(0xc4c4c4c6), Rgba::hex(0xffffff99)),
                _ => {}
            }
            self.look(pen, square, 2.5, fill, 0.0, fill);
            let color = pen.tone.apply(mark).fade(pen.alpha);
            self.put(pen, false, Draw::Check { rect: square, color });
        } else {
            let frame = Rgba::hex([0x767676ff, 0x8d8d8dff, 0x7676764d][state]);
            self.look(pen, square, 2.5, if state == 2 { Rgba::hex(0xf5f5f5ad) } else { WHITE }, 1.0, frame);
        }
        self.focus_ring(pen, node, r, 3.0, 3.0);
    }
    fn range(&mut self, pen: &Pen, node: Id, r: &R, css: &Style, value: f64) {
        let Some(e) = self.dom.elem(node) else { return };
        let range = Range::of(e);
        let state = self.state(node, css);
        let mut fill = accent(css);
        let mut track = Rgba::hex([0xefefefff, 0xf5f5f5ff, 0xefefef4d][state]);
        let mut frame = Rgba::hex([0x76767680, 0x8d8d8d80, 0x7676764d][state]);
        match state {
            1 => fill = ACCENT_PRESSED,
            2 => fill = Rgba::hex(0xcbcbcbff),
            _ if low_contrast(fill, track) => (track, frame) = (Rgba::hex(0x3b3b3bff), Rgba::hex(0x858585ff)),
            _ => {}
        }
        let span = range.max - range.min;
        let part = if span > 0.0 { ((value - range.min) / span) as f32 } else { 0.0 };
        let half = THUMB / 2.0;
        let center = r.x + half + part * (r.w - THUMB);
        let middle = r.y + r.h / 2.0;
        self.look(pen, R { x: r.x, y: middle - 4.0, w: r.w, h: 8.0 }, 4.0, track, 1.0, frame);
        self.look(pen, R { x: r.x, y: middle - 4.0, w: center - r.x, h: 8.0 }, 4.0, fill, 1.0, frame);
        self.look(pen, R { x: center - half, y: middle - half, w: THUMB, h: THUMB }, half, fill, 0.0, fill);
        self.focus_ring(pen, node, r, 1.0, 4.0);
    }
    fn field(&mut self, pen: &Pen, b: usize, node: Id, css: &Style) {
        let Some(e) = self.dom.elem(node) else { return };
        let Some(Control::Text(f)) = &e.control else { return };
        let area = self.l.content_box(b);
        let m = self.shaper.metrics(css);
        let height = m.ascent + m.descent;
        let top = area.y + (area.h - height) / 2.0;
        let base = ((top + m.ascent) * self.ratio + 0.5).floor() / self.ratio;
        let focused = self.focus == Some(node);
        if f.text.is_empty() {
            if let Some(hint) = e.attr("placeholder") {
                let s = e.placeholder.clone().unwrap_or_else(|| e.style.clone());
                let hint = crate::form::one_line(hint);
                self.text(pen, true, &s, &hint, area.x, base, s.text_color().fade(s.opacity));
            }
        } else {
            let dot = bullet(self.shaper, css);
            let shown = f.shown(dot);
            self.text(pen, true, css, &shown, area.x - f.scroll, base, css.text_color());
        }
        if !focused {
            return;
        }
        let dot = bullet(self.shaper, css);
        let shown = f.shown(dot);
        let at = |me: &mut Self, i: usize| area.x - f.scroll + me.shaper.width(css, &shown[..f.to_shown(i, dot)]);
        let x = at(self, f.caret);
        let clip = self.l.padding_box(b);
        if f.caret != f.anchor {
            let other = at(self, f.anchor);
            let (x0, x1) = (x.min(other).max(clip.x), x.max(other).min(clip.right()));
            self.put(pen, true, solid(R { x: x0, y: top, w: (x1 - x0).max(0.0), h: height }, SELECTION.fade(pen.alpha)));
        } else {
            let r = snap(&R { x, y: top, w: 1.0, h: height }, self.ratio);
            self.put(pen, true, solid(r, pen.tone.apply(css.text_color()).fade(pen.alpha)));
        }
    }
}

/// Знак пароля: `•`, а если его нет в шрифте, `*`.
pub fn bullet(shaper: &mut Shaper, css: &Style) -> char {
    let fonts = shaper.fonts(css);
    if fonts.iter().any(|f| shaper.engine.has_glyph(*f, '•')) { '•' } else { '*' }
}

pub fn can_select(dom: &Dom, node: Id, css: &Style) -> bool {
    node != NONE
        && css.user_select != UserSelect::None
        && css.visibility == Visibility::Visible
        && !dom.elem(dom.node(node).parent).is_some_and(|e| matches!(&*e.tag, "button" | "input"))
        && matches!(dom.node(node).kind, Kind::Text(_))
}

/// Сквозной номер первого глифа каждого текста.
pub fn glyph_bases(l: &Layout) -> HashMap<(usize, u32), u32> {
    let mut out = HashMap::new();
    let mut n = 0;
    for (b, x) in l.boxes.iter().enumerate() {
        if let BoxKind::Lines(f) = &x.kind {
            for (i, t) in f.texts.iter().enumerate() {
                out.insert((b, i as u32), n);
                n += t.glyphs.len() as u32;
            }
        }
    }
    out
}

fn grow(r: &R, by: f32) -> R {
    R { x: r.x - by, y: r.y - by, w: (r.w + 2.0 * by).max(0.0), h: (r.h + 2.0 * by).max(0.0) }
}
pub fn solid(rect: R, color: Rgba) -> Draw {
    rounded(rect, NO_RADII, color)
}
pub fn rounded(rect: R, radii: Radii, color: Rgba) -> Draw {
    Draw::Box { rect, radii, color, borders: [0.0; 4], colors: [Rgba::CLEAR; 4], styles: [BorderStyle::None; 4] }
}

fn accent(css: &Style) -> Rgba {
    let Some(c) = css.accent_color.map(|c| c.get(css.text_color())) else { return ACCENT };
    // Прозрачный цвет ложится на белый.
    let f = |v: f32| v * c.a + 1.0 - c.a;
    Rgba { r: f(c.r), g: f(c.g), b: f(c.b), a: 1.0 }
}
fn low_contrast(a: Rgba, back: Rgba) -> bool {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let lum = |c: Rgba| 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b);
    lum(back) + 0.05 < 3.0 * (lum(a) + 0.05)
}

/// Линия градиента и места его цветов.
fn gradient(image: &Image, tile: &R, ink: Rgba, look: &dyn Fn(Rgba) -> Rgba) -> Option<Fill> {
    let (cx, cy) = (tile.x + tile.w / 2.0, tile.y + tile.h / 2.0);
    match image {
        Image::Linear(dir, stops) => {
            let (dx, dy) = match dir {
                Direction::Angle(a) => {
                    let (s, c) = a.to_radians().sin_cos();
                    (s, -c)
                }
                Direction::To(x, y) if *x != 0 && *y != 0 => {
                    let (x, y) = (*x as f32 * tile.h, *y as f32 * tile.w);
                    let n = x.hypot(y).max(f32::MIN_POSITIVE);
                    (x / n, y / n)
                }
                Direction::To(x, y) => (*x as f32, *y as f32),
            };
            let len = tile.w * dx.abs() + tile.h * dy.abs();
            let (hx, hy) = (dx * len / 2.0, dy * len / 2.0);
            Some(Fill::Linear { from: (cx - hx, cy - hy), to: (cx + hx, cy + hy), stops: places(stops, len, ink, look) })
        }
        Image::Radial { circle, size, at, stops } => {
            let (x, y) = (at.0.or0(tile.w), at.1.or0(tile.h));
            let (l, r) = (x.abs(), (tile.w - x).abs());
            let (t, b) = (y.abs(), (tile.h - y).abs());
            let (near, far) = ((l.min(r), t.min(b)), (l.max(r), t.max(b)));
            let q = std::f32::consts::SQRT_2;
            let round = |v: f32| (v, v);
            let radius = match (size, circle) {
                (RadialSize::Lens(a, _), true) => round(a.or0(tile.w)),
                (RadialSize::Lens(a, b), false) => (a.or0(tile.w), b.or0(tile.h)),
                (RadialSize::NearSide, true) => round(near.0.min(near.1)),
                (RadialSize::NearSide, false) => near,
                (RadialSize::FarSide, true) => round(far.0.max(far.1)),
                (RadialSize::FarSide, false) => far,
                (RadialSize::NearCorner, true) => round(near.0.hypot(near.1)),
                (RadialSize::NearCorner, false) => (near.0 * q, near.1 * q),
                (RadialSize::FarCorner, true) => round(far.0.hypot(far.1)),
                (RadialSize::FarCorner, false) => (far.0 * q, far.1 * q),
            };
            Some(Fill::Radial { at: (tile.x + x, tile.y + y), radius, stops: places(stops, radius.0, ink, look) })
        }
        _ => None,
    }
}

fn places(stops: &[Stop], len: f32, ink: Rgba, look: &dyn Fn(Rgba) -> Rgba) -> Vec<(f32, Rgba)> {
    let last = stops.len() - 1;
    let mut at: Vec<Option<f32>> = Vec::new();
    let mut top = f32::MIN;
    for (i, s) in stops.iter().enumerate() {
        let own = s.at.as_ref().map(|l| if len > 0.0 { l.or0(len) / len } else { 0.0 });
        let v = own.or(if i == 0 { Some(0.0) } else if i == last { Some(1.0) } else { None });
        // Цвет не может стоять раньше прошлого.
        at.push(v.map(|v| {
            top = top.max(v);
            top
        }));
    }
    let mut prev = 0;
    for i in 1..at.len() {
        if let (Some(a), Some(b)) = (at[prev], at[i]) {
            for k in prev + 1..i {
                at[k] = Some(a + (b - a) * (k - prev) as f32 / (i - prev) as f32);
            }
            prev = i;
        }
    }
    let color = |i: usize| stops[i].color.map(|c| look(c.get(ink)));
    let at = at.into_iter().map(|a| a.unwrap_or(0.0)).enumerate();
    at.map(|(i, a)| {
        // Подсказка не бывает крайней, и рядом с ней нет другой подсказки.
        let between = || Some(color(i.checked_sub(1)?)?.mix(color((i + 1).min(last))?, 0.5));
        (a, color(i).or_else(between).unwrap_or(Rgba::CLEAR))
    })
    .collect()
}

/// Цветные полосы коробки для отладки: поля, рамка, отступы, содержимое.
pub fn debug_box(l: &Layout, b: usize, out: &mut Vec<Item>) {
    let x = &l.boxes[b].layout;
    let border = l.border_box(b);
    let m = &x.margin;
    let outer = border.inset([-m.top.max(0.0), -m.right.max(0.0), -m.bottom.max(0.0), -m.left.max(0.0)]);
    let (padding, content) = (l.padding_box(b), l.content_box(b));
    let mut ring = |a: &R, i: &R, c: u32| {
        let strips = [
            R { x: a.x, y: a.y, w: a.w, h: i.y - a.y },
            R { x: a.x, y: i.bottom(), w: a.w, h: a.bottom() - i.bottom() },
            R { x: a.x, y: i.y, w: i.x - a.x, h: i.h },
            R { x: i.right(), y: i.y, w: a.right() - i.right(), h: i.h },
        ];
        for r in strips.into_iter().filter(|r| !r.is_empty()) {
            out.push(Item { m: Affine::ONE, clip: None, draw: solid(r, Rgba::hex(c)) });
        }
    };
    ring(&outer, &border, 0xf26b1d73);
    ring(&border, &padding, 0xffc24b99);
    ring(&padding, &content, 0x2ec4b673);
    out.push(Item { m: Affine::ONE, clip: None, draw: solid(content, Rgba::hex(0x4c6ef566)) });
}
/// Линия вокруг прямоугольника.
pub fn debug_line(r: &R, by: f32, w: f32, c: u32) -> Item {
    let color = Rgba::hex(c);
    let draw = Draw::Box { rect: grow(r, by), radii: NO_RADII, color: Rgba::CLEAR, borders: [w; 4], colors: [color; 4], styles: [BorderStyle::Solid; 4] };
    Item { m: Affine::ONE, clip: None, draw }
}

//! Готовит список `Item` для видеокарты: простые прямоугольники отдаёт как
//! есть, остальное рисует `Raster` в плитки, которые живут между кадрами.
use crate::layout::{bounds, R};
use crate::paint::{Clip, Draw, Fill, Item, Radii, NO_RADII};
use crate::raster::{Loader, Outline, Pixmap, Raster};
use crate::style::BorderStyle;
use crate::text::{FontId, Seg};
use crate::value::{Affine, Rgba};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Рисунок больше этого, в точках экрана, делится на куски: при прокрутке
/// дорисовываются только те, что появились.
const LARGE: f32 = 200_000.0;
/// Сторона куска.
const PIECE: f32 = 256.0;
/// Столько кадров плитка живёт без дела.
const KEEP: u64 = 40;

/// Шаг рисования на видеокарте. Всё в пикселях CSS, `mask` обрезает.
#[derive(Clone, Debug, PartialEq)]
pub enum Op<T> {
    Quad { rect: R, radii: [f32; 4], color: Rgba, borders: [f32; 4], border: Rgba, mask: R },
    Tile { rect: R, image: T, mask: R },
}

/// Плитка, которую надо нарисовать.
struct Job {
    key: u64,
    size: (u32, u32),
    item: Item,
    base: Affine,
}
impl Job {
    /// Шрифты и картинки читает только основной поток.
    fn alone(&self) -> bool {
        matches!(&self.item.draw, Draw::Text { .. } | Draw::Nine { .. } | Draw::Fill { fill: Fill::Image { .. }, .. })
    }
    fn paint(&self, raster: &mut Raster, outline: &mut Outline, load: &mut Loader) -> Option<Pixmap> {
        let mut pix = Pixmap::new(self.size.0, self.size.1)?;
        raster.draw(&mut pix, std::slice::from_ref(&self.item), self.base, outline, load);
        Some(pix)
    }
}
/// Меньше стольких точек лишние потоки не окупаются.
const SHARE: u64 = 200_000;

/// Рисует плитки. Большую работу делят до четырёх потоков.
fn paint_all(jobs: &[Job], raster: &mut Raster, outline: &mut Outline, load: &mut Loader) -> Vec<Option<Pixmap>> {
    raster.trim();
    let mut done: Vec<Option<Pixmap>> = jobs.iter().map(|_| None).collect();
    let free: Vec<usize> = (0..jobs.len()).filter(|i| !jobs[*i].alone()).collect();
    let area: u64 = free.iter().map(|i| jobs[*i].size.0 as u64 * jobs[*i].size.1 as u64).sum();
    // Число ядер на Android читается из файлов, это полмиллисекунды.
    static CORES: OnceLock<usize> = OnceLock::new();
    let cores = || *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    let more = if area < SHARE { 0 } else { cores().min(4).min(free.len()) - 1 };
    let next = AtomicUsize::new(0);
    let work = || {
        let (mut raster, mut out) = (Raster::default(), vec![]);
        while let Some(i) = free.get(next.fetch_add(1, Ordering::Relaxed)) {
            out.push((*i, jobs[*i].paint(&mut raster, &mut |_, _, _| None, &mut |_| None)));
        }
        out
    };
    std::thread::scope(|s| {
        // Поток мог не создаться: тогда его долю сделают остальные.
        let threads: Vec<_> = (0..more).filter_map(|_| std::thread::Builder::new().name("rakit".into()).spawn_scoped(s, work).ok()).collect();
        for (i, job) in jobs.iter().enumerate().filter(|j| j.1.alone()) {
            done[i] = job.paint(raster, outline, load);
        }
        let mut parts = work();
        threads.into_iter().filter_map(|t| t.join().ok()).for_each(|p| parts.extend(p));
        parts.into_iter().for_each(|(i, p)| done[i] = p);
    });
    // Сорвавшийся поток уносит свои плитки с собой.
    for i in free.into_iter().filter(|i| done[*i].is_none()).collect::<Vec<_>>() {
        done[i] = jobs[i].paint(raster, outline, load);
    }
    done
}

struct Tile<T> {
    image: T,
    used: u64,
}

pub struct Tiles<T> {
    raster: Raster,
    map: HashMap<u64, Tile<T>>,
    frame: u64,
    /// Рамки глифов в пикселях.
    boxes: HashMap<(FontId, u32, u32), Option<R>>,
    gone: Vec<T>,
    /// Сколько плиток нарисовано за последний кадр.
    pub fresh: usize,
}

impl<T> Default for Tiles<T> {
    fn default() -> Self {
        Tiles { raster: Raster::default(), map: HashMap::new(), frame: 0, boxes: HashMap::new(), gone: vec![], fresh: 0 }
    }
}

fn is_shift(m: &Affine) -> bool {
    m.0[..4] == [1.0, 0.0, 0.0, 1.0]
}
fn moved(r: &R, x: f32, y: f32) -> R {
    R { x: r.x + x, y: r.y + y, ..*r }
}
fn meets(a: &R, b: &R) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// Обрезка предмета с рамкой `at`: прямоугольник и нужна ли ещё маска.
fn cut(clip: &Option<Arc<Clip>>, at: &R, screen: &R, k: f32) -> (R, bool) {
    let (mut mask, mut hard) = (*screen, false);
    let mut next = clip.as_ref();
    while let Some(c) = next {
        let r = bounds(&c.m, &c.rect);
        mask = mask.cut(&r);
        let corner = |i: usize| {
            let (w, h) = c.radii[i];
            let x = if i == 0 || i == 3 { r.x } else { r.right() - w };
            let y = if i < 2 { r.y } else { r.bottom() - h };
            w > 0.0 && meets(at, &R { x, y, w, h })
        };
        let inside = at.x >= r.x && at.y >= r.y && at.right() <= r.right() && at.bottom() <= r.bottom();
        // Край обрезки между точками экрана виден как полутон.
        let part = |v: f32| ((v * k).round() - v * k).abs() > 0.02;
        let edge = at.x < r.x && part(r.x) || at.y < r.y && part(r.y) || at.right() > r.right() && part(r.right()) || at.bottom() > r.bottom() && part(r.bottom());
        hard |= if is_shift(&c.m) { edge || (0..4).any(corner) } else { !inside || !c.m.0[1..3].iter().all(|v| *v == 0.0) };
        next = c.outer.as_ref();
    }
    (mask, hard)
}

/// Отпечаток предмета относительно точки `(x, y)`.
struct Print {
    h: DefaultHasher,
    x: f32,
    y: f32,
}
impl Print {
    fn n(&mut self, v: f32) {
        ((v * 64.0).round() as i64).hash(&mut self.h);
    }
    fn fine(&mut self, v: f32) {
        ((v * 65536.0).round() as i64).hash(&mut self.h);
    }
    fn radii(&mut self, r: &Radii) {
        r.iter().for_each(|c| (self.n(c.0), self.n(c.1)).1);
    }
    fn rgba(&mut self, c: &Rgba) {
        c.to_u32().hash(&mut self.h);
    }
    /// Рамка уже в координатах, куда сдвиг матрицы внесён.
    fn rect(&mut self, r: &R) {
        [r.x, r.y, r.w, r.h].iter().for_each(|v| self.n(*v));
    }
    fn matrix(&mut self, m: &Affine) {
        m.0[..4].iter().for_each(|v| self.fine(*v));
        self.n(m.0[4] - self.x);
        self.n(m.0[5] - self.y);
    }
    fn stops(&mut self, s: &[(f32, Rgba)]) {
        s.len().hash(&mut self.h);
        s.iter().for_each(|(t, c)| (self.fine(*t), self.rgba(c)).1);
    }
    fn clip(&mut self, c: &Option<Arc<Clip>>) {
        let mut next = c.as_ref();
        while let Some(c) = next {
            self.matrix(&c.m);
            self.rect(&c.rect);
            self.radii(&c.radii);
            next = c.outer.as_ref();
        }
    }
    fn draw(&mut self, d: &Draw) {
        std::mem::discriminant(d).hash(&mut self.h);
        match d {
            Draw::Box { rect, radii, color, borders, colors, styles } => {
                self.rect(rect);
                self.radii(radii);
                self.rgba(color);
                borders.iter().for_each(|v| self.n(*v));
                colors.iter().for_each(|c| self.rgba(c));
                styles.iter().for_each(|s| (*s as u32).hash(&mut self.h));
            }
            Draw::Fill { rect, radii, fill, tile, repeat } => {
                self.rect(rect);
                self.radii(radii);
                self.rect(tile);
                (repeat.x, repeat.y).hash(&mut self.h);
                match fill {
                    Fill::Linear { from, to, stops } => {
                        [from.0, from.1, to.0, to.1].iter().for_each(|v| self.n(*v));
                        self.stops(stops);
                    }
                    Fill::Radial { at, radius, stops } => {
                        [at.0, at.1, radius.0, radius.1, -1.0].iter().for_each(|v| self.n(*v));
                        self.stops(stops);
                    }
                    Fill::Image { path, alpha, brightness, grayscale } => {
                        path.hash(&mut self.h);
                        [*alpha, *brightness, *grayscale].iter().for_each(|v| self.fine(*v));
                    }
                }
            }
            Draw::Nine { rect, path, cuts, alpha } => {
                self.rect(rect);
                path.hash(&mut self.h);
                cuts.iter().chain([alpha]).for_each(|v| self.fine(*v));
            }
            Draw::Shadow { rect, radii, sigma, color, hole, hole_radii, inset } => {
                self.rect(rect);
                self.radii(radii);
                self.n(*sigma);
                self.rgba(color);
                self.rect(hole);
                self.radii(hole_radii);
                inset.hash(&mut self.h);
            }
            Draw::Text { font, size, color, blur, glyphs } => {
                font.hash(&mut self.h);
                self.fine(*size);
                self.rgba(color);
                self.n(*blur);
                glyphs.iter().for_each(|g| (g.id.hash(&mut self.h), self.n(g.x), self.n(g.y)).2);
            }
            Draw::Check { rect, color } => {
                self.rect(rect);
                self.rgba(color);
            }
        }
    }
}

/// Сдвигает рисунок так, чтобы его матрица стала единичной.
fn shifted(d: &Draw, x: f32, y: f32) -> Draw {
    let mut d = d.clone();
    let at = |r: &mut R| *r = moved(r, x, y);
    match &mut d {
        Draw::Box { rect, .. } | Draw::Nine { rect, .. } | Draw::Check { rect, .. } => at(rect),
        Draw::Shadow { rect, hole, .. } => (at(rect), at(hole)).1,
        Draw::Fill { rect, tile, fill, .. } => {
            at(rect);
            at(tile);
            match fill {
                Fill::Linear { from, to, .. } => [from, to].into_iter().for_each(|p| *p = (p.0 + x, p.1 + y)),
                Fill::Radial { at, .. } => *at = (at.0 + x, at.1 + y),
                Fill::Image { .. } => {}
            }
        }
        Draw::Text { glyphs, .. } => glyphs.iter_mut().for_each(|g| (g.x, g.y) = (g.x + x, g.y + y)),
    }
    d
}

/// Кусок тени, целиком закрытый самой коробкой, пуст.
fn blank(d: &Draw, at: &R) -> bool {
    let Draw::Shadow { hole, hole_radii, inset: false, .. } = d else { return false };
    let by = hole_radii.iter().fold(0f32, |a, r| a.max(r.0).max(r.1)) + 1.0;
    at.x >= hole.x + by && at.y >= hole.y + by && at.right() <= hole.right() - by && at.bottom() <= hole.bottom() - by
}

/// Кусок коробки между её рамками и углами: один цвет.
fn plain(d: &Draw, at: &R) -> Option<Rgba> {
    let Draw::Box { rect, radii, color, borders, .. } = d else { return None };
    let by = radii.iter().fold(0f32, |a, r| a.max(r.0).max(r.1)) + 0.01;
    let i = rect.inset(*borders);
    let inside = at.x >= i.x && at.y >= i.y && at.right() <= i.right() && at.bottom() <= i.bottom();
    let far = at.x >= rect.x + by && at.right() <= rect.right() - by || at.y >= rect.y + by && at.bottom() <= rect.bottom() - by;
    (inside && far).then_some(*color)
}

/// Дальние края тени на кусок не влияют. Они ставятся на одно и то же
/// расстояние, и вдоль всей стороны годится одна плитка.
fn near(d: &Draw, at: &R) -> Option<Draw> {
    let Draw::Shadow { rect, radii, sigma, color, hole, hole_radii, inset } = d else { return None };
    let round = radii.iter().chain(hole_radii).fold(0f32, |a, r| a.max(r.0).max(r.1));
    let by = (sigma * 3.0 + round + 4.0).ceil();
    let fit = |r: &R| {
        let (x, y) = (r.x.max(at.x - by), r.y.max(at.y - by));
        R { x, y, w: r.right().min(at.right() + by) - x, h: r.bottom().min(at.bottom() + by) - y }
    };
    let (rect, hole) = (fit(rect), fit(hole));
    let whole = |r: &R| r.w > 2.0 * round && r.h > 2.0 * round;
    (whole(&rect) && whole(&hole)).then(|| Draw::Shadow { rect, radii: *radii, sigma: *sigma, color: *color, hole, hole_radii: *hole_radii, inset: *inset })
}

/// Прямоугольник, который видеокарта нарисует сама.
fn quad<T>(d: &Draw, mask: R) -> Option<Op<T>> {
    let Draw::Box { rect, radii, color, borders, colors, styles } = d else { return None };
    if radii.iter().any(|r| (r.0 - r.1).abs() > 0.01) {
        return None;
    }
    let shown: Vec<usize> = (0..4).filter(|i| borders[*i] > 0.0 && !matches!(styles[*i], BorderStyle::None | BorderStyle::Hidden)).collect();
    let border = shown.first().map_or(Rgba::CLEAR, |i| colors[*i]);
    if shown.iter().any(|i| styles[*i] != BorderStyle::Solid || colors[*i] != border) {
        return None;
    }
    // Прозрачную рамку поверх заливки точнее смешивает растр.
    if !shown.is_empty() && border.a < 1.0 && color.a > 0.0 {
        return None;
    }
    let mut widths = [0.0; 4];
    shown.iter().for_each(|i| widths[*i] = borders[*i]);
    Some(Op::Quad { rect: *rect, radii: radii.map(|r| r.0), color: *color, borders: widths, border, mask })
}

impl<T: Clone> Tiles<T> {
    /// Картинки, которые больше не нужны.
    pub fn take_gone(&mut self) -> Vec<T> {
        std::mem::take(&mut self.gone)
    }
    /// Забывает всё: файлы или масштаб поменялись.
    pub fn clear(&mut self) {
        self.gone.extend(self.map.drain().map(|t| t.1.image));
        self.raster = Raster::default();
        self.boxes.clear();
    }
    /// Оставляет только плитки последнего кадра: страница стоит на месте.
    pub fn trim(&mut self) {
        let frame = self.frame;
        self.drop_old(|used| used < frame);
    }
    fn drop_old(&mut self, is_old: impl Fn(u64) -> bool) {
        let old: Vec<u64> = self.map.iter().filter(|t| is_old(t.1.used)).map(|t| *t.0).collect();
        self.gone.extend(old.iter().filter_map(|k| self.map.remove(k)).map(|t| t.image));
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn glyph_box(&mut self, font: FontId, size: f32, id: u32, outline: &mut Outline) -> Option<R> {
        *self.boxes.entry((font, id, size.to_bits())).or_insert_with(|| {
            let mut all: Option<R> = None;
            let mut add = |x: f32, y: f32| {
                let p = R { x, y, w: 0.0, h: 0.0 };
                all = Some(all.map_or(p, |a| a.join(&p)));
            };
            for s in outline(font, size, id)? {
                match s {
                    Seg::Move(x, y) | Seg::Line(x, y) => add(x, y),
                    Seg::Quad(a, b, x, y) => (add(a, b), add(x, y)).1,
                    Seg::Cubic(a, b, c, d, x, y) => (add(a, b), add(c, d), add(x, y)).2,
                    Seg::Close => {}
                }
            }
            all
        })
    }
    /// Где рисунок оставляет следы.
    fn extent(&mut self, d: &Draw, outline: &mut Outline) -> Option<R> {
        let grow = |r: R, by: f32| R { x: r.x - by, y: r.y - by, w: r.w + 2.0 * by, h: r.h + 2.0 * by };
        match d {
            Draw::Box { rect, .. } | Draw::Fill { rect, .. } | Draw::Nine { rect, .. } | Draw::Check { rect, .. } => Some(*rect),
            Draw::Shadow { hole, inset: true, .. } => Some(*hole),
            Draw::Shadow { rect, sigma, .. } => Some(grow(*rect, sigma * 3.0 + 1.0)),
            Draw::Text { font, size, blur, glyphs, .. } => {
                let mut all: Option<R> = None;
                for g in glyphs {
                    let Some(b) = self.glyph_box(*font, *size, g.id, outline) else { continue };
                    let b = moved(&b, g.x, g.y);
                    all = Some(all.map_or(b, |a| a.join(&b)));
                }
                all.map(|r| grow(r, blur * 3.0))
            }
        }
    }

    /// Кусок рисунка `at` из запаса или нарисованный заново.
    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, item: &Item, draw: &Draw, m: Affine, at: R, (mask, hard): (R, bool), screen: &R, k: f32, jobs: &mut Vec<Job>, out: &mut Vec<Op<u64>>) {
        // Плитка на целых точках экрана.
        let area = if hard { at.cut(&mask) } else { at };
        let (x0, y0) = ((area.x * k + 0.01).floor(), (area.y * k + 0.01).floor());
        let (w, h) = ((area.right() * k - 0.01).ceil() - x0, (area.bottom() * k - 0.01).ceil() - y0);
        if w < 1.0 || h < 1.0 {
            return;
        }
        let (ox, oy) = (x0 / k, y0 / k);
        let mut p = Print { h: DefaultHasher::new(), x: ox, y: oy };
        (w as u32, h as u32, k.to_bits(), hard).hash(&mut p.h);
        if is_shift(&m) {
            p.draw(&shifted(draw, -ox, -oy));
        } else {
            p.matrix(&m);
            p.draw(draw);
        }
        if hard {
            p.clip(&item.clip);
        }
        let key = p.h.finish();
        if let Some(t) = self.map.get_mut(&key) {
            t.used = self.frame;
        } else if !jobs.iter().any(|j| j.key == key) {
            let item = Item { m, clip: if hard { item.clip.clone() } else { None }, draw: draw.clone() };
            jobs.push(Job { key, size: (w as u32, h as u32), item, base: Affine([k, 0.0, 0.0, k, -x0, -y0]) });
        }
        out.push(Op::Tile { rect: R { x: ox, y: oy, w: w / k, h: h / k }, image: key, mask: if hard { *screen } else { mask } });
    }

    /// Готовит кадр. `make` превращает нарисованную плитку в картинку хозяина.
    pub fn compose(&mut self, items: &[Item], screen: R, k: f32, outline: &mut Outline, load: &mut Loader, make: &mut dyn FnMut(Pixmap) -> T) -> Vec<Op<T>> {
        self.frame += 1;
        self.fresh = 0;
        if self.boxes.len() > crate::raster::GLYPHS {
            self.boxes.clear();
        }
        let (mut out, mut jobs): (Vec<Op<u64>>, _) = (Vec::with_capacity(items.len()), vec![]);
        for item in items {
            let shift = is_shift(&item.m);
            // Сдвиг вносится в рисунок. Рамки уже стоят на целых точках экрана,
            // а строки ставятся здесь, чтобы при прокрутке годились те же плитки.
            let draw = if shift {
                let (x, y) = (item.m.0[4], item.m.0[5]);
                let fit = |a: f32, v: f32, step: f32| ((a + v) * k * step).round() / (k * step) - a;
                match &item.draw {
                    Draw::Text { glyphs, .. } => {
                        let a = glyphs.first().map_or((0.0, 0.0), |g| (g.x, g.y));
                        shifted(&item.draw, fit(a.0, x, 4.0), fit(a.1, y, 1.0))
                    }
                    d => shifted(d, x, y),
                }
            } else {
                item.draw.clone()
            };
            let m = if shift { Affine::ONE } else { item.m };
            let Some(local) = self.extent(&draw, outline) else { continue };
            let at = bounds(&m, &local);
            let (mask, hard) = cut(&item.clip, &at, &screen, k);
            if at.is_empty() || mask.is_empty() || !meets(&at, &mask) {
                continue;
            }
            let whole = |r: &R| [r.x, r.y, r.w, r.h].iter().all(|v| ((v * k).round() - v * k).abs() < 0.02);
            if shift && !hard {
                if let Some(q) = quad(&draw, mask).filter(|_| whole(&at)) {
                    out.push(q);
                    continue;
                }
            }
            if at.w * k * at.h * k <= LARGE {
                self.tile(item, &draw, m, at, (mask, hard), &screen, k, &mut jobs, &mut out);
                continue;
            }
            // Сетка кусков стоит на рисунке, а не на экране.
            let (x0, y0) = ((at.x * k + 0.01).floor() / k, (at.y * k + 0.01).floor() / k);
            let side = PIECE / k;
            let first = |from: f32, at: f32| ((at - from) / side).floor().max(0.0) as i32;
            for j in first(y0, mask.y).. {
                let y = y0 + j as f32 * side;
                if y >= mask.bottom().min(at.bottom()) {
                    break;
                }
                for i in first(x0, mask.x).. {
                    let x = x0 + i as f32 * side;
                    if x >= mask.right().min(at.right()) {
                        break;
                    }
                    let piece = at.cut(&R { x, y, w: side, h: side });
                    if piece.is_empty() || shift && blank(&draw, &piece) {
                        continue;
                    }
                    let c = cut(&item.clip, &piece, &screen, k);
                    if let Some(color) = plain(&draw, &piece).filter(|_| shift && !c.1 && whole(&piece)) {
                        if color.a > 0.0 && !c.0.is_empty() {
                            out.push(Op::Quad { rect: piece, radii: [0.0; 4], color, borders: [0.0; 4], border: Rgba::CLEAR, mask: c.0 });
                        }
                        continue;
                    }
                    if !c.0.is_empty() && meets(&piece, &c.0) {
                        let close = if shift { near(&draw, &piece) } else { None };
                        self.tile(item, close.as_ref().unwrap_or(&draw), m, piece, c, &screen, k, &mut jobs, &mut out);
                    }
                }
            }
        }
        for (job, pix) in jobs.iter().zip(paint_all(&jobs, &mut self.raster, outline, load)) {
            if let Some(pix) = pix {
                self.fresh += 1;
                self.map.insert(job.key, Tile { image: make(pix), used: self.frame });
            }
        }
        let out = out.into_iter().filter_map(|op| {
            Some(match op {
                Op::Tile { rect, image, mask } => Op::Tile { rect, image: self.map.get(&image)?.image.clone(), mask },
                Op::Quad { rect, radii, color, borders, border, mask } => Op::Quad { rect, radii, color, borders, border, mask },
            })
        });
        let out = out.collect();
        let frame = self.frame;
        self.drop_old(|used| used + KEEP < frame);
        out
    }
}

/// Собирает кадр на процессоре: так тест сверяет его с прямым рисованием.
pub fn flatten(ops: &[Op<Arc<Pixmap>>], pix: &mut Pixmap, k: f32) {
    let base = Affine([k, 0.0, 0.0, k, 0.0, 0.0]);
    for op in ops {
        match op {
            Op::Quad { rect, radii, color, borders, border, mask } => {
                let draw = Draw::Box {
                    rect: *rect,
                    radii: radii.map(|r| (r, r)),
                    color: *color,
                    borders: *borders,
                    colors: [*border; 4],
                    styles: [BorderStyle::Solid; 4],
                };
                let clip = Some(Arc::new(Clip { rect: *mask, radii: NO_RADII, m: Affine::ONE, outer: None }));
                let item = Item { m: Affine::ONE, clip, draw };
                Raster::default().draw(pix, &[item], base, &mut |_, _, _| None, &mut |_| None);
            }
            Op::Tile { rect, image, mask } => {
                let (x0, y0) = ((rect.x * k).round() as i32, (rect.y * k).round() as i32);
                let (w, h) = (pix.width() as i32, pix.height() as i32);
                for y in 0..image.height() as i32 {
                    for x in 0..image.width() as i32 {
                        let (px, py) = (x0 + x, y0 + y);
                        let seen = mask.has((px as f32 + 0.5) / k, (py as f32 + 0.5) / k);
                        if !seen || px < 0 || py < 0 || px >= w || py >= h {
                            continue;
                        }
                        let s = ((y * image.width() as i32 + x) * 4) as usize;
                        let d = ((py * w + px) * 4) as usize;
                        let a = image.data()[s + 3] as u32;
                        for c in 0..4 {
                            let v = image.data()[s + c] as u32 + (pix.data()[d + c] as u32 * (255 - a) + 127) / 255;
                            pix.data_mut()[d + c] = v.min(255) as u8;
                        }
                    }
                }
            }
        }
    }
}

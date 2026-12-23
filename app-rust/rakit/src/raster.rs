//! Рисует список `Item` на процессоре. Нужен для снимков в тестах и для
//! того, чего нет в GPUI: поворотов, скруглённых обрезок, сложных градиентов.
use crate::layout::R;
use crate::paint::{shrink, Clip, Draw, Fill, Item, Radii};
use crate::style::BorderStyle;
use crate::text::{FontId, Seg};
use crate::value::{Affine, Rgba};
use std::collections::HashMap;
use std::sync::Arc;
use tiny_skia::*;

pub use tiny_skia::Pixmap;

pub type Loader<'a> = dyn FnMut(&str) -> Option<Vec<u8>> + 'a;
pub type Outline<'a> = dyn FnMut(FontId, f32, u32) -> Option<Vec<Seg>> + 'a;

/// Кэши между кадрами: контуры глифов и картинки.
#[derive(Default)]
pub struct Raster {
    glyphs: HashMap<(FontId, u32, u32), Option<Path>>,
    images: HashMap<Arc<str>, Option<Pixmap>>,
}

fn matrix(m: &Affine) -> Transform {
    let [a, b, c, d, e, f] = m.0;
    Transform::from_row(a, b, c, d, e, f)
}
fn color(c: Rgba) -> Color {
    let u = |v: f32| v.clamp(0.0, 1.0);
    Color::from_rgba(u(c.r), u(c.g), u(c.b), u(c.a)).unwrap_or(Color::TRANSPARENT)
}
fn paint(c: Rgba) -> Paint<'static> {
    Paint { shader: Shader::SolidColor(color(c)), anti_alias: true, ..Paint::default() }
}

fn push_rounded(p: &mut PathBuilder, r: &R, c: &Radii) {
    // Дуга четверти эллипса кривой Безье.
    const K: f32 = 0.447_715_24;
    let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
    p.move_to(x0 + c[0].0, y0);
    p.line_to(x1 - c[1].0, y0);
    if c[1].0 > 0.0 {
        p.cubic_to(x1 - c[1].0 * K, y0, x1, y0 + c[1].1 * K, x1, y0 + c[1].1);
    }
    p.line_to(x1, y1 - c[2].1);
    if c[2].0 > 0.0 {
        p.cubic_to(x1, y1 - c[2].1 * K, x1 - c[2].0 * K, y1, x1 - c[2].0, y1);
    }
    p.line_to(x0 + c[3].0, y1);
    if c[3].0 > 0.0 {
        p.cubic_to(x0 + c[3].0 * K, y1, x0, y1 - c[3].1 * K, x0, y1 - c[3].1);
    }
    p.line_to(x0, y0 + c[0].1);
    if c[0].0 > 0.0 {
        p.cubic_to(x0, y0 + c[0].1 * K, x0 + c[0].0 * K, y0, x0 + c[0].0, y0);
    }
    p.close();
}
fn shape(r: &R, c: &Radii) -> Option<Path> {
    if r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let mut p = PathBuilder::new();
    push_rounded(&mut p, r, c);
    p.finish()
}
fn polygon(points: &[(f32, f32)]) -> Option<Path> {
    let mut p = PathBuilder::new();
    p.move_to(points[0].0, points[0].1);
    points[1..].iter().for_each(|q| p.line_to(q.0, q.1));
    p.close();
    p.finish()
}

/// Цвета градиента. CSS смешивает их с учётом прозрачности, поэтому между
/// цветами разной прозрачности нужны промежуточные.
fn stops(list: &[(f32, Rgba)], from: f32, to: f32) -> Vec<GradientStop> {
    let at = |t: f32| if to > from { (t - from) / (to - from) } else { 0.0 };
    let mut out = Vec::new();
    for (i, (t, c)) in list.iter().enumerate() {
        if let Some((t0, c0)) = i.checked_sub(1).map(|k| list[k]).filter(|p| p.1.a != c.a && *t > p.0) {
            for k in 1..16 {
                let k = k as f32 / 16.0;
                out.push(GradientStop::new(at(t0 + (t - t0) * k), color(c0.mix(*c, k))));
            }
        }
        out.push(GradientStop::new(at(*t), color(*c)));
    }
    out
}

/// Размытие по Гауссу одной плоскости.
fn blur(a: &mut Vec<f32>, w: usize, h: usize, sigma: f32) {
    if sigma <= 0.05 || w == 0 || h == 0 {
        return;
    }
    // Оба прохода идут по столбцам целыми строками: так быстрее для памяти.
    blur_down(a, w, h, sigma);
    let mut t = turn(a, w, h);
    blur_down(&mut t, h, w, sigma);
    *a = turn(&t, h, w);
}
fn turn(a: &[f32], w: usize, h: usize) -> Vec<f32> {
    const B: usize = 16;
    let mut out = vec![0.0; a.len()];
    for y0 in (0..h).step_by(B) {
        for x0 in (0..w).step_by(B) {
            for y in y0..(y0 + B).min(h) {
                for x in x0..(x0 + B).min(w) {
                    out[x * h + y] = a[y * w + x];
                }
            }
        }
    }
    out
}
fn add(sum: &mut [f32], row: &[f32], k: f32) {
    sum.iter_mut().zip(row).for_each(|(s, v)| *s += v * k);
}
fn blur_down(a: &mut [f32], w: usize, h: usize, sigma: f32) {
    let mut out = vec![0.0f32; a.len()];
    if sigma < 3.0 {
        let n = (sigma * 3.0).ceil() as i32;
        let kernel: Vec<f32> = (-n..=n).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = kernel.iter().sum();
        for (y, to) in out.chunks_exact_mut(w).enumerate() {
            for (k, v) in kernel.iter().enumerate() {
                let from = y as i32 + k as i32 - n;
                if (0..h as i32).contains(&from) {
                    add(to, &a[from as usize * w..][..w], v / sum);
                }
            }
        }
        a.copy_from_slice(&out);
        return;
    }
    // Большие размытия идут тремя проходами скользящего среднего
    // с дробной шириной окна: крайние строки берутся частью.
    let size = (4.0 * sigma * sigma + 1.0).sqrt();
    let r = (size - 1.0) / 2.0;
    let (whole, rest) = (r.floor() as i64, r.fract());
    let mut sum = vec![0.0f32; w];
    for _ in 0..3 {
        let row = |i: i64| (0..h as i64).contains(&i).then(|| &a[i as usize * w..][..w]);
        sum.fill(0.0);
        (0..whole).filter_map(row).for_each(|r| add(&mut sum, r, 1.0));
        for (y, to) in out.chunks_exact_mut(w).enumerate() {
            let y = y as i64;
            if let Some(r) = row(y + whole) {
                add(&mut sum, r, 1.0);
            }
            to.iter_mut().zip(&sum).for_each(|(t, s)| *t = s / size);
            for edge in [y - whole - 1, y + whole + 1] {
                if let Some(r) = row(edge) {
                    add(to, r, rest / size);
                }
            }
            if let Some(r) = row(y - whole) {
                add(&mut sum, r, -1.0);
            }
        }
        a.copy_from_slice(&out);
    }
    // Накопленная сумма может уйти чуть ниже нуля.
    a.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
}

#[test]
fn blur_keeps_the_sum_and_spreads_by_sigma() {
    for sigma in [1.5f32, 8.0] {
        let n = 101;
        let mut a = vec![0.0; n * n];
        a[50 * n + 50] = 1.0;
        blur(&mut a, n, n, sigma);
        let at = |i: usize| ((i % n) as f32 - 50.0, a[i]);
        let sum: f32 = a.iter().sum();
        let spread: f32 = (0..a.len()).map(at).map(|(x, v)| x * x * v).sum();
        assert!((sum - 1.0).abs() < 0.01, "{sigma}: {sum}");
        assert!((spread.sqrt() / sigma - 1.0).abs() < 0.03, "{sigma}: {}", spread.sqrt());
        assert!((a[50 * n + 40] - a[40 * n + 50]).abs() < 1e-5);
    }
}

/// Уменьшает картинку вдвое.
fn half(p: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (p.width().div_ceil(2), p.height().div_ceil(2));
    let mut out = Pixmap::new(w, h)?;
    let (src, sw, sh) = (p.data(), p.width(), p.height());
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                let at = |dx: u32, dy: u32| src[(((y * 2 + dy).min(sh - 1) * sw + (x * 2 + dx).min(sw - 1)) * 4 + c) as usize] as u32;
                out.data_mut()[((y * w + x) * 4 + c) as usize] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
            }
        }
    }
    Some(out)
}

struct Target<'a> {
    pix: &'a mut Pixmap,
    base: Affine,
    m: Affine,
    mask: Option<&'a Mask>,
}

impl Target<'_> {
    fn t(&self) -> Transform {
        matrix(&self.base.then(&self.m))
    }
    fn scale(&self) -> f32 {
        let m = self.base.then(&self.m).0;
        (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
    }
    fn fill(&mut self, path: Option<Path>, c: Rgba) {
        if let Some(p) = path.filter(|_| c.a > 0.0) {
            self.pix.fill_path(&p, &paint(c), FillRule::Winding, self.t(), self.mask);
        }
    }
    fn ring(&mut self, outer: &R, oc: &Radii, inner: &R, ic: &Radii, c: Rgba, mask: Option<&Mask>) {
        let mut p = PathBuilder::new();
        push_rounded(&mut p, outer, oc);
        if inner.w > 0.0 && inner.h > 0.0 {
            push_rounded(&mut p, inner, ic);
        }
        if let Some(p) = p.finish().filter(|_| c.a > 0.0) {
            self.pix.fill_path(&p, &paint(c), FillRule::EvenOdd, self.t(), mask);
        }
    }
    fn clipped(&self, path: Option<Path>) -> Option<Mask> {
        let path = path?;
        let mut m = match self.mask {
            Some(m) => m.clone(),
            None => {
                let mut m = Mask::new(self.pix.width(), self.pix.height())?;
                m.fill_path(&path, FillRule::Winding, true, self.t());
                return Some(m);
            }
        };
        m.intersect_path(&path, FillRule::Winding, true, self.t());
        Some(m)
    }

    fn borders(&mut self, r: &R, radii: &Radii, w: &[f32; 4], colors: &[Rgba; 4], styles: &[BorderStyle; 4]) {
        let sides: Vec<usize> = (0..4).filter(|i| w[*i] > 0.0 && !matches!(styles[*i], BorderStyle::None | BorderStyle::Hidden)).collect();
        if sides.is_empty() {
            return;
        }
        let same = sides.iter().all(|i| colors[*i] == colors[sides[0]] && styles[*i] == styles[sides[0]]);
        if same && sides.len() == 4 || same && !matches!(styles[sides[0]], BorderStyle::Dashed | BorderStyle::Dotted) {
            self.side(None, r, radii, w, colors[sides[0]], styles[sides[0]], self.mask.cloned().as_ref());
            return;
        }
        let i = r.inset(*w);
        let outer = [(r.x, r.y), (r.right(), r.y), (r.right(), r.bottom()), (r.x, r.bottom())];
        let (ix1, iy1) = (i.x + i.w.max(0.0), i.y + i.h.max(0.0));
        let mut inner = [(i.x, i.y), (ix1, i.y), (ix1, iy1), (i.x, iy1)];
        // На скруглённых углах граница сторон идёт дальше, внутрь дуги.
        for k in 0..4 {
            let (o, n) = (outer[k], &mut inner[k]);
            let (dx, dy) = (n.0 - o.0, n.1 - o.1);
            let grow = |d: f32, c: f32| if d != 0.0 { c / d.abs() } else { 0.0 };
            let half = |d: f32, size: f32| if d != 0.0 { size / 2.0 / d.abs() } else { f32::MAX };
            let limit = half(dx, r.w).min(half(dy, r.h)).max(1.0);
            let s = grow(dx, radii[k].0).max(grow(dy, radii[k].1)).clamp(1.0, limit);
            *n = (o.0 + dx * s, o.1 + dy * s);
        }
        for k in sides {
            let next = (k + 1) % 4;
            let mask = self.clipped(polygon(&[outer[k], outer[next], inner[next], inner[k]]));
            self.side(Some(k), r, radii, w, colors[k], styles[k], mask.as_ref());
        }
    }
    /// Рамка одного вида: вся или одна сторона, которую вырезает `mask`.
    #[allow(clippy::too_many_arguments)]
    fn side(&mut self, only: Option<usize>, r: &R, radii: &Radii, w: &[f32; 4], c: Rgba, style: BorderStyle, mask: Option<&Mask>) {
        let part = |k: f32| {
            let e = w.map(|v| v * k);
            (r.inset(e), shrink(radii, e))
        };
        let (inner, ic) = part(1.0);
        match style {
            BorderStyle::Double if w.iter().any(|v| *v >= 3.0) => {
                let third = |v: f32| (v / 3.0).round().max(1.0);
                let a = w.map(third);
                let b: [f32; 4] = std::array::from_fn(|i| (w[i] - third(w[i])).max(0.0));
                self.ring(r, radii, &r.inset(a), &shrink(radii, a), c, mask);
                self.ring(&r.inset(b), &shrink(radii, b), &inner, &ic, c, mask);
            }
            BorderStyle::Groove | BorderStyle::Ridge => {
                let (mid, mc) = part(0.5);
                let dark = Rgba { r: c.r * 0.66, g: c.g * 0.66, b: c.b * 0.66, a: c.a };
                let flip = only.is_none_or(|k| k == 0 || k == 3) == (style == BorderStyle::Groove);
                let (a, b) = if flip { (dark, c) } else { (c, dark) };
                self.ring(r, radii, &mid, &mc, a, mask);
                self.ring(&mid, &mc, &inner, &ic, b, mask);
            }
            BorderStyle::Dashed | BorderStyle::Dotted => {
                let wide = only.map_or(w[0], |k| w[k]);
                let (mid, mc) = part(0.5);
                let round = style == BorderStyle::Dotted && wide > 1.0;
                let dash = match style {
                    BorderStyle::Dotted => wide,
                    _ if wide >= 3.0 => wide * 2.0,
                    _ => wide * 3.0,
                };
                let line = |p: Path, len: f32, me: &mut Self, open: bool| {
                    // Штрихи подгоняются так, чтобы их помещалось целое число.
                    let n = if open { ((len + dash) / (2.0 * dash)).round().max(1.0) } else { (len / (2.0 * dash)).round().max(1.0) };
                    let gap = if open { if n > 1.0 { (len - n * dash) / (n - 1.0) } else { len } } else { len / n - dash };
                    let array = if round { vec![0.001, (dash + gap).max(0.1)] } else { vec![dash, gap.max(0.1)] };
                    let stroke = Stroke {
                        width: wide,
                        line_cap: if round { LineCap::Round } else { LineCap::Butt },
                        dash: StrokeDash::new(array, if round { -dash / 2.0 } else { 0.0 }),
                        ..Stroke::default()
                    };
                    me.pix.stroke_path(&p, &paint(c), &stroke, me.t(), mask);
                };
                let square = radii.iter().all(|c| c.0 == 0.0);
                match only {
                    None if !square => {
                        let arc = |c: (f32, f32)| std::f32::consts::FRAC_PI_4 * (c.0 + c.1) - (c.0 + c.1);
                        let len = 2.0 * (mid.w + mid.h) + mc.iter().map(|c| arc(*c)).sum::<f32>();
                        if let Some(p) = shape(&mid, &mc) {
                            line(p, len, self, false);
                        }
                    }
                    _ => {
                        let ends = |k: usize| match k {
                            0 => ((r.x, mid.y), (r.right(), mid.y)),
                            1 => ((mid.right(), r.y), (mid.right(), r.bottom())),
                            2 => ((r.x, mid.bottom()), (r.right(), mid.bottom())),
                            _ => ((mid.x, r.y), (mid.x, r.bottom())),
                        };
                        for k in only.map_or(0..4, |k| k..k + 1) {
                            let (a, b) = ends(k);
                            let mut p = PathBuilder::new();
                            p.move_to(a.0, a.1);
                            p.line_to(b.0, b.1);
                            if let Some(p) = p.finish() {
                                line(p, (b.0 - a.0) + (b.1 - a.1), self, true);
                            }
                        }
                    }
                }
            }
            _ => self.ring(r, radii, &inner, &ic, c, mask),
        }
    }

    /// Кладёт размытую плоскость: `cover` даёт долю цвета в точке экрана.
    fn soft(&mut self, path: Option<Path>, invert: bool, sigma: f32, c: Rgba, hole: Option<(Option<Path>, bool)>) {
        let (w, h) = (self.pix.width() as usize, self.pix.height() as usize);
        let t = self.t();
        let pad = (sigma * 3.0).ceil() as usize + 1;
        // Поле вокруг экрана, чтобы тень с краёв не пропадала.
        let (bw, bh) = (w + 2 * pad, h + 2 * pad);
        let Some(mut m) = Mask::new(bw as u32, bh as u32) else { return };
        if let Some(p) = path {
            m.fill_path(&p, FillRule::Winding, true, t.post_translate(pad as f32, pad as f32));
        }
        let mut a: Vec<f32> = m.data().iter().map(|v| *v as f32 / 255.0).collect();
        if invert {
            a.iter_mut().for_each(|v| *v = 1.0 - *v);
        }
        blur(&mut a, bw, bh, sigma);
        let hole = hole.and_then(|(p, keep)| {
            let mut m = Mask::new(w as u32, h as u32)?;
            if let Some(p) = p {
                m.fill_path(&p, FillRule::Winding, true, t);
            }
            Some((m, keep))
        });
        let premul = [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
        let clip = self.mask;
        let data = self.pix.data_mut();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let mut k = a[(y + pad) * bw + x + pad];
                if let Some((m, keep)) = &hole {
                    let v = m.data()[i] as f32 / 255.0;
                    k *= if *keep { v } else { 1.0 - v };
                }
                if let Some(m) = clip {
                    k *= m.data()[i] as f32 / 255.0;
                }
                if k <= 0.0 {
                    continue;
                }
                for (n, p) in premul.iter().enumerate() {
                    let d = &mut data[i * 4 + n];
                    *d = (p * k * 255.0 + *d as f32 * (1.0 - c.a * k) + 0.5) as u8;
                }
            }
        }
    }

    fn image(&mut self, area: Option<Path>, p: &Pixmap, tile: &R, alpha: f32) {
        let Some(area) = area else { return };
        // Сильное уменьшение идёт ступенями вдвое, иначе картинка рябит.
        let k = self.scale();
        if p.width() > 1 && p.height() > 1 && p.width() as f32 >= tile.w * k * 2.0 && p.height() as f32 >= tile.h * k * 2.0 {
            if let Some(p) = half(p) {
                self.image(Some(area), &p, tile, alpha);
            }
            return;
        }
        let t = Transform::from_row(tile.w / p.width() as f32, 0.0, 0.0, tile.h / p.height() as f32, tile.x, tile.y);
        let shader = Pattern::new(p.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, alpha.clamp(0.0, 1.0), t);
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        self.pix.fill_path(&area, &paint, FillRule::Winding, self.t(), self.mask);
    }
}

impl Raster {
    /// Рисует `items` поверх `pix`; `base` переводит пиксели CSS в точки.
    pub fn draw(&mut self, pix: &mut Pixmap, items: &[Item], base: Affine, outline: &mut Outline, load: &mut Loader) {
        let mut last: Option<(Arc<Clip>, Option<Mask>)> = None;
        for item in items {
            if let Some(c) = &item.clip {
                if !last.as_ref().is_some_and(|l| Arc::ptr_eq(&l.0, c)) {
                    last = Some((c.clone(), clip_mask(c, &base, pix.width(), pix.height())));
                }
            }
            let mask = match &item.clip {
                None => None,
                // Обрезка пустая: рисовать нечего.
                Some(_) => match last.as_ref().and_then(|l| l.1.as_ref()) {
                    None => continue,
                    m => m,
                },
            };
            self.item(&mut Target { pix, base, m: item.m, mask }, &item.draw, outline, load);
        }
    }

    fn picture(&mut self, path: &Arc<str>, load: &mut Loader) -> Option<&Pixmap> {
        self.images.entry(path.clone()).or_insert_with(|| Pixmap::decode_png(&load(path)?).ok()).as_ref()
    }
    /// Забывает файл, который изменился.
    pub fn forget(&mut self, path: &str) {
        self.images.remove(path);
    }

    fn item(&mut self, t: &mut Target, draw: &Draw, outline: &mut Outline, load: &mut Loader) {
        match draw {
            Draw::Box { rect, radii, color, borders, colors, styles } => {
                t.fill(shape(rect, radii), *color);
                t.borders(rect, radii, borders, colors, styles);
            }
            Draw::Check { rect, color } => {
                let at = |x: f32, y: f32| (rect.x + x * rect.w, rect.y + y * rect.w);
                let mut p = PathBuilder::new();
                let (a, b, c) = (at(0.2, 0.5), at(0.4, 0.7), at(0.8, 0.2));
                p.move_to(a.0, a.1);
                p.line_to(b.0, b.1);
                p.line_to(c.0, c.1);
                if let Some(p) = p.finish() {
                    let stroke = Stroke { width: 0.16 * rect.w, ..Stroke::default() };
                    t.pix.stroke_path(&p, &paint(*color), &stroke, t.t(), t.mask);
                }
            }
            Draw::Shadow { rect, radii, sigma, color, hole, hole_radii, inset } => {
                let sigma = sigma * t.scale();
                t.soft(shape(rect, radii), *inset, sigma, *color, Some((shape(hole, hole_radii), *inset)));
            }
            Draw::Text { font, size, color, blur, glyphs } => {
                let mut all = PathBuilder::new();
                for g in glyphs {
                    let path = self.glyphs.entry((*font, g.id, size.to_bits())).or_insert_with(|| {
                        let mut p = PathBuilder::new();
                        for s in outline(*font, *size, g.id)? {
                            match s {
                                Seg::Move(x, y) => p.move_to(x, y),
                                Seg::Line(x, y) => p.line_to(x, y),
                                Seg::Quad(a, b, x, y) => p.quad_to(a, b, x, y),
                                Seg::Cubic(a, b, c, d, x, y) => p.cubic_to(a, b, c, d, x, y),
                                Seg::Close => p.close(),
                            }
                        }
                        p.finish()
                    });
                    if let Some(p) = path.clone().and_then(|p| p.transform(Transform::from_translate(g.x, g.y))) {
                        all.push_path(&p);
                    }
                }
                if *blur > 0.0 {
                    let sigma = blur * t.scale();
                    t.soft(all.finish(), false, sigma, *color, None);
                } else {
                    t.fill(all.finish(), *color);
                }
            }
            Draw::Nine { rect, path, cuts, alpha } => {
                let Some(p) = self.picture(path, load).cloned() else { return };
                let (w, h) = (p.width() as f32, p.height() as f32);
                let (sx, sy) = ([0.0, cuts[3], w - cuts[1], w], [0.0, cuts[0], h - cuts[2], h]);
                let k = (rect.w / (cuts[1] + cuts[3]).max(rect.w)).min(rect.h / (cuts[0] + cuts[2]).max(rect.h));
                let dx = [rect.x, rect.x + cuts[3] * k, rect.right() - cuts[1] * k, rect.right()];
                let dy = [rect.y, rect.y + cuts[0] * k, rect.bottom() - cuts[2] * k, rect.bottom()];
                for i in 0..3 {
                    for j in 0..3 {
                        let (a, b) = (sx[i] as i32, sy[j] as i32);
                        let cut = IntRect::from_ltrb(a, b, sx[i + 1] as i32, sy[j + 1] as i32).and_then(|r| p.clone_rect(r));
                        let to = R { x: dx[i], y: dy[j], w: dx[i + 1] - dx[i], h: dy[j + 1] - dy[j] };
                        if let Some(cut) = cut {
                            t.image(shape(&to, &crate::paint::NO_RADII), &cut, &to, *alpha);
                        }
                    }
                }
            }
            Draw::Fill { rect, radii, fill, tile, repeat } => self.fill(t, rect, radii, fill, tile, (repeat.x, repeat.y), load),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, t: &mut Target, rect: &R, radii: &Radii, fill: &Fill, tile: &R, repeat: (bool, bool), load: &mut Loader) {
        if tile.w <= 0.0 || tile.h <= 0.0 {
            return;
        }
        let span = |on: bool, from: f32, to: f32, at: f32, size: f32| {
            if !on {
                return 0..1;
            }
            let a = ((from - at) / size).floor() as i32;
            a..(((to - at) / size).ceil() as i32).clamp(a, a + 4000)
        };
        let (xs, ys) = (span(repeat.0, rect.x, rect.right(), tile.x, tile.w), span(repeat.1, rect.y, rect.bottom(), tile.y, tile.h));
        let rounded = radii.iter().any(|c| c.0 > 0.0);
        let mask = if rounded { t.clipped(shape(rect, radii)) } else { None };
        if rounded && mask.is_none() {
            return;
        }
        let mut t = Target { pix: t.pix, base: t.base, m: t.m, mask: mask.as_ref().or(t.mask) };
        for y in ys {
            for x in xs.clone() {
                let (dx, dy) = (x as f32 * tile.w, y as f32 * tile.h);
                let one = R { x: tile.x + dx, y: tile.y + dy, w: tile.w, h: tile.h };
                let (x0, y0) = (one.x.max(rect.x), one.y.max(rect.y));
                let area = R { x: x0, y: y0, w: one.right().min(rect.right()) - x0, h: one.bottom().min(rect.bottom()) - y0 };
                let Some(path) = shape(&area, &crate::paint::NO_RADII) else { continue };
                let shader = match fill {
                    Fill::Image { path: name, alpha, brightness, grayscale } => {
                        let Some(p) = self.picture(name, load) else { return };
                        if *brightness == 1.0 && *grayscale == 0.0 {
                            let p = p.clone();
                            t.image(Some(path), &p, &one, *alpha);
                        } else {
                            let p = toned(p, *brightness, *grayscale);
                            t.image(Some(path), &p, &one, *alpha);
                        }
                        continue;
                    }
                    Fill::Linear { from, to, stops: list } => {
                        // Цвета могут стоять и за краями линии.
                        let lo = list.first().map_or(0.0, |s| s.0);
                        let hi = list.last().map_or(1.0, |s| s.0).max(lo + 1e-5);
                        let at = |k: f32| Point::from_xy(from.0 + (to.0 - from.0) * k + dx, from.1 + (to.1 - from.1) * k + dy);
                        LinearGradient::new(at(lo), at(hi), stops(list, lo, hi), SpreadMode::Pad, Transform::identity())
                    }
                    Fill::Radial { at, radius, stops: list } => {
                        let hi = list.last().map_or(1.0, |s| s.0).max(1e-5);
                        let (rx, ry) = (radius.0.max(1e-3), radius.1.max(1e-3));
                        let m = Transform::from_row(1.0, 0.0, 0.0, ry / rx, at.0 + dx, at.1 + dy);
                        let zero = Point::from_xy(0.0, 0.0);
                        RadialGradient::new(zero, zero, rx * hi, stops(list, 0.0, hi), SpreadMode::Pad, m)
                    }
                };
                let Some(shader) = shader else { continue };
                let paint = Paint { shader, anti_alias: true, ..Paint::default() };
                t.pix.fill_path(&path, &paint, FillRule::Winding, t.t(), t.mask);
            }
        }
    }
}

fn toned(p: &Pixmap, brightness: f32, grayscale: f32) -> Pixmap {
    let mut out = p.clone();
    for px in out.data_mut().chunks_exact_mut(4) {
        let c = [px[0] as f32, px[1] as f32, px[2] as f32];
        let gray = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for i in 0..3 {
            let v = (c[i] + (gray - c[i]) * grayscale) * brightness;
            px[i] = v.min(px[3] as f32) as u8;
        }
    }
    out
}

fn clip_mask(c: &Arc<Clip>, base: &Affine, w: u32, h: u32) -> Option<Mask> {
    let mut mask: Option<Mask> = None;
    let mut at = Some(c);
    while let Some(c) = at {
        let path = shape(&c.rect, &c.radii)?;
        let t = matrix(&base.then(&c.m));
        match &mut mask {
            Some(m) => m.intersect_path(&path, FillRule::Winding, true, t),
            None => {
                let mut m = Mask::new(w, h)?;
                m.fill_path(&path, FillRule::Winding, true, t);
                mask = Some(m);
            }
        }
        at = c.outer.as_ref();
    }
    mask
}

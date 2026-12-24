//! Доли точек, закрытые контурами букв. Общий растр `tiny_skia` на мелких
//! фигурах тратит почти всё время на подготовку, а букв в кадре сотни.
use crate::value::Rgba;
use tiny_skia::{Mask, Path, PathSegment, Pixmap, Point};

/// Насколько ломаная может отойти от кривой, в точках экрана.
const BEND: f32 = 0.1;

/// Доли точек, закрытые контурами. Отрезок пишет в свою строку площадь
/// справа от себя, сумма слева направо даёт долю каждой точки.
#[derive(Default)]
pub struct Cover {
    w: usize,
    h: usize,
    /// Строки, которые задел хотя бы один контур.
    rows: std::ops::Range<usize>,
    /// В строке `w + 2` числа: правый край пишет на два дальше.
    a: Vec<f32>,
}

impl Cover {
    pub fn start(&mut self, w: usize, h: usize) {
        (self.w, self.h, self.rows) = (w, h, h..0);
        self.a.clear();
        self.a.resize((w + 2) * h, 0.0);
    }

    /// Добавляет контуры; `at` переводит их точки в точки плитки.
    pub fn path(&mut self, path: &Path, at: impl Fn(Point) -> (f32, f32)) {
        let b = path.bounds();
        let c = [(b.left(), b.top()), (b.right(), b.top()), (b.right(), b.bottom()), (b.left(), b.bottom())].map(|c| at(Point::from_xy(c.0, c.1)));
        let (w, h) = (self.w as f32, self.h as f32);
        // Замкнутый контур целиком за краем в сумме ничего не даёт.
        if c.iter().any(|c| !c.0.is_finite() || !c.1.is_finite())
            || c.iter().all(|c| c.0 <= 0.0)
            || c.iter().all(|c| c.0 >= w)
            || c.iter().all(|c| c.1 <= 0.0)
            || c.iter().all(|c| c.1 >= h)
        {
            return;
        }
        let far = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| (a.0 - 2.0 * b.0 + c.0).hypot(a.1 - 2.0 * b.1 + c.1);
        let (mut first, mut last) = ((0.0, 0.0), (0.0, 0.0));
        for s in path.segments() {
            match s {
                PathSegment::MoveTo(p) => {
                    self.edge(last, first);
                    first = at(p);
                    last = first;
                }
                PathSegment::LineTo(p) => {
                    let p = at(p);
                    self.edge(last, p);
                    last = p;
                }
                PathSegment::QuadTo(b, c) => {
                    let (a, b, c) = (last, at(b), at(c));
                    self.curve(a, c, far(a, b, c) / (4.0 * BEND), |t| {
                        let u = 1.0 - t;
                        let f = |a: f32, b: f32, c: f32| u * u * a + 2.0 * u * t * b + t * t * c;
                        (f(a.0, b.0, c.0), f(a.1, b.1, c.1))
                    });
                    last = c;
                }
                PathSegment::CubicTo(b, c, d) => {
                    let (a, b, c, d) = (last, at(b), at(c), at(d));
                    self.curve(a, d, far(a, b, c).max(far(b, c, d)) * 0.75 / BEND, |t| {
                        let u = 1.0 - t;
                        let f = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
                        (f(a.0, b.0, c.0, d.0), f(a.1, b.1, c.1, d.1))
                    });
                    last = d;
                }
                PathSegment::Close => {
                    self.edge(last, first);
                    last = first;
                }
            }
        }
        // Незакрытый контур закрывается сам, как в tiny-skia.
        self.edge(last, first);
    }

    fn curve(&mut self, from: (f32, f32), to: (f32, f32), bend: f32, at: impl Fn(f32) -> (f32, f32)) {
        let n = bend.sqrt().ceil().clamp(1.0, 256.0) as usize;
        let mut p = from;
        for i in 1..n {
            let q = at(i as f32 / n as f32);
            self.edge(p, q);
            p = q;
        }
        self.edge(p, to);
    }

    /// Отрезок режется по краям плитки: слева он весь идёт в нулевой столбец.
    fn edge(&mut self, p: (f32, f32), q: (f32, f32)) {
        if p.1 == q.1 {
            return;
        }
        let (dir, mut p, mut q) = if p.1 < q.1 { (1.0, p, q) } else { (-1.0, q, p) };
        let (w, h) = (self.w as f32, self.h as f32);
        if q.1 <= 0.0 || p.1 >= h {
            return;
        }
        let k = (q.0 - p.0) / (q.1 - p.1);
        if p.1 < 0.0 {
            p = (p.0 - p.1 * k, 0.0);
        }
        if q.1 > h {
            q = (q.0 - (q.1 - h) * k, h);
        }
        let mut from = p;
        for x in if k > 0.0 { [0.0, w] } else { [w, 0.0] } {
            if (from.0 < x) != (q.0 < x) {
                let to = (x, (p.1 + (x - p.0) / k).max(from.1).min(q.1));
                self.part(from, to, k, dir);
                from = to;
            }
        }
        self.part(from, q, k, dir);
    }

    fn part(&mut self, p: (f32, f32), q: (f32, f32), k: f32, dir: f32) {
        let max = self.w as f32;
        // Правее плитки площадь не видна.
        if q.1 <= p.1 || p.0.min(q.0) >= max {
            return;
        }
        let (y0, y1) = (p.1 as usize, (q.1.ceil() as usize).min(self.h));
        self.rows = self.rows.start.min(y0)..self.rows.end.max(y1);
        let mut x = p.0;
        for y in y0..y1 {
            let d = ((y + 1) as f32).min(q.1) - (y as f32).max(p.1);
            let next = x + k * d;
            let row = &mut self.a[y * (self.w + 2)..][..self.w + 2];
            cell(row, x.min(next).clamp(0.0, max), x.max(next).clamp(0.0, max), d * dir);
            x = next;
        }
    }

    /// Заливает накопленные контуры цветом.
    pub fn paint(&self, pix: &mut Pixmap, mask: Option<&Mask>, c: Rgba) {
        let (w, a) = (self.w, c.a.clamp(0.0, 1.0));
        let premul = [c.r, c.g, c.b, 1.0].map(|v| v.clamp(0.0, 1.0) * a * 255.0);
        let data = pix.data_mut();
        for y in self.rows.clone() {
            let mask = mask.map(|m| &m.data()[y * w..][..w]);
            let line = &self.a[y * (w + 2)..][..w];
            let mut sum = 0.0f32;
            for (x, (px, v)) in data[y * w * 4..][..w * 4].chunks_exact_mut(4).zip(line).enumerate() {
                sum += v;
                let k = sum.abs().min(1.0) * mask.map_or(1.0, |m| m[x] as f32 / 255.0);
                // Остаток округления после контура не рисуется.
                if k < 0.002 {
                    continue;
                }
                let rest = 1.0 - a * k;
                for (d, p) in px.iter_mut().zip(&premul) {
                    *d = (p * k + *d as f32 * rest + 0.5) as u8;
                }
            }
        }
    }
}

/// Отрезок внутри одной строки: от `x0` до `x1`, высотой `d` со знаком.
fn cell(row: &mut [f32], x0: f32, x1: f32, d: f32) {
    let (i, j) = (x0 as usize, x1.ceil() as usize);
    let l = x0 - i as f32;
    if j <= i + 1 {
        let m = 0.5 * (x0 + x1) - i as f32;
        row[i] += d - d * m;
        row[i + 1] += d * m;
        return;
    }
    let s = 1.0 / (x1 - x0);
    let r = x1 - (j - 1) as f32;
    let (a0, am) = (0.5 * s * (1.0 - l) * (1.0 - l), 0.5 * s * r * r);
    row[i] += d * a0;
    if j == i + 2 {
        row[i + 1] += d * (1.0 - a0 - am);
    } else {
        let a1 = s * (1.5 - l);
        row[i + 1] += d * (a1 - a0);
        row[i + 2..j - 1].iter_mut().for_each(|v| *v += d * s);
        row[j - 1] += d * (1.0 - a1 - (j - i - 3) as f32 * s - am);
    }
    row[j] += d * am;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{FillRule, PathBuilder, Transform};

    fn square(p: &mut PathBuilder, x0: f32, y0: f32, x1: f32, y1: f32, back: bool) {
        let mut c = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        if back {
            c.reverse();
        }
        p.move_to(c[0].0, c[0].1);
        c[1..].iter().for_each(|q| p.line_to(q.0, q.1));
        p.close();
    }
    fn shares(w: usize, h: usize, path: &Path, shift: f32) -> Vec<f32> {
        let mut c = Cover::default();
        c.start(w, h);
        c.path(path, |p| (p.x + shift, p.y));
        let row = |y: usize| {
            c.a[y * (w + 2)..][..w].iter().scan(0.0f32, |s, v| {
                *s += v;
                Some(s.abs().min(1.0))
            })
        };
        (0..h).flat_map(row).collect()
    }
    fn near(a: &[f32], b: &[f32]) {
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4) && a.len() == b.len(), "{a:?} != {b:?}");
    }

    #[test]
    fn a_rectangle_covers_exact_shares() {
        let mut p = PathBuilder::new();
        square(&mut p, 2.5, 1.0, 5.25, 2.5, false);
        let p = p.finish().unwrap();
        near(&shares(7, 3, &p, 0.0), &[0., 0., 0., 0., 0., 0., 0., 0., 0., 0.5, 1., 1., 0.25, 0., 0., 0., 0.25, 0.5, 0.5, 0.125, 0.]);
        // Начало за левым краем, конец за правым.
        near(&shares(2, 2, &p, -3.0), &[0., 0., 1., 1.]);
        near(&shares(3, 2, &p, 0.0), &[0., 0., 0., 0., 0., 0.5]);
        near(&shares(3, 2, &p, -9.0), &[0.0; 6]);
        near(&shares(3, 2, &p, 9.0), &[0.0; 6]);
    }
    #[test]
    fn holes_stay_open_and_doubles_do_not_add_up() {
        let mut p = PathBuilder::new();
        square(&mut p, 0.0, 0.0, 5.0, 1.0, false);
        square(&mut p, 1.0, 0.0, 3.5, 1.0, true);
        near(&shares(5, 1, &p.finish().unwrap(), 0.0), &[1., 0., 0., 0.5, 1.]);
        let mut p = PathBuilder::new();
        square(&mut p, 1.0, 0.0, 3.0, 1.0, false);
        square(&mut p, 1.0, 0.0, 3.0, 1.0, false);
        near(&shares(4, 1, &p.finish().unwrap(), 0.0), &[0., 1., 1., 0.]);
    }
    fn letter() -> Path {
        let mut p = PathBuilder::new();
        p.move_to(3.0, 2.0);
        p.quad_to(24.0, -6.0, 30.0, 12.0);
        p.cubic_to(36.0, 30.0, 8.0, 34.0, 2.0, 21.0);
        p.close();
        p.move_to(10.0, 9.0);
        p.line_to(12.0, 20.0);
        p.quad_to(22.0, 22.0, 21.0, 10.0);
        p.finish().unwrap()
    }
    #[test]
    fn two_tiles_match_one() {
        let p = letter();
        let (all, left, right) = (shares(36, 32, &p, 0.0), shares(17, 32, &p, 0.0), shares(19, 32, &p, -17.0));
        let both: Vec<f32> = (0..32).flat_map(|y| [&left[y * 17..][..17], &right[y * 19..][..19]].concat()).collect();
        near(&all, &both);
    }
    /// Поворот и маска дают ту же картинку, что и общий растр.
    #[test]
    fn matches_the_common_raster() {
        for (turn, masked) in [(0.0, false), (25.0, false), (0.0, true), (140.0, true)] {
            let t = Transform::from_rotate_at(turn, 16.0, 16.0).post_scale(2.0, 2.0);
            let mut mask = Mask::new(72, 72).unwrap();
            let mut hole = PathBuilder::new();
            square(&mut hole, 10.0, 12.0, 60.0, 50.0, false);
            mask.fill_path(&hole.finish().unwrap(), FillRule::Winding, true, Transform::identity());
            let mask = Some(&mask).filter(|_| masked);
            let (mut a, mut b) = (Pixmap::new(72, 72).unwrap(), Pixmap::new(72, 72).unwrap());
            [&mut a, &mut b].into_iter().for_each(|p| p.data_mut().fill(255));
            let ink = Rgba { r: 0.2, g: 0.4, b: 0.1, a: 0.8 };
            let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
            paint.set_color(tiny_skia::Color::from_rgba(ink.r, ink.g, ink.b, ink.a).unwrap());
            a.fill_path(&letter(), &paint, FillRule::Winding, t, mask);
            let mut c = Cover::default();
            c.start(72, 72);
            c.path(&letter(), |mut p| {
                t.map_point(&mut p);
                (p.x, p.y)
            });
            c.paint(&mut b, mask, ink);
            let off: Vec<u32> = a.data().iter().zip(b.data()).map(|(a, b)| a.abs_diff(*b) as u32).collect();
            let (mean, worst) = (off.iter().sum::<u32>() as f32 / off.len() as f32, off.iter().max().unwrap());
            assert!(mean < 0.6 && *worst < 40, "поворот {turn}, маска {masked}: в среднем {mean}, хуже всего {worst}");
        }
    }
}

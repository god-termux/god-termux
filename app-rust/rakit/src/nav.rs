//! Выбор следующего элемента стрелками, как пространственная навигация Chrome.
use crate::layout::R;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug)]
struct B {
    x: f64,
    y: f64,
    r: f64,
    b: f64,
}

/// К нулю до 1/64 пикселя.
fn unit(v: f32) -> f64 {
    let u = v as f64 * 64.0;
    ((u.abs() + 0.001).trunc() * u.signum()) / 64.0
}

impl B {
    fn of(r: &R) -> B {
        B { x: unit(r.x), y: unit(r.y), r: unit(r.right()), b: unit(r.bottom()) }
    }
    fn common(&self, o: &B) -> Option<B> {
        let c = B { x: self.x.max(o.x), y: self.y.max(o.y), r: self.r.min(o.r), b: self.b.min(o.b) };
        (c.x < c.r && c.y < c.b).then_some(c)
    }
    fn touches(&self, o: &B) -> bool {
        self.x <= o.r && o.x <= self.r && self.y <= o.b && o.y <= self.b
    }
    fn holds(&self, o: &B) -> bool {
        self.x <= o.x && o.r <= self.r && self.y <= o.y && o.b <= self.b
    }
    fn below(&self, o: &B) -> bool {
        self.y >= o.b || (self.y > o.y && self.touches(o))
    }
    fn above(&self, o: &B) -> bool {
        self.b <= o.y || (self.b < o.b && self.touches(o))
    }
    fn right_of(&self, o: &B) -> bool {
        self.x >= o.r || (self.x > o.x && self.touches(o))
    }
    fn left_of(&self, o: &B) -> bool {
        self.r <= o.x || (self.r < o.r && self.touches(o))
    }
}

/// Откуда искать: видимая часть фокуса или край экрана.
fn origin(view: &B, focus: Option<&R>, d: Dir) -> B {
    if let Some(v) = focus.and_then(|f| B::of(f).common(view)) {
        return v;
    }
    let mut o = *view;
    match d {
        Dir::Left => {
            o.x = o.r + 1.0;
            o.r = o.x;
        }
        Dir::Right => {
            o.x -= 1.0;
            o.r = o.x;
        }
        Dir::Down => {
            o.y -= 1.0;
            o.b = o.y;
        }
        Dir::Up => {
            o.y = o.b + 1.0;
            o.b = o.y;
        }
    }
    o
}

fn distance(d: Dir, o: &B, c: &B) -> Option<f64> {
    if c.holds(o) {
        return None;
    }
    let ok = o.holds(c)
        || match d {
            Dir::Up => c.above(o),
            Dir::Down => c.below(o),
            Dir::Left => c.left_of(o),
            Dir::Right => c.right_of(o),
        };
    if !ok {
        return None;
    }
    let side = matches!(d, Dir::Left | Dir::Right);
    let (mut dx, mut dy) = match d {
        Dir::Left => (o.x - c.r.min(o.x), 0.0),
        Dir::Right => (c.x.max(o.r) - o.r, 0.0),
        Dir::Up => (0.0, o.y - c.b.min(o.y)),
        Dir::Down => (0.0, c.y.max(o.b) - o.b),
    };
    if side {
        if o.below(c) {
            dy = o.y - c.b.min(o.y);
        } else if c.below(o) {
            dy = c.y.max(o.b) - o.b;
        }
    } else if o.right_of(c) {
        dx = o.x - c.r.min(o.x);
    } else if c.right_of(o) {
        dx = c.x.max(o.r) - o.r;
    }
    let (w, h) = (o.r - o.x, o.b - o.y);
    // Вес стороны, на которой стоит кандидат, и совпадение по оси.
    let (main, cross, weight, size, lo, hi) = if side {
        (dx, dy, 30.0, h, c.y.max(o.y), c.b.min(o.b))
    } else {
        (dy, dx, 2.0, w, c.x.max(o.x), c.r.min(o.r))
    };
    let bias = if hi > lo { 0.0 } else { (size / 2.0).trunc() };
    let aligned = 5.0 * (hi - lo).max(0.0) / size;
    Some(dx.hypot(dy) + main + (cross + bias) * weight - aligned)
}

/// Лучший кандидат: рамка и область, до которой его можно прокрутить.
pub fn pick<T: Copy>(view: &R, focus: Option<&R>, d: Dir, list: impl Iterator<Item = (T, R, R)>) -> Option<T> {
    let view = B::of(view);
    let o = origin(&view, focus, d);
    let mut best: Option<(T, f64, B)> = None;
    for (id, rect, reach) in list {
        if B::of(&reach).common(&view).is_none() {
            continue;
        }
        let c = B::of(&rect);
        let Some(dist) = distance(d, &o, &c) else { continue };
        let better = best.as_ref().is_none_or(|(_, b, held)| dist < *b || ((dist - b).abs() < f64::EPSILON && c.holds(held)));
        if better {
            best = Some((id, dist, c));
        }
    }
    best.map(|b| b.0)
}

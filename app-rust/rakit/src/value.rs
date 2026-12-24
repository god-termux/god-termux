//! Типы значений CSS: длины, цвета, тени, градиенты, преобразования.
use crate::token::{join_path, Tok, S};
use std::sync::Arc;

/// Чем разрешаются относительные единицы.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ctx {
    pub em: f32,
    pub rem: f32,
    pub vw: f32,
    pub vh: f32,
}

/// Значение свойства: приведение к вычисленному виду и смешивание для анимаций.
pub trait Val: Clone + PartialEq {
    fn resolve(&mut self, _: &Ctx) {}
    fn lerp(&self, _to: &Self, _t: f32) -> Option<Self> {
        None
    }
}

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Val for f32 {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        Some(mix(*self, *to, t))
    }
}
impl Val for i32 {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        Some(mix(*self as f32, *to as f32, t).round() as i32)
    }
}
impl Val for bool {}
impl<T: Clone + PartialEq> Val for Option<T> {}

/// Ключевые слова одним перечислением.
#[macro_export]
macro_rules! keywords {
    ($(#[$m:meta])* $name:ident { $($var:ident = $css:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($var),* }
        impl $name {
            pub fn parse(s: &mut $crate::token::S) -> Option<Self> {
                let word = s.try_(|s| s.ident().cloned())?;
                $(if word.eq_ignore_ascii_case($css) { return Some(Self::$var); })*
                None
            }
            pub fn name(self) -> &'static str { match self { $(Self::$var => $css),* } }
        }
        impl $crate::value::Val for $name {}
    };
}

// ---------------------------------------------------------------- длины

/// Сумма единиц одной длины.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Units {
    pub px: f32,
    pub pct: f32,
    pub em: f32,
    pub rem: f32,
    pub vw: f32,
    pub vh: f32,
    pub vmin: f32,
    pub vmax: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Math {
    Units(Units),
    Sum(Vec<Math>),
    Scale(f32, Box<Math>),
    Min(Vec<Math>),
    Max(Vec<Math>),
}

impl Math {
    fn eval(&self, c: &Ctx) -> (f32, f32) {
        match self {
            Math::Units(u) => (
                u.px + u.em * c.em
                    + u.rem * c.rem
                    + (u.vw * c.vw + u.vh * c.vh + u.vmin * c.vw.min(c.vh) + u.vmax * c.vw.max(c.vh)) / 100.0,
                u.pct,
            ),
            Math::Sum(v) => v.iter().map(|m| m.eval(c)).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1)),
            Math::Scale(k, m) => {
                let (a, b) = m.eval(c);
                (a * k, b * k)
            }
            // Проценты внутри min/max сюда не доходят: см. `Len::resolve`.
            Math::Min(v) => (v.iter().map(|m| m.eval(c).0).fold(f32::INFINITY, f32::min), 0.0),
            Math::Max(v) => (v.iter().map(|m| m.eval(c).0).fold(f32::NEG_INFINITY, f32::max), 0.0),
        }
    }
    /// Стоят ли проценты внутри `min()` или `max()`: тогда итог зависит от основы.
    fn mixed(&self) -> bool {
        match self {
            Math::Units(_) => false,
            Math::Sum(v) => v.iter().any(Math::mixed),
            Math::Min(v) | Math::Max(v) => v.iter().any(Math::has_pct),
            Math::Scale(_, m) => m.mixed(),
        }
    }
    /// То же выражение, где остались только пиксели и проценты.
    fn settled(&self, c: &Ctx) -> Math {
        let all = |v: &[Math]| v.iter().map(|m| m.settled(c)).collect();
        match self {
            Math::Units(_) => {
                let (px, pct) = self.eval(c);
                Math::Units(Units { px, pct, ..Units::default() })
            }
            Math::Sum(v) => Math::Sum(all(v)),
            Math::Min(v) => Math::Min(all(v)),
            Math::Max(v) => Math::Max(all(v)),
            Math::Scale(k, m) => Math::Scale(*k, m.settled(c).into()),
        }
    }
    /// Пиксели выражения из `settled` при основе `base` для процентов.
    pub fn at(&self, base: f32) -> f32 {
        match self {
            Math::Units(u) => u.px + u.pct * base / 100.0,
            Math::Sum(v) => v.iter().map(|m| m.at(base)).sum(),
            Math::Scale(k, m) => k * m.at(base),
            Math::Min(v) => v.iter().map(|m| m.at(base)).fold(f32::INFINITY, f32::min),
            Math::Max(v) => v.iter().map(|m| m.at(base)).fold(f32::NEG_INFINITY, f32::max),
        }
    }
    fn has_pct(&self) -> bool {
        match self {
            Math::Units(u) => u.pct != 0.0,
            Math::Sum(v) | Math::Min(v) | Math::Max(v) => v.iter().any(Math::has_pct),
            Math::Scale(_, m) => m.has_pct(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Len {
    Auto,
    Nothing,
    Normal,
    Content,
    MinContent,
    MaxContent,
    FitContent,
    /// Вычисленный вид: пиксели и проценты.
    Lin { px: f32, pct: f32 },
    /// После вычисления остаётся, только если проценты стоят внутри `min()`.
    Calc(Arc<Math>),
}

impl Len {
    pub const ZERO: Len = Len::px(0.0);
    pub const fn px(px: f32) -> Len {
        Len::Lin { px, pct: 0.0 }
    }
    pub const fn pct(pct: f32) -> Len {
        Len::Lin { px: 0.0, pct }
    }
    pub fn em(em: f32) -> Len {
        Len::Calc(Math::Units(Units { em, ..Units::default() }).into())
    }
    /// Пиксели при основе `base` для процентов; ключевые слова дают `None`.
    pub fn get(&self, base: f32) -> Option<f32> {
        match self {
            Len::Lin { px, pct } => Some(px + pct * base / 100.0),
            Len::Calc(m) => Some(m.at(base)),
            _ => None,
        }
    }
    pub fn or0(&self, base: f32) -> f32 {
        self.get(base).unwrap_or(0.0)
    }
    /// Длина или процент любого знака.
    pub fn parse(s: &mut S) -> Option<Len> {
        s.try_(|s| {
            let len = match s.peek()? {
                Tok::Num(0.0) => {
                    s.next();
                    Len::ZERO
                }
                Tok::Pct(p) => {
                    s.next();
                    Len::pct(*p)
                }
                Tok::Dim(n, u) => {
                    s.next();
                    from_units(units(*n, u)?)
                }
                Tok::Func(_) => match calc(s)? {
                    Calc::Len(Math::Units(u)) => from_units(u),
                    Calc::Len(m) => Len::Calc(m.into()),
                    _ => return None,
                },
                _ => return None,
            };
            Some(len)
        })
    }
    pub fn parse_positive(s: &mut S) -> Option<Len> {
        s.try_(|s| {
            let calc = matches!(s.peek(), Some(Tok::Func(_)));
            let negative = matches!(s.peek(), Some(Tok::Num(n) | Tok::Pct(n) | Tok::Dim(n, _)) if *n < 0.0);
            Len::parse(s).filter(|_| calc || !negative)
        })
    }
    /// Только длина, без процентов.
    pub fn parse_length(s: &mut S) -> Option<Len> {
        s.try_(|s| {
            Len::parse(s).filter(|l| match l {
                Len::Lin { pct, .. } => *pct == 0.0,
                Len::Calc(m) => !m.has_pct(),
                _ => false,
            })
        })
    }
}

fn from_units(u: Units) -> Len {
    if u.em == 0.0 && u.rem == 0.0 && u.vw == 0.0 && u.vh == 0.0 && u.vmin == 0.0 && u.vmax == 0.0 {
        Len::Lin { px: u.px, pct: u.pct }
    } else {
        Len::Calc(Math::Units(u).into())
    }
}

fn units(n: f32, unit: &str) -> Option<Units> {
    let d = Units::default();
    Some(match unit {
        "px" => Units { px: n, ..d },
        "em" => Units { em: n, ..d },
        "rem" => Units { rem: n, ..d },
        "vw" => Units { vw: n, ..d },
        "vh" => Units { vh: n, ..d },
        "vmin" => Units { vmin: n, ..d },
        "vmax" => Units { vmax: n, ..d },
        "in" => Units { px: n * 96.0, ..d },
        "cm" => Units { px: n * 96.0 / 2.54, ..d },
        "mm" => Units { px: n * 96.0 / 25.4, ..d },
        "q" => Units { px: n * 96.0 / 101.6, ..d },
        "pt" => Units { px: n * 4.0 / 3.0, ..d },
        "pc" => Units { px: n * 16.0, ..d },
        _ => return None,
    })
}

enum Calc {
    Num(f32),
    Len(Math),
    /// Градусы и секунды.
    Deg(f32),
    Sec(f32),
}

fn degrees(n: f32, unit: &str) -> Option<f32> {
    Some(match unit {
        "deg" => n,
        "grad" => n * 0.9,
        "rad" => n.to_degrees(),
        "turn" => n * 360.0,
        _ => return None,
    })
}
fn seconds(n: f32, unit: &str) -> Option<f32> {
    match unit {
        "s" => Some(n),
        "ms" => Some(n / 1000.0),
        _ => None,
    }
}

fn calc(s: &mut S) -> Option<Calc> {
    let (name, mut a) = s.any_func()?;
    match &**name {
        "calc" => {
            let v = sum(&mut a, 0)?;
            a.done().then_some(v)
        }
        "min" | "max" | "clamp" => {
            let mut args = Vec::new();
            for mut part in a.commas() {
                args.push(sum(&mut part, 0)?);
                if !part.done() {
                    return None;
                }
            }
            if name.starts_with("clamp") {
                if args.len() != 3 {
                    return None;
                }
                let hi = args.pop()?;
                let mid = args.pop()?;
                let lo = args.pop()?;
                let inner = fold(vec![mid, hi], false)?;
                return fold(vec![lo, inner], true);
            }
            fold(args, name.starts_with("max"))
        }
        _ => None,
    }
}

fn fold(args: Vec<Calc>, max: bool) -> Option<Calc> {
    let plain = |of: fn(&Calc) -> Option<f32>| {
        let v = args.iter().map(of).collect::<Option<Vec<f32>>>()?.into_iter();
        Some(if max { v.fold(f32::NEG_INFINITY, f32::max) } else { v.fold(f32::INFINITY, f32::min) })
    };
    if let Some(v) = plain(|a| if let Calc::Num(n) = a { Some(*n) } else { None }) {
        return Some(Calc::Num(v));
    }
    if let Some(v) = plain(|a| if let Calc::Deg(n) = a { Some(*n) } else { None }) {
        return Some(Calc::Deg(v));
    }
    if let Some(v) = plain(|a| if let Calc::Sec(n) = a { Some(*n) } else { None }) {
        return Some(Calc::Sec(v));
    }
    let mut out = Vec::new();
    for a in args {
        match a {
            Calc::Len(m) => out.push(m),
            _ => return None,
        }
    }
    Some(Calc::Len(if max { Math::Max(out) } else { Math::Min(out) }))
}

fn sum(s: &mut S, depth: u32) -> Option<Calc> {
    if depth > 32 {
        return None;
    }
    let mut left = product(s, depth)?;
    loop {
        let sign = if s.eat(&Tok::Delim('+')) {
            1.0
        } else if s.eat(&Tok::Delim('-')) {
            -1.0
        } else {
            return Some(left);
        };
        left = match (left, product(s, depth)?) {
            (Calc::Num(a), Calc::Num(b)) => Calc::Num(a + sign * b),
            (Calc::Deg(a), Calc::Deg(b)) => Calc::Deg(a + sign * b),
            (Calc::Sec(a), Calc::Sec(b)) => Calc::Sec(a + sign * b),
            (Calc::Len(Math::Units(a)), Calc::Len(Math::Units(b))) => Calc::Len(Math::Units(Units {
                px: a.px + sign * b.px,
                pct: a.pct + sign * b.pct,
                em: a.em + sign * b.em,
                rem: a.rem + sign * b.rem,
                vw: a.vw + sign * b.vw,
                vh: a.vh + sign * b.vh,
                vmin: a.vmin + sign * b.vmin,
                vmax: a.vmax + sign * b.vmax,
            })),
            (Calc::Len(a), Calc::Len(b)) => Calc::Len(Math::Sum(vec![a, Math::Scale(sign, b.into())])),
            _ => return None,
        };
    }
}

fn product(s: &mut S, depth: u32) -> Option<Calc> {
    let mut left = atom(s, depth)?;
    loop {
        let divide = if s.eat(&Tok::Delim('*')) {
            false
        } else if s.eat(&Tok::Delim('/')) {
            true
        } else {
            return Some(left);
        };
        left = match (left, atom(s, depth)?) {
            (Calc::Num(a), Calc::Num(b)) if divide => Calc::Num((b != 0.0).then(|| a / b)?),
            (Calc::Num(a), Calc::Num(b)) => Calc::Num(a * b),
            (Calc::Len(a), Calc::Num(b)) if divide => Calc::Len(scale(a, (b != 0.0).then(|| 1.0 / b)?)),
            (Calc::Len(a), Calc::Num(b)) | (Calc::Num(b), Calc::Len(a)) if !divide => Calc::Len(scale(a, b)),
            (Calc::Deg(a), Calc::Num(b)) if divide => Calc::Deg((b != 0.0).then(|| a / b)?),
            (Calc::Deg(a), Calc::Num(b)) | (Calc::Num(b), Calc::Deg(a)) if !divide => Calc::Deg(a * b),
            (Calc::Sec(a), Calc::Num(b)) if divide => Calc::Sec((b != 0.0).then(|| a / b)?),
            (Calc::Sec(a), Calc::Num(b)) | (Calc::Num(b), Calc::Sec(a)) if !divide => Calc::Sec(a * b),
            _ => return None,
        };
    }
}

fn scale(m: Math, k: f32) -> Math {
    match m {
        Math::Units(u) => Math::Units(Units {
            px: u.px * k,
            pct: u.pct * k,
            em: u.em * k,
            rem: u.rem * k,
            vw: u.vw * k,
            vh: u.vh * k,
            vmin: u.vmin * k,
            vmax: u.vmax * k,
        }),
        m => Math::Scale(k, m.into()),
    }
}

fn atom(s: &mut S, depth: u32) -> Option<Calc> {
    match s.peek()? {
        Tok::Num(n) => {
            s.next();
            Some(Calc::Num(*n))
        }
        Tok::Pct(p) => {
            s.next();
            Some(Calc::Len(Math::Units(Units { pct: *p, ..Units::default() })))
        }
        Tok::Dim(n, u) => {
            s.next();
            if let Some(v) = degrees(*n, u) {
                return Some(Calc::Deg(v));
            }
            if let Some(v) = seconds(*n, u) {
                return Some(Calc::Sec(v));
            }
            Some(Calc::Len(Math::Units(units(*n, u)?)))
        }
        Tok::Open('(') => {
            s.next();
            let v = sum(s, depth + 1)?;
            s.eat(&Tok::Close(')')).then_some(v)
        }
        Tok::Func(_) => calc(s),
        _ => None,
    }
}

/// Число, в том числе `calc()` без единиц.
pub fn number(s: &mut S) -> Option<f32> {
    s.try_(|s| match s.peek()? {
        Tok::Num(n) => {
            s.next();
            Some(*n)
        }
        Tok::Func(_) => match calc(s)? {
            Calc::Num(n) => Some(n),
            _ => None,
        },
        _ => None,
    })
}
pub fn positive(s: &mut S) -> Option<f32> {
    s.try_(|s| number(s).filter(|n| *n >= 0.0))
}

impl Val for Len {
    fn resolve(&mut self, c: &Ctx) {
        if let Len::Calc(m) = self {
            *self = if m.mixed() {
                Len::Calc(m.settled(c).into())
            } else {
                let (px, pct) = m.eval(c);
                Len::Lin { px, pct }
            };
        }
    }
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        match (self, to) {
            (Len::Lin { px: a, pct: p }, Len::Lin { px: b, pct: q }) => {
                Some(Len::Lin { px: mix(*a, *b, t), pct: mix(*p, *q, t) })
            }
            (Len::Lin { .. } | Len::Calc(_), Len::Lin { .. } | Len::Calc(_)) => {
                let part = |l: &Len, k: f32| match l {
                    Len::Lin { px, pct } => Math::Units(Units { px: px * k, pct: pct * k, ..Units::default() }),
                    Len::Calc(m) => Math::Scale(k, Box::new((**m).clone())),
                    _ => Math::Units(Units::default()),
                };
                Some(Len::Calc(Math::Sum(vec![part(self, 1.0 - t), part(to, t)]).into()))
            }
            _ => None,
        }
    }
}

impl Val for (Len, Len) {
    fn resolve(&mut self, c: &Ctx) {
        self.0.resolve(c);
        self.1.resolve(c);
    }
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        Some((self.0.lerp(&to.0, t)?, self.1.lerp(&to.1, t)?))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Num(f32),
    Len(Len),
}
impl Val for LineHeight {
    fn resolve(&mut self, c: &Ctx) {
        if let LineHeight::Len(l) = self {
            l.resolve(c);
            // Проценты считаются от своего шрифта.
            *l = Len::px(l.or0(c.em));
        }
    }
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        match (self, to) {
            (LineHeight::Num(a), LineHeight::Num(b)) => Some(LineHeight::Num(mix(*a, *b, t))),
            (LineHeight::Len(a), LineHeight::Len(b)) => Some(LineHeight::Len(a.lerp(b, t)?)),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------- цвета

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const CLEAR: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const fn hex(v: u32) -> Rgba {
        Rgba {
            r: ((v >> 24) & 255) as f32 / 255.0,
            g: ((v >> 16) & 255) as f32 / 255.0,
            b: ((v >> 8) & 255) as f32 / 255.0,
            a: (v & 255) as f32 / 255.0,
        }
    }
    pub fn to_u32(self) -> u32 {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        c(self.r) << 24 | c(self.g) << 16 | c(self.b) << 8 | c(self.a)
    }
    pub fn fade(self, k: f32) -> Rgba {
        Rgba { a: self.a * k, ..self }
    }
    /// Смешивание с учётом прозрачности, как в CSS.
    pub fn mix(self, to: Rgba, t: f32) -> Rgba {
        let a = mix(self.a, to.a, t);
        if a <= 0.0 {
            return Rgba::CLEAR;
        }
        let c = |x: f32, y: f32| (mix(x * self.a, y * to.a, t) / a).clamp(0.0, 1.0);
        Rgba { r: c(self.r, to.r), g: c(self.g, to.g), b: c(self.b, to.b), a: a.min(1.0) }
    }
    pub fn luma(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    Current,
    Rgba(Rgba),
}

impl Color {
    pub fn get(self, current: Rgba) -> Rgba {
        match self {
            Color::Current => current,
            Color::Rgba(c) => c,
        }
    }
    pub fn parse(s: &mut S) -> Option<Color> {
        s.try_(|s| match s.next()? {
            Tok::Hash(h) => hex(h).map(Color::Rgba),
            Tok::Ident(w) if w.eq_ignore_ascii_case("currentcolor") => Some(Color::Current),
            Tok::Ident(w) if w.eq_ignore_ascii_case("transparent") => Some(Color::Rgba(Rgba::CLEAR)),
            Tok::Ident(w) => {
                let w = w.to_ascii_lowercase();
                let i = NAMED.binary_search_by(|(n, _)| (*n).cmp(&w)).ok()?;
                Some(Color::Rgba(Rgba::hex(NAMED[i].1 << 8 | 0xff)))
            }
            Tok::Func(_) => None,
            _ => None,
        })
        .or_else(|| s.try_(color_func))
    }
}

fn hex(h: &str) -> Option<Rgba> {
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    let wide = |v: u32| (0..4).fold(0, |a, i| a | ((v >> (i * 4) & 15) * 17) << (i * 8));
    Some(Rgba::hex(match h.len() {
        3 => wide(v << 4 | 15),
        4 => wide(v),
        6 => v << 8 | 0xff,
        8 => v,
        _ => return None,
    }))
}

fn color_func(s: &mut S) -> Option<Color> {
    let (name, mut a) = s.any_func()?;
    let hsl = matches!(&**name, "hsl" | "hsla");
    if !hsl && !matches!(&**name, "rgb" | "rgba") {
        return None;
    }
    let part = |i: usize, a: &mut S| -> Option<f32> {
        if i > 0 && !a.eat(&Tok::Comma) {
            a.eat(&Tok::Delim('/'));
        }
        if hsl && i == 0 {
            return angle(a).or_else(|| number(a));
        }
        let (n, pct) = match a.peek()? {
            Tok::Pct(n) => {
                a.next();
                (*n, true)
            }
            Tok::Num(n) => {
                a.next();
                (*n, false)
            }
            Tok::Func(_) => match calc(a)? {
                Calc::Num(n) => (n, false),
                Calc::Len(Math::Units(u)) if u == (Units { pct: u.pct, ..Units::default() }) => (u.pct, true),
                _ => return None,
            },
            _ => return None,
        };
        Some(match pct {
            true => n / 100.0,
            false if i == 3 => n,
            false if hsl => n / 100.0,
            false => n / 255.0,
        })
    };
    let c = [part(0, &mut a)?, part(1, &mut a)?, part(2, &mut a)?];
    let alpha = if a.done() { 1.0 } else { part(3, &mut a)? };
    if !a.done() {
        return None;
    }
    let u = |v: f32| v.clamp(0.0, 1.0);
    let [r, g, b] = if hsl {
        let (h, sat, l) = (c[0].rem_euclid(360.0) / 30.0, u(c[1]), u(c[2]));
        let f = |n: f32| {
            let k = (n + h) % 12.0;
            l - sat * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
        };
        [f(0.0), f(8.0), f(4.0)]
    } else {
        c
    };
    Some(Color::Rgba(Rgba { r: u(r), g: u(g), b: u(b), a: u(alpha) }))
}

impl Val for Color {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        match (self, to) {
            (Color::Rgba(a), Color::Rgba(b)) => Some(Color::Rgba(a.mix(*b, t))),
            _ => None,
        }
    }
}

/// Угол в градусах.
pub fn angle(s: &mut S) -> Option<f32> {
    s.try_(|s| match s.peek()? {
        Tok::Func(_) => match calc(s)? {
            Calc::Deg(v) => Some(v),
            _ => None,
        },
        Tok::Num(0.0) => s.next().map(|_| 0.0),
        Tok::Dim(n, u) => {
            s.next();
            degrees(*n, u)
        }
        _ => None,
    })
}

pub fn time(s: &mut S) -> Option<f32> {
    s.try_(|s| match s.peek()? {
        Tok::Func(_) => match calc(s)? {
            Calc::Sec(v) => Some(v),
            _ => None,
        },
        Tok::Dim(n, u) => {
            s.next();
            seconds(*n, u)
        }
        _ => None,
    })
}

// ---------------------------------------------------------------- тени

#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub x: Len,
    pub y: Len,
    pub blur: Len,
    pub spread: Len,
    pub color: Color,
    pub inset: bool,
}

pub type Shadows = Arc<Vec<Shadow>>;

pub fn shadows(s: &mut S, text: bool) -> Option<Shadows> {
    if s.word("none") {
        return Some(Arc::default());
    }
    let mut out = Vec::new();
    for mut p in s.commas() {
        let (mut lens, mut color, mut inset) = (Vec::new(), None, false);
        while !p.done() {
            if !text && !inset && p.word("inset") {
                inset = true;
            } else if let Some(l) = Len::parse_length(&mut p) {
                lens.push(l);
            } else if color.is_none() {
                color = Some(Color::parse(&mut p)?);
            } else {
                return None;
            }
        }
        if lens.len() < 2 || lens.len() > if text { 3 } else { 4 } {
            return None;
        }
        let mut l = lens.into_iter();
        let mut get = || l.next().unwrap_or(Len::ZERO);
        out.push(Shadow { x: get(), y: get(), blur: get(), spread: get(), color: color.unwrap_or(Color::Current), inset });
    }
    s.t = &[];
    Some(out.into())
}

impl Val for Shadows {
    fn resolve(&mut self, c: &Ctx) {
        if self.is_empty() {
            return;
        }
        for s in Arc::make_mut(self) {
            for l in [&mut s.x, &mut s.y, &mut s.blur, &mut s.spread] {
                l.resolve(c);
            }
        }
    }
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        let mut out = Vec::new();
        for i in 0..self.len().max(to.len()) {
            // Короткий список дополняется прозрачными тенями.
            let blank = |s: &Shadow| Shadow {
                x: Len::ZERO,
                y: Len::ZERO,
                blur: Len::ZERO,
                spread: Len::ZERO,
                color: Color::Rgba(Rgba::CLEAR),
                inset: s.inset,
            };
            let (a, b) = match (self.get(i), to.get(i)) {
                (Some(a), Some(b)) => (a.clone(), b.clone()),
                (Some(a), None) => (a.clone(), blank(a)),
                (None, Some(b)) => (blank(b), b.clone()),
                (None, None) => break,
            };
            if a.inset != b.inset {
                return None;
            }
            out.push(Shadow {
                x: a.x.lerp(&b.x, t)?,
                y: a.y.lerp(&b.y, t)?,
                blur: a.blur.lerp(&b.blur, t)?,
                spread: a.spread.lerp(&b.spread, t)?,
                color: a.color.lerp(&b.color, t)?,
                inset: a.inset,
            });
        }
        Some(out.into())
    }
}

// ---------------------------------------------------------------- картинки

#[derive(Clone, Debug, PartialEq)]
pub enum Direction {
    Angle(f32),
    /// К стороне или углу: знаки по x и y.
    To(i8, i8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RadialSize {
    /// Дальний угол, дальняя сторона, ближний угол, ближняя сторона.
    FarCorner,
    FarSide,
    NearCorner,
    NearSide,
    Lens(Len, Len),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    /// `None` у подсказки: в этом месте цвет посередине между соседними.
    pub color: Option<Color>,
    pub at: Option<Len>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Image {
    None,
    Url(Arc<str>),
    Linear(Direction, Vec<Stop>),
    Radial { circle: bool, size: RadialSize, at: (Len, Len), stops: Vec<Stop> },
}

impl Image {
    pub fn parse(s: &mut S) -> Option<Image> {
        if s.word("none") {
            return Some(Image::None);
        }
        if let Some(u) = url(s) {
            return Some(Image::Url(u));
        }
        if let Some(a) = s.func("linear-gradient") {
            let mut parts = a.commas();
            let first = parts.first_mut()?;
            let mut dir = Direction::Angle(180.0);
            let mut head = false;
            if let Some(d) = angle(first) {
                dir = Direction::Angle(d);
                head = true;
            } else if first.word("to") {
                let (mut x, mut y) = (0, 0);
                while !first.done() {
                    match &*first.ident()?.to_ascii_lowercase() {
                        "left" if x == 0 => x = -1,
                        "right" if x == 0 => x = 1,
                        "top" if y == 0 => y = -1,
                        "bottom" if y == 0 => y = 1,
                        _ => return None,
                    }
                }
                if (x, y) == (0, 0) {
                    return None;
                }
                dir = Direction::To(x, y);
                head = true;
            }
            if head && !first.done() {
                return None;
            }
            return Some(Image::Linear(dir, stops(&mut parts[head as usize..])?));
        }
        let a = s.func("radial-gradient")?;
        let mut parts = a.commas();
        let first = parts.first_mut()?;
        let mut head = false;
        let (mut circle, mut size, mut lens) = (None, None, Vec::new());
        let mut at = (Len::pct(50.0), Len::pct(50.0));
        while !first.done() {
            if first.word("circle") {
                circle = Some(true);
            } else if first.word("ellipse") {
                circle = Some(false);
            } else if first.word("farthest-corner") {
                size = Some(RadialSize::FarCorner);
            } else if first.word("farthest-side") {
                size = Some(RadialSize::FarSide);
            } else if first.word("closest-corner") {
                size = Some(RadialSize::NearCorner);
            } else if first.word("closest-side") {
                size = Some(RadialSize::NearSide);
            } else if first.word("at") {
                at = position(first)?;
            } else if let Some(l) = Len::parse_positive(first) {
                lens.push(l);
            } else if head {
                return None;
            } else {
                break;
            }
            head = true;
        }
        match lens.len() {
            0 => {}
            1 => {
                circle = Some(true);
                size = Some(RadialSize::Lens(lens[0].clone(), lens[0].clone()));
            }
            2 => size = Some(RadialSize::Lens(lens[0].clone(), lens[1].clone())),
            _ => return None,
        }
        let stops = stops(&mut parts[head as usize..])?;
        Some(Image::Radial { circle: circle.unwrap_or(false), size: size.unwrap_or(RadialSize::FarCorner), at, stops })
    }
}

fn stops(parts: &mut [S]) -> Option<Vec<Stop>> {
    let mut out = Vec::new();
    let last = parts.len();
    for (i, p) in parts.iter_mut().enumerate() {
        let Some(color) = Color::parse(p).map(Some) else {
            // Подсказка стоит только между двумя цветами.
            let at = Some(Len::parse(p)?);
            if !p.done() || i + 1 == last || out.last().is_none_or(|s: &Stop| s.color.is_none()) {
                return None;
            }
            out.push(Stop { color: None, at });
            continue;
        };
        let at = Len::parse(p);
        let second = Len::parse(p);
        if !p.done() {
            return None;
        }
        out.push(Stop { color, at });
        if second.is_some() {
            out.push(Stop { color, at: second });
        }
    }
    (out.iter().filter(|s| s.color.is_some()).count() >= 2).then_some(out)
}

pub fn url(s: &mut S) -> Option<Arc<str>> {
    s.try_(|s| {
        if let Some(Tok::Url(u)) = s.peek() {
            s.next();
            return Some(join_path(s.base, u).into());
        }
        let base = s.base;
        let mut a = s.func("url")?;
        match a.next()? {
            Tok::Str(u) if a.done() => Some(join_path(base, u).into()),
            _ => None,
        }
    })
}

impl Val for Image {
    fn resolve(&mut self, c: &Ctx) {
        let stops = match self {
            Image::Linear(_, stops) => stops,
            Image::Radial { size, at, stops, .. } => {
                at.resolve(c);
                if let RadialSize::Lens(a, b) = size {
                    a.resolve(c);
                    b.resolve(c);
                }
                stops
            }
            _ => return,
        };
        for s in stops {
            if let Some(l) = &mut s.at {
                l.resolve(c);
            }
        }
    }
}

/// `background-position` и `transform-origin`: проценты плюс пиксели.
pub fn position(s: &mut S) -> Option<(Len, Len)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Axis {
        X,
        Y,
        Any,
    }
    let mut parts: Vec<(Axis, Len)> = Vec::new();
    while parts.len() < 2 {
        let side = s.try_(|s| {
            Some(match &*s.ident()?.to_ascii_lowercase() {
                "left" => (Axis::X, 0.0),
                "right" => (Axis::X, 100.0),
                "top" => (Axis::Y, 0.0),
                "bottom" => (Axis::Y, 100.0),
                "center" => (Axis::Any, 50.0),
                _ => return None,
            })
        });
        match side {
            Some((axis, pct)) => {
                // Отступ от стороны: `right 10px`. Он есть, только если дальше ещё сторона
                // или до этого уже была сторона с отступом.
                let offset = s.try_(|s| {
                    let l = Len::parse(s)?;
                    let next_side = matches!(s.peek(), Some(Tok::Ident(_)));
                    (axis != Axis::Any && (next_side || parts.len() == 1)).then_some(l)
                });
                parts.push((
                    axis,
                    match (offset, pct == 100.0) {
                        (None, _) => Len::pct(pct),
                        (Some(l), false) => l,
                        (Some(Len::Lin { px, pct }), true) => Len::Lin { px: -px, pct: 100.0 - pct },
                        (Some(Len::Calc(m)), true) => Len::Calc(
                            Math::Sum(vec![
                                Math::Units(Units { pct: 100.0, ..Units::default() }),
                                Math::Scale(-1.0, Box::new((*m).clone())),
                            ])
                            .into(),
                        ),
                        _ => return None,
                    },
                ));
            }
            None => match Len::parse(s) {
                Some(l) => parts.push((Axis::Any, l)),
                None => break,
            },
        }
    }
    let mut it = parts.into_iter();
    let first = it.next()?;
    let second = it.next().unwrap_or((Axis::Any, Len::pct(50.0)));
    match (first.0, second.0) {
        (Axis::Y, Axis::Y) | (Axis::X, Axis::X) => None,
        (Axis::Y, _) | (_, Axis::X) => Some((second.1, first.1)),
        _ => Some((first.1, second.1)),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BgSize {
    Cover,
    Contain,
    Size(Len, Len),
}
impl BgSize {
    pub fn parse(s: &mut S) -> Option<BgSize> {
        if s.word("cover") {
            return Some(BgSize::Cover);
        }
        if s.word("contain") {
            return Some(BgSize::Contain);
        }
        let one = |s: &mut S| if s.word("auto") { Some(Len::Auto) } else { Len::parse_positive(s) };
        let w = one(s)?;
        Some(BgSize::Size(w, one(s).unwrap_or(Len::Auto)))
    }
}
impl Val for BgSize {
    fn resolve(&mut self, c: &Ctx) {
        if let BgSize::Size(a, b) = self {
            a.resolve(c);
            b.resolve(c);
        }
    }
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        match (self, to) {
            (BgSize::Size(a, b), BgSize::Size(x, y)) => Some(BgSize::Size(a.lerp(x, t)?, b.lerp(y, t)?)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NineSlice {
    pub image: Arc<str>,
    /// Верх, право, низ, лево в пикселях картинки.
    pub insets: [f32; 4],
}

// ---------------------------------------------------------------- transform

#[derive(Clone, Debug, PartialEq)]
pub enum TransformOp {
    Translate(Len, Len),
    Scale(f32, f32),
    Rotate(f32),
    Matrix(Affine),
}

pub type Transform = Arc<Vec<TransformOp>>;

/// Матрица `a b c d e f`, как в CSS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f32; 6]);

impl Affine {
    pub const ONE: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    pub fn shift(x: f32, y: f32) -> Affine {
        Affine([1.0, 0.0, 0.0, 1.0, x, y])
    }
    pub fn then(&self, o: &Affine) -> Affine {
        let ([a, b, c, d, e, f], m) = (self.0, o.0);
        Affine([
            a * m[0] + c * m[1],
            b * m[0] + d * m[1],
            a * m[2] + c * m[3],
            b * m[2] + d * m[3],
            a * m[4] + c * m[5] + e,
            b * m[4] + d * m[5] + f,
        ])
    }
    pub fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
    pub fn invert(&self) -> Option<Affine> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        Some(Affine([d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det]))
    }
    /// Матрица списка функций для коробки `w` на `h`.
    pub fn of(ops: &[TransformOp], w: f32, h: f32) -> Affine {
        ops.iter().fold(Affine::ONE, |m, op| {
            m.then(&match op {
                TransformOp::Translate(x, y) => Affine::shift(x.or0(w), y.or0(h)),
                TransformOp::Scale(x, y) => Affine([*x, 0.0, 0.0, *y, 0.0, 0.0]),
                TransformOp::Rotate(a) => {
                    let (s, c) = a.to_radians().sin_cos();
                    Affine([c, s, -s, c, 0.0, 0.0])
                }
                TransformOp::Matrix(m) => *m,
            })
        })
    }
    /// Сдвиг, масштаб, угол и скос; `None` у вырожденной матрицы.
    fn split(&self) -> Option<[f32; 6]> {
        let [mut a, mut b, c, d, e, f] = self.0;
        let mut sx = a.hypot(b);
        if sx == 0.0 {
            return None;
        }
        (a, b) = (a / sx, b / sx);
        let mut skew = a * c + b * d;
        let (rx, ry) = (c - skew * a, d - skew * b);
        let sy = rx.hypot(ry);
        if sy == 0.0 {
            return None;
        }
        if self.0[0] * d - self.0[1] * c < 0.0 {
            (sx, skew, a, b) = (-sx, -skew, -a, -b);
        }
        Some([e, f, sx, sy, b.atan2(a), skew / sy])
    }
    pub fn mix(&self, to: &Affine, t: f32) -> Option<Affine> {
        let (mut p, mut q) = (self.split()?, to.split()?);
        // Кратчайший поворот.
        let turn = std::f32::consts::PI;
        if q[4] - p[4] > turn {
            p[4] += 2.0 * turn;
        } else if p[4] - q[4] > turn {
            q[4] += 2.0 * turn;
        }
        let v: [f32; 6] = std::array::from_fn(|i| mix(p[i], q[i], t));
        let (s, c) = v[4].sin_cos();
        Some(Affine([1.0, 0.0, 0.0, 1.0, v[0], v[1]]).then(&Affine([c, s, -s, c, 0.0, 0.0])).then(&Affine([1.0, 0.0, v[5], 1.0, 0.0, 0.0])).then(
            &Affine([v[2], 0.0, 0.0, v[3], 0.0, 0.0]),
        ))
    }
}

/// Готовит списки к смешиванию: с первой разной функции остаток это матрица.
pub fn align_transforms(a: &Transform, b: &Transform, w: f32, h: f32) -> Option<(Transform, Transform)> {
    let kind = |t: &TransformOp| std::mem::discriminant(t);
    let common = a.iter().zip(b.iter()).take_while(|(x, y)| kind(x) == kind(y)).count();
    if common == a.len().min(b.len()) {
        return None;
    }
    let tail = |t: &Transform| {
        let mut v = t[..common].to_vec();
        v.push(TransformOp::Matrix(Affine::of(&t[common..], w, h)));
        Arc::new(v)
    };
    Some((tail(a), tail(b)))
}

pub fn transform(s: &mut S) -> Option<Transform> {
    if s.word("none") {
        return Some(Arc::default());
    }
    let mut out = Vec::new();
    while !s.done() {
        let (name, mut a) = s.any_func()?;
        let factor = |a: &mut S| match a.peek()? {
            Tok::Pct(p) => {
                a.next();
                Some(p / 100.0)
            }
            _ => number(a),
        };
        out.push(match &**name {
            "translate" => {
                let x = Len::parse(&mut a)?;
                let y = if a.eat(&Tok::Comma) { Len::parse(&mut a)? } else { Len::ZERO };
                TransformOp::Translate(x, y)
            }
            "translatex" => TransformOp::Translate(Len::parse(&mut a)?, Len::ZERO),
            "translatey" => TransformOp::Translate(Len::ZERO, Len::parse(&mut a)?),
            "scale" => {
                let x = factor(&mut a)?;
                TransformOp::Scale(x, if a.eat(&Tok::Comma) { factor(&mut a)? } else { x })
            }
            "scalex" => TransformOp::Scale(factor(&mut a)?, 1.0),
            "scaley" => TransformOp::Scale(1.0, factor(&mut a)?),
            "rotate" => TransformOp::Rotate(angle(&mut a)?),
            _ => return None,
        });
        if !a.done() {
            return None;
        }
    }
    (!out.is_empty()).then(|| out.into())
}

impl Val for Transform {
    fn resolve(&mut self, c: &Ctx) {
        if self.is_empty() {
            return;
        }
        for op in Arc::make_mut(self) {
            if let TransformOp::Translate(x, y) = op {
                x.resolve(c);
                y.resolve(c);
            }
        }
    }
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        use TransformOp::*;
        let neutral = |op: &TransformOp| match op {
            Translate(..) => Translate(Len::ZERO, Len::ZERO),
            Scale(..) => Scale(1.0, 1.0),
            Rotate(_) => Rotate(0.0),
            Matrix(_) => Matrix(Affine::ONE),
        };
        let mut out = Vec::new();
        for i in 0..self.len().max(to.len()) {
            let (a, b) = match (self.get(i), to.get(i)) {
                (Some(a), Some(b)) => (a.clone(), b.clone()),
                (Some(a), None) => (a.clone(), neutral(a)),
                (None, Some(b)) => (neutral(b), b.clone()),
                (None, None) => break,
            };
            out.push(match (a, b) {
                (Translate(a, b), Translate(x, y)) => Translate(a.lerp(&x, t)?, b.lerp(&y, t)?),
                (Scale(a, b), Scale(x, y)) => Scale(mix(a, x, t), mix(b, y, t)),
                (Rotate(a), Rotate(b)) => Rotate(mix(a, b, t)),
                (Matrix(a), Matrix(b)) => Matrix(a.mix(&b, t)?),
                _ => return None,
            });
        }
        Some(out.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    pub opacity: f32,
    pub brightness: f32,
    pub grayscale: f32,
}
impl Filter {
    pub const NONE: Filter = Filter { opacity: 1.0, brightness: 1.0, grayscale: 0.0 };
    pub fn parse(s: &mut S) -> Option<Filter> {
        let mut f = Filter::NONE;
        if s.word("none") {
            return Some(f);
        }
        while !s.done() {
            let (name, mut a) = s.any_func()?;
            let v = match a.next() {
                None => 1.0,
                Some(Tok::Num(n)) => *n,
                Some(Tok::Pct(p)) => p / 100.0,
                _ => return None,
            };
            if v < 0.0 || !a.done() {
                return None;
            }
            match &**name {
                "opacity" => f.opacity *= v.min(1.0),
                "brightness" => f.brightness *= v,
                "grayscale" => f.grayscale = 1.0 - (1.0 - f.grayscale) * (1.0 - v.min(1.0)),
                _ => return None,
            }
        }
        Some(f)
    }
    pub fn apply(&self, c: Rgba) -> Rgba {
        let l = c.luma();
        let f = |v: f32| (mix(v, l, self.grayscale) * self.brightness).clamp(0.0, 1.0);
        Rgba { r: f(c.r), g: f(c.g), b: f(c.b), a: c.a }
    }
}
impl Val for Filter {
    fn lerp(&self, to: &Self, t: f32) -> Option<Self> {
        Some(Filter {
            opacity: mix(self.opacity, to.opacity, t),
            brightness: mix(self.brightness, to.brightness, t),
            grayscale: mix(self.grayscale, to.grayscale, t),
        })
    }
}

/// Имена цветов CSS по алфавиту.
static NAMED: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e), ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc), ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3), ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969),
    ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082),
    ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3), ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("magenta", 0xff00ff),
    ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6),
    ("purple", 0x800080), ("rebeccapurple", 0x663399), ("red", 0xff0000), ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::tokenize;
    pub fn toks(s: &str) -> Vec<Tok> {
        tokenize(s).into_iter().map(|t| t.tok).filter(|t| *t != Tok::Ws).collect()
    }
    const C: Ctx = Ctx { em: 10.0, rem: 16.0, vw: 800.0, vh: 600.0 };
    fn len(s: &str) -> Option<(f32, f32)> {
        let t = toks(s);
        let mut l = Len::parse(&mut S::new(&t, ""))?;
        l.resolve(&C);
        match l {
            Len::Lin { px, pct } => Some((px, pct)),
            _ => None,
        }
    }
    #[test]
    fn lengths() {
        assert_eq!(len("calc(100% - 2 * (1em + 3px))"), Some((-26.0, 100.0)));
        assert_eq!(len("clamp(10px, 50vw, 30rem)"), Some((400.0, 0.0)));
        assert_eq!(len("min(1rem, 20px)"), Some((16.0, 0.0)));
        assert_eq!(len("1in"), Some((96.0, 0.0)));
        for bad in ["5", "calc(1px + 2)", "calc(1px / 0)", "3foo", "calc(1px * 2px)"] {
            assert_eq!(len(bad), None, "{bad}");
        }
    }
    fn color(s: &str) -> Option<u32> {
        let t = toks(s);
        match Color::parse(&mut S::new(&t, ""))? {
            Color::Rgba(c) => Some(c.to_u32()),
            _ => None,
        }
    }
    #[test]
    fn colors() {
        assert!(NAMED.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(color("#1af"), Some(0x11aaffff));
        assert_eq!(color("#11223344"), Some(0x11223344));
        assert_eq!(color("Tomato"), Some(0xff6347ff));
        assert_eq!(color("rgb(255, 0, 51, 0.4)"), Some(0xff003366));
        assert_eq!(color("rgb(10% 20% 30% / 50%)"), Some(0x1a334d80));
        assert_eq!(color("hsl(120, 100%, 25%)"), Some(0x008000ff));
        assert_eq!(color("#12"), None);
    }
    #[test]
    fn positions() {
        let p = |s: &str| {
            let t = toks(s);
            let mut st = S::new(&t, "");
            position(&mut st).filter(|_| st.done())
        };
        assert_eq!(p("top"), Some((Len::pct(50.0), Len::pct(0.0))));
        assert_eq!(p("right 10px bottom 20px"), Some((Len::Lin { px: -10.0, pct: 100.0 }, Len::Lin { px: -20.0, pct: 100.0 })));
        assert_eq!(p("-512px 0"), Some((Len::px(-512.0), Len::ZERO)));
        assert_eq!(p("left right"), None);
    }
}

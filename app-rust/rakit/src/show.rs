//! Вычисленные значения свойств текстом, как их отдаёт `getComputedStyle`.
use crate::easing::{Easing, Jump};
use crate::style::*;
use crate::token::Tok;
use crate::value::*;
use std::fmt::Write;
use std::sync::Arc;

/// Число с шестью значащими цифрами.
pub fn number(v: f32) -> String {
    let (n, mut decimals) = (v.abs() as f64, 6i32);
    let mut whole = n as u64;
    while whole != 0 && decimals > 0 {
        whole /= 10;
        decimals -= 1;
    }
    let mut small = n;
    while small != 0.0 && small < 0.1 && decimals < 12 {
        small *= 10.0;
        decimals += 1;
    }
    let mut s = format!("{n:.*}", decimals as usize);
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if v < 0.0 && s != "0" { format!("-{s}") } else { s }
}

fn px(v: f32) -> String {
    number(v) + "px"
}

pub fn len(l: &Len) -> String {
    match l {
        Len::Auto => "auto".into(),
        Len::Nothing => "none".into(),
        Len::Normal => "normal".into(),
        Len::Content => "content".into(),
        Len::MinContent => "min-content".into(),
        Len::MaxContent => "max-content".into(),
        Len::FitContent => "fit-content".into(),
        Len::Lin { px: v, pct } if *pct == 0.0 => px(*v),
        Len::Lin { px: v, pct } if *v == 0.0 => number(*pct) + "%",
        Len::Lin { px: v, pct } => format!("calc({}% {} {})", number(*pct), if *v < 0.0 { '-' } else { '+' }, px(v.abs())),
        // После каскада таких уже нет.
        Len::Calc(_) => "calc()".into(),
    }
}

pub fn rgba(c: Rgba) -> String {
    let v = c.to_u32();
    let (r, g, b, a) = (v >> 24, v >> 16 & 255, v >> 8 & 255, v & 255);
    if a == 255 {
        return format!("rgb({r}, {g}, {b})");
    }
    let near = |scale: u32| (a * scale + 127) / 255;
    let two = near(100);
    let alpha = if (two * 255 + 50) / 100 == a { two as f32 / 100.0 } else { near(1000) as f32 / 1000.0 };
    format!("rgba({r}, {g}, {b}, {})", number(alpha))
}

/// Строка в двойных кавычках.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\0' => out.push('\u{fffd}'),
            c if c.is_ascii_control() => write!(out, "\\{:x} ", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out + "\""
}

fn join<T>(list: &[T], sep: &str, f: impl Fn(&T) -> String) -> String {
    list.iter().map(f).collect::<Vec<_>>().join(sep)
}
fn or_none(s: String) -> String {
    if s.is_empty() { "none".into() } else { s }
}
fn pair(p: &(Len, Len)) -> String {
    len(&p.0) + " " + &len(&p.1)
}

fn family(name: &str) -> String {
    let word = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit() || c == '-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !["inherit", "initial", "unset", "default"].iter().any(|k| name.eq_ignore_ascii_case(k));
    if word { name.into() } else { format!("\"{name}\"") }
}

fn shadow(s: &Shadow, text: bool, current: Rgba) -> String {
    let mut out = format!("{} {} {} {}", rgba(s.color.get(current)), len(&s.x), len(&s.y), len(&s.blur));
    if !text {
        out += &format!(" {}", len(&s.spread));
    }
    if s.inset { out + " inset" } else { out }
}

fn stops(list: &[Stop], current: Rgba) -> String {
    join(list, ", ", |s| {
        let Some(c) = s.color.map(|c| rgba(c.get(current))) else { return s.at.as_ref().map(len).unwrap_or_default() };
        s.at.as_ref().map_or(c.clone(), |l| c + " " + &len(l))
    })
}

fn image(i: &Image, current: Rgba) -> String {
    match i {
        Image::None => "none".into(),
        Image::Url(u) => format!("url({})", quoted(u)),
        Image::Linear(d, list) => {
            let head = match d {
                Direction::Angle(a) if *a == 180.0 => String::new(),
                Direction::Angle(a) => number(*a) + "deg, ",
                Direction::To(x, y) => {
                    let x = ["left", "", "right"][(*x + 1) as usize];
                    let y = ["top", "", "bottom"][(*y + 1) as usize];
                    format!("to {}, ", format!("{x} {y}").trim())
                }
            };
            format!("linear-gradient({head}{})", stops(list, current))
        }
        Image::Radial { circle, size, at, stops: list } => {
            let mut head: Vec<String> = Vec::new();
            if *circle {
                head.push("circle".into());
            }
            match size {
                RadialSize::FarCorner => {}
                RadialSize::FarSide => head.push("farthest-side".into()),
                RadialSize::NearCorner => head.push("closest-corner".into()),
                RadialSize::NearSide => head.push("closest-side".into()),
                RadialSize::Lens(x, _) if *circle => head.push(len(x)),
                RadialSize::Lens(x, y) => head.push(len(x) + " " + &len(y)),
            }
            if *at != (Len::pct(50.0), Len::pct(50.0)) {
                head.push("at ".to_string() + &pair(at));
            }
            let head = if head.is_empty() { String::new() } else { head.join(" ") + ", " };
            format!("radial-gradient({head}{})", stops(list, current))
        }
    }
}

fn transform(op: &TransformOp) -> String {
    match op {
        TransformOp::Translate(x, y) => format!("translate({}, {})", len(x), len(y)),
        TransformOp::Scale(x, y) => format!("scale({}, {})", number(*x), number(*y)),
        TransformOp::Rotate(a) => format!("rotate({}deg)", number(*a)),
        TransformOp::Matrix(m) => format!("matrix({})", join(&m.0, ", ", |n| number(*n))),
    }
}

fn easing(e: &Easing) -> String {
    match e {
        Easing::Linear => "linear".into(),
        e if *e == Easing::EASE => "ease".into(),
        Easing::Bezier(a, b, c, d) => match (*a, *b, *c, *d) {
            (0.42, 0.0, 1.0, 1.0) => "ease-in".into(),
            (0.0, 0.0, 0.58, 1.0) => "ease-out".into(),
            (0.42, 0.0, 0.58, 1.0) => "ease-in-out".into(),
            _ => format!("cubic-bezier({})", join(&[*a, *b, *c, *d], ", ", |n| number(*n))),
        },
        Easing::Steps(n, j) => {
            let word = match j {
                Jump::Start => ", start",
                Jump::End => "",
                Jump::None => ", jump-none",
                Jump::Both => ", jump-both",
            };
            format!("steps({n}{word})")
        }
        Easing::Points(p) => format!("linear({})", join(p, ", ", |p| format!("{} {}%", number(p.1), number(p.0 * 100.0)))),
    }
}

fn breadth(b: &Breadth) -> String {
    match b {
        Breadth::Auto => "auto".into(),
        Breadth::MinContent => "min-content".into(),
        Breadth::MaxContent => "max-content".into(),
        Breadth::Fr(n) => number(*n) + "fr",
        Breadth::Len(l) => len(l),
        Breadth::FitContent(l) => format!("fit-content({})", len(l)),
    }
}
fn track(t: &Track) -> String {
    match t {
        Track(a, b) if a == b => breadth(a),
        // `1fr` хранится как minmax(auto, 1fr), `fit-content()` тоже.
        Track(Breadth::Auto, b @ (Breadth::Fr(_) | Breadth::FitContent(_))) => breadth(b),
        Track(a, b) => format!("minmax({}, {})", breadth(a), breadth(b)),
    }
}
fn tracks(list: &Tracks) -> String {
    join(list, " ", |i| match i {
        TrackItem::One(t) => track(t),
        TrackItem::Repeat(n, v) => {
            let n = match n {
                RepeatCount::Count(n) => n.to_string(),
                RepeatCount::Fill => "auto-fill".into(),
                RepeatCount::Fit => "auto-fit".into(),
            };
            format!("repeat({n}, {})", join(v, " ", track))
        }
    })
}
fn grid_line(l: &GridLine) -> String {
    match l {
        GridLine::Auto => "auto".into(),
        GridLine::Line(n) => n.to_string(),
        GridLine::Span(n) => format!("span {n}"),
        GridLine::Name(n) => n.to_string(),
    }
}
fn align(a: &Align) -> String {
    let safe = if a.safe { "safe " } else { "" };
    let last = if a.last { "last " } else { "" };
    format!("{safe}{last}{}", a.word.name())
}
fn vertical(v: &VerticalAlign) -> String {
    match v {
        VerticalAlign::Baseline => "baseline".into(),
        VerticalAlign::Sub => "sub".into(),
        VerticalAlign::Super => "super".into(),
        VerticalAlign::Top => "top".into(),
        VerticalAlign::TextTop => "text-top".into(),
        VerticalAlign::Middle => "middle".into(),
        VerticalAlign::Bottom => "bottom".into(),
        VerticalAlign::TextBottom => "text-bottom".into(),
        VerticalAlign::Raise(px, pct) => len(&Len::Lin { px: *px, pct: *pct }),
        VerticalAlign::RaiseEm(e) => number(*e) + "em",
    }
}

/// Слова, из которых состоит своё свойство `--name`.
pub fn tokens(list: &[Tok]) -> String {
    let mut out = String::new();
    for t in list {
        match t {
            Tok::Ident(s) => out += s,
            Tok::Func(s) => write!(out, "{s}(").unwrap(),
            Tok::At(s) => write!(out, "@{s}").unwrap(),
            Tok::Hash(s) => write!(out, "#{s}").unwrap(),
            Tok::Str(s) => out += &quoted(s),
            Tok::Url(s) => write!(out, "url({})", quoted(s)).unwrap(),
            Tok::Num(n) => out += &number(*n),
            Tok::Pct(n) => write!(out, "{}%", number(*n)).unwrap(),
            Tok::Dim(n, u) => write!(out, "{}{u}", number(*n)).unwrap(),
            Tok::Delim(c) | Tok::Open(c) | Tok::Close(c) => out.push(*c),
            Tok::Comma => out.push(','),
            Tok::Colon => out.push(':'),
            Tok::Semi => out.push(';'),
            Tok::Ws => out.push(' '),
        }
    }
    out.trim().to_string()
}

impl Style {
    /// Вычисленное значение свойства текстом.
    pub fn css(&self, p: Prop) -> String {
        let current = self.text_color();
        let color = |c: &Color| rgba(c.get(current));
        let seconds = |v: &Arc<Vec<f32>>| join(v, ", ", |n| number(*n) + "s");
        let [top, right, bottom, left] = self.borders();
        // Второе слово стиля, которое не видно по самому свойству.
        match p {
            Prop::BorderTopWidth => return px(top),
            Prop::BorderRightWidth => return px(right),
            Prop::BorderBottomWidth => return px(bottom),
            Prop::BorderLeftWidth => return px(left),
            Prop::OutlineWidth if self.outline_style == BorderStyle::None => return px(0.0),
            Prop::LetterSpacing if self.letter_spacing == Len::ZERO => return "normal".into(),
            _ => {}
        }
        match self.get(p) {
            Set::FontFamily(v) => join(&v, ", ", |n| family(n)),
            Set::FontWeight(_) => self.weight().to_string(),
            Set::LineHeight(LineHeight::Normal) => "normal".into(),
            Set::LineHeight(LineHeight::Num(n)) => px(n * self.fs()),
            Set::LineHeight(LineHeight::Len(l)) => len(&l),
            Set::FontStyle(v) => v.name().into(),
            Set::TextAlign(v) => v.name().into(),
            Set::WhiteSpace(v) => v.name().into(),
            Set::TextOverflow(v) => v.name().into(),
            Set::PointerEvents(v) => v.name().into(),
            Set::OverflowX(v) | Set::OverflowY(v) => v.name().into(),
            Set::Display(v) => v.name().into(),
            Set::BoxSizing(v) => v.name().into(),
            Set::FlexDirection(v) => v.name().into(),
            Set::FlexWrap(v) => v.name().into(),
            Set::Position(v) => v.name().into(),
            Set::Visibility(v) => v.name().into(),
            Set::TextTransform(v) => v.name().into(),
            Set::ObjectFit(v) => v.name().into(),
            Set::Cursor(v) => v.name().into(),
            Set::UserSelect(v) => v.name().into(),
            Set::Float(v) => v.name().into(),
            Set::Clear(v) => v.name().into(),
            Set::BorderTopStyle(v)
            | Set::BorderRightStyle(v)
            | Set::BorderBottomStyle(v)
            | Set::BorderLeftStyle(v)
            | Set::OutlineStyle(v) => v.name().into(),
            Set::Color(v)
            | Set::BackgroundColor(v)
            | Set::BorderTopColor(v)
            | Set::BorderRightColor(v)
            | Set::BorderBottomColor(v)
            | Set::BorderLeftColor(v)
            | Set::OutlineColor(v) => color(&v),
            Set::AccentColor(v) => v.map_or("auto".into(), |c| color(&c)),
            Set::FontSize(v)
            | Set::LetterSpacing(v)
            | Set::Width(v)
            | Set::Height(v)
            | Set::MinWidth(v)
            | Set::MinHeight(v)
            | Set::MaxWidth(v)
            | Set::MaxHeight(v)
            | Set::MarginTop(v)
            | Set::MarginRight(v)
            | Set::MarginBottom(v)
            | Set::MarginLeft(v)
            | Set::PaddingTop(v)
            | Set::PaddingRight(v)
            | Set::PaddingBottom(v)
            | Set::PaddingLeft(v)
            | Set::BorderTopWidth(v)
            | Set::BorderRightWidth(v)
            | Set::BorderBottomWidth(v)
            | Set::BorderLeftWidth(v)
            | Set::FlexBasis(v)
            | Set::RowGap(v)
            | Set::ColumnGap(v)
            | Set::Top(v)
            | Set::Right(v)
            | Set::Bottom(v)
            | Set::Left(v)
            | Set::OutlineWidth(v)
            | Set::OutlineOffset(v) => len(&v),
            Set::FlexGrow(v) | Set::FlexShrink(v) | Set::Opacity(v) => number(v),
            Set::Order(v) => v.to_string(),
            Set::ZIndex(v) => v.map_or("auto".into(), |n| n.to_string()),
            Set::AspectRatio(v) => v.map_or("auto".into(), number),
            Set::JustifyContent(v)
            | Set::AlignItems(v)
            | Set::AlignSelf(v)
            | Set::AlignContent(v)
            | Set::JustifyItems(v)
            | Set::JustifySelf(v) => align(&v),
            Set::NavUp(v) | Set::NavDown(v) | Set::NavLeft(v) | Set::NavRight(v) => match v {
                Nav::Auto => "auto".into(),
                Nav::Id(id) => format!("#{id}"),
            },
            Set::SoundHover(v)
            | Set::SoundFocus(v)
            | Set::SoundPress(v)
            | Set::SoundClick(v)
            | Set::SoundBack(v)
            | Set::SoundInput(v) => v.map_or("none".into(), |n| quoted(&n)),
            Set::RadiusTopLeft(v) | Set::RadiusTopRight(v) | Set::RadiusBottomRight(v) | Set::RadiusBottomLeft(v) => {
                if v.0 == v.1 { len(&v.0) } else { pair(&v) }
            }
            Set::BoxShadow(v) => or_none(join(&v, ", ", |s| shadow(s, false, current))),
            Set::TextShadow(v) => or_none(join(&v, ", ", |s| shadow(s, true, current))),
            Set::BackgroundImage(v) => image(&v, current),
            Set::Transform(v) => or_none(join(&v, " ", transform)),
            Set::TransformOrigin(v) | Set::BackgroundPosition(v) => pair(&v),
            Set::BackgroundSize(v) => match v {
                BgSize::Cover => "cover".into(),
                BgSize::Contain => "contain".into(),
                BgSize::Size(Len::Auto, Len::Auto) => "auto".into(),
                BgSize::Size(a, b) => pair(&(a, b)),
            },
            Set::BackgroundRepeat(v) => match (v.x, v.y) {
                (true, true) => "repeat",
                (true, false) => "repeat-x",
                (false, true) => "repeat-y",
                _ => "no-repeat",
            }
            .into(),
            Set::NineSlice(None) => "none".into(),
            Set::NineSlice(Some(v)) => format!("url({}) {}", quoted(&v.image), join(&v.insets, " ", |n| number(*n))),
            Set::TransitionProperty(v) => or_none(join(&v, ", ", |t| match t {
                Transited::All => "all".into(),
                Transited::One(p) => p.name().into(),
                Transited::Unknown(name) => name.to_string(),
            })),
            Set::TransitionDuration(v) | Set::TransitionDelay(v) | Set::AnimationDuration(v) | Set::AnimationDelay(v) => seconds(&v),
            Set::TransitionTiming(v) | Set::AnimationTiming(v) => join(&v, ", ", easing),
            Set::AnimationName(v) => or_none(join(&v, ", ", |n| or_none(n.to_string()))),
            Set::AnimationCount(v) => join(&v, ", ", |n| if n.is_finite() { number(*n) } else { "infinite".into() }),
            Set::AnimationDirection(v) => join(&v, ", ", |w| w.name().into()),
            Set::AnimationFill(v) => join(&v, ", ", |w| w.name().into()),
            Set::AnimationPlay(v) => join(&v, ", ", |w| w.name().into()),
            Set::TextDecoration(v) => {
                let words = [(v.under, "underline"), (v.over, "overline"), (v.through, "line-through")];
                or_none(words.iter().filter(|w| w.0).map(|w| w.1).collect::<Vec<_>>().join(" "))
            }
            Set::GridTemplateColumns(v) | Set::GridTemplateRows(v) => or_none(tracks(&v)),
            Set::GridAutoColumns(v) | Set::GridAutoRows(v) => {
                let s = tracks(&v);
                if s.is_empty() { "auto".into() } else { s }
            }
            Set::GridAutoFlow(v) => match (v.column, v.dense) {
                (false, false) => "row",
                (true, false) => "column",
                (false, true) => "row dense",
                _ => "column dense",
            }
            .into(),
            Set::GridTemplateAreas(v) => or_none(join(&v, " ", |r| quoted(&join(r, " ", |n| if n.is_empty() { ".".into() } else { n.to_string() })))),
            Set::GridColumnStart(v) | Set::GridColumnEnd(v) | Set::GridRowStart(v) | Set::GridRowEnd(v) => grid_line(&v),
            Set::Filter(f) => {
                let parts = [("opacity", f.opacity, 1.0), ("brightness", f.brightness, 1.0), ("grayscale", f.grayscale, 0.0)];
                or_none(parts.iter().filter(|p| p.1 != p.2).map(|p| format!("{}({})", p.0, number(p.1))).collect::<Vec<_>>().join(" "))
            }
            Set::VerticalAlign(v) => vertical(&v),
            Set::Content(Content::Normal) => "normal".into(),
            Set::Content(Content::None) => "none".into(),
            Set::Content(Content::Text(t)) => quoted(&t),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_as_in_a_browser() {
        for (v, want) in [(10.0, "10"), (10.5, "10.5"), (1.0 / 3.0, "0.333333"), (-0.0, "0"), (-2.25, "-2.25"), (1234567.0, "1234567"), (0.00123456, "0.00123456")] {
            assert_eq!(number(v), want);
        }
        assert_eq!(rgba(Rgba::hex(0x0000ff80)), "rgba(0, 0, 255, 0.5)");
        assert_eq!(rgba(Rgba::hex(0x01020304)), "rgba(1, 2, 3, 0.016)");
        assert_eq!(len(&Len::Lin { px: -9.0, pct: 90.0 }), "calc(90% - 9px)");
        assert_eq!(quoted("a\"\n"), "\"a\\\"\\a \"");
    }
}

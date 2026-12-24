//! Таблицы стилей: правила, селекторы, `@media`, `@font-face`, `@keyframes`.
use crate::diag::{Log, Pos};
use crate::easing::Easing;
use crate::style::{longhands, parse_value, Prop, Set};
use crate::token::{skip_block, tokenize, Tok, Token, S};
use crate::value::number;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wide {
    Inherit,
    Initial,
    /// `unset` и `revert`.
    Unset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeclValue {
    Set(Set),
    Wide(Prop, Wide),
    /// Значение с `var()`: разбирается после подстановки.
    Var { name: Arc<str>, tokens: Arc<Vec<Tok>> },
    Custom(Arc<str>, Option<Arc<Vec<Tok>>>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decl {
    pub value: DeclValue,
    pub important: bool,
    pub pos: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    Next,
    Later,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrOp {
    Exists,
    Equals,
    Word,
    Dash,
    Prefix,
    Suffix,
    Contains,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttrTest {
    pub name: String,
    pub op: AttrOp,
    pub value: Arc<str>,
    pub ignore_case: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pseudo {
    Hover,
    Active,
    Focus,
    FocusVisible,
    FocusWithin,
    Disabled,
    Enabled,
    Checked,
    Required(bool),
    ReadOnly(bool),
    PlaceholderShown,
    Indeterminate,
    Valid(bool),
    Root,
    Empty,
    /// `an+b`, считая с конца и среди своего типа.
    Nth { a: i32, b: i32, last: bool, of_type: bool },
    Is(Vec<Selector>),
    Not(Vec<Selector>),
    /// Никогда не совпадает.
    Never,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Compound {
    pub tag: Option<Arc<str>>,
    pub ids: Vec<Arc<str>>,
    pub classes: Vec<Arc<str>>,
    pub attrs: Vec<AttrTest>,
    pub pseudos: Vec<Pseudo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PseudoElement {
    Before,
    After,
    Placeholder,
    /// Есть в браузерах, но не здесь: правило цело и ни к чему не подходит.
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    /// Справа налево; связка ведёт к следующему, то есть к левому.
    pub parts: Vec<(Compound, Combinator)>,
    pub spec: (u16, u16, u16),
    pub pseudo: Option<PseudoElement>,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub decls: Arc<Vec<Decl>>,
    pub media: Option<usize>,
    /// Слой `@layer`; правила вне слоёв старше всех.
    pub layer: u32,
}

#[derive(Clone, Debug)]
pub struct FontFace {
    pub family: Arc<str>,
    pub src: Arc<str>,
    pub weight: (u16, u16),
    pub italic: bool,
}

#[derive(Clone, Debug)]
pub struct Keyframe {
    pub at: f32,
    pub decls: Arc<Vec<Decl>>,
    pub easing: Option<Easing>,
}

#[derive(Clone, Debug)]
pub struct Keyframes {
    pub name: Arc<str>,
    pub frames: Vec<Keyframe>,
    pub media: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub rules: Vec<Rule>,
    /// Условия `@media`; первое поле это внешнее условие.
    pub media: Vec<(Option<usize>, MediaList)>,
    pub faces: Vec<FontFace>,
    pub keyframes: Vec<Keyframes>,
    layers: Vec<String>,
}

// ---------------------------------------------------------------- media

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub width: f32,
    pub height: f32,
    pub ratio: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Feature {
    Width,
    Height,
    Aspect,
    Resolution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmp {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MUnit {
    Fixed,
    Vw,
    Vh,
    Vmin,
    Vmax,
}

#[derive(Clone, Debug, PartialEq)]
enum Cond {
    Always,
    Never,
    Test(Feature, Cmp, f32, MUnit),
    Portrait(bool),
    Not(Box<Cond>),
    All(Vec<Cond>),
    Any(Vec<Cond>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaList(Vec<Cond>);

impl Cond {
    fn hit(&self, s: &Screen) -> bool {
        match self {
            Cond::Always => true,
            Cond::Never => false,
            Cond::Portrait(p) => (s.height >= s.width) == *p,
            Cond::Not(c) => !c.hit(s),
            Cond::All(v) => v.iter().all(|c| c.hit(s)),
            Cond::Any(v) => v.iter().any(|c| c.hit(s)),
            Cond::Test(f, cmp, v, unit) => {
                let v = *v
                    * match unit {
                        MUnit::Fixed => 1.0,
                        MUnit::Vw => s.width / 100.0,
                        MUnit::Vh => s.height / 100.0,
                        MUnit::Vmin => s.width.min(s.height) / 100.0,
                        MUnit::Vmax => s.width.max(s.height) / 100.0,
                    };
                let have = match f {
                    Feature::Width => s.width,
                    Feature::Height => s.height,
                    // Без деления: пустое окно не даёт NaN.
                    Feature::Aspect => return cmp.test(s.width, v * s.height),
                    Feature::Resolution => s.ratio,
                };
                cmp.test(have, v)
            }
        }
    }
}
impl Cmp {
    fn test(self, a: f32, b: f32) -> bool {
        match self {
            Cmp::Lt => a < b,
            Cmp::Le => a <= b,
            Cmp::Eq => (a - b).abs() < 1e-3,
            Cmp::Ge => a >= b,
            Cmp::Gt => a > b,
        }
    }
    fn flip(self) -> Cmp {
        match self {
            Cmp::Lt => Cmp::Gt,
            Cmp::Le => Cmp::Ge,
            Cmp::Eq => Cmp::Eq,
            Cmp::Ge => Cmp::Le,
            Cmp::Gt => Cmp::Lt,
        }
    }
}

impl MediaList {
    pub fn matches(&self, s: &Screen) -> bool {
        self.0.is_empty() || self.0.iter().any(|c| c.hit(s))
    }
    pub fn parse(text: &str, log: &mut Log) -> MediaList {
        parse_media(&tokenize(text), log)
    }
}

fn values(t: &[Token]) -> Vec<Tok> {
    t.iter().map(|t| t.tok.clone()).filter(|t| *t != Tok::Ws).collect()
}

fn parse_media(t: &[Token], log: &mut Log) -> MediaList {
    let toks = values(t);
    if toks.is_empty() {
        return MediaList::default();
    }
    let pos = t.first().map_or(Pos::default(), |t| t.pos);
    let list = S::new(&toks, "").commas();
    MediaList(
        list.into_iter()
            .map(|mut s| {
                let c = media_query(&mut s).filter(|_| s.done());
                c.unwrap_or_else(|| {
                    log.warn(pos, "the media query is not valid or not supported: it never matches");
                    Cond::Never
                })
            })
            .collect(),
    )
}

fn media_query(s: &mut S) -> Option<Cond> {
    if let Some(q) = s.try_(|s| {
        let not = s.word("not");
        if !not {
            s.word("only");
        }
        let kind = s.ident()?;
        let known = kind.eq_ignore_ascii_case("all") || kind.eq_ignore_ascii_case("screen");
        let mut all = vec![if known { Cond::Always } else { Cond::Never }];
        while s.word("and") {
            all.push(media_paren(s, 0)?);
        }
        let c = Cond::All(all);
        Some(if not { Cond::Not(c.into()) } else { c })
    }) {
        return Some(q);
    }
    media_condition(s, 0)
}

fn media_condition(s: &mut S, depth: u32) -> Option<Cond> {
    if depth > 16 {
        return None;
    }
    if s.word("not") {
        return Some(Cond::Not(media_paren(s, depth)?.into()));
    }
    let mut v = vec![media_paren(s, depth)?];
    let any = matches!(s.peek(), Some(Tok::Ident(w)) if w.eq_ignore_ascii_case("or"));
    while s.word(if any { "or" } else { "and" }) {
        v.push(media_paren(s, depth)?);
    }
    Some(if any { Cond::Any(v) } else { Cond::All(v) })
}

fn media_paren(s: &mut S, depth: u32) -> Option<Cond> {
    if s.peek() != Some(&Tok::Open('(')) {
        return None;
    }
    let mut level = 0;
    let end = s.t.iter().position(|t| {
        match t {
            Tok::Open(_) | Tok::Func(_) => level += 1,
            Tok::Close(_) => level -= 1,
            _ => {}
        }
        level == 0
    })?;
    let mut a = S::new(&s.t[1..end], s.base);
    s.t = &s.t[end + 1..];
    let c = match a.peek()? {
        Tok::Open(_) => media_condition(&mut a, depth + 1)?,
        Tok::Ident(w) if w.eq_ignore_ascii_case("not") => media_condition(&mut a, depth + 1)?,
        _ => media_feature(&mut a)?,
    };
    a.done().then_some(c)
}

fn feature(name: &str) -> Option<Feature> {
    Some(match name {
        "width" => Feature::Width,
        "height" => Feature::Height,
        "aspect-ratio" => Feature::Aspect,
        "resolution" => Feature::Resolution,
        _ => return None,
    })
}

fn media_value(s: &mut S, f: Feature) -> Option<(f32, MUnit)> {
    match f {
        Feature::Aspect => {
            let w = number(s)?;
            let h = if s.eat(&Tok::Delim('/')) { number(s)? } else { 1.0 };
            Some((if h == 0.0 { f32::INFINITY } else { w / h }, MUnit::Fixed))
        }
        Feature::Resolution => match s.next()? {
            Tok::Dim(n, u) => match &**u {
                "dppx" | "x" => Some((*n, MUnit::Fixed)),
                "dpi" => Some((n / 96.0, MUnit::Fixed)),
                "dpcm" => Some((n * 2.54 / 96.0, MUnit::Fixed)),
                _ => None,
            },
            _ => None,
        },
        _ => match s.next()? {
            Tok::Num(0.0) => Some((0.0, MUnit::Fixed)),
            Tok::Dim(n, u) => Some(match &**u {
                "vw" => (*n, MUnit::Vw),
                "vh" => (*n, MUnit::Vh),
                "vmin" => (*n, MUnit::Vmin),
                "vmax" => (*n, MUnit::Vmax),
                "em" | "rem" => (n * 16.0, MUnit::Fixed),
                _ => {
                    let one = [Tok::Dim(*n, u.clone())];
                    let px = crate::value::Len::parse(&mut S::new(&one, ""))?.get(0.0)?;
                    (px, MUnit::Fixed)
                }
            }),
            _ => None,
        },
    }
}

fn media_cmp(s: &mut S) -> Option<Cmp> {
    if s.eat(&Tok::Delim('<')) {
        return Some(if s.eat(&Tok::Delim('=')) { Cmp::Le } else { Cmp::Lt });
    }
    if s.eat(&Tok::Delim('>')) {
        return Some(if s.eat(&Tok::Delim('=')) { Cmp::Ge } else { Cmp::Gt });
    }
    s.eat(&Tok::Delim('=')).then_some(Cmp::Eq)
}

fn media_feature(s: &mut S) -> Option<Cond> {
    if let Some(name) = s.ident() {
        let name = name.to_ascii_lowercase();
        if name == "orientation" {
            s.eat(&Tok::Colon).then_some(())?;
            return if s.word("portrait") { Some(Cond::Portrait(true)) } else { s.word("landscape").then_some(Cond::Portrait(false)) };
        }
        if s.eat(&Tok::Colon) {
            let (cmp, name) = match (name.strip_prefix("min-"), name.strip_prefix("max-")) {
                (Some(n), _) => (Cmp::Ge, n),
                (_, Some(n)) => (Cmp::Le, n),
                _ => (Cmp::Eq, &*name),
            };
            let f = feature(name)?;
            let (v, u) = media_value(s, f)?;
            return Some(Cond::Test(f, cmp, v, u));
        }
        let f = feature(&name)?;
        if s.done() {
            // `(width)`: размер не нулевой.
            return Some(Cond::Not(Cond::Test(f, Cmp::Eq, 0.0, MUnit::Fixed).into()));
        }
        let cmp = media_cmp(s)?;
        let (v, u) = media_value(s, f)?;
        return Some(Cond::Test(f, cmp, v, u));
    }
    // `400px < width <= 800px`: имя стоит посередине.
    let f = feature(&s.t.iter().find_map(|t| match t {
        Tok::Ident(i) => Some(i.to_ascii_lowercase()),
        _ => None,
    })?)?;
    let (v, u) = media_value(s, f)?;
    let cmp = media_cmp(s)?.flip();
    s.ident()?;
    let mut out = vec![Cond::Test(f, cmp, v, u)];
    if !s.done() {
        let cmp = media_cmp(s)?;
        let (v, u) = media_value(s, f)?;
        out.push(Cond::Test(f, cmp, v, u));
    }
    Some(Cond::All(out))
}

// ---------------------------------------------------------------- селекторы

/// Разбирает список селекторов; `parent` нужен для `&` во вложенных правилах.
pub fn parse_selectors(t: &[Token], parent: Option<&[Selector]>) -> Result<Vec<Selector>, String> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for i in 0..=t.len() {
        match t.get(i).map(|t| &t.tok) {
            Some(Tok::Func(_) | Tok::Open(_)) => depth += 1,
            Some(Tok::Close(_)) => depth -= 1,
            Some(Tok::Comma) if depth == 0 => {
                out.push(selector(&t[start..i], parent)?);
                start = i + 1;
            }
            None => out.push(selector(&t[start..], parent)?),
            _ => {}
        }
    }
    Ok(out)
}

/// Лексемы внутри скобок, которые открылись на `i`; `end` стоит за ними.
/// В конце текста скобка могла и не закрыться.
fn inside(t: &[Token], i: usize, end: usize) -> &[Token] {
    let closed = end > i + 1 && matches!(t[end - 1].tok, Tok::Close(_));
    &t[i + 1..if closed { end - 1 } else { end }]
}

/// Список внутри `:is()` и `:where()`: негодные селекторы пропадают.
fn forgiving(t: &[Token], parent: Option<&[Selector]>) -> Vec<Selector> {
    let (mut depth, mut start, mut out) = (0, 0, Vec::new());
    for i in 0..=t.len() {
        match t.get(i).map(|t| &t.tok) {
            Some(Tok::Func(_) | Tok::Open(_)) => depth += 1,
            Some(Tok::Close(_)) => depth -= 1,
            Some(Tok::Comma) if depth == 0 => {
                out.extend(selector(&t[start..i], parent).ok().filter(|s| s.pseudo.is_none()));
                start = i + 1;
            }
            None => out.extend(selector(&t[start..], parent).ok().filter(|s| s.pseudo.is_none())),
            _ => {}
        }
    }
    out
}

fn selector(t: &[Token], parent: Option<&[Selector]>) -> Result<Selector, String> {
    let bad = |m: &str| Err(m.to_string());
    let mut t = t;
    while let [Token { tok: Tok::Ws, .. }, rest @ ..] = t {
        t = rest;
    }
    while let [rest @ .., Token { tok: Tok::Ws, .. }] = t {
        t = rest;
    }
    if t.is_empty() {
        return bad("a selector is empty");
    }
    // Слева направо: связка перед каждым составным селектором.
    let mut parts: Vec<(Combinator, Compound)> = Vec::new();
    let mut spec = (0u16, 0u16, 0u16);
    let mut pseudo = None;
    // Части полей вида `::-webkit-…`: своих `:disabled` у них нет.
    let mut inner = false;
    let mut i = 0;
    let mut comb = Combinator::Descendant;
    let mut leading = false;
    let mut nested = false;
    while i < t.len() {
        let mut explicit = false;
        while i < t.len() {
            match t[i].tok {
                Tok::Ws => {}
                Tok::Delim(c @ ('>' | '+' | '~')) => {
                    if explicit {
                        return bad("two combinators stand side by side");
                    }
                    explicit = true;
                    leading |= parts.is_empty();
                    comb = match c {
                        '>' => Combinator::Child,
                        '+' => Combinator::Next,
                        _ => Combinator::Later,
                    };
                }
                _ => break,
            }
            i += 1;
        }
        if i >= t.len() {
            return bad("the selector ends with a combinator");
        }
        if pseudo.is_some() {
            return bad("a pseudo-element must be the last part");
        }
        let mut c = Compound::default();
        let start = i;
        while i < t.len() {
            match &t[i].tok {
                Tok::Ident(n) if i == start => {
                    c.tag = Some(n.to_ascii_lowercase().into());
                    spec.2 += 1;
                }
                Tok::Delim('*') if i == start => {}
                Tok::Delim('&') => {
                    nested = true;
                    match parent {
                        Some(p) => {
                            add(&mut spec, max_spec(p));
                            c.pseudos.push(Pseudo::Is(p.to_vec()));
                        }
                        None => c.pseudos.push(Pseudo::Root),
                    }
                }
                Tok::Hash(id) => {
                    c.ids.push(id.clone());
                    spec.0 += 1;
                }
                Tok::Delim('.') => {
                    i += 1;
                    let Some(Tok::Ident(n)) = t.get(i).map(|t| &t.tok) else { return bad("'.' needs a class name") };
                    c.classes.push(n.clone());
                    spec.1 += 1;
                }
                Tok::Open('[') => {
                    let end = skip_block(t, i);
                    let body = inside(t, i, end);
                    // Знак сравнения пишется слитно.
                    let split = body.windows(2).any(|w| {
                        matches!(w[0].tok, Tok::Delim('~' | '|' | '^' | '$' | '*'))
                            && (w[1].tok != Tok::Delim('=') || (w[1].pos.line, w[1].pos.col) != (w[0].pos.line, w[0].pos.col + 1))
                    });
                    c.attrs.push(attr_test(&values(body)).filter(|_| !split).ok_or("the attribute selector is not valid")?);
                    spec.1 += 1;
                    i = end - 1;
                }
                Tok::Colon => {
                    i += 1;
                    let double = matches!(t.get(i).map(|t| &t.tok), Some(Tok::Colon));
                    if double {
                        i += 1;
                    }
                    match t.get(i).map(|t| &t.tok) {
                        Some(Tok::Ident(n)) => {
                            let n = n.to_ascii_lowercase();
                            let element = match &*n {
                                "before" => Some(PseudoElement::Before),
                                "after" => Some(PseudoElement::After),
                                "placeholder" if double => Some(PseudoElement::Placeholder),
                                "first-line" | "first-letter" => Some(PseudoElement::Other),
                                "file-selector-button" | "marker" | "selection" | "backdrop" | "cue" | "target-text" | "spelling-error" | "grammar-error"
                                    if double =>
                                {
                                    Some(PseudoElement::Other)
                                }
                                n if double && n.starts_with("-webkit-") => {
                                    inner = true;
                                    Some(PseudoElement::Other)
                                }
                                _ => None,
                            };
                            if element.is_some() {
                                pseudo = element;
                                spec.2 += 1;
                            } else if double {
                                return Err(format!("the pseudo-element '::{n}' is not supported"));
                            } else {
                                let state = matches!(&*n, "hover" | "active" | "focus" | "focus-visible" | "focus-within")
                                    || !inner && matches!(&*n, "disabled" | "enabled");
                                if pseudo.is_some() && !state {
                                    return bad("a pseudo-element must be the last part");
                                }
                                let nth = |a, b, last, of_type| Pseudo::Nth { a, b, last, of_type };
                                match &*n {
                                    "only-child" => c.pseudos.extend([nth(0, 1, false, false), nth(0, 1, true, false)]),
                                    "only-of-type" => c.pseudos.extend([nth(0, 1, false, true), nth(0, 1, true, true)]),
                                    _ => c.pseudos.push(match &*n {
                                        "hover" => Pseudo::Hover,
                                        "active" => Pseudo::Active,
                                        "focus" => Pseudo::Focus,
                                        "focus-visible" => Pseudo::FocusVisible,
                                        "focus-within" => Pseudo::FocusWithin,
                                        "disabled" => Pseudo::Disabled,
                                        "enabled" => Pseudo::Enabled,
                                        "checked" => Pseudo::Checked,
                                        "required" => Pseudo::Required(true),
                                        "optional" => Pseudo::Required(false),
                                        "read-only" => Pseudo::ReadOnly(true),
                                        "read-write" => Pseudo::ReadOnly(false),
                                        "placeholder-shown" => Pseudo::PlaceholderShown,
                                        "indeterminate" => Pseudo::Indeterminate,
                                        "valid" => Pseudo::Valid(true),
                                        "invalid" => Pseudo::Valid(false),
                                        // Теневых деревьев нет, поэтому и хозяина у них нет.
                                        "host" => Pseudo::Never,
                                        "root" => Pseudo::Root,
                                        "empty" => Pseudo::Empty,
                                        "first-child" => nth(0, 1, false, false),
                                        "last-child" => nth(0, 1, true, false),
                                        "first-of-type" => nth(0, 1, false, true),
                                        "last-of-type" => nth(0, 1, true, true),
                                        _ => return Err(format!("the pseudo-class ':{n}' is not supported")),
                                    }),
                                }
                                spec.1 += 1;
                            }
                        }
                        Some(Tok::Func(n)) if !double => {
                            let end = skip_block(t, i);
                            let args = inside(t, i, end);
                            if pseudo.is_some() && !matches!(&**n, "is" | "where") {
                                return bad("a pseudo-element must be the last part");
                            }
                            c.pseudos.push(match &**n {
                                "not" | "is" | "where" => {
                                    let list = if &**n == "not" { parse_selectors(args, parent)? } else { forgiving(args, parent) };
                                    if list.iter().any(|s| s.pseudo.is_some()) {
                                        return bad("a pseudo-element cannot stand in brackets");
                                    }
                                    if &**n != "where" {
                                        add(&mut spec, max_spec(&list));
                                    }
                                    if &**n == "not" { Pseudo::Not(list) } else { Pseudo::Is(list) }
                                }
                                "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                                    let (a, b) = an_plus_b(args).ok_or_else(|| format!("the argument of ':{n}()' is not valid"))?;
                                    spec.1 += 1;
                                    Pseudo::Nth { a, b, last: n.contains("last"), of_type: n.contains("type") }
                                }
                                "host" => {
                                    let one = selector(args, None)?;
                                    if one.parts.len() != 1 || one.pseudo.is_some() {
                                        return bad("':host()' takes one compound selector");
                                    }
                                    spec.1 += 1;
                                    add(&mut spec, one.spec);
                                    Pseudo::Never
                                }
                                _ => return Err(format!("the pseudo-class ':{n}()' is not supported")),
                            });
                            i = end - 1;
                        }
                        _ => return bad("':' needs a name"),
                    }
                }
                _ => break,
            }
            i += 1;
        }
        if i == start {
            return bad("unexpected text in the selector");
        }
        parts.push((comb, c));
        comb = Combinator::Descendant;
        // Дальше должен идти пробел или связка.
        if i < t.len() && !matches!(t[i].tok, Tok::Ws | Tok::Delim('>' | '+' | '~')) {
            return bad("unexpected text in the selector");
        }
    }
    if let (Some(p), false) = (parent, nested) {
        // Вложенное правило без `&` относится к потомкам родителя.
        add(&mut spec, max_spec(p));
        parts.insert(0, (Combinator::Descendant, Compound { pseudos: vec![Pseudo::Is(p.to_vec())], ..Compound::default() }));
    } else if leading {
        return bad("the selector starts with a combinator");
    }
    let mut out = Vec::new();
    for i in (0..parts.len()).rev() {
        let (comb, c) = std::mem::take(&mut parts[i]);
        out.push((c, comb));
    }
    Ok(Selector { parts: out, spec, pseudo })
}

impl Default for Combinator {
    fn default() -> Self {
        Combinator::Descendant
    }
}

fn add(a: &mut (u16, u16, u16), b: (u16, u16, u16)) {
    *a = (a.0.saturating_add(b.0), a.1.saturating_add(b.1), a.2.saturating_add(b.2));
}
fn max_spec(s: &[Selector]) -> (u16, u16, u16) {
    s.iter().map(|s| s.spec).max().unwrap_or_default()
}

fn attr_test(t: &[Tok]) -> Option<AttrTest> {
    let mut s = S::new(t, "");
    let name = s.ident()?.to_ascii_lowercase();
    if s.done() {
        return Some(AttrTest { name, op: AttrOp::Exists, value: "".into(), ignore_case: false });
    }
    let op = match s.next()? {
        Tok::Delim('=') => AttrOp::Equals,
        Tok::Delim(c) => {
            let op = match c {
                '~' => AttrOp::Word,
                '|' => AttrOp::Dash,
                '^' => AttrOp::Prefix,
                '$' => AttrOp::Suffix,
                '*' => AttrOp::Contains,
                _ => return None,
            };
            if !s.eat(&Tok::Delim('=')) {
                return None;
            }
            op
        }
        _ => return None,
    };
    let value = match s.next()? {
        Tok::Ident(v) | Tok::Str(v) => v.clone(),
        _ => return None,
    };
    let ignore_case = s.word("i");
    s.done().then_some(AttrTest { name, op, value, ignore_case })
}

/// Аргумент `:nth-child()`: лексер отдаёт его текстом, потому что пробелы и
/// знаки в нём важны. `\u{1}` стоит на месте комментария.
fn an_plus_b(t: &[Token]) -> Option<(i32, i32)> {
    let [Token { tok: Tok::Str(text), .. }] = t else { return None };
    let gap = |c: char| c.is_ascii_whitespace() || c == '\u{1}';
    let text = text.trim_matches(gap).to_ascii_lowercase();
    match &*text {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let digits = |s: &str| (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse::<i32>().unwrap_or(i32::MAX / 4).min(i32::MAX / 4));
    let signed = |s: &str| match s.as_bytes().first()? {
        b'-' => digits(&s[1..]).map(|n| -n),
        b'+' => digits(&s[1..]),
        _ => digits(s),
    };
    let Some((a, b)) = text.split_once('n') else { return Some((0, signed(&text)?)) };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        a => signed(a)?,
    };
    // После `n` нужен знак, и он один.
    let b = b.trim_start_matches(gap);
    let b = match b.chars().next() {
        None => 0,
        Some('+') => digits(b[1..].trim_start_matches(gap))?,
        Some('-') => -digits(b[1..].trim_start_matches(gap))?,
        _ => return None,
    };
    Some((a, b))
}

// ---------------------------------------------------------------- таблица

struct Parser<'a, 'b> {
    base: &'a str,
    sheet: Sheet,
    log: &'a mut Log<'b>,
}

pub fn parse_sheet(src: &str, base: &str, log: &mut Log) -> Sheet {
    let t = tokenize(src);
    let mut p = Parser { base, sheet: Sheet::default(), log };
    p.rules(&t, None, None, u32::MAX, 0);
    p.sheet
}

/// Объявления атрибута `style`.
pub fn parse_inline(src: &str, base: &str, pos: Pos, log: &mut Log) -> Arc<Vec<Decl>> {
    let mut t = tokenize(src);
    for token in &mut t {
        token.pos = if token.pos.line == 1 { Pos { line: pos.line, col: pos.col + token.pos.col - 1 } } else { pos };
    }
    let mut p = Parser { base, sheet: Sheet::default(), log };
    p.decls(&t).into()
}

const MAX_NESTING: u32 = 32;

impl Parser<'_, '_> {
    fn rules(&mut self, t: &[Token], media: Option<usize>, parent: Option<&[Selector]>, layer: u32, depth: u32) {
        let mut i = 0;
        while i < t.len() {
            match &t[i].tok {
                Tok::Ws | Tok::Semi => i += 1,
                Tok::At(name) => i = self.at_rule(t, i, name, media, parent, layer, depth),
                Tok::Delim('<') | Tok::Delim('-') => i += 1,
                _ => i = self.style_rule(t, i, media, parent, layer, depth),
            }
        }
    }

    /// Конец заголовка правила: место `{`, `;` или конец.
    fn head(t: &[Token], mut i: usize) -> usize {
        while i < t.len() {
            match t[i].tok {
                Tok::Open('{') | Tok::Semi | Tok::Close('}') => return i,
                Tok::Func(_) | Tok::Open(_) => i = skip_block(t, i),
                _ => i += 1,
            }
        }
        i
    }

    fn style_rule(&mut self, t: &[Token], i: usize, media: Option<usize>, parent: Option<&[Selector]>, layer: u32, depth: u32) -> usize {
        let pos = t[i].pos;
        let open = Self::head(t, i);
        if t.get(open).map(|t| &t.tok) != Some(&Tok::Open('{')) {
            self.log.warn(pos, "the rule has no block: it has no effect");
            return open + 1;
        }
        let end = skip_block(t, open);
        let closed = matches!(t[end - 1].tok, Tok::Close('}')) && end - 1 > open;
        let body = &t[open + 1..if closed { end - 1 } else { end }];
        match parse_selectors(&t[i..open], parent) {
            Err(m) => self.log.warn(pos, format!("{m}: the rule has no effect")),
            Ok(selectors) if depth < MAX_NESTING => self.block(body, selectors, media, layer, depth),
            Ok(_) => self.log.warn(pos, "the rules are nested too deep"),
        }
        end
    }

    /// Тело правила: объявления вперемешку с вложенными правилами.
    fn block(&mut self, body: &[Token], selectors: Vec<Selector>, media: Option<usize>, layer: u32, depth: u32) {
        let mut plain = Vec::new();
        let mut nested: Vec<&[Token]> = Vec::new();
        let mut i = 0;
        while i < body.len() {
            if matches!(body[i].tok, Tok::Ws | Tok::Semi) {
                i += 1;
                continue;
            }
            let stop = Self::head(body, i);
            let is_rule = body.get(stop).map(|t| &t.tok) == Some(&Tok::Open('{')) && {
                // `--x: {…}` это значение, а `a:hover {` это правило.
                !matches!(&body[i].tok, Tok::Ident(n) if n.starts_with("--"))
            };
            if is_rule {
                let end = skip_block(body, stop);
                nested.push(&body[i..end]);
                i = end;
            } else {
                let end = (stop..body.len()).find(|j| body[*j].tok == Tok::Semi).unwrap_or(body.len());
                plain.extend(self.decls(&body[i..end]));
                i = end + 1;
            }
        }
        self.sheet.rules.push(Rule { selectors: selectors.clone(), decls: plain.into(), media, layer });
        for n in nested {
            self.rules(n, media, Some(&selectors), layer, depth + 1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn at_rule(&mut self, t: &[Token], i: usize, name: &str, media: Option<usize>, parent: Option<&[Selector]>, layer: u32, depth: u32) -> usize {
        let pos = t[i].pos;
        let open = Self::head(t, i + 1);
        let prelude = &t[i + 1..open];
        if t.get(open).map(|t| &t.tok) != Some(&Tok::Open('{')) {
            match name {
                "charset" => {}
                "layer" => {
                    for part in values(prelude).split(|t| *t == Tok::Comma) {
                        self.layer(&layer_name(part));
                    }
                }
                "import" => self.log.warn(pos, "@import is not supported: use a link for each file"),
                _ => self.log.warn(pos, format!("the @{name} rule has no block: it has no effect")),
            }
            return open + 1;
        }
        let end = skip_block(t, open);
        let closed = matches!(t[end - 1].tok, Tok::Close('}')) && end - 1 > open;
        let body = &t[open + 1..if closed { end - 1 } else { end }];
        if depth >= MAX_NESTING {
            self.log.warn(pos, format!("the @{name} rule is nested too deep: it has no effect"));
            return end;
        }
        let inner = |me: &mut Self, media, layer| match parent {
            Some(p) => me.block(body, p.to_vec(), media, layer, depth + 1),
            None => me.rules(body, media, None, layer, depth + 1),
        };
        match name {
            "media" => {
                let list = parse_media(prelude, self.log);
                self.sheet.media.push((media, list));
                let index = self.sheet.media.len() - 1;
                inner(self, Some(index), layer);
            }
            "supports" => {
                let v = values(prelude);
                let mut s = S::new(&v, self.base);
                if supports(&mut s, 0).unwrap_or(false) && s.done() {
                    inner(self, media, layer);
                }
            }
            "layer" => {
                let n = layer_name(&values(prelude));
                let l = self.layer(&n);
                inner(self, media, l);
            }
            "font-face" => self.font_face(body, pos),
            "keyframes" | "-webkit-keyframes" => self.keyframes(prelude, body, pos, media),
            _ => self.log.warn(pos, format!("the @{name} rule is not supported: it has no effect")),
        }
        end
    }

    fn layer(&mut self, name: &str) -> u32 {
        let list = &mut self.sheet.layers;
        if !name.is_empty() {
            if let Some(i) = list.iter().position(|l| l == name) {
                return i as u32;
            }
        }
        list.push(name.into());
        (list.len() - 1) as u32
    }

    fn decls(&mut self, t: &[Token]) -> Vec<Decl> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < t.len() {
            if matches!(t[i].tok, Tok::Ws | Tok::Semi) {
                i += 1;
                continue;
            }
            let mut end = i;
            while end < t.len() && t[end].tok != Tok::Semi {
                end = if matches!(t[end].tok, Tok::Func(_) | Tok::Open(_)) { skip_block(t, end) } else { end + 1 };
            }
            self.decl(&t[i..end], &mut out);
            i = end + 1;
        }
        out
    }

    fn decl(&mut self, t: &[Token], out: &mut Vec<Decl>) {
        let pos = t[0].pos;
        let Tok::Ident(name) = &t[0].tok else {
            self.log.warn(pos, "expected the name of a property");
            return;
        };
        let mut v = values(&t[1..]);
        if v.first() != Some(&Tok::Colon) {
            self.log.warn(pos, format!("the property '{name}' has no ':'"));
            return;
        }
        v.remove(0);
        let mut important = false;
        if let [.., Tok::Delim('!'), Tok::Ident(w)] = &v[..] {
            if w.eq_ignore_ascii_case("important") {
                important = true;
                v.truncate(v.len() - 2);
            }
        }
        let mut push = |value| out.push(Decl { value, important, pos });
        if name.starts_with("--") {
            let wide = wide_word(&v);
            push(DeclValue::Custom(name.clone(), if wide.is_some() { None } else { Some(v.into()) }));
            return;
        }
        let name = name.to_ascii_lowercase();
        let name = modern(&name);
        let one = Prop::find(name);
        let many = longhands(name);
        if one.is_none() && many.is_none() {
            self.log.warn(pos, format!("the property '{name}' is not supported"));
            return;
        }
        if v.iter().any(|t| matches!(t, Tok::Func(f) if &**f == "var")) {
            push(DeclValue::Var { name: name.into(), tokens: v.into() });
            return;
        }
        if name.starts_with("background") && crate::style::layers(&v).len() > 1 {
            self.log.warn(pos, format!("the property '{name}' takes one layer: only the first one shows"));
        }
        if let Some(w) = wide_word(&v) {
            match one {
                Some(p) => push(DeclValue::Wide(p, w)),
                None => many.unwrap_or(&[]).iter().for_each(|p| push(DeclValue::Wide(*p, w))),
            }
            return;
        }
        match parse_value(name, &v, self.base) {
            Some(sets) => sets.into_iter().for_each(|s| push(DeclValue::Set(s))),
            None => self.log.warn(pos, format!("the value of the property '{name}' is not valid")),
        }
    }

    fn font_face(&mut self, body: &[Token], pos: Pos) {
        let (mut family, mut src, mut weight, mut italic) = (None, None, (400, 400), false);
        for part in body.split(|t| t.tok == Tok::Semi) {
            let v = values(part);
            let [Tok::Ident(name), Tok::Colon, value @ ..] = &v[..] else {
                if !v.is_empty() {
                    self.log.warn(part[0].pos, "the @font-face descriptor is not valid");
                }
                continue;
            };
            let at = part.iter().find(|t| t.tok != Tok::Ws).map_or(pos, |t| t.pos);
            let mut s = S::new(value, self.base);
            match &*name.to_ascii_lowercase() {
                "font-family" => {
                    let words: Vec<&str> = value
                        .iter()
                        .filter_map(|t| match t {
                            Tok::Str(w) | Tok::Ident(w) => Some(&**w),
                            _ => None,
                        })
                        .collect();
                    family = (!words.is_empty()).then(|| words.join(" "));
                }
                "src" => {
                    for mut p in s.commas() {
                        let Some(url) = crate::value::url(&mut p) else {
                            self.log.warn(at, "an src entry of the @font-face rule must start with url()");
                            continue;
                        };
                        let lower = url.to_ascii_lowercase();
                        let woff = lower.ends_with(".woff") || lower.ends_with(".woff2");
                        if !woff && src.is_none() {
                            src = Some(url);
                        }
                    }
                }
                "font-weight" => {
                    let mut one = || match s.next()? {
                        Tok::Ident(w) if w.eq_ignore_ascii_case("normal") => Some(400),
                        Tok::Ident(w) if w.eq_ignore_ascii_case("bold") => Some(700),
                        Tok::Num(n) if (1.0..=1000.0).contains(n) => Some(*n as u16),
                        _ => None,
                    };
                    match one() {
                        Some(a) => {
                            let b = one().unwrap_or(a);
                            weight = (a.min(b), a.max(b));
                        }
                        None => self.log.warn(at, "the font-weight of the @font-face rule is not valid"),
                    }
                }
                "font-style" => italic = !s.word("normal"),
                "font-display" | "unicode-range" => {}
                n => self.log.warn(at, format!("the @font-face descriptor '{n}' is not supported")),
            }
        }
        match (family, src) {
            (Some(f), Some(src)) => self.sheet.faces.push(FontFace { family: f.into(), src, weight, italic }),
            (None, _) => self.log.warn(pos, "the @font-face rule has no font-family: it has no effect"),
            _ => self.log.error(pos, "the @font-face rule has no TTF or OTF file"),
        }
    }

    fn keyframes(&mut self, prelude: &[Token], body: &[Token], pos: Pos, media: Option<usize>) {
        let name = match &values(prelude)[..] {
            [Tok::Ident(n) | Tok::Str(n)] => n.clone(),
            _ => return self.log.warn(pos, "the @keyframes rule needs one name: it has no effect"),
        };
        let mut frames: Vec<Keyframe> = Vec::new();
        let mut i = 0;
        while i < body.len() {
            if body[i].tok == Tok::Ws {
                i += 1;
                continue;
            }
            let open = Self::head(body, i);
            if body.get(open).map(|t| &t.tok) != Some(&Tok::Open('{')) {
                self.log.warn(body[i].pos, "the keyframe has no block");
                break;
            }
            let end = skip_block(body, open);
            let mut at = Vec::new();
            for part in values(&body[i..open]).split(|t| *t == Tok::Comma) {
                match part {
                    [Tok::Pct(p)] if (0.0..=100.0).contains(p) => at.push(p / 100.0),
                    [Tok::Ident(w)] if w.eq_ignore_ascii_case("from") => at.push(0.0),
                    [Tok::Ident(w)] if w.eq_ignore_ascii_case("to") => at.push(1.0),
                    _ => self.log.warn(body[i].pos, "the selector of the keyframe is not valid"),
                }
            }
            let mut decls = self.decls(inside(body, open, end));
            let mut easing = None;
            decls.retain(|d| {
                if let DeclValue::Set(Set::AnimationTiming(e)) = &d.value {
                    easing = e.first().cloned();
                    return false;
                }
                !d.important
            });
            let decls = Arc::new(decls);
            frames.extend(at.into_iter().map(|at| Keyframe { at, decls: decls.clone(), easing: easing.clone() }));
            i = end;
        }
        frames.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.sheet.keyframes.push(Keyframes { name, frames, media });
    }
}

/// Старые и чужие имена свойств.
fn modern(name: &str) -> &str {
    match name {
        "word-spacing" | "-webkit-tap-highlight-color" => name,
        "grid-gap" => "gap",
        "grid-row-gap" => "row-gap",
        "grid-column-gap" => "column-gap",
        n => n.strip_prefix("-webkit-").unwrap_or(n),
    }
}

fn layer_name(t: &[Tok]) -> String {
    t.iter()
        .map(|t| match t {
            Tok::Ident(i) => i.to_string(),
            _ => ".".into(),
        })
        .collect()
}

fn supports(s: &mut S, depth: u32) -> Option<bool> {
    if depth > 16 {
        return None;
    }
    let one = |s: &mut S| -> Option<bool> {
        if s.peek() != Some(&Tok::Open('(')) {
            // selector() и прочие функции.
            return s.any_func().map(|_| false);
        }
        let mut level = 0;
        let end = s.t.iter().position(|t| {
            match t {
                Tok::Open(_) | Tok::Func(_) => level += 1,
                Tok::Close(_) => level -= 1,
                _ => {}
            }
            level == 0
        })?;
        let inner = &s.t[1..end];
        s.t = &s.t[end + 1..];
        if let [Tok::Ident(n), Tok::Colon, v @ ..] = inner {
            let n = n.to_ascii_lowercase();
            let n = modern(&n);
            return Some(n.starts_with("--") || wide_word(v).is_some() || parse_value(n, v, "").is_some());
        }
        supports(&mut S::new(inner, ""), depth + 1)
    };
    if s.word("not") {
        return one(s).map(|b| !b);
    }
    let mut r = one(s)?;
    while s.word("and") {
        r &= one(s)?;
    }
    while s.word("or") {
        r |= one(s)?;
    }
    Some(r)
}

fn wide_word(v: &[Tok]) -> Option<Wide> {
    let [Tok::Ident(w)] = v else { return None };
    Some(match &*w.to_ascii_lowercase() {
        "inherit" => Wide::Inherit,
        "initial" => Wide::Initial,
        "unset" | "revert" | "revert-layer" => Wide::Unset,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::join_path;
    fn sheet(src: &str) -> (Sheet, Vec<String>) {
        let mut out = vec![];
        let s = parse_sheet(src, "ui/", &mut Log { file: "a.css".into(), out: &mut out });
        (s, out.iter().map(|d| d.to_string()).collect())
    }
    #[test]
    fn rules_and_warnings() {
        let (s, log) = sheet("a, b > .c:not(.d) { color: red; foo: 1; width: x }\n@media (min-width: 10px) { p { top: 1px !important } }");
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].selectors[1].spec, (0, 2, 1));
        assert_eq!(s.rules[1].media, Some(0));
        assert!(s.rules[1].decls[0].important);
        assert_eq!(
            log,
            [
                "warning: a.css:1:33: the property 'foo' is not supported",
                "warning: a.css:1:41: the value of the property 'width' is not valid"
            ]
        );
    }
    #[test]
    fn nesting() {
        let (s, log) = sheet(".a { color: red; &:hover { top: 0 } .b { left: 0 } @media (width > 1px) { right: 0 } }");
        assert!(log.is_empty(), "{log:?}");
        assert_eq!(s.rules.len(), 4);
        assert_eq!(s.rules[1].selectors[0].spec, (0, 2, 0));
        assert_eq!(s.rules[2].selectors[0].parts.len(), 2);
    }
    #[test]
    fn media() {
        let m = |q: &str, w: f32, h: f32| {
            let mut out = vec![];
            let r = MediaList::parse(q, &mut Log { file: "".into(), out: &mut out }).matches(&Screen { width: w, height: h, ratio: 2.0 });
            (r, out.len())
        };
        assert_eq!(m("(400px < width <= 800px)", 800.0, 1.0), (true, 0));
        assert_eq!(m("(400px < width <= 800px)", 400.0, 1.0), (false, 0));
        assert_eq!(m("screen and (max-width: 20em), print", 320.0, 1.0), (true, 0));
        assert_eq!(m("not (min-aspect-ratio: 16/9)", 100.0, 100.0), (true, 0));
        assert_eq!(m("(min-resolution: 192dpi) and (orientation: landscape)", 2.0, 1.0), (true, 0));
        assert_eq!(m("(foo: 1)", 1.0, 1.0), (false, 1));
    }
    #[test]
    fn nth() {
        let f = |s: &str| an_plus_b(&tokenize(&format!(":nth-child({s}"))[2..]);
        assert_eq!(f("2n+1"), Some((2, 1)));
        assert_eq!(f("-n + 3"), Some((-1, 3)));
        assert_eq!(f("3n-2"), Some((3, -2)));
        assert_eq!(f("n"), Some((1, 0)));
        assert_eq!(f("4"), Some((0, 4)));
        assert_eq!(f("odd"), Some((2, 1)));
        assert_eq!((f("n5"), f("2 n"), f("2n + +1"), f("1.0")), (None, None, None, None));
    }
    #[test]
    fn faces_and_frames() {
        let (s, log) = sheet("@font-face { font-family: \"x y\"; src: url(f/a.ttf) format(\"truetype\"); font-weight: bold }\n\
            @keyframes k { from, 50% { opacity: 0; animation-timing-function: linear } to { opacity: 1 } }");
        assert!(log.is_empty(), "{log:?}");
        assert_eq!(&*s.faces[0].src, "ui/f/a.ttf");
        assert_eq!(s.faces[0].weight, (700, 700));
        assert_eq!(s.keyframes[0].frames.len(), 3);
        assert_eq!(s.keyframes[0].frames[1].easing, Some(Easing::Linear));
    }
    #[test]
    fn url_keeps_path() {
        assert_eq!(join_path("ui/", "a.png"), "ui/a.png");
    }
}

//! Каскад: какие объявления достаются элементу и какой стиль из них выходит.
use crate::css::{Combinator, Compound, Decl, DeclValue, Pseudo, PseudoElement, Screen, Selector, Sheet, Wide};
use crate::diag::{Log, Pos};
use crate::dom::{Dom, Id};
use crate::style::{longhands, parse_value, Display, FloatSide, Overflow, Position, Prop, Set, Style, Weight};
use crate::token::Tok;
use crate::value::{Color, Ctx, Len, Rgba};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

const DEFAULT_SHEET: &str = "\
head, title, meta, link, script, style, template { display: none }
html, body, div, p, h1, h2, h3, h4, h5, h6, ul, ol, li, section, header, nav, main, footer, article, aside, figure, figcaption, form, blockquote, pre, address, hr { display: block }
button, input { display: inline-block }
button { user-select: none; padding: 1px 6px; border: 2px outset #000; background-color: #efefef; color: #000; font-style: normal; font-weight: normal; font-size: 13.333333px; line-height: normal; letter-spacing: normal; text-align: center; text-shadow: none; text-transform: none; box-sizing: border-box }
button:disabled { color: #1010104d; background-color: #efefef4d; border-color: #7676764d }
input { padding: 1px 2px; border: 2px inset #767676; background-color: #fff; color: #000; font-style: normal; font-weight: normal; font-size: 13.333333px; line-height: normal; letter-spacing: normal; text-align: start; text-shadow: none; text-transform: none; white-space: pre; cursor: text }
input::placeholder { color: #757575 }
input[type=checkbox i], input[type=range i] { padding: 0; border: 0; background-color: transparent; cursor: default }
input[type=checkbox i] { margin: 3px 3px 3px 4px }
input[type=range i] { margin: 2px }
input[type=hidden i] { display: none }
b, strong { font-weight: bolder }
i, em { font-style: italic }
body { margin: 8px }
slot { display: contents }
p { margin: 1em 0 }
pre { margin: 1em 0; white-space: pre }
hr { margin: 0.5em 0; border: 1px inset }
h1 { font-size: 2em; margin: 0.67em 0 }
h1, h2, h3, h4, h5, h6 { font-weight: bold }
h2 { font-size: 1.5em; margin: 0.83em 0 }
h3 { font-size: 1.17em; margin: 1em 0 }
h4 { margin: 1.33em 0 }
h5 { font-size: 0.83em; margin: 1.67em 0 }
h6 { font-size: 0.67em; margin: 2.33em 0 }
ul, ol { margin: 1em 0; padding-left: 40px }
ul ul, ul ol, ol ul, ol ol { margin-top: 0; margin-bottom: 0 }
";

fn default_sheet() -> &'static Arc<Sheet> {
    static S: OnceLock<Arc<Sheet>> = OnceLock::new();
    S.get_or_init(|| {
        let mut out = Vec::new();
        let s = crate::css::parse_sheet(DEFAULT_SHEET, "", &mut Log { file: "default.css".into(), out: &mut out });
        debug_assert!(out.is_empty(), "{out:?}");
        Arc::new(s)
    })
}

/// Таблица стилей документа и условие `media` её ссылки.
#[derive(Clone)]
pub struct Linked {
    pub path: Arc<str>,
    pub media: crate::css::MediaList,
    pub sheet: Arc<Sheet>,
}

#[derive(Clone, Copy)]
struct Entry {
    sheet: u16,
    rule: u32,
    selector: u16,
    order: u32,
}

/// Какие изменения элемента видны за его пределами.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reach {
    pub hover: bool,
    pub active: bool,
    pub focus: bool,
    /// Есть `+`, `~` или счёт соседей.
    pub siblings: bool,
}

/// Правила документа, разложенные по последней части селектора.
#[derive(Default)]
pub struct Rules {
    sheets: Vec<(bool, Arc<Sheet>, Vec<bool>)>,
    ids: HashMap<Arc<str>, Vec<Entry>>,
    classes: HashMap<Arc<str>, Vec<Entry>>,
    tags: HashMap<Arc<str>, Vec<Entry>>,
    rest: Vec<Entry>,
    pub reach: Reach,
    /// Атрибуты, от которых зависят стили.
    attrs: HashSet<String>,
}

/// Объявления одного правила и их старшинство.
type Hit<'a> = (u8, u32, (u16, u16, u16), u32, &'a [Decl]);

/// Стили элемента и его псевдоэлементов.
pub struct Computed {
    pub style: Arc<Style>,
    pub before: Option<Style>,
    pub after: Option<Style>,
    pub placeholder: Option<Style>,
}

impl Rules {
    pub fn new(linked: &[Linked], screen: &Screen) -> Rules {
        let mut r = Rules::default();
        r.sheets.push((false, default_sheet().clone(), vec![]));
        for l in linked {
            let mut on: Vec<bool> = Vec::with_capacity(l.sheet.media.len());
            let whole = l.media.matches(screen);
            for (outer, list) in &l.sheet.media {
                let v = whole && outer.is_none_or(|o| on[o]) && list.matches(screen);
                on.push(v);
            }
            if whole {
                r.sheets.push((true, l.sheet.clone(), on));
            }
        }
        let mut order = 0;
        for s in 0..r.sheets.len() {
            let (_, sheet, on) = r.sheets[s].clone();
            for (i, rule) in sheet.rules.iter().enumerate() {
                if rule.media.is_some_and(|m| !on[m]) {
                    continue;
                }
                order += 1;
                for (j, sel) in rule.selectors.iter().enumerate() {
                    let e = Entry { sheet: s as u16, rule: i as u32, selector: j as u16, order };
                    r.note(sel, s > 0);
                    let last = &sel.parts[0].0;
                    if let Some(id) = last.ids.first() {
                        r.ids.entry(id.clone()).or_default().push(e);
                    } else if let Some(c) = last.classes.first() {
                        r.classes.entry(c.clone()).or_default().push(e);
                    } else if let Some(t) = &last.tag {
                        r.tags.entry(t.clone()).or_default().push(e);
                    } else {
                        r.rest.push(e);
                    }
                }
            }
        }
        r
    }

    fn note(&mut self, s: &Selector, _author: bool) {
        for (i, (c, comb)) in s.parts.iter().enumerate() {
            self.reach.siblings |= matches!(comb, Combinator::Next | Combinator::Later);
            self.note_compound(c, i > 0);
        }
    }
    fn note_compound(&mut self, c: &Compound, outer: bool) {
        for a in &c.attrs {
            self.attrs.insert(a.name.clone());
        }
        for p in &c.pseudos {
            match p {
                Pseudo::Hover => self.reach.hover |= outer,
                Pseudo::Active => self.reach.active |= outer,
                Pseudo::Focus | Pseudo::FocusVisible | Pseudo::FocusWithin => self.reach.focus |= outer,
                Pseudo::Is(l) | Pseudo::Not(l) => {
                    for s in l {
                        for (i, (c, comb)) in s.parts.iter().enumerate() {
                            self.reach.siblings |= matches!(comb, Combinator::Next | Combinator::Later);
                            self.note_compound(c, outer || i > 0);
                        }
                    }
                }
                Pseudo::Required(_) | Pseudo::ReadOnly(_) | Pseudo::PlaceholderShown | Pseudo::Indeterminate | Pseudo::Valid(_) => {
                    self.attrs.extend(["required", "readonly", "placeholder", "value"].map(String::from));
                }
                _ => {}
            }
        }
    }

    /// Меняет ли атрибут чьи-нибудь стили.
    pub fn uses_attr(&self, name: &str) -> bool {
        matches!(name, "class" | "id" | "style" | "disabled" | "type") || self.attrs.contains(name)
    }

    pub fn keyframes(&self, name: &str) -> Option<&crate::css::Keyframes> {
        // Последнее объявление с этим именем побеждает.
        self.sheets.iter().rev().find_map(|(_, s, on)| {
            s.keyframes.iter().rev().find(|k| &*k.name == name && k.media.is_none_or(|m| on[m]))
        })
    }

    /// `font` заменяет размер шрифта, когда его двигает анимация.
    #[allow(clippy::too_many_arguments)]
    pub fn compute(&self, dom: &Dom, id: Id, parent: Option<&Style>, screen: &Screen, rem: f32, font: Option<f32>, log: &mut Report) -> Computed {
        let mut hits: [Vec<Hit>; 4] = Default::default();
        let Some(e) = dom.elem(id) else {
            return Computed { style: Arc::new(Style::initial()), before: None, after: None, placeholder: None };
        };
        let mut try_list = |list: Option<&Vec<Entry>>| {
            for x in list.into_iter().flatten() {
                let (author, sheet, _) = &self.sheets[x.sheet as usize];
                let rule = &sheet.rules[x.rule as usize];
                let sel = &rule.selectors[x.selector as usize];
                if dom.matches(id, sel) {
                    let slot = match sel.pseudo {
                        None => 0,
                        Some(PseudoElement::Before) => 1,
                        Some(PseudoElement::After) => 2,
                        Some(PseudoElement::Placeholder) => 3,
                        Some(PseudoElement::Other) => continue,
                    };
                    hits[slot].push((*author as u8, rule.layer, sel.spec, x.order, &rule.decls));
                }
            }
        };
        if let Some(i) = e.id() {
            try_list(self.ids.get(i));
        }
        for c in &e.classes {
            try_list(self.classes.get(c));
        }
        try_list(self.tags.get(&e.tag));
        try_list(Some(&self.rest));
        if let Some(d) = &e.inline {
            hits[0].push((2, u32::MAX, (0, 0, 0), u32::MAX, d));
        }
        let [own, before, after, placeholder] = hits;
        let is_root = parent.is_none();
        // Свои стили элемента и размер из GPUI в ключ не входят.
        let alone = e.inline.is_some() || is_root || font.is_some() || log.ready.is_none();
        let key = parent.filter(|_| !alone).map(|p| (p as *const Style as usize, sorted(own.clone()).iter().map(|d| *d as *const Decl as usize).collect::<Vec<_>>()));
        let style = match key.as_ref().and_then(|k| log.ready.as_ref()?.get(k)) {
            Some(s) => s.clone(),
            None => {
                let s = Arc::new(build(own, parent, screen, rem, is_root, font, log));
                if let (Some(k), Some(r)) = (key, &mut log.ready) {
                    r.insert(k, s.clone());
                }
                s
            }
        };
        let rem = if is_root { style.fs() } else { rem };
        let mut pseudo = |h: Vec<Hit>| (!h.is_empty()).then(|| build(h, Some(&style), screen, rem, false, None, log));
        let shown = |s: Style| (matches!(s.content, crate::style::Content::Text(_)) && s.display != Display::None).then_some(s);
        let before = pseudo(before).and_then(shown);
        let after = pseudo(after).and_then(shown);
        let placeholder = if &*e.tag == "input" { pseudo(placeholder) } else { None };
        Computed { style, before, after, placeholder }
    }
}

/// Предупреждения о значениях с `var()`: каждое место один раз.
#[derive(Default)]
pub struct Report {
    seen: HashSet<(u32, u32, Arc<str>)>,
    pub new: Vec<(Pos, String)>,
    /// Готовые стили за один проход: у соседей с одними правилами и одним
    /// родителем они одинаковы.
    ready: Option<HashMap<(usize, Vec<usize>), Arc<Style>>>,
}
impl Report {
    /// Начало и конец прохода: вне его адреса родителей могут повториться.
    pub fn share(&mut self, on: bool) {
        self.ready = on.then(HashMap::new);
    }
    fn once(&mut self, pos: Pos, name: &Arc<str>, message: String) {
        if self.seen.insert((pos.line, pos.col, name.clone())) {
            self.new.push((pos, message));
        }
    }
}

enum Win<'a> {
    Set(&'a Set),
    Own(Set),
    Wide(Wide),
}

fn sorted<'a>(mut hits: Vec<Hit<'a>>) -> Vec<&'a Decl> {
    hits.sort_by_key(|h| (h.0, h.1, h.2, h.3));
    let mut out: Vec<&Decl> = Vec::new();
    for h in &hits {
        out.extend(h.4.iter().filter(|d| !d.important));
    }
    // У важных объявлений старшинство источников и слоёв обратное.
    hits.sort_by_key(|h| (h.0 == 0, h.0, std::cmp::Reverse(h.1), h.2, h.3));
    for h in &hits {
        out.extend(h.4.iter().filter(|d| d.important));
    }
    out
}

fn build(hits: Vec<Hit>, parent: Option<&Style>, screen: &Screen, rem: f32, is_root: bool, font: Option<f32>, log: &mut Report) -> Style {
    let decls = sorted(hits);
    let mut style = parent.map_or_else(Style::initial, Style::inherit);
    style.ratio = screen.ratio;
    // Сначала переменные: от них зависят остальные значения.
    if decls.iter().any(|d| matches!(d.value, DeclValue::Custom(..))) {
        let mut vars: BTreeMap<Arc<str>, Arc<Vec<Tok>>> = (*style.vars).clone();
        for d in &decls {
            if let DeclValue::Custom(name, value) = &d.value {
                match value {
                    Some(v) => vars.insert(name.clone(), v.clone()),
                    None => vars.remove(name),
                };
            }
        }
        let raw = vars.clone();
        for value in vars.values_mut() {
            if has_var(value) {
                *value = Arc::new(substitute(value, &raw, 0).unwrap_or_else(|| vec![Tok::Delim('\0')]));
            }
        }
        vars.retain(|_, v| v.first() != Some(&Tok::Delim('\0')));
        style.vars = Arc::new(vars);
    }
    let mut wins: Vec<Option<Win>> = Vec::new();
    wins.resize_with(Prop::ALL.len(), || None);
    for d in &decls {
        match &d.value {
            DeclValue::Custom(..) => {}
            DeclValue::Set(s) => wins[s.prop() as usize] = Some(Win::Set(s)),
            DeclValue::Wide(p, w) => wins[*p as usize] = Some(Win::Wide(*w)),
            DeclValue::Var { name, tokens } => {
                let one = Prop::find(name);
                let props: &[Prop] = match &one {
                    Some(p) => std::slice::from_ref(p),
                    None => longhands(name).unwrap_or(&[]),
                };
                let sets = substitute(tokens, &style.vars, 0).and_then(|v| {
                    if let [Tok::Ident(w)] = &v[..] {
                        let wide = match &**w {
                            "inherit" => Some(Wide::Inherit),
                            "initial" => Some(Wide::Initial),
                            "unset" | "revert" => Some(Wide::Unset),
                            _ => None,
                        };
                        if let Some(w) = wide {
                            return Some(Err(w));
                        }
                    }
                    parse_value(name, &v, "").map(Ok)
                });
                match sets {
                    Some(Ok(sets)) => sets.into_iter().for_each(|s| {
                        let at = s.prop() as usize;
                        wins[at] = Some(Win::Own(s));
                    }),
                    Some(Err(w)) => props.iter().for_each(|p| wins[*p as usize] = Some(Win::Wide(w))),
                    None => {
                        log.once(d.pos, name, format!("the value of the property '{name}' is not valid after var()"));
                        props.iter().for_each(|p| wins[*p as usize] = Some(Win::Wide(Wide::Unset)));
                    }
                }
            }
        }
    }
    let initial = Style::initial();
    let parent_or = parent.unwrap_or(&initial);
    let mut ctx = Ctx { em: parent_or.fs(), rem, vw: screen.width, vh: screen.height };
    let mut put = |style: &mut Style, p: Prop, ctx: &Ctx| {
        let set = match wins[p as usize].take() {
            None => return,
            Some(Win::Set(s)) => s.clone(),
            Some(Win::Own(s)) => s,
            Some(Win::Wide(w)) => {
                let inherit = w == Wide::Inherit || (w == Wide::Unset && p.inherited());
                style.set(if inherit { parent_or.get(p) } else { initial.get(p) });
                return;
            }
        };
        let mut set = set;
        set.resolve(ctx);
        match set {
            Set::FontSize(l) => style.font_size = Len::px(l.or0(parent_or.fs()).clamp(0.0, 10000.0)),
            Set::FontWeight(w) => {
                let from = parent_or.weight();
                style.font_weight = Weight::Num(match w {
                    Weight::Num(n) => n,
                    Weight::Bolder if from < 350 => 400,
                    Weight::Bolder if from < 550 => 700,
                    Weight::Bolder => from.max(900),
                    Weight::Lighter if from < 550 => from.min(100),
                    Weight::Lighter if from < 750 => 400,
                    Weight::Lighter => 700,
                })
            }
            Set::Color(Color::Current) => style.color = parent.map_or(Color::Rgba(Rgba::BLACK), |p| p.color),
            other => style.set(other),
        }
    };
    put(&mut style, Prop::FontSize, &ctx);
    if let Some(px) = font {
        style.font_size = Len::px(px);
    }
    ctx.em = style.fs();
    if is_root {
        ctx.rem = ctx.em;
    }
    for p in Prop::ALL {
        put(&mut style, *p, &ctx);
    }
    // Одна видимая ось рядом с прокруткой не бывает.
    let hides = |o: Overflow| !matches!(o, Overflow::Visible | Overflow::Clip);
    if hides(style.overflow_x) != hides(style.overflow_y) {
        for o in [&mut style.overflow_x, &mut style.overflow_y] {
            match o {
                Overflow::Visible => *o = Overflow::Auto,
                Overflow::Clip => *o = Overflow::Hidden,
                _ => {}
            }
        }
    }
    if matches!(style.position, Position::Absolute | Position::Fixed) {
        style.float = FloatSide::None;
    }
    // У float и абсолютных элементов вид меняет раскладка: ей нужен исходный.
    if is_root {
        style.display = blockify(style.display);
    }
    style
}

/// Блочный вид для float, абсолютных элементов и детей flex и grid.
pub fn blockify(d: Display) -> Display {
    match d {
        Display::Inline | Display::InlineBlock => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        d => d,
    }
}

fn has_var(v: &[Tok]) -> bool {
    v.iter().any(|t| matches!(t, Tok::Func(f) if &**f == "var"))
}

const MAX_VAR_TOKENS: usize = 10_000;

/// Подставляет `var(--x, запас)`. `None`, если значения нет.
fn substitute(v: &[Tok], vars: &BTreeMap<Arc<str>, Arc<Vec<Tok>>>, depth: u32) -> Option<Vec<Tok>> {
    if depth > 16 {
        return None;
    }
    let mut out = Vec::with_capacity(v.len());
    let mut i = 0;
    while i < v.len() {
        if !matches!(&v[i], Tok::Func(f) if &**f == "var") {
            out.push(v[i].clone());
            i += 1;
            continue;
        }
        let mut level = 0;
        let end = (i..v.len()).find(|j| {
            match v[*j] {
                Tok::Func(_) | Tok::Open(_) => level += 1,
                Tok::Close(_) => level -= 1,
                _ => {}
            }
            level == 0
        })?;
        let args = &v[i + 1..end];
        let Some(Tok::Ident(name)) = args.first() else { return None };
        let found = vars.get(name).and_then(|value| if has_var(value) { substitute(value, vars, depth + 1) } else { Some((**value).clone()) });
        match found {
            Some(value) => out.extend(value),
            None if args.get(1) == Some(&Tok::Comma) => out.extend(substitute(&args[2..], vars, depth + 1)?),
            None => return None,
        }
        if out.len() > MAX_VAR_TOKENS {
            return None;
        }
        i = end + 1;
    }
    Some(out)
}

/// Готовит значения кадра `@keyframes` к вычисленному виду.
pub fn frame_sets(decls: &[Decl], style: &Style, parent: Option<&Style>, screen: &Screen, rem: f32) -> Vec<Set> {
    let ctx = Ctx { em: style.fs(), rem, vw: screen.width, vh: screen.height };
    let initial = Style::initial();
    let mut out: Vec<Set> = Vec::new();
    for d in decls {
        let sets = match &d.value {
            DeclValue::Set(s) => vec![s.clone()],
            DeclValue::Wide(p, w) => {
                let inherit = *w == Wide::Inherit || (*w == Wide::Unset && p.inherited());
                vec![if inherit { parent.unwrap_or(&initial).get(*p) } else { initial.get(*p) }]
            }
            DeclValue::Var { name, tokens } => {
                substitute(tokens, &style.vars, 0).and_then(|v| parse_value(name, &v, "")).unwrap_or_default()
            }
            DeclValue::Custom(..) => vec![],
        };
        for mut s in sets {
            s.resolve(&ctx);
            if let Set::Color(Color::Current) = s {
                s = Set::Color(style.color);
            }
            out.retain(|o| o.prop() != s.prop());
            out.push(s);
        }
    }
    out
}

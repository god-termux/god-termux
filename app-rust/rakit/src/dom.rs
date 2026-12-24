//! Живое дерево документа и сопоставление селекторов.
use crate::anim::Motion;
use crate::bind::{Binds, Block, Plan};
use crate::css::{AttrOp, AttrTest, Combinator, Compound, Decl, Pseudo, Selector};
use crate::diag::Pos;
use crate::expr::Part;
use crate::form::Control;
use crate::style::Style;
use std::sync::Arc;

pub type Id = u32;
pub const NONE: Id = u32::MAX;

/// Ссылка на элемент для приложения. После удаления элемента она недействительна.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ElementId {
    pub(crate) index: Id,
    pub(crate) gen: u32,
}

pub struct Node {
    pub gen: u32,
    pub parent: Id,
    pub children: Vec<Id>,
    pub doc: u32,
    pub kind: Kind,
}

pub enum Kind {
    Free,
    Element(Box<Elem>),
    Text(TextNode),
    /// Место `data-if` или `data-for`; его элементы стоят перед ним.
    Marker(Box<Block>),
}

pub struct TextNode {
    pub text: Arc<str>,
    pub parts: Option<Arc<Vec<Part>>>,
    pub scope: u32,
    pub pos: Pos,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub hover: bool,
    pub active: bool,
    pub focus: bool,
    pub focus_visible: bool,
    pub focus_within: bool,
}

/// Что пересчитать в стилях.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dirty {
    #[default]
    Clean,
    /// Кто-то внутри требует пересчёта.
    Inside,
    /// Сам элемент.
    Own,
    /// Элемент и все потомки.
    Deep,
}

pub struct Elem {
    pub tag: Arc<str>,
    pub attrs: Vec<(Arc<str>, Arc<str>)>,
    pub classes: Vec<Arc<str>>,
    /// Классы от `data-class-*`.
    pub toggled: Vec<Arc<str>>,
    pub state: State,
    pub pos: Pos,
    pub scope: u32,
    pub owns_scope: bool,
    pub binds: Arc<Binds>,
    /// Образец, по которому элемент создан.
    pub live: Arc<Plan>,
    /// Атрибуты, которые поменяло приложение: привязки их не трогают.
    pub host: Vec<Arc<str>>,
    pub inline: Option<Arc<Vec<Decl>>>,
    /// Стиль из каскада, без анимаций.
    pub base: Option<Arc<Style>>,
    /// Стиль, который видно: каскад плюс переходы и анимации.
    pub style: Arc<Style>,
    /// Общий стиль, с которого снят `style`.
    pub source: Option<Arc<Style>>,
    pub before: Option<Arc<Style>>,
    pub after: Option<Arc<Style>>,
    /// Стиль из каскада и движение `::before` и `::after`.
    pub pseudo: [Option<Box<(Arc<Style>, Motion)>>; 2],
    pub placeholder: Option<Arc<Style>>,
    pub dirty: Dirty,
    pub control: Option<Control>,
    pub scroll: (f32, f32),
    pub motion: Option<Box<Motion>>,
    /// Текст от `data-l10n`, который заменяет детей.
    pub localized: bool,
}

impl Elem {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| &*a.0 == name).map(|a| &*a.1)
    }
    pub fn id(&self) -> Option<&str> {
        self.attr("id").filter(|i| !i.is_empty())
    }
    pub fn has_class(&self, c: &str) -> bool {
        self.classes.iter().any(|k| &**k == c)
    }
    pub fn disabled(&self) -> bool {
        matches!(&*self.tag, "button" | "input") && self.attr("disabled").is_some()
    }
    pub fn rebuild_classes(&mut self) {
        let mut out: Vec<Arc<str>> = Vec::new();
        for c in self.attr("class").unwrap_or("").split_ascii_whitespace() {
            if !out.iter().any(|k| &**k == c) {
                out.push(c.into());
            }
        }
        for c in &self.toggled {
            if !out.contains(c) {
                out.push(c.clone());
            }
        }
        self.classes = out;
    }
}

#[derive(Default)]
pub struct Dom {
    pub nodes: Vec<Node>,
    free: Vec<Id>,
}

impl Dom {
    pub fn add(&mut self, parent: Id, doc: u32, kind: Kind) -> Id {
        match self.free.pop() {
            Some(id) => {
                let n = &mut self.nodes[id as usize];
                n.parent = parent;
                n.doc = doc;
                n.kind = kind;
                id
            }
            None => {
                self.nodes.push(Node { gen: 0, parent, children: vec![], doc, kind });
                (self.nodes.len() - 1) as Id
            }
        }
    }
    pub fn len(&self) -> usize {
        self.nodes.len() - self.free.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id as usize]
    }
    pub fn node_mut(&mut self, id: Id) -> &mut Node {
        &mut self.nodes[id as usize]
    }
    pub fn elem(&self, id: Id) -> Option<&Elem> {
        match &self.nodes.get(id as usize)?.kind {
            Kind::Element(e) => Some(e),
            _ => None,
        }
    }
    pub fn elem_mut(&mut self, id: Id) -> Option<&mut Elem> {
        match &mut self.nodes.get_mut(id as usize)?.kind {
            Kind::Element(e) => Some(e),
            _ => None,
        }
    }
    pub fn handle(&self, id: Id) -> ElementId {
        ElementId { index: id, gen: self.node(id).gen }
    }
    pub fn resolve(&self, h: ElementId) -> Option<Id> {
        let n = self.nodes.get(h.index as usize)?;
        (n.gen == h.gen && matches!(n.kind, Kind::Element(_))).then_some(h.index)
    }
    /// Убирает поддерево; `gone` получает каждый узел перед удалением.
    pub fn remove(&mut self, id: Id, gone: &mut dyn FnMut(Id, &Node)) {
        let parent = self.node(id).parent;
        if parent != NONE {
            self.node_mut(parent).children.retain(|c| *c != id);
        }
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            gone(id, &self.nodes[id as usize]);
            let n = &mut self.nodes[id as usize];
            stack.append(&mut n.children);
            n.kind = Kind::Free;
            n.gen = n.gen.wrapping_add(1);
            n.parent = NONE;
            self.free.push(id);
        }
    }
    pub fn parent_elem(&self, id: Id) -> Option<Id> {
        let p = self.node(id).parent;
        (p != NONE).then_some(p)
    }
    /// Сам узел и его предки снизу вверх.
    pub fn chain(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors((id != NONE).then_some(id), move |i| self.parent_elem(*i))
    }
    pub fn is_inside(&self, id: Id, root: Id) -> bool {
        self.chain(id).any(|i| i == root)
    }
    /// Путь к элементу: имя и номер среди соседей с тем же именем.
    pub fn path(&self, root: Id, id: Id) -> Vec<(Arc<str>, usize)> {
        let mut out = Vec::new();
        let mut at = id;
        while at != root {
            let (Some(e), up) = (self.elem(at), self.node(at).parent) else { break };
            if up == NONE {
                break;
            }
            let same = self.node(up).children.iter().take_while(|c| **c != at).filter(|c| self.elem(**c).is_some_and(|x| x.tag == e.tag));
            out.push((e.tag.clone(), same.count()));
            at = up;
        }
        out.reverse();
        out
    }
    pub fn follow(&self, root: Id, path: &[(Arc<str>, usize)]) -> Option<Id> {
        path.iter().try_fold(root, |at, (tag, n)| {
            self.node(at).children.iter().copied().filter(|c| self.elem(*c).is_some_and(|e| e.tag == *tag)).nth(*n)
        })
    }
    /// Элементы поддерева в порядке документа.
    pub fn walk(&self, root: Id, f: &mut dyn FnMut(Id, &Elem)) {
        if let Some(e) = self.elem(root) {
            f(root, e);
            for c in &self.node(root).children {
                self.walk(*c, f);
            }
        }
    }
    pub fn text(&self, id: Id, out: &mut String) {
        match &self.node(id).kind {
            Kind::Text(t) => out.push_str(&t.text),
            Kind::Element(_) => self.node(id).children.iter().for_each(|c| self.text(*c, out)),
            _ => {}
        }
    }

    // ------------------------------------------------------------ селекторы

    pub fn matches(&self, id: Id, s: &Selector) -> bool {
        self.matches_from(id, &s.parts)
    }

    fn matches_from(&self, id: Id, parts: &[(Compound, Combinator)]) -> bool {
        let Some(((c, comb), rest)) = parts.split_first() else { return true };
        if !self.compound(id, c) {
            return false;
        }
        if rest.is_empty() {
            return true;
        }
        match comb {
            Combinator::Descendant => {
                let mut p = self.parent_elem(id);
                while let Some(i) = p {
                    if self.matches_from(i, rest) {
                        return true;
                    }
                    p = self.parent_elem(i);
                }
                false
            }
            Combinator::Child => self.parent_elem(id).is_some_and(|p| self.matches_from(p, rest)),
            Combinator::Next => self.previous(id).next().is_some_and(|p| self.matches_from(p, rest)),
            Combinator::Later => self.previous(id).any(|p| self.matches_from(p, rest)),
        }
    }

    /// Соседние элементы перед `id`, от ближнего к дальнему.
    fn previous(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        let siblings: &[Id] = self.parent_elem(id).map_or(&[], |p| &self.node(p).children);
        let at = siblings.iter().position(|c| *c == id).unwrap_or(0);
        siblings[..at].iter().rev().copied().filter(|c| self.elem(*c).is_some())
    }

    fn compound(&self, id: Id, c: &Compound) -> bool {
        let Some(e) = self.elem(id) else { return false };
        c.tag.as_ref().is_none_or(|t| *t == e.tag)
            && c.ids.iter().all(|i| e.id() == Some(i))
            && c.classes.iter().all(|k| e.has_class(k))
            && c.attrs.iter().all(|a| attr_hit(e, a))
            && c.pseudos.iter().all(|p| self.pseudo(id, e, p))
    }

    fn pseudo(&self, id: Id, e: &Elem, p: &Pseudo) -> bool {
        match p {
            Pseudo::Hover => e.state.hover,
            Pseudo::Active => e.state.active,
            Pseudo::Focus => e.state.focus,
            Pseudo::FocusVisible => e.state.focus_visible,
            Pseudo::FocusWithin => e.state.focus_within,
            Pseudo::Disabled => e.disabled(),
            Pseudo::Enabled => matches!(&*e.tag, "button" | "input") && !e.disabled(),
            Pseudo::Checked => matches!(&e.control, Some(Control::Check { on, .. }) if *on),
            Pseudo::Required(want) => e.required() == Some(*want),
            Pseudo::ReadOnly(want) => e.read_only() == *want,
            Pseudo::PlaceholderShown => e.placeholder_shown(),
            Pseudo::Indeterminate => &*e.tag == "progress" && e.attr("value").is_none(),
            Pseudo::Valid(want) => e.valid() == Some(*want),
            Pseudo::Root => self.node(id).parent == NONE,
            Pseudo::Empty => self.node(id).children.iter().all(|c| match &self.node(*c).kind {
                Kind::Text(t) => t.text.is_empty(),
                Kind::Marker(_) => true,
                _ => false,
            }),
            Pseudo::Is(list) => list.iter().any(|s| self.matches(id, s)),
            Pseudo::Not(list) => !list.iter().any(|s| self.matches(id, s)),
            Pseudo::Never => false,
            Pseudo::Nth { a, b, last, of_type } => {
                let alone = [id];
                let siblings: &[Id] = self.parent_elem(id).map_or(&alone, |p| &self.node(p).children);
                let at = siblings.iter().position(|c| *c == id).unwrap_or(0);
                let side = if *last { &siblings[at + 1..] } else { &siblings[..at] };
                let n = 1 + side.iter().filter(|c| self.elem(**c).is_some_and(|s| !*of_type || s.tag == e.tag)).count() as i32;
                match a {
                    0 => n == *b,
                    a => (n - b) % a == 0 && (n - b) / a >= 0,
                }
            }
        }
    }
}

fn attr_hit(e: &Elem, t: &AttrTest) -> bool {
    let Some(have) = e.attr(&t.name) else { return false };
    // Значения этих атрибутов в HTML сравниваются без учёта регистра.
    const FOLDED: &[&str] = &[
        "accept", "accept-charset", "align", "alink", "axis", "bgcolor", "charset", "checked", "clear", "codetype", "color", "compact", "declare",
        "defer", "dir", "direction", "disabled", "enctype", "face", "frame", "hreflang", "http-equiv", "lang", "language", "link", "media", "method",
        "multiple", "nohref", "noresize", "noshade", "nowrap", "readonly", "rel", "rev", "rules", "scope", "scrolling", "selected", "shape", "target",
        "text", "type", "valign", "valuetype", "vlink",
    ];
    let (have, want) = if t.ignore_case || FOLDED.contains(&&*t.name) {
        (have.to_ascii_lowercase(), t.value.to_ascii_lowercase())
    } else {
        (have.to_string(), t.value.to_string())
    };
    match t.op {
        AttrOp::Exists => true,
        AttrOp::Equals => have == want,
        AttrOp::Word => !want.is_empty() && have.split_ascii_whitespace().any(|w| w == want),
        AttrOp::Dash => have == want || have.strip_prefix(&*want).is_some_and(|r| r.starts_with('-')),
        AttrOp::Prefix => !want.is_empty() && have.starts_with(&*want),
        AttrOp::Suffix => !want.is_empty() && have.ends_with(&*want),
        AttrOp::Contains => !want.is_empty() && have.contains(&*want),
    }
}

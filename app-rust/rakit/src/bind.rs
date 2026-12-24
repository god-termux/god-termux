//! Привязки: образец документа, модели, области видимости и живые копии
//! `data-if` и `data-for`.
use crate::css::{parse_inline, Decl};
use crate::diag::{Diagnostic, Log, Pos, Severity};
use crate::dom::{Dirty, Dom, Elem, Id, Kind, State, TextNode, NONE};
use crate::expr::{self, parse_text, Env, Expr, Part, Value};
use crate::form::{control_of, one_line, Control, Range};
use crate::html::{Tpl, TplElement};
use crate::style::Style;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum On {
    Click,
    Input,
    Change,
    Back,
    AnimationEnd,
    ContextMenu,
}

const EVENTS: &[(&str, On)] = &[
    ("data-on-click", On::Click),
    ("data-on-input", On::Input),
    ("data-on-change", On::Change),
    ("data-on-back", On::Back),
    ("data-on-animationend", On::AnimationEnd),
    ("data-on-contextmenu", On::ContextMenu),
];

#[derive(Clone, Debug)]
pub enum AttrValue {
    Fixed(Arc<str>),
    Parts(Vec<Part>),
    /// `disabled="{{x}}"`: атрибут есть, только пока выражение истинно.
    Flag(Expr),
}

#[derive(Clone, Debug)]
pub struct Handler {
    pub on: On,
    pub name: Arc<str>,
    pub args: Vec<Expr>,
    pub pos: Pos,
}

/// Привязки одного элемента образца.
#[derive(Debug, Default)]
pub struct Binds {
    pub model: Option<Arc<str>>,
    pub cond: Option<Expr>,
    /// Имя элемента и имя списка.
    pub list: Option<(Arc<str>, Arc<str>)>,
    pub value: Option<(Arc<str>, Pos)>,
    pub l10n: Option<Vec<Part>>,
    pub toggles: Vec<(Arc<str>, Expr)>,
    pub on: Vec<Handler>,
    pub pos: Pos,
}

#[derive(Debug)]
pub struct Plan {
    pub tag: Arc<str>,
    pub attrs: Vec<(Arc<str>, AttrValue, Pos)>,
    pub binds: Arc<Binds>,
    pub children: Vec<PlanNode>,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub enum PlanNode {
    Element(Arc<Plan>),
    Text(Arc<str>, Option<Arc<Vec<Part>>>, Pos),
}

/// Живые копии одного элемента с `data-if` или `data-for`.
pub struct Block {
    plan: Arc<Plan>,
    scope: u32,
    items: Vec<(u32, Id)>,
}

const INPUT_TYPES: &[&str] = &["text", "checkbox", "range", "hidden", "password", "search", "email", "url", "tel", "number"];

fn call_of(text: &str) -> Option<(Arc<str>, Vec<Expr>)> {
    match expr::parse(text) {
        Ok(Expr::Call(name, args)) => Some((name.into(), args)),
        _ => None,
    }
}

impl Plan {
    pub fn new(t: &TplElement, in_model: bool, log: &mut Log) -> Plan {
        let mut b = Binds { pos: t.pos, ..Binds::default() };
        let mut attrs = Vec::new();
        let own_model = t.attr("data-model").is_some_and(|m| !m.trim().is_empty());
        for a in &t.attrs {
            let bad = |log: &mut Log, what: &str| log.warn(a.pos, what);
            if let Some((_, on)) = EVENTS.iter().find(|e| e.0 == a.name) {
                match call_of(&a.value) {
                    Some((name, args)) => {
                        if *on == On::Click && matches!(&*t.tag, "html" | "body") {
                            bad(log, "data-on-click on html or body has no effect: put it on an element that covers the screen");
                        }
                        b.on.push(Handler { on: *on, name, args, pos: a.pos });
                    }
                    None => bad(log, &format!("the {} value is not valid: expected one function call, such as start(1)", a.name)),
                }
                continue;
            }
            if let Some(class) = a.name.strip_prefix("data-class-") {
                match expr::parse(&a.value) {
                    _ if class.is_empty() => bad(log, "data-class- needs a class name after it, such as data-class-active"),
                    Ok(e) => b.toggles.push((class.into(), e)),
                    Err(m) => bad(log, &format!("the {} value is not valid: {m}", a.name)),
                }
                continue;
            }
            match a.name.as_str() {
                "data-model" if a.value.trim().is_empty() => bad(log, "the data-model value is empty: it uses no model"),
                "data-model" => b.model = Some(a.value.trim().into()),
                "data-if" => match expr::parse(&a.value) {
                    Ok(e) => b.cond = Some(e),
                    Err(m) => bad(log, &format!("the data-if value is not valid: {m}")),
                },
                "data-for" => {
                    let words: Vec<&str> = a.value.split_ascii_whitespace().collect();
                    let name = |n: &str| matches!(expr::parse(n), Ok(Expr::Name(_)));
                    match words[..] {
                        [item, "in", list] if name(item) && name(list) && !item.contains('.') => {
                            if !in_model {
                                bad(log, "data-for needs an element with data-model around it");
                            }
                            b.list = Some((item.into(), list.into()));
                        }
                        _ => bad(log, "the data-for value is not valid: expected 'item in list', such as 'slot in slots'"),
                    }
                }
                "data-value" if t.tag != "input" => bad(log, "data-value has an effect only on an input element"),
                "data-value" => match expr::parse(&a.value) {
                    Ok(Expr::Name(n)) => b.value = Some((n.into(), a.pos)),
                    _ => bad(log, "the data-value value is not valid: expected the name of a value, such as audio.volume"),
                },
                "data-l10n" if t.tag == "input" => bad(log, "data-l10n has no effect on an input element"),
                "data-l10n" if a.value.trim().is_empty() => bad(log, "the data-l10n value is empty: the element keeps its children"),
                "data-l10n" => {
                    if t.children.iter().any(|c| matches!(c, Tpl::Element(_))) {
                        bad(log, "the text of data-l10n replaces the children of the element");
                    }
                    let parts = parse_text(a.value.trim(), |m| log.warn(a.pos, m));
                    b.l10n = Some(parts.unwrap_or_else(|| vec![Part::Text(a.value.trim().into())]));
                }
                n if n.starts_with("data-on-") => bad(log, &format!("the event attribute '{n}' is not supported")),
                n => {
                    if t.tag == "input" && n == "type" && !INPUT_TYPES.iter().any(|k| a.value.eq_ignore_ascii_case(k)) {
                        bad(log, &format!("the input type '{}' is not supported: it is a text input", a.value));
                    }
                    let value = match parse_text(&a.value, |m| log.warn(a.pos, m)) {
                        None => AttrValue::Fixed(a.value.as_str().into()),
                        Some(p) if n == "disabled" && p.len() == 1 => match p.into_iter().next() {
                            Some(Part::Expr(e)) => AttrValue::Flag(e),
                            _ => AttrValue::Fixed("".into()),
                        },
                        Some(p) => AttrValue::Parts(p),
                    };
                    attrs.push((n.into(), value, a.pos));
                }
            }
        }
        let inside = in_model || own_model;
        let children = t
            .children
            .iter()
            .filter(|c| !matches!(c, Tpl::Element(e) if e.tag == "template"))
            .map(|c| match c {
                Tpl::Element(e) => PlanNode::Element(Arc::new(Plan::new(e, inside, log))),
                Tpl::Text(s, pos) => {
                    let parts = parse_text(s, |m| log.warn(*pos, m)).map(Arc::new);
                    if parts.is_some() && !inside {
                        log.warn(*pos, "a binding needs an element with data-model around it: it shows no value");
                    }
                    PlanNode::Text(s.as_str().into(), parts, *pos)
                }
            })
            .collect();
        Plan { tag: t.tag.as_str().into(), attrs, binds: Arc::new(b), children, pos: t.pos }
    }
}

// ---------------------------------------------------------------- области

#[derive(Clone, Debug)]
pub enum Scope {
    Free,
    Root,
    Model(Arc<str>, u32),
    /// Имя элемента, его значение, имя списка, номер и внешняя область.
    Item { name: Arc<str>, value: Value, list: Arc<str>, index: usize, parent: u32 },
}

/// Вызов функции приложения.
pub struct Call<'a> {
    pub name: &'a str,
    pub args: &'a [Value],
}
pub type Func = Box<dyn FnMut(&Call) -> Value + Send>;
pub type Localize = Box<dyn Fn(&str) -> Option<String> + Send>;

/// Всё, что нужно привязкам.
#[derive(Default)]
pub struct World {
    pub dom: Dom,
    scopes: Vec<Scope>,
    free: Vec<u32>,
    pub models: BTreeMap<Arc<str>, BTreeMap<String, Value>>,
    pub functions: HashMap<Arc<str>, Func>,
    pub localize: Option<Localize>,
    pub log: Vec<Diagnostic>,
    failing: HashSet<(u32, Pos2, String)>,
    failed_now: HashSet<(u32, Pos2, String)>,
    pub files: HashMap<u32, Arc<str>>,
    inline: HashMap<(Arc<str>, Arc<str>), Arc<Vec<Decl>>>,
    /// Узлы, которых больше нет: приложению надо забыть фокус и нажатия.
    pub gone: Vec<Id>,
    pub relayout: bool,
}
type Pos2 = (u32, u32);

const MAX_ITEMS: usize = 10_000;

struct Eyes<'a> {
    scopes: &'a [Scope],
    scope: u32,
    models: &'a BTreeMap<Arc<str>, BTreeMap<String, Value>>,
    functions: &'a mut HashMap<Arc<str>, Func>,
    errors: Vec<String>,
}

/// Значение `a.b.c`: ключ целиком или по частям.
pub fn lookup(map: &BTreeMap<String, Value>, path: &str) -> Option<Value> {
    if let Some(v) = map.get(path) {
        return Some(v.clone());
    }
    path.match_indices('.').find_map(|(i, _)| walk(map.get(&path[..i])?, &path[i + 1..]))
}
fn walk(v: &Value, path: &str) -> Option<Value> {
    match v {
        Value::Map(m) => lookup(m, path),
        Value::List(l) if path == "length" => Some(l.len().into()),
        _ => None,
    }
}

/// Тип значения приложения сохраняется: набранный текст числа станет числом,
/// а то, что ничем не станет, не записывается.
fn keep_kind(old: Option<Value>, new: Value) -> Result<Value, &'static str> {
    match (old, new) {
        (Some(Value::Num(_)), Value::Str(s)) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map(Value::Num).ok_or("a number"),
        (Some(Value::Num(_)), Value::Bool(b)) => Ok(Value::Num(b as u8 as f64)),
        (Some(Value::Str(_)), Value::Num(_) | Value::Bool(_)) => Err("a text"),
        (Some(Value::Bool(_)), Value::Num(n)) => Ok(Value::Bool(n != 0.0)),
        (Some(Value::Bool(_)), Value::Str(_)) => Err("true or false"),
        (_, v) => Ok(v),
    }
}
/// Записывает значение на то место, где его нашёл бы `lookup`.
pub fn store(map: &mut BTreeMap<String, Value>, path: &str, value: Value) -> bool {
    if let Some(v) = map.get_mut(path) {
        *v = value;
        return true;
    }
    for (i, _) in path.match_indices('.') {
        if let Some(Value::Map(m)) = map.get_mut(&path[..i]) {
            if lookup(m, &path[i + 1..]).is_some() {
                return store(Arc::make_mut(m), &path[i + 1..], value);
            }
        }
    }
    false
}

impl Env for Eyes<'_> {
    fn get(&mut self, name: &str) -> Option<Value> {
        let mut s = self.scope;
        let item_name = loop {
            match &self.scopes[s as usize] {
                Scope::Item { name: item, value, parent, .. } => {
                    if let Some(rest) = name.strip_prefix(&**item) {
                        if rest.is_empty() {
                            return Some(value.clone());
                        }
                        if let Some(rest) = rest.strip_prefix('.') {
                            if let Some(v) = walk(value, rest) {
                                return Some(v);
                            }
                            break item.clone();
                        }
                    }
                    s = *parent;
                }
                Scope::Model(model, _) => {
                    // Про отсутствующую модель сообщает её элемент.
                    let Some(m) = self.models.get(model) else { return None };
                    if let Some(v) = lookup(m, name) {
                        return Some(v);
                    }
                    self.errors.push(format!("the value '{name}' is not bound in the model '{model}'"));
                    return None;
                }
                _ => return None,
            }
        };
        self.errors.push(format!("the item '{item_name}' has no value '{name}'"));
        None
    }
    fn call(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        self.functions.get_mut(name).map(|f| f(&Call { name, args }))
    }
    fn report(&mut self, message: String) {
        self.errors.push(message);
    }
}

impl World {
    pub fn scope(&mut self, s: Scope) -> u32 {
        match self.free.pop() {
            Some(i) => {
                self.scopes[i as usize] = s;
                i
            }
            None => {
                self.scopes.push(s);
                self.scopes.len() as u32 - 1
            }
        }
    }
    fn drop_scope(&mut self, i: u32) {
        self.scopes[i as usize] = Scope::Free;
        self.free.push(i);
    }

    fn fail(&mut self, doc: u32, pos: Pos, message: String, severity: Severity) {
        let key = (doc, (pos.line, pos.col), message);
        if !self.failing.contains(&key) && !self.failed_now.contains(&key) {
            let file = self.files.get(&doc).cloned().unwrap_or_else(|| "".into());
            self.log.push(Diagnostic { severity, file, pos, message: key.2.clone() });
        }
        self.failed_now.insert(key);
    }
    /// Полный проход окончен: исправленные привязки снова могут жаловаться.
    pub fn end_pass(&mut self, doc: u32) {
        self.failing.retain(|k| k.0 != doc);
        let now = std::mem::take(&mut self.failed_now);
        self.failing.extend(now);
    }

    pub fn eval(&mut self, e: &Expr, scope: u32, doc: u32, pos: Pos) -> Value {
        self.try_eval(e, scope, doc, pos).unwrap_or(Value::Null)
    }
    /// `None`, если в выражении ошибка.
    pub fn try_eval(&mut self, e: &Expr, scope: u32, doc: u32, pos: Pos) -> Option<Value> {
        let mut eyes = Eyes { scopes: &self.scopes, scope, models: &self.models, functions: &mut self.functions, errors: vec![] };
        let v = e.run(&mut eyes);
        for m in eyes.errors {
            self.fail(doc, pos, m, Severity::Error);
        }
        v
    }
    fn text_of(&mut self, parts: &[Part], scope: u32, doc: u32, pos: Pos) -> Arc<str> {
        let mut out = String::new();
        for p in parts {
            match p {
                Part::Text(t) => out.push_str(t),
                Part::Expr(e) => out.push_str(&self.eval(e, scope, doc, pos).to_string()),
            }
        }
        out.into()
    }

    /// Имя и модель, куда элемент формы пишет значение.
    pub fn write_value(&mut self, scope: u32, name: &str, value: Value) -> Result<Arc<str>, String> {
        let mut s = scope;
        loop {
            match self.scopes[s as usize].clone() {
                Scope::Item { name: item, value: old, list, index, parent } => {
                    let Some(rest) = name.strip_prefix(&*item).and_then(|r| r.strip_prefix('.')) else {
                        s = parent;
                        continue;
                    };
                    // Поле элемента списка: меняется запись в самом списке модели.
                    let Value::Map(mut m) = old else { return Err(format!("the item '{item}' has no value '{rest}'")) };
                    let value = keep_kind(lookup(&m, rest), value).map_err(|kind| format!("the value '{name}' is {kind}"))?;
                    if !store(Arc::make_mut(&mut m), rest, value) {
                        return Err(format!("the item '{item}' has no value '{rest}'"));
                    }
                    let new = Value::Map(m);
                    let model = self.model_of(parent).ok_or("the list has no model")?;
                    let map = self.models.get_mut(&model).ok_or("the model is missing")?;
                    let Some(Value::List(mut l)) = lookup(map, &list) else { return Err("the list is missing".into()) };
                    if let Some(slot) = Arc::make_mut(&mut l).get_mut(index) {
                        *slot = new;
                    }
                    store(map, &list, Value::List(l));
                    return Ok(model);
                }
                Scope::Model(model, _) => {
                    let map = self.models.get_mut(&model).ok_or_else(|| format!("the model '{model}' is missing"))?;
                    let old = lookup(map, name);
                    if old.is_none() {
                        return Err(format!("the value '{name}' is not bound in the model '{model}'"));
                    }
                    let value = keep_kind(old, value).map_err(|kind| format!("the value '{name}' is {kind}"))?;
                    store(map, name, value);
                    return Ok(model);
                }
                _ => return Err("the input has no data-model around it".into()),
            }
        }
    }
    fn model_of(&self, mut s: u32) -> Option<Arc<str>> {
        loop {
            match &self.scopes[s as usize] {
                Scope::Item { parent, .. } => s = *parent,
                Scope::Model(m, _) => return Some(m.clone()),
                _ => return None,
            }
        }
    }

    // ------------------------------------------------------------ создание

    /// Помечает элемент для нового стиля, а предков как путь к нему.
    pub fn touch(&mut self, id: Id, how: Dirty) {
        let Some(e) = self.dom.elem_mut(id) else { return };
        e.dirty = e.dirty.max(how);
        let mut p = self.dom.node(id).parent;
        while let Some(e) = self.dom.elem_mut(p) {
            if e.dirty != Dirty::Clean {
                break;
            }
            e.dirty = Dirty::Inside;
            p = self.dom.node(p).parent;
        }
    }

    pub fn add_child(&mut self, parent: Id, at: usize, node: &PlanNode, scope: u32, doc: u32) {
        match node {
            PlanNode::Text(text, parts, pos) => {
                let text = match parts {
                    Some(p) => self.text_of(p, scope, doc, *pos),
                    None => text.clone(),
                };
                let id = self.dom.add(parent, doc, Kind::Text(TextNode { text, parts: parts.clone(), scope, pos: *pos }));
                self.attach(parent, at, id);
            }
            PlanNode::Element(plan) if plan.binds.list.is_some() || plan.binds.cond.is_some() => {
                let block = Block { plan: plan.clone(), scope, items: vec![] };
                let id = self.dom.add(parent, doc, Kind::Marker(Box::new(block)));
                self.attach(parent, at, id);
                self.reconcile(id);
            }
            PlanNode::Element(plan) => {
                let (scope, owns) = self.model_scope(&plan.binds, scope, doc);
                let id = self.element(parent, plan, scope, doc);
                if let Some(e) = self.dom.elem_mut(id) {
                    e.owns_scope = owns;
                }
                self.attach(parent, at, id);
                self.fill(id, plan, scope, doc);
            }
        }
    }
    fn attach(&mut self, parent: Id, at: usize, id: Id) {
        if parent != NONE {
            let c = &mut self.dom.node_mut(parent).children;
            let at = at.min(c.len());
            c.insert(at, id);
        }
    }
    fn model_scope(&mut self, b: &Binds, scope: u32, doc: u32) -> (u32, bool) {
        let Some(m) = &b.model else { return (scope, false) };
        if !self.models.contains_key(m) {
            self.fail(doc, b.pos, format!("the model '{m}' does not exist"), Severity::Error);
        }
        (self.scope(Scope::Model(m.clone(), scope)), true)
    }

    /// Корень документа.
    pub fn root(&mut self, plan: &Arc<Plan>, doc: u32) -> Id {
        let outer = self.scope(Scope::Root);
        let (scope, _) = self.model_scope(&plan.binds, outer, doc);
        let id = self.element(NONE, plan, scope, doc);
        self.fill(id, plan, scope, doc);
        id
    }

    fn element(&mut self, parent: Id, plan: &Arc<Plan>, scope: u32, doc: u32) -> Id {
        let e = Elem {
            tag: plan.tag.clone(),
            attrs: vec![],
            classes: vec![],
            toggled: vec![],
            state: State::default(),
            pos: plan.pos,
            scope,
            owns_scope: false,
            binds: plan.binds.clone(),
            live: plan.clone(),
            host: vec![],
            inline: None,
            base: None,
            source: None,
            style: Style::first(),
            before: None,
            after: None,
            pseudo: [None, None],
            placeholder: None,
            dirty: Dirty::Deep,
            control: None,
            scroll: (0.0, 0.0),
            motion: None,
            localized: plan.binds.l10n.is_some(),
        };
        self.dom.add(parent, doc, Kind::Element(Box::new(e)))
    }
    fn fill(&mut self, id: Id, plan: &Arc<Plan>, scope: u32, doc: u32) {
        self.update_element(id, true);
        if plan.binds.l10n.is_none() {
            for (i, c) in plan.children.iter().enumerate() {
                let at = self.dom.node(id).children.len().max(i);
                self.add_child(id, at, c, scope, doc);
            }
        }
        self.touch(id, Dirty::Deep);
        self.relayout = true;
    }

    // ------------------------------------------------------------ обновление

    /// Заново читает все привязки поддерева.
    pub fn refresh(&mut self, id: Id) {
        let doc = self.dom.node(id).doc;
        match &self.dom.node(id).kind {
            Kind::Text(t) => {
                let Some(parts) = t.parts.clone() else { return };
                let (scope, pos) = (t.scope, t.pos);
                let text = self.text_of(&parts, scope, doc, pos);
                self.set_text_node(id, text);
            }
            Kind::Marker(_) => self.reconcile(id),
            Kind::Element(e) => {
                if let Some(m) = e.binds.model.clone().filter(|m| !self.models.contains_key(m)) {
                    let pos = e.binds.pos;
                    self.fail(doc, pos, format!("the model '{m}' does not exist"), Severity::Error);
                }
                self.update_element(id, false);
                // Место `data-for` само обновляет свои копии, стоящие перед ним.
                let children = self.dom.node(id).children.clone();
                let owned: HashSet<Id> = children
                    .iter()
                    .filter_map(|c| match &self.dom.node(*c).kind {
                        Kind::Marker(b) => Some(b.items.iter().map(|i| i.1).collect::<Vec<_>>()),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                for c in children {
                    if !owned.contains(&c) {
                        self.refresh(c);
                    }
                }
            }
            Kind::Free => {}
        }
    }

    fn set_text_node(&mut self, id: Id, text: Arc<str>) {
        let parent = self.dom.node(id).parent;
        if let Kind::Text(t) = &mut self.dom.node_mut(id).kind {
            if t.text != text {
                let blank = t.text.is_empty() != text.is_empty();
                t.text = text;
                self.relayout = true;
                if blank {
                    // Мог измениться `:empty`.
                    self.touch(parent, Dirty::Own);
                }
            }
        }
    }

    fn reconcile(&mut self, id: Id) {
        let doc = self.dom.node(id).doc;
        let parent = self.dom.node(id).parent;
        let Kind::Marker(b) = &mut self.dom.node_mut(id).kind else { return };
        let plan = b.plan.clone();
        let outer = b.scope;
        let mut items = std::mem::take(&mut b.items);
        let binds = plan.binds.clone();
        let values: Option<Vec<Value>> = match &binds.list {
            None => None,
            Some((_, list)) => {
                let found = self.model_of(outer).and_then(|m| self.models.get(&m).map(|map| (m.clone(), lookup(map, list))));
                Some(match found {
                    Some((_, Some(Value::List(l)))) => {
                        if l.len() > MAX_ITEMS {
                            self.fail(
                                doc,
                                binds.pos,
                                format!("the list '{list}' has more than {MAX_ITEMS} items: only the first {MAX_ITEMS} show"),
                                Severity::Warning,
                            );
                        }
                        l.iter().take(MAX_ITEMS).cloned().collect()
                    }
                    Some((m, _)) => {
                        self.fail(doc, binds.pos, format!("the list '{list}' is not bound in the model '{m}'"), Severity::Error);
                        vec![]
                    }
                    None => vec![],
                })
            }
        };
        let count = values.as_ref().map_or(1, Vec::len);
        while items.len() > count {
            let (scope, node) = items.pop().unwrap_or((0, NONE));
            self.drop_node(node);
            if binds.list.is_some() {
                self.drop_scope(scope);
            }
        }
        for i in 0..count {
            let scope = match (&values, &binds.list) {
                (Some(v), Some((name, list))) => {
                    let s = Scope::Item { name: name.clone(), value: v[i].clone(), list: list.clone(), index: i, parent: outer };
                    match items.get(i) {
                        Some((old, _)) => {
                            self.scopes[*old as usize] = s;
                            *old
                        }
                        None => self.scope(s),
                    }
                }
                _ => outer,
            };
            if items.len() <= i {
                items.push((scope, NONE));
            }
            let node = items[i].1;
            // Условие читается уже внутри `data-model` того же элемента.
            let show = match &binds.cond {
                None => true,
                Some(c) => match (&binds.model, node) {
                    (Some(m), NONE) => {
                        let s = self.scope(Scope::Model(m.clone(), scope));
                        let v = self.eval(c, s, doc, binds.pos).truthy();
                        self.drop_scope(s);
                        v
                    }
                    (Some(_), n) => {
                        let s = self.dom.elem(n).map_or(scope, |e| e.scope);
                        self.eval(c, s, doc, binds.pos).truthy()
                    }
                    _ => self.eval(c, scope, doc, binds.pos).truthy(),
                },
            };
            if show && node != NONE {
                self.refresh(node);
            } else if show {
                let next = items[i + 1..].iter().map(|x| x.1).find(|n| *n != NONE).unwrap_or(id);
                let at = self.dom.node(parent).children.iter().position(|c| *c == next).unwrap_or(0);
                let (own, owns) = self.model_scope(&binds, scope, doc);
                let new = self.element(parent, &plan, own, doc);
                if let Some(e) = self.dom.elem_mut(new) {
                    e.owns_scope = owns;
                }
                self.attach(parent, at, new);
                self.fill(new, &plan, own, doc);
                self.touch(parent, Dirty::Deep);
                items[i].1 = new;
            } else if node != NONE {
                self.drop_node(node);
                items[i].1 = NONE;
            }
        }
        if let Kind::Marker(b) = &mut self.dom.node_mut(id).kind {
            b.items = items;
        }
    }

    pub fn drop_node(&mut self, id: Id) {
        if id == NONE {
            return;
        }
        let parent = self.dom.node(id).parent;
        let mut scopes = Vec::new();
        let mut gone = Vec::new();
        self.dom.remove(id, &mut |id, n| {
            gone.push(id);
            match &n.kind {
                Kind::Element(e) if e.owns_scope => scopes.push(e.scope),
                Kind::Marker(b) if b.plan.binds.list.is_some() => scopes.extend(b.items.iter().map(|i| i.0)),
                _ => {}
            }
        });
        self.gone.extend(gone);
        for s in scopes {
            self.drop_scope(s);
        }
        self.touch(parent, Dirty::Deep);
        self.relayout = true;
    }

    /// Атрибуты, классы, значение и перевод одного элемента.
    fn update_element(&mut self, id: Id, first: bool) {
        let doc = self.dom.node(id).doc;
        let Some(e) = self.dom.elem(id) else { return };
        let (plan, scope) = (e.live.clone(), e.scope);
        let host = e.host.clone();
        for (name, value, pos) in &plan.attrs {
            if host.contains(name) {
                continue;
            }
            let v = match value {
                AttrValue::Fixed(v) if first => Some(v.clone()),
                AttrValue::Fixed(_) => continue,
                AttrValue::Parts(p) => Some(self.text_of(p, scope, doc, *pos)),
                AttrValue::Flag(e) => self.eval(e, scope, doc, *pos).truthy().then(|| "".into()),
            };
            self.set_attr(id, name, v);
        }
        if !plan.binds.toggles.is_empty() {
            let mut on = Vec::new();
            for (class, e) in &plan.binds.toggles {
                if self.eval(e, scope, doc, plan.binds.pos).truthy() {
                    on.push(class.clone());
                }
            }
            if let Some(e) = self.dom.elem_mut(id) {
                if e.toggled != on {
                    e.toggled = on;
                    e.rebuild_classes();
                    self.touch(id, Dirty::Deep);
                }
            }
        }
        if first {
            if let Some(e) = self.dom.elem_mut(id) {
                e.control = control_of(e);
            }
        }
        if let Some((name, pos)) = &plan.binds.value {
            let v = self.eval(&Expr::Name(name.to_string()), scope, doc, *pos);
            self.set_control(id, &v);
        }
        if let Some(key) = &plan.binds.l10n {
            let key = self.text_of(key, scope, doc, plan.binds.pos);
            let text: Arc<str> = match self.localize.as_ref().map(|f| f(&key)) {
                Some(Some(t)) => t.into(),
                Some(None) => {
                    self.fail(doc, plan.binds.pos, format!("there is no text for the localization key '{key}'"), Severity::Warning);
                    key
                }
                None => key,
            };
            match self.dom.node(id).children.first().copied() {
                Some(c) => self.set_text_node(c, text),
                None => {
                    let t = self.dom.add(id, doc, Kind::Text(TextNode { text, parts: None, scope, pos: plan.pos }));
                    self.attach(id, 0, t);
                    self.relayout = true;
                }
            }
        }
    }

    /// Значение приложения в элементе формы.
    pub fn set_control(&mut self, id: Id, v: &Value) {
        let Some(e) = self.dom.elem_mut(id) else { return };
        let range = Range::of(e);
        let mut changed = false;
        match &mut e.control {
            Some(Control::Check { on, dirty }) => {
                changed = *on != v.truthy();
                (*on, *dirty) = (v.truthy(), true);
            }
            Some(Control::Range { value, dirty }) => {
                let n = range.fit(v.as_f64().unwrap_or(range.min));
                changed = *value != n;
                (*value, *dirty) = (n, true);
            }
            Some(Control::Text(f)) => {
                let t = one_line(&v.to_string());
                // «1.» пока печатают число, это то же самое число.
                let same = f.text == t || matches!(v, Value::Num(n) if f.half_number || f.text.trim().parse() == Ok(*n));
                if !same {
                    f.settled = t.clone();
                    f.set(t);
                    changed = true;
                }
                f.dirty = true;
            }
            _ => {}
        }
        if changed {
            self.touch(id, Dirty::Deep);
            self.relayout = true;
        }
    }

    /// Меняет или убирает атрибут. `true`, если он стал другим.
    pub fn set_attr(&mut self, id: Id, name: &str, v: Option<Arc<str>>) -> bool {
        let file = self.files.get(&self.dom.node(id).doc).cloned().unwrap_or_else(|| "".into());
        let Some(e) = self.dom.elem_mut(id) else { return false };
        let at = e.attrs.iter().position(|a| &*a.0 == name);
        match (at, &v) {
            (None, None) => return false,
            (Some(i), Some(v)) if e.attrs[i].1 == *v => return false,
            (Some(i), Some(v)) => e.attrs[i].1 = v.clone(),
            (None, Some(v)) => e.attrs.push((name.into(), v.clone())),
            (Some(i), None) => {
                e.attrs.remove(i);
            }
        }
        match name {
            "class" => e.rebuild_classes(),
            "style" => {
                let pos = e.pos;
                e.inline = v.filter(|v| !v.is_empty()).map(|text| {
                    if self.inline.len() > 4096 {
                        self.inline.clear();
                    }
                    let log = &mut self.log;
                    self.inline
                        .entry((file.clone(), text.clone()))
                        .or_insert_with(|| {
                            let base = crate::token::dir_of(&file).to_string();
                            parse_inline(&text, &base, pos, &mut Log { file: file.clone(), out: log })
                        })
                        .clone()
                });
            }
            "src" | "size" => self.relayout = true,
            "checked" | "value" | "min" | "max" | "step" => {
                let fresh = control_of(e);
                let range = Range::of(e);
                match (&mut e.control, fresh) {
                    (Some(Control::Check { on, dirty: false }), Some(Control::Check { on: n, .. })) => *on = n,
                    (Some(Control::Range { value, dirty: false }), Some(Control::Range { value: n, .. })) => *value = n,
                    (Some(Control::Range { value, .. }), _) => *value = range.fit(*value),
                    (Some(Control::Text(f)), Some(Control::Text(n))) if !f.dirty => *f = n,
                    _ => {}
                }
            }
            "type" if e.control.is_some() => {
                let new = control_of(e);
                let old = std::mem::replace(&mut e.control, new);
                // «Показать пароль»: набранный текст остаётся.
                if let (Some(Control::Text(new)), Some(Control::Text(old))) = (&mut e.control, old) {
                    *new = crate::form::Field { password: new.password, ..old };
                }
                self.relayout = true;
            }
            _ => {}
        }
        self.touch(id, Dirty::Deep);
        true
    }

    /// Текст вместо всех детей.
    pub fn set_text(&mut self, id: Id, text: &str) {
        let doc = self.dom.node(id).doc;
        for c in self.dom.node(id).children.clone() {
            self.drop_node(c);
        }
        let Some(e) = self.dom.elem_mut(id) else { return };
        let (scope, pos) = (e.scope, e.pos);
        let t = self.dom.add(id, doc, Kind::Text(TextNode { text: text.into(), parts: None, scope, pos }));
        self.attach(id, 0, t);
        self.touch(id, Dirty::Deep);
        self.relayout = true;
    }
}

/// Зовёт ли образец функции приложения: тогда он обновляется каждый кадр.
pub fn has_calls(p: &Plan) -> bool {
    fn in_expr(e: &Expr) -> bool {
        match e {
            Expr::Call(..) => true,
            Expr::Not(a) => in_expr(a),
            Expr::Bin(_, a, b) => in_expr(a) || in_expr(b),
            _ => false,
        }
    }
    let parts = |p: &[Part]| p.iter().any(|p| matches!(p, Part::Expr(e) if in_expr(e)));
    p.attrs.iter().any(|a| match &a.1 {
        AttrValue::Parts(p) => parts(p),
        AttrValue::Flag(e) => in_expr(e),
        _ => false,
    }) || p.binds.cond.as_ref().is_some_and(in_expr)
        || p.binds.toggles.iter().any(|t| in_expr(&t.1))
        || p.binds.l10n.as_ref().is_some_and(|l| parts(l))
        || p.children.iter().any(|c| match c {
            PlanNode::Element(e) => has_calls(e),
            PlanNode::Text(_, Some(t), _) => parts(t),
            _ => false,
        })
}

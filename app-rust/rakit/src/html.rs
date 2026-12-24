//! Строгий разбор HTML в дерево-образец и подстановка `<template>`.
//!
//! Как в исходной библиотеке: у каждого элемента должен быть закрывающий тег,
//! `<script>` это ошибка, документ с ошибкой не загружается.
use crate::diag::{Log, Pos};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Attr {
    pub name: String,
    pub value: String,
    pub pos: Pos,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tpl {
    Element(TplElement),
    Text(String, Pos),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TplElement {
    pub tag: String,
    pub attrs: Vec<Attr>,
    pub children: Vec<Tpl>,
    pub pos: Pos,
    /// Шаблон уже подставлен.
    pub done: bool,
}

impl TplElement {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
];

const KNOWN: &[&str] = &[
    "html", "head", "body", "title", "meta", "link", "div", "span", "p", "h1", "h2", "h3", "h4", "h5", "h6", "img",
    "br", "button", "label", "ul", "ol", "li", "input", "template", "slot", "section", "header", "nav", "main",
    "footer", "article", "aside", "pre", "b", "strong", "i", "em", "hr",
];

pub fn is_void(tag: &str) -> bool {
    VOID.contains(&tag)
}

struct Parser<'a, 'b, 'c> {
    src: &'a str,
    at: usize,
    pos: Pos,
    log: &'b mut Log<'c>,
    failed: bool,
}

/// Разбирает файл. `None`, если в нём есть ошибки (они уже в журнале).
/// Обход дерева, стили и раскладка рекурсивны, а у потока рисования Android
/// всего 2 МБ стека. Сколько уходит на уровень, меряет `tests/behaviour.rs`.
const MAX_DEPTH: usize = 64;

pub fn parse(src: &str, log: &mut Log) -> Option<TplElement> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut p = Parser { src, at: 0, pos: Pos { line: 1, col: 1 }, log, failed: false };
    let roots = p.document();
    if p.failed {
        return None;
    }
    Some(normalize(roots))
}

/// Приводит корни к виду `html > head, body`, как это делает браузер.
fn normalize(roots: Vec<Tpl>) -> TplElement {
    let empty = |tag: &str| TplElement { tag: tag.into(), attrs: vec![], children: vec![], pos: Pos { line: 1, col: 1 }, done: false };
    let mut html = None;
    let mut loose = Vec::new();
    for node in roots {
        match node {
            Tpl::Element(e) if e.tag == "html" && html.is_none() => html = Some(e),
            other => loose.push(other),
        }
    }
    let mut html = html.unwrap_or_else(|| empty("html"));
    let mut head = None;
    let mut body = None;
    let mut rest = Vec::new();
    for node in std::mem::take(&mut html.children).into_iter().chain(loose) {
        match node {
            Tpl::Element(e) if e.tag == "head" && head.is_none() => head = Some(e),
            Tpl::Element(e) if e.tag == "body" && body.is_none() => body = Some(e),
            Tpl::Text(t, _) if t.trim().is_empty() => {}
            other => rest.push(other),
        }
    }
    let mut head = head.unwrap_or_else(|| empty("head"));
    let mut body = body.unwrap_or_else(|| empty("body"));
    for node in rest {
        match node {
            Tpl::Element(e) if matches!(e.tag.as_str(), "link" | "meta" | "title" | "template") => {
                head.children.push(Tpl::Element(e))
            }
            other => body.children.push(other),
        }
    }
    html.children = vec![Tpl::Element(head), Tpl::Element(body)];
    html
}

impl Parser<'_, '_, '_> {
    fn rest(&self) -> &str {
        &self.src[self.at..]
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        if c == '\n' {
            self.pos.line += 1;
            self.pos.col = 1;
        } else {
            self.pos.col += 1;
        }
        Some(c)
    }
    fn skip(&mut self, bytes: usize) {
        let end = (self.at + bytes).min(self.src.len());
        while self.at < end {
            self.bump();
        }
    }
    fn eat(&mut self, text: &str) -> bool {
        let hit = self.rest().starts_with(text);
        if hit {
            self.skip(text.len());
        }
        hit
    }
    fn space(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.bump();
        }
    }
    fn fail(&mut self, pos: Pos, message: impl Into<String>) {
        self.failed = true;
        self.log.error(pos, message);
    }

    fn document(&mut self) -> Vec<Tpl> {
        // Открытые элементы; нулевой уровень держит корни.
        let mut open: Vec<TplElement> = vec![];
        let mut roots: Vec<Tpl> = vec![];
        fn push(open: &mut [TplElement], roots: &mut Vec<Tpl>, node: Tpl) {
            match open.last_mut() {
                Some(e) => e.children.push(node),
                None => roots.push(node),
            }
        }
        while self.at < self.src.len() {
            let start = self.pos;
            if self.rest().starts_with("<!--") {
                match self.rest()[4..].find("-->") {
                    Some(end) => self.skip(4 + end + 3),
                    None => {
                        self.fail(start, "the comment has no '-->'");
                        break;
                    }
                }
            } else if self.rest().starts_with("<!") {
                let head: String = self.rest().chars().take(15).collect();
                if head.eq_ignore_ascii_case("<!doctype html>") {
                    self.skip(15);
                } else {
                    self.fail(start, "unknown markup: only '<!--' and '<!DOCTYPE html>' can start with '<!'");
                    break;
                }
            } else if self.eat("</") {
                let name = self.name();
                self.space();
                if !self.eat(">") {
                    self.fail(start, format!("the end tag '</{name}' has no '>'"));
                    break;
                }
                if is_void(&name) {
                    self.fail(start, format!("the element '{name}' is void, so it has no end tag"));
                    break;
                }
                match open.pop() {
                    None => {
                        self.fail(start, format!("found '</{name}>', but no element is open"));
                        break;
                    }
                    Some(e) if e.tag != name => {
                        self.fail(start, format!("expected '</{}>', but found '</{name}>'", e.tag));
                        break;
                    }
                    Some(e) => push(&mut open, &mut roots, Tpl::Element(e)),
                }
            } else if self.rest().starts_with('<') {
                if !self.rest()[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
                    self.fail(start, "a '<' that does not start a tag must be written as '&lt;'");
                    break;
                }
                self.bump();
                let Some((element, closed)) = self.start_tag(start) else { break };
                if element.tag == "script" {
                    self.fail(start, "the element 'script' is not supported: Rakit UI runs no scripts");
                    break;
                }
                if element.tag == "style" {
                    // Содержимое style не разметка: пропускаем до конца.
                    self.log.warn(start, "a style element has no effect: use a link to a CSS file");
                    let end = self.rest().to_ascii_lowercase().find("</style").unwrap_or(self.rest().len());
                    self.skip(end);
                }
                if closed || is_void(&element.tag) {
                    push(&mut open, &mut roots, Tpl::Element(element));
                } else if open.len() >= MAX_DEPTH {
                    self.fail(start, format!("the elements nest deeper than {MAX_DEPTH} levels"));
                    break;
                } else {
                    open.push(element);
                }
            } else {
                let end = self.rest().find('<').unwrap_or(self.rest().len());
                let raw = self.rest()[..end].to_string();
                self.skip(end);
                let mut text = self.unescape(&raw, start);
                // Первый перевод строки в <pre> не показывается.
                if let Some(e) = open.last() {
                    if e.tag == "pre" && e.children.is_empty() && text.starts_with('\n') {
                        text.remove(0);
                    }
                }
                push(&mut open, &mut roots, Tpl::Text(text, start));
            }
        }
        if !self.failed {
            if let Some(e) = open.last() {
                let (pos, message) = (e.pos, format!("the element '{}' has no end tag", e.tag));
                self.fail(pos, message);
            }
        }
        roots
    }

    fn name(&mut self) -> String {
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':') {
                name.push(c.to_ascii_lowercase());
                self.bump();
            } else {
                break;
            }
        }
        name
    }

    fn start_tag(&mut self, start: Pos) -> Option<(TplElement, bool)> {
        let tag = self.name();
        if !KNOWN.contains(&tag.as_str()) && !tag.contains('-') && tag != "script" && tag != "style" {
            self.log.warn(start, format!("unknown element '{tag}'"));
        }
        let mut attrs: Vec<Attr> = Vec::new();
        loop {
            self.space();
            if self.eat(">") {
                return Some((TplElement { tag, attrs, children: vec![], pos: start, done: false }, false));
            }
            if self.eat("/>") {
                if !is_void(&tag) {
                    self.fail(start, format!("the element '{tag}' is not void, so it cannot end with '/>'"));
                    return None;
                }
                return Some((TplElement { tag, attrs, children: vec![], pos: start, done: false }, true));
            }
            let pos = self.pos;
            let Some(c) = self.peek() else {
                self.fail(start, format!("the tag '{tag}' has no '>'"));
                return None;
            };
            let name = self.name();
            if name.is_empty() {
                self.fail(pos, format!("unexpected character '{c}' in the tag '{tag}'"));
                return None;
            }
            self.space();
            let mut value = String::new();
            let mut value_pos = pos;
            if self.eat("=") {
                self.space();
                value_pos = self.pos;
                match self.peek() {
                    Some(q @ ('"' | '\'')) => {
                        self.bump();
                        value_pos = self.pos;
                        let Some(end) = self.rest().find(q) else {
                            self.fail(value_pos, format!("the attribute value has no closing '{q}'"));
                            return None;
                        };
                        let raw = self.rest()[..end].to_string();
                        self.skip(end + 1);
                        value = self.unescape(&raw, value_pos);
                    }
                    _ => {
                        let end = self
                            .rest()
                            .find(|c: char| c.is_ascii_whitespace() || c == '>')
                            .unwrap_or(self.rest().len());
                        let raw = self.rest()[..end].to_string();
                        self.skip(end);
                        value = self.unescape(&raw, value_pos);
                    }
                }
            }
            if attrs.iter().any(|a| a.name == name) {
                self.log.warn(pos, format!("the attribute '{name}' is already set; the first value is used"));
            } else {
                attrs.push(Attr { name, value, pos: value_pos });
            }
        }
    }

    fn unescape(&mut self, raw: &str, pos: Pos) -> String {
        let raw = raw.replace("\r\n", "\n");
        if !raw.contains('&') {
            return raw;
        }
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw.as_str();
        while let Some(at) = rest.find('&') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            // `&&` в выражениях остаётся как есть.
            let end = rest[1..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
                .map(|e| e + 1)
                .filter(|&e| rest.as_bytes()[e] == b';' && e > 1);
            let Some(end) = end else {
                out.push('&');
                rest = &rest[1..];
                continue;
            };
            let name = &rest[1..end];
            let decoded = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => name.strip_prefix('#').and_then(|n| {
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    Some(char::from_u32(code).filter(|&c| c != '\0').unwrap_or('\u{fffd}'))
                }),
            };
            match decoded {
                Some(c) => out.push(c),
                None => {
                    self.log.warn(pos, format!("unknown character reference '&{name};'"));
                    out.push_str(&rest[..=end]);
                }
            }
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        out
    }
}

const MAX_TEMPLATE_DEPTH: usize = 32;
const MAX_TEMPLATE_NODES: usize = 100_000;

fn too_deep() -> String {
    format!("the elements nest deeper than {MAX_DEPTH} levels: the rest does not show")
}

/// Подставляет шаблоны `<template id="my-tag">` вместо `<my-tag>`.
pub fn expand_templates(root: &mut TplElement, log: &mut Log) {
    let mut templates = HashMap::new();
    collect(root, &mut templates, log);
    let mut budget = MAX_TEMPLATE_NODES;
    root.children = expand(std::mem::take(&mut root.children), &templates, 0, 1, &mut budget, log);
    // Шаблоны вкладываются друг в друга: лишнее обрезается.
    let mut open = vec![(root, 0)];
    while let Some((e, depth)) = open.pop() {
        if depth >= MAX_DEPTH && !e.children.is_empty() {
            log.warn(e.pos, too_deep());
            e.children.clear();
        }
        let inner = e.children.iter_mut().filter_map(|c| if let Tpl::Element(e) = c { Some(e) } else { None });
        open.extend(inner.map(|e| (e, depth + 1)));
    }
}

fn collect(e: &mut TplElement, out: &mut HashMap<String, Vec<Tpl>>, log: &mut Log) {
    let mut kept = Vec::new();
    for child in std::mem::take(&mut e.children) {
        match child {
            Tpl::Element(t) if t.tag == "template" => match t.attr("id").map(str::to_string) {
                None => log.warn(t.pos, "the template has no id, so no custom tag can use it"),
                Some(id) if !id.contains('-') || !id.starts_with(|c: char| c.is_ascii_lowercase()) => {
                    log.warn(t.pos, format!("the template id '{id}' is not a custom tag name"))
                }
                Some(id) if out.contains_key(&id) => log
                    .warn(t.pos, format!("a template with the id '{id}' is already set; the first one is used")),
                Some(id) => {
                    out.insert(id, t.children);
                }
            },
            Tpl::Element(mut c) => {
                collect(&mut c, out, log);
                kept.push(Tpl::Element(c));
            }
            text => kept.push(text),
        }
    }
    e.children = kept;
}

/// `level` это глубина элемента: шаблон может звать сам себя.
fn expand(nodes: Vec<Tpl>, t: &HashMap<String, Vec<Tpl>>, depth: usize, level: usize, budget: &mut usize, log: &mut Log) -> Vec<Tpl> {
    nodes
        .into_iter()
        .map(|node| {
            let Tpl::Element(mut e) = node else { return node };
            if e.done {
                return Tpl::Element(e);
            }
            if level >= MAX_DEPTH && !(e.children.is_empty() && t.get(&e.tag).is_none()) {
                log.warn(e.pos, too_deep());
                e.children.clear();
                return Tpl::Element(e);
            }
            if let Some(content) = t.get(&e.tag) {
                if depth >= MAX_TEMPLATE_DEPTH || *budget == 0 {
                    log.warn(e.pos, format!("the template '{}' nests too deep: it does not show", e.tag));
                    e.children.clear();
                    return Tpl::Element(e);
                }
                let mut given = Vec::new();
                open_slots(expand(std::mem::take(&mut e.children), t, depth, level + 1, budget, log), &mut given);
                let filled = fill_slots(content, &given, budget);
                e.children = expand(filled, t, depth + 1, level + 1, budget, log);
                e.done = true;
            } else {
                e.children = expand(std::mem::take(&mut e.children), t, depth, level + 1, budget, log);
            }
            Tpl::Element(e)
        })
        .collect()
}

/// Содержимое внешнего шаблона передаётся дальше без самого `slot`.
fn open_slots(nodes: Vec<Tpl>, out: &mut Vec<Tpl>) {
    for n in nodes {
        match n {
            Tpl::Element(e) if e.tag == "slot" && e.attr("slot").is_none() => open_slots(e.children, out),
            n => out.push(n),
        }
    }
}

fn fill_slots(content: &[Tpl], given: &[Tpl], budget: &mut usize) -> Vec<Tpl> {
    let slot_of = |n: &Tpl| match n {
        Tpl::Element(e) => e.attr("slot").unwrap_or("").to_string(),
        Tpl::Text(..) => String::new(),
    };
    let mut out = Vec::new();
    for node in content {
        *budget = budget.saturating_sub(1);
        if *budget == 0 {
            break;
        }
        match node {
            Tpl::Element(s) if s.tag == "slot" => {
                let name = s.attr("name").unwrap_or("");
                let chosen: Vec<Tpl> = given.iter().filter(|n| slot_of(n) == name).cloned().collect();
                let blank = chosen.iter().all(|n| matches!(n, Tpl::Text(t, _) if t.trim().is_empty()));
                let mut slot = s.clone();
                slot.children = if blank { fill_slots(&s.children, given, budget) } else { chosen };
                out.push(Tpl::Element(slot));
            }
            Tpl::Element(e) => {
                let mut copy = TplElement { tag: e.tag.clone(), attrs: e.attrs.clone(), children: vec![], pos: e.pos, done: e.done };
                copy.children = fill_slots(&e.children, given, budget);
                out.push(Tpl::Element(copy));
            }
            text => out.push(text.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(src: &str) -> (Option<TplElement>, Vec<String>) {
        let mut out = vec![];
        let tree = parse(src, &mut Log { file: "t.html".into(), out: &mut out });
        (tree, out.iter().map(|d| d.to_string()).collect())
    }
    #[test]
    fn strict_errors() {
        assert_eq!(run("<div><p></div>").1, ["error: t.html:1:9: expected '</p>', but found '</div>'"]);
        assert_eq!(run("<div/>").1, ["error: t.html:1:1: the element 'div' is not void, so it cannot end with '/>'"]);
        assert!(run("<script>x</script>").0.is_none());
        assert!(run("<p>a < b</p>").0.is_none());
        assert!(run("<div>").0.is_none());
    }
    #[test]
    fn entities_and_expressions() {
        let (tree, log) = run("<p title=\"a &amp;&amp; b && c\">&#x41;&lt;&bad;</p>");
        assert_eq!(log, ["warning: t.html:1:32: unknown character reference '&bad;'"]);
        let Tpl::Element(body) = &tree.unwrap().children[1] else { panic!() };
        let Tpl::Element(p) = &body.children[0] else { panic!() };
        assert_eq!(p.attr("title"), Some("a && b && c"));
        assert_eq!(p.children, [Tpl::Text("A<&bad;".into(), Pos { line: 1, col: 32 })]);
    }
    #[test]
    fn slots() {
        let (tree, _) = run("<template id=\"x-row\"><b><slot name=\"l\">none</slot></b><slot></slot></template>\
            <x-row><i slot=\"l\">L</i>T</x-row><x-row></x-row>");
        let mut tree = tree.unwrap();
        let mut out = vec![];
        expand_templates(&mut tree, &mut Log { file: "t".into(), out: &mut out });
        fn text(n: &Tpl) -> String {
            match n {
                Tpl::Text(t, _) => t.clone(),
                Tpl::Element(e) => format!("<{}>{}", e.tag, e.children.iter().map(text).collect::<String>()),
            }
        }
        assert_eq!(text(&tree.children[1]), "<body><x-row><b><slot><i>L<slot>T<x-row><b><slot>none<slot>");
    }
}

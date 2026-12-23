//! Лексер CSS и поток лексем для разбора значений.
use crate::diag::Pos;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(Arc<str>),
    /// Имя функции; за ним идут аргументы и `Close(')')`.
    Func(Arc<str>),
    At(Arc<str>),
    Hash(Arc<str>),
    Str(Arc<str>),
    Url(Arc<str>),
    Num(f32),
    Pct(f32),
    Dim(f32, Arc<str>),
    Delim(char),
    Open(char),
    Close(char),
    Comma,
    Colon,
    Semi,
    Ws,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub pos: Pos,
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}
fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

pub fn tokenize(src: &str) -> Vec<Token> {
    let chars: Vec<char> = src.strip_prefix('\u{feff}').unwrap_or(src).chars().collect();
    let mut lx = Lexer { c: &chars, i: 0, pos: Pos { line: 1, col: 1 } };
    let mut out: Vec<Token> = Vec::new();
    while lx.i < chars.len() {
        let pos = lx.pos;
        if let Some(tok) = lx.next() {
            let nth = matches!(&tok, Tok::Func(n) if n.starts_with("nth-")) && matches!(out.last(), Some(Token { tok: Tok::Colon, .. }));
            out.push(Token { tok, pos });
            if nth {
                let pos = lx.pos;
                out.push(Token { tok: Tok::Str(lx.raw().into()), pos });
            }
        }
    }
    out
}

struct Lexer<'a> {
    c: &'a [char],
    i: usize,
    pos: Pos,
}

impl Lexer<'_> {
    fn at(&self, n: usize) -> char {
        self.c.get(self.i + n).copied().unwrap_or('\0')
    }
    fn bump(&mut self) -> char {
        let c = self.at(0);
        self.i += 1;
        if c == '\n' {
            self.pos.line += 1;
            self.pos.col = 1;
        } else {
            self.pos.col += 1;
        }
        c
    }
    fn starts_ident(&self, n: usize) -> bool {
        let c = self.at(n);
        is_name_start(c)
            || (c == '-' && (is_name_start(self.at(n + 1)) || self.at(n + 1) == '-' || self.at(n + 1) == '\\'))
            || (c == '\\' && self.at(n + 1) != '\n' && self.at(n + 1) != '\0')
    }
    fn starts_number(&self) -> bool {
        let sign = matches!(self.at(0), '+' | '-') as usize;
        self.at(sign).is_ascii_digit() || (self.at(sign) == '.' && self.at(sign + 1).is_ascii_digit())
    }
    fn escape(&mut self) -> char {
        self.bump();
        let mut hex = 0u32;
        let mut n = 0;
        while n < 6 && self.at(0).is_ascii_hexdigit() {
            hex = hex * 16 + self.bump().to_digit(16).unwrap_or(0);
            n += 1;
        }
        if n == 0 {
            return self.bump();
        }
        if self.at(0).is_ascii_whitespace() {
            self.bump();
        }
        char::from_u32(hex).filter(|&c| c != '\0').unwrap_or('\u{fffd}')
    }
    fn name(&mut self) -> Arc<str> {
        let mut s = String::new();
        while self.i < self.c.len() {
            let c = self.at(0);
            if is_name(c) {
                s.push(self.bump());
            } else if c == '\\' && self.at(1) != '\n' && self.i + 1 < self.c.len() {
                s.push(self.escape());
            } else {
                break;
            }
        }
        s.into()
    }
    /// Текст до закрывающей скобки как есть; комментарий становится `\u{1}`.
    fn raw(&mut self) -> String {
        let mut s = String::new();
        while self.i < self.c.len() && self.at(0) != ')' {
            if self.at(0) == '/' && self.at(1) == '*' {
                self.next();
                s.push('\u{1}');
            } else {
                s.push(self.bump());
            }
        }
        s
    }
    fn next(&mut self) -> Option<Tok> {
        let c = self.at(0);
        if c.is_ascii_whitespace() {
            while self.at(0).is_ascii_whitespace() {
                self.bump();
            }
            return Some(Tok::Ws);
        }
        if c == '/' && self.at(1) == '*' {
            self.bump();
            self.bump();
            while self.i < self.c.len() && !(self.at(0) == '*' && self.at(1) == '/') {
                self.bump();
            }
            self.bump();
            self.bump();
            return None;
        }
        if c == '"' || c == '\'' {
            self.bump();
            let mut s = String::new();
            while self.i < self.c.len() && self.at(0) != c && self.at(0) != '\n' {
                if self.at(0) == '\\' {
                    if self.at(1) == '\n' {
                        self.bump();
                        self.bump();
                    } else {
                        s.push(self.escape());
                    }
                } else {
                    s.push(self.bump());
                }
            }
            self.bump();
            return Some(Tok::Str(s.into()));
        }
        if self.starts_number() {
            let mut s = String::new();
            if matches!(c, '+' | '-') {
                s.push(self.bump());
            }
            while self.at(0).is_ascii_digit() {
                s.push(self.bump());
            }
            if self.at(0) == '.' && self.at(1).is_ascii_digit() {
                s.push(self.bump());
                while self.at(0).is_ascii_digit() {
                    s.push(self.bump());
                }
            }
            if matches!(self.at(0), 'e' | 'E') {
                let sign = matches!(self.at(1), '+' | '-') as usize;
                if self.at(1 + sign).is_ascii_digit() {
                    for _ in 0..1 + sign {
                        s.push(self.bump());
                    }
                    while self.at(0).is_ascii_digit() {
                        s.push(self.bump());
                    }
                }
            }
            let n: f32 = s.parse().unwrap_or(0.0);
            let n = n.clamp(-1e9, 1e9);
            if self.at(0) == '%' {
                self.bump();
                return Some(Tok::Pct(n));
            }
            if self.starts_ident(0) {
                return Some(Tok::Dim(n, self.name().to_ascii_lowercase().into()));
            }
            return Some(Tok::Num(n));
        }
        if self.starts_ident(0) {
            let name = self.name();
            if self.at(0) != '(' {
                return Some(Tok::Ident(name));
            }
            self.bump();
            if name.eq_ignore_ascii_case("url") {
                let mut n = 0;
                while self.at(n).is_ascii_whitespace() {
                    n += 1;
                }
                if !matches!(self.at(n), '"' | '\'') {
                    let mut s = String::new();
                    while self.i < self.c.len() && self.at(0) != ')' {
                        if self.at(0) == '\\' {
                            s.push(self.escape());
                        } else {
                            s.push(self.bump());
                        }
                    }
                    self.bump();
                    return Some(Tok::Url(s.trim().into()));
                }
            }
            return Some(Tok::Func(name.to_ascii_lowercase().into()));
        }
        self.bump();
        Some(match c {
            '#' if is_name(self.at(0)) || self.at(0) == '\\' => Tok::Hash(self.name()),
            '@' if self.starts_ident(0) => Tok::At(self.name().to_ascii_lowercase().into()),
            ',' => Tok::Comma,
            ':' => Tok::Colon,
            ';' => Tok::Semi,
            '(' | '[' | '{' => Tok::Open(c),
            ')' | ']' | '}' => Tok::Close(c),
            c => Tok::Delim(c),
        })
    }
}

/// Индекс лексемы сразу после блока, который открывается на `i`.
pub fn skip_block(t: &[Token], i: usize) -> usize {
    let mut depth = 0i32;
    for (n, token) in t.iter().enumerate().skip(i) {
        match token.tok {
            Tok::Open(_) | Tok::Func(_) => depth += 1,
            Tok::Close(_) => depth -= 1,
            _ => {}
        }
        if depth <= 0 {
            return n + 1;
        }
    }
    t.len()
}

/// Поток лексем значения без пробелов.
#[derive(Clone)]
pub struct S<'a> {
    pub t: &'a [Tok],
    /// Каталог файла стилей: от него считаются `url()`.
    pub base: &'a str,
}

impl<'a> S<'a> {
    pub fn new(t: &'a [Tok], base: &'a str) -> Self {
        S { t, base }
    }
    pub fn done(&self) -> bool {
        self.t.is_empty()
    }
    pub fn peek(&self) -> Option<&'a Tok> {
        self.t.first()
    }
    pub fn next(&mut self) -> Option<&'a Tok> {
        let (first, rest) = self.t.split_first()?;
        self.t = rest;
        Some(first)
    }
    pub fn eat(&mut self, tok: &Tok) -> bool {
        let hit = self.peek() == Some(tok);
        if hit {
            self.next();
        }
        hit
    }
    pub fn word(&mut self, w: &str) -> bool {
        let hit = matches!(self.peek(), Some(Tok::Ident(i)) if i.eq_ignore_ascii_case(w));
        if hit {
            self.next();
        }
        hit
    }
    pub fn ident(&mut self) -> Option<&'a Arc<str>> {
        match self.peek() {
            Some(Tok::Ident(i)) => {
                self.next();
                Some(i)
            }
            _ => None,
        }
    }
    /// Пробует разобрать; при неудаче возвращает поток на место.
    pub fn try_<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let saved = self.t;
        let r = f(self);
        if r.is_none() {
            self.t = saved;
        }
        r
    }
    /// Аргументы функции с именем `name`, если она следующая.
    pub fn func(&mut self, name: &str) -> Option<S<'a>> {
        match self.peek() {
            Some(Tok::Func(f)) if &**f == name => self.any_func().map(|(_, a)| a),
            _ => None,
        }
    }
    pub fn any_func(&mut self) -> Option<(&'a Arc<str>, S<'a>)> {
        let Some(Tok::Func(name)) = self.peek() else { return None };
        let mut depth = 0;
        for (i, tok) in self.t.iter().enumerate() {
            match tok {
                Tok::Func(_) | Tok::Open(_) => depth += 1,
                Tok::Close(_) => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                let args = &self.t[1..i];
                self.t = &self.t[i + 1..];
                return Some((name, S { t: args, base: self.base }));
            }
        }
        None
    }
    /// Делит остаток по запятым верхнего уровня.
    pub fn commas(&self) -> Vec<S<'a>> {
        let mut out = Vec::new();
        let (mut depth, mut start) = (0, 0);
        for (i, tok) in self.t.iter().enumerate() {
            match tok {
                Tok::Func(_) | Tok::Open(_) => depth += 1,
                Tok::Close(_) => depth -= 1,
                Tok::Comma if depth == 0 => {
                    out.push(S { t: &self.t[start..i], base: self.base });
                    start = i + 1;
                }
                _ => {}
            }
        }
        out.push(S { t: &self.t[start..], base: self.base });
        out
    }
}

/// Путь `rel` относительно каталога `base`; `..` и `.` сворачиваются.
pub fn join_path(base: &str, rel: &str) -> String {
    if rel.contains("://") || rel.starts_with('/') || rel.starts_with("data:") {
        return rel.to_string();
    }
    let (scheme, dir) = match base.find("://") {
        Some(i) => base.split_at(i + 3),
        None => ("", base),
    };
    let absolute = dir.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for p in dir.split('/').chain(rel.split('/')) {
        match p {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("{scheme}{}{}", if absolute { "/" } else { "" }, parts.join("/"))
}

pub fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens() {
        let t: Vec<Tok> = tokenize("a-b:#fff -1.5em url( x.png )/* c */12% f(1)").into_iter().map(|t| t.tok).collect();
        assert_eq!(t[0], Tok::Ident("a-b".into()));
        assert_eq!(t[2], Tok::Hash("fff".into()));
        assert_eq!(t[4], Tok::Dim(-1.5, "em".into()));
        assert_eq!(t[6], Tok::Url("x.png".into()));
        assert_eq!(t[7], Tok::Pct(12.0));
        assert_eq!(t[9], Tok::Func("f".into()));
    }
    #[test]
    fn paths() {
        assert_eq!(join_path("res://ui/css/", "../img/a.png"), "res://ui/img/a.png");
        assert_eq!(join_path("/a/b/", "c.css"), "/a/b/c.css");
        assert_eq!(join_path("", "x.css"), "x.css");
    }
}

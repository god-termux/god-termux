//! Значения моделей и выражения `{{ }}`: имена, числа, строки, сравнения,
//! `&&`, `||`, `!`, скобки и вызовы функций. Арифметики нет.
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Num(f64),
    Str(Arc<str>),
    List(Arc<Vec<Value>>),
    Map(Arc<BTreeMap<String, Value>>),
}

impl Value {
    /// Правда по правилам JavaScript: ложны `false`, 0, NaN и пустая строка.
    pub fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            Value::List(_) | Value::Map(_) => true,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            Value::Bool(b) => Some(*b as u8 as f64),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m.get(name),
            _ => None,
        }
    }
    /// Элемент списка или запись из пар имя-значение.
    pub fn map<K: Into<String>, V: Into<Value>>(items: impl IntoIterator<Item = (K, V)>) -> Value {
        Value::Map(Arc::new(items.into_iter().map(|(k, v)| (k.into(), v.into())).collect()))
    }
    pub fn list<V: Into<Value>>(items: impl IntoIterator<Item = V>) -> Value {
        Value::List(Arc::new(items.into_iter().map(Into::into).collect()))
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Null | Value::List(_) | Value::Map(_) => Ok(()),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Num(n) if *n == 0.0 => write!(f, "0"),
            Value::Num(n) => write!(f, "{n}"),
            Value::Str(s) => f.write_str(s),
        }
    }
}

macro_rules! from_num { ($($t:ty),*) => { $(impl From<$t> for Value { fn from(v: $t) -> Self { Value::Num(v as f64) } })* } }
from_num!(i32, u32, i64, u64, usize, f64, u16, u8);
impl From<f32> for Value {
    // Через текст, чтобы 0.1f32 показывалось как 0.1.
    fn from(v: f32) -> Self {
        Value::Num(v.to_string().parse().unwrap_or(v as f64))
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.into())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Str(v.into())
    }
}
impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Self {
        Value::list(v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    And,
    Or,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Lit(Value),
    Name(String),
    Call(String, Vec<Expr>),
    Not(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
}

/// Откуда выражение берёт значения.
pub trait Env {
    /// О неизвестном имени сообщает сама среда: ей виднее, где его нет.
    fn get(&mut self, name: &str) -> Option<Value>;
    fn call(&mut self, name: &str, args: &[Value]) -> Option<Value>;
    fn report(&mut self, message: String);
}

impl Expr {
    /// Ошибка внутри обрывает всё выражение, и значения у него нет: иначе
    /// `!missing` было бы истиной.
    pub fn eval(&self, env: &mut dyn Env) -> Value {
        self.run(env).unwrap_or(Value::Null)
    }
    pub fn run(&self, env: &mut dyn Env) -> Option<Value> {
        Some(match self {
            Expr::Lit(v) => v.clone(),
            Expr::Name(n) => env.get(n)?,
            Expr::Call(n, args) => {
                let args = args.iter().map(|a| a.run(env)).collect::<Option<Vec<Value>>>()?;
                match env.call(n, &args) {
                    Some(v) => v,
                    None => {
                        env.report(format!("the function '{n}' is not registered"));
                        return None;
                    }
                }
            }
            Expr::Not(e) => Value::Bool(!e.run(env)?.truthy()),
            Expr::Bin(Op::And, a, b) => Value::Bool(a.run(env)?.truthy() && b.run(env)?.truthy()),
            Expr::Bin(Op::Or, a, b) => Value::Bool(a.run(env)?.truthy() || b.run(env)?.truthy()),
            Expr::Bin(op, a, b) => {
                let (a, b) = (a.run(env)?, b.run(env)?);
                Value::Bool(match op {
                    Op::Eq => a == b,
                    Op::Ne => a != b,
                    _ => {
                        let (Value::Num(x), Value::Num(y)) = (&a, &b) else {
                            env.report(format!("'{}' compares only numbers", op.text()));
                            return None;
                        };
                        match op {
                            Op::Lt => x < y,
                            Op::Le => x <= y,
                            Op::Gt => x > y,
                            _ => x >= y,
                        }
                    }
                })
            }
        })
    }
}

impl Op {
    fn text(self) -> &'static str {
        match self {
            Op::And => "&&",
            Op::Or => "||",
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
        }
    }
}

const MAX_DEPTH: usize = 64;
const MAX_ARGS: usize = 32;

pub fn parse(text: &str) -> Result<Expr, String> {
    let mut p = P { s: text, depth: 0 };
    let e = p.or()?;
    p.space();
    if !p.s.is_empty() {
        return Err(if p.s.starts_with('=') {
            "use '==' to compare".into()
        } else {
            format!("unexpected text '{}' after the expression", p.s)
        });
    }
    Ok(e)
}

struct P<'a> {
    s: &'a str,
    depth: usize,
}

impl P<'_> {
    fn space(&mut self) {
        self.s = self.s.trim_start();
    }
    fn eat(&mut self, t: &str) -> bool {
        self.space();
        match self.s.strip_prefix(t) {
            Some(rest) => {
                self.s = rest;
                true
            }
            None => false,
        }
    }
    fn or(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("the expression is nested too deep".into());
        }
        let mut e = self.and()?;
        while self.eat("||") {
            e = Expr::Bin(Op::Or, e.into(), self.and()?.into());
        }
        self.depth -= 1;
        Ok(e)
    }
    fn and(&mut self) -> Result<Expr, String> {
        let mut e = self.equality()?;
        while self.eat("&&") {
            e = Expr::Bin(Op::And, e.into(), self.equality()?.into());
        }
        Ok(e)
    }
    fn equality(&mut self) -> Result<Expr, String> {
        let mut e = self.relation()?;
        loop {
            // `===` принимается как `==`.
            let op = if self.eat("===") || self.eat("==") {
                Op::Eq
            } else if self.eat("!==") || self.eat("!=") {
                Op::Ne
            } else {
                return Ok(e);
            };
            e = Expr::Bin(op, e.into(), self.relation()?.into());
        }
    }
    fn relation(&mut self) -> Result<Expr, String> {
        let mut e = self.unary()?;
        loop {
            let op = if self.eat("<=") {
                Op::Le
            } else if self.eat(">=") {
                Op::Ge
            } else if self.eat("<") {
                Op::Lt
            } else if self.eat(">") {
                Op::Gt
            } else {
                return Ok(e);
            };
            e = Expr::Bin(op, e.into(), self.unary()?.into());
        }
    }
    fn unary(&mut self) -> Result<Expr, String> {
        self.space();
        if self.s.starts_with('!') && !self.s.starts_with("!=") {
            self.s = &self.s[1..];
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return Err("the expression is nested too deep".into());
            }
            let e = self.unary()?;
            self.depth -= 1;
            return Ok(Expr::Not(e.into()));
        }
        self.value()
    }
    fn value(&mut self) -> Result<Expr, String> {
        self.space();
        let Some(c) = self.s.chars().next() else { return Err("expected a value".into()) };
        if c == '(' {
            self.s = &self.s[1..];
            let e = self.or()?;
            return if self.eat(")") { Ok(e) } else { Err("a '(' has no ')'".into()) };
        }
        if c == '"' || c == '\'' {
            let mut out = String::new();
            let mut it = self.s[1..].char_indices();
            while let Some((i, ch)) = it.next() {
                if ch == c {
                    self.s = &self.s[1 + i + ch.len_utf8()..];
                    return Ok(Expr::Lit(Value::Str(out.into())));
                }
                if ch == '\\' {
                    match it.next().map(|(_, e)| e) {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some(e @ ('\\' | '\'' | '"')) => out.push(e),
                        _ => return Err("unknown escape in a text".into()),
                    }
                } else {
                    out.push(ch);
                }
            }
            return Err("a text has no end quote".into());
        }
        if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') {
            let b = self.s.as_bytes();
            let mut end = 1;
            while end < b.len()
                && (b[end].is_ascii_digit()
                    || matches!(b[end], b'.' | b'e' | b'E')
                    || (matches!(b[end], b'+' | b'-') && matches!(b[end - 1], b'e' | b'E')))
            {
                end += 1;
            }
            let n: f64 = self.s[..end].parse().map_err(|_| format!("'{}' is not a number", &self.s[..end]))?;
            self.s = &self.s[end..];
            return Ok(Expr::Lit(Value::Num(n)));
        }
        if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let end = self
                .s
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.')))
                .unwrap_or(self.s.len());
            let name = self.s[..end].to_string();
            self.s = &self.s[end..];
            match name.as_str() {
                "true" => return Ok(Expr::Lit(true.into())),
                "false" => return Ok(Expr::Lit(false.into())),
                _ => {}
            }
            if !self.eat("(") {
                return Ok(Expr::Name(name));
            }
            let mut args = Vec::new();
            if !self.eat(")") {
                loop {
                    args.push(self.or()?);
                    if args.len() > MAX_ARGS {
                        return Err("a call has too many arguments".into());
                    }
                    if self.eat(")") {
                        break;
                    }
                    if !self.eat(",") {
                        return Err("expected ',' or ')' in the call".into());
                    }
                }
            }
            return Ok(Expr::Call(name, args));
        }
        Err(format!("unexpected character '{c}'"))
    }
}

/// Кусок текста с привязками.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Expr(Expr),
}

/// Делит `a {{b}} c` на части. `None`, если привязок нет.
pub fn parse_text(text: &str, mut warn: impl FnMut(String)) -> Option<Vec<Part>> {
    if !text.contains("{{") {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        if open > 0 {
            parts.push(Part::Text(rest[..open].into()));
        }
        rest = &rest[open..];
        let Some(end) = binding_end(&rest[2..]) else {
            warn("the binding has no '}}': it shows as written".into());
            break;
        };
        match parse(&rest[2..2 + end]) {
            Ok(e) => parts.push(Part::Expr(e)),
            Err(m) => warn(format!("the {{{{ }}}} expression is not valid: {m}")),
        }
        rest = &rest[2 + end + 2..];
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest.into()));
    }
    Some(parts)
}

fn binding_end(s: &str) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if s[i..].starts_with("}}") => return Some(i),
            None => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    struct T(Vec<String>);
    impl Env for T {
        fn get(&mut self, n: &str) -> Option<Value> {
            match n {
                "hp" => Some(25.into()),
                "item.name" => Some("меч".into()),
                "f" => Some(0.1f32.into()),
                _ => {
                    self.report(format!("нет {n}"));
                    None
                }
            }
        }
        fn call(&mut self, n: &str, a: &[Value]) -> Option<Value> {
            (n == "join").then(|| a.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("+").into())
        }
        fn report(&mut self, m: String) {
            self.0.push(m)
        }
    }
    fn ev(s: &str) -> String {
        parse(s).unwrap().eval(&mut T(vec![])).to_string()
    }
    #[test]
    fn values() {
        assert_eq!(ev("hp < 30 && hp >= 25"), "true");
        assert_eq!(ev("!(hp == 25) || 'x'"), "true");
        assert_eq!(ev("join(item.name, 2, true, 'a\\'b')"), "меч+2+true+a'b");
        assert_eq!(ev("-1.5"), "-1.5");
        assert_eq!(ev("f"), "0.1");
        assert_eq!(ev("'1' == 1"), "false");
        let mut t = T(vec![]);
        assert_eq!(parse("'a' < 1").unwrap().eval(&mut t), Value::Null);
        assert_eq!(parse("!zz").unwrap().eval(&mut T(vec![])), Value::Null, "ошибка обрывает выражение");
        assert_eq!(ev("+5"), "5");
        assert_eq!(parse("zz").unwrap().eval(&mut t), Value::Null);
        assert_eq!(t.0.len(), 2);
    }
    #[test]
    fn errors() {
        for bad in ["", "a = b", "(a", "'x", "f(1", "a b", "a & b", &"(".repeat(100), &"!".repeat(100)] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn text_parts() {
        let parts = parse_text("a {{ '}}' }}b{{hp}}", |_| panic!()).unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[1], Part::Expr(Expr::Lit("}}".into())));
        assert!(parse_text("plain", |_| ()).is_none());
    }
}

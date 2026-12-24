//! Элементы форм: флажок, ползунок и текстовое поле.
use crate::dom::Elem;

#[derive(Clone, Debug)]
pub enum Control {
    Hidden,
    Check {
        on: bool,
        /// Игрок менял сам: атрибут `checked` больше не решает.
        dirty: bool,
    },
    Range {
        value: f64,
        dirty: bool,
    },
    Text(Field),
}

/// Ширина ручки ползунка.
pub const THUMB: f32 = 16.0;

#[derive(Clone, Debug, Default)]
pub struct Field {
    pub text: String,
    /// Каретка и другой конец выделения в байтах.
    pub caret: usize,
    pub anchor: usize,
    pub dirty: bool,
    pub password: bool,
    /// Насколько текст ушёл влево, чтобы каретка была видна.
    pub scroll: f32,
    /// Начало числа, которое модель ещё не приняла: пусто, `-` или `-.`.
    pub half_number: bool,
    /// Текст при фокусе или прошлом `change`.
    pub settled: String,
}

/// Число по правилам HTML: `-1.5e3`, но не `+1`, `1.` или ` 1`.
pub fn html_number(s: &str) -> Option<f64> {
    let b = s.strip_prefix('-').unwrap_or(s);
    let (mantissa, exp) = match b.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (b, None),
    };
    let digits = |d: &str| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit());
    let ok = match mantissa.split_once('.') {
        Some((w, f)) => (w.is_empty() || digits(w)) && digits(f),
        None => digits(mantissa),
    };
    let exp_ok = exp.is_none_or(|e| digits(e.strip_prefix(['-', '+']).unwrap_or(e)));
    (ok && exp_ok).then(|| s.parse().ok()).flatten().filter(|v: &f64| v.is_finite())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    /// 0 значит без шага.
    pub step: f64,
}

impl Range {
    pub fn of(e: &Elem) -> Range {
        let num = |n| e.attr(n).and_then(html_number);
        let min = num("min").unwrap_or(0.0);
        let step = match e.attr("step") {
            Some(s) if s.eq_ignore_ascii_case("any") => 0.0,
            Some(s) => html_number(s).filter(|v| *v > 0.0).unwrap_or(1.0),
            None => 1.0,
        };
        Range { min, max: num("max").unwrap_or(100.0).max(min), step }
    }
    pub fn fit(&self, v: f64) -> f64 {
        let v = if v.is_nan() { self.min } else { v.clamp(self.min, self.max) };
        if self.step <= 0.0 {
            return v;
        }
        let mut s = self.min + ((v - self.min) / self.step + 0.5).floor() * self.step;
        if s > self.max {
            s -= self.step;
        }
        // Шаг 0.1 даёт 0.3, а не 0.30000000000000004.
        let places = |v: f64| {
            let t = v.to_string();
            t.split_once('.').map_or(0, |p| p.1.len())
        };
        let places = places(self.step).max(places(self.min));
        if places > 15 { s } else { format!("{s:.places$}").parse().unwrap_or(s) }
    }
    pub fn start(&self, e: &Elem) -> f64 {
        self.fit(e.attr("value").and_then(html_number).unwrap_or(self.min + (self.max - self.min) * 0.5))
    }
    /// Шаг стрелкой; без шага это сотая часть.
    pub fn nudge(&self, v: f64, by: f64) -> f64 {
        let step = if self.step > 0.0 { self.step } else { (self.max - self.min) / 100.0 };
        self.fit(v + by * step)
    }
}

pub fn control_of(e: &Elem) -> Option<Control> {
    if &*e.tag != "input" {
        return None;
    }
    let kind = e.attr("type").unwrap_or("text").to_ascii_lowercase();
    Some(match kind.as_str() {
        "hidden" => Control::Hidden,
        "checkbox" => Control::Check { on: e.attr("checked").is_some(), dirty: false },
        "range" => Control::Range { value: Range::of(e).start(e), dirty: false },
        _ => {
            let mut f = Field { password: kind == "password", ..Field::default() };
            f.set(one_line(e.attr("value").unwrap_or("")));
            f.settled = f.text.clone();
            Control::Text(f)
        }
    })
}

pub fn one_line(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '\n' | '\r')).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Other,
}
fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Other
    }
}

/// Слово вокруг байта `at`.
pub fn word_at(text: &str, at: usize) -> (usize, usize) {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let here = text[at..].chars().next().or_else(|| text[..at].chars().next_back());
    let Some(k) = here.map(class) else { return (0, 0) };
    let end = text[at..].char_indices().find(|(_, c)| class(*c) != k).map_or(text.len(), |(i, _)| at + i);
    let start = text[..at].char_indices().rev().find(|(_, c)| class(*c) != k).map_or(0, |(i, c)| i + c.len_utf8());
    (start, end)
}

fn joins(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f | 0x1f3fb..=0x1f3ff)
}

pub fn next_char(t: &str, at: usize) -> usize {
    let mut chars = t[at..].char_indices();
    let mut glue = matches!(chars.next(), Some((_, '\u{200d}')));
    for (i, c) in chars {
        if !joins(c) && !glue {
            return at + i;
        }
        glue = c == '\u{200d}';
    }
    t.len()
}
pub fn prev_char(t: &str, at: usize) -> usize {
    let mut at = at;
    while let Some(c) = t[..at].chars().next_back() {
        at -= c.len_utf8();
        if !joins(c) && !t[..at].ends_with('\u{200d}') {
            break;
        }
    }
    at
}

impl Field {
    /// Новый текст от приложения: каретка в конце.
    pub fn set(&mut self, text: String) {
        self.caret = text.len();
        self.anchor = self.caret;
        self.text = text;
    }
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
    pub fn selected(&self) -> &str {
        let (a, b) = self.selection();
        &self.text[a..b]
    }
    /// Меняет выделение на текст.
    pub fn insert(&mut self, s: &str) -> bool {
        let (a, b) = self.selection();
        if a == b && s.is_empty() {
            return false;
        }
        self.text.replace_range(a..b, s);
        self.caret = a + s.len();
        self.anchor = self.caret;
        self.dirty = true;
        true
    }
    pub fn delete(&mut self, forward: bool) -> bool {
        if self.caret == self.anchor {
            self.anchor = if forward { next_char(&self.text, self.caret) } else { prev_char(&self.text, self.caret) };
        }
        self.insert("")
    }
    pub fn go(&mut self, to: usize, select: bool) {
        self.caret = to.min(self.text.len());
        if !select {
            self.anchor = self.caret;
        }
    }
    /// То, что видно: у пароля точка на каждый знак.
    pub fn shown(&self, bullet: char) -> String {
        if self.password { self.text.chars().map(|_| bullet).collect() } else { self.text.clone() }
    }
    /// Байт видимого текста для байта настоящего и обратно.
    pub fn to_shown(&self, at: usize, bullet: char) -> usize {
        if self.password { self.text[..at].chars().count() * bullet.len_utf8() } else { at }
    }
    pub fn from_shown(&self, at: usize, bullet: char) -> usize {
        if !self.password {
            return at;
        }
        self.text.char_indices().nth(at / bullet.len_utf8()).map_or(self.text.len(), |c| c.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_and_steps() {
        assert_eq!(html_number("-1.5e3"), Some(-1500.0));
        assert_eq!(html_number(".5"), Some(0.5));
        for bad in ["", "+1", "1.", " 1", "1e", "inf", "0x1"] {
            assert_eq!(html_number(bad), None, "{bad}");
        }
        let r = Range { min: 0.0, max: 1.0, step: 0.1 };
        assert_eq!(r.fit(0.31), 0.3);
        assert_eq!(r.fit(9.0), 1.0);
        assert_eq!(Range { min: 0.0, max: 10.0, step: 4.0 }.fit(10.0), 8.0);
        assert_eq!(r.nudge(0.3, 1.0), 0.4);
    }
    #[test]
    fn editing() {
        let mut f = Field::default();
        f.insert("привет мир");
        assert_eq!(word_at(&f.text, 3), (0, 12));
        f.go(12, false);
        f.go(0, true);
        assert_eq!(f.selected(), "привет");
        f.insert("э");
        assert_eq!(f.text, "э мир");
        assert!(f.delete(false));
        assert!(!f.delete(false));
        assert!(f.delete(true));
        assert_eq!(f.text, "мир");
        f.set("e\u{301}x👨‍👩".into());
        assert_eq!(next_char(&f.text, 0), 3);
        assert_eq!(prev_char(&f.text, f.text.len()), 4);
        f.password = true;
        assert_eq!(f.shown('•'), "••••••");
        assert_eq!(f.from_shown(f.to_shown(3, '•'), '•'), 3);
    }
}

/// Проверка полей по правилам HTML для `:required`, `:valid` и похожих.
impl Elem {
    fn kind(&self) -> String {
        self.attr("type").unwrap_or("").to_ascii_lowercase()
    }
    fn can_require(&self) -> bool {
        &*self.tag == "input" && !matches!(&*self.kind(), "range" | "hidden" | "submit" | "reset" | "button" | "image" | "color")
    }
    /// `:required` и `:optional`; `None` не для полей.
    pub fn required(&self) -> Option<bool> {
        matches!(&*self.tag, "input" | "button").then(|| self.can_require() && self.attr("required").is_some())
    }
    pub fn read_only(&self) -> bool {
        let texts = &*self.tag == "input"
            && !matches!(&*self.kind(), "range" | "hidden" | "submit" | "reset" | "button" | "image" | "color" | "checkbox" | "radio" | "file");
        !texts || self.disabled() || self.attr("readonly").is_some()
    }
    fn empty_text(&self) -> bool {
        match &self.control {
            Some(Control::Text(f)) => f.text.is_empty(),
            _ => self.attr("value").unwrap_or("").is_empty(),
        }
    }
    pub fn placeholder_shown(&self) -> bool {
        let kind = self.kind();
        let other = ["range", "hidden", "submit", "reset", "button", "image", "color", "checkbox", "radio", "file", "date", "datetime-local", "month", "week", "time"];
        &*self.tag == "input" && !other.contains(&&*kind) && self.attr("placeholder").is_some() && self.empty_text()
    }
    /// `None`: поле не проверяется.
    pub fn valid(&self) -> Option<bool> {
        let kind = self.kind();
        let checked = match &*self.tag {
            "input" => !matches!(&*kind, "hidden" | "reset" | "button"),
            "button" => !matches!(&*kind, "reset" | "button"),
            _ => false,
        };
        if !checked || self.disabled() || self.attr("readonly").is_some() {
            return None;
        }
        let missing = match &self.control {
            Some(Control::Check { on, .. }) => !on,
            _ => self.empty_text(),
        };
        Some(!(self.required() == Some(true) && missing))
    }
}

//! Инженерный калькулятор своей клавиатуры: набранное выражение и его значение. Вид рисует `softpanel`.
use crate::i18n::tr;

/// Дальше этого выражение не растёт.
const LONGEST: usize = 200;
/// Глубже скобки не вкладываются: у потока рисования небольшой стек.
const DEEPEST: usize = 64;

/// Что делает клавиша.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Put(&'static str),
    Back,
    Clear,
    Equals,
    Second,
    Angle,
}

#[derive(Clone, Debug, Default)]
pub struct Calc {
    /// Куски выражения: стирание убирает `sin(` целиком.
    parts: Vec<String>,
    pub second: bool,
    pub radians: bool,
    /// Последний ответ, его ставит `Ans`.
    ans: f64,
    /// Выражение только что посчитано: цифра начнёт новое, знак продолжит это.
    done: bool,
    error: Option<&'static str>,
}

impl Calc {
    pub fn text(&self) -> String {
        self.parts.concat()
    }
    fn value(&self) -> Result<f64, &'static str> {
        eval(&self.text(), self.radians, self.ans)
    }
    /// Строка под выражением. Пока оно не закончено, ошибка не показывается.
    pub fn result(&self) -> Result<String, &'static str> {
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.value().map(show).unwrap_or_default()),
        }
    }
    /// Целое число в шестнадцатеричном виде.
    pub fn hex(&self) -> Option<String> {
        let v = self.value().ok().filter(|v| v.fract() == 0.0 && (10.0..9e15).contains(&v.abs()))?;
        Some(format!("{}0x{:X}", if v < 0.0 { "-" } else { "" }, v.abs() as u64))
    }
    pub fn press(&mut self, press: Press) {
        let done = std::mem::take(&mut self.done);
        self.error = None;
        match press {
            Press::Put(part) => {
                let goes_on = part.starts_with(['+', '−', '×', '÷', '^', '!', '%']) || part == " mod ";
                if done && !goes_on {
                    self.parts.clear();
                }
                if self.parts.iter().map(String::len).sum::<usize>() < LONGEST {
                    self.parts.push(part.into());
                }
                self.second = false;
            }
            Press::Back => drop(self.parts.pop()),
            Press::Clear => self.parts.clear(),
            Press::Second => self.second = !self.second,
            Press::Angle => self.radians = !self.radians,
            Press::Equals if self.parts.is_empty() => {}
            Press::Equals => match self.value() {
                Ok(v) => {
                    // Дальше счёт идёт с тем, что на экране, а не с хвостом после двенадцатого знака.
                    let text = show(v);
                    self.ans = text.replace('−', "-").parse().unwrap_or(v);
                    // По одному знаку, чтобы и ответ можно было поправить.
                    self.parts = text.chars().map(String::from).collect();
                    self.done = true;
                }
                Err(e) => self.error = Some(e),
            },
        }
    }
}

/// Двенадцать значащих цифр: ошибки двоичных дробей в них не видны.
pub fn show(v: f64) -> String {
    let a = v.abs();
    if a < 1e-15 {
        return "0".into();
    }
    let text = if (1e-6..1e12).contains(&a) {
        let whole = a.log10().floor() as i32 + 1;
        let text = format!("{v:.*}", (12 - whole).clamp(0, 17) as usize);
        if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text }
    } else if a < 9e15 && v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        let text = format!("{v:.11e}");
        let (number, power) = text.split_once('e').unwrap_or((&text, "0"));
        format!("{}e{power}", number.trim_end_matches('0').trim_end_matches('.'))
    };
    text.replace('-', "−")
}

const NAMES: [&str; 15] = ["asin", "acos", "atan", "sinh", "cosh", "tanh", "sin", "cos", "tan", "ln", "lg", "log₂", "abs", "³√", "√"];

struct Reader<'a> {
    rest: &'a str,
    radians: bool,
    ans: f64,
    deep: usize,
}

/// Считает выражение. Незакрытые скобки в конце закрываются сами.
pub fn eval(text: &str, radians: bool, ans: f64) -> Result<f64, &'static str> {
    let mut r = Reader { rest: text, radians, ans, deep: 0 };
    let v = r.sum()?;
    r.skip();
    if !r.rest.is_empty() {
        return Err(broken());
    }
    finite(v)
}
fn broken() -> &'static str {
    tr("Выражение не закончено", "The expression is not finished")
}
fn undefined() -> &'static str {
    tr("Не определено", "Undefined")
}
fn finite(v: f64) -> Result<f64, &'static str> {
    if v.is_nan() {
        Err(undefined())
    } else if v.is_infinite() {
        Err(tr("Слишком большое число", "The number is too big"))
    } else {
        Ok(v)
    }
}

impl Reader<'_> {
    fn skip(&mut self) {
        self.rest = self.rest.trim_start();
    }
    fn take(&mut self, what: &str) -> bool {
        self.skip();
        let rest = self.rest.strip_prefix(what);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }
    fn sum(&mut self) -> Result<f64, &'static str> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return Err(tr("Слишком много скобок", "Too many brackets"));
        }
        let mut v = self.product()?.0;
        loop {
            let sign = if self.take("+") { 1.0 } else if self.take("−") { -1.0 } else { break };
            // 200 + 10% — это 220, как на обычном калькуляторе.
            v += match self.product()? {
                (part, true) => sign * v * part,
                (add, false) => sign * add,
            };
        }
        self.deep -= 1;
        Ok(v)
    }
    /// Значение и состоит ли произведение из одних процентов.
    fn product(&mut self) -> Result<(f64, bool), &'static str> {
        let (mut v, mut percent) = self.signed()?;
        loop {
            if self.take("×") {
                v *= self.signed()?.0;
            } else if self.take("÷") {
                let by = self.signed()?.0;
                if by == 0.0 {
                    return Err(tr("На ноль делить нельзя", "Cannot divide by zero"));
                }
                v /= by;
            } else if self.take("mod") {
                let by = self.signed()?.0;
                if by == 0.0 {
                    return Err(tr("На ноль делить нельзя", "Cannot divide by zero"));
                }
                v = v.rem_euclid(by);
            } else if self.starts_value() {
                // 2π и 3(4+5) — тоже умножение.
                v *= self.power()?.0;
            } else {
                return Ok((v, percent));
            }
            percent = false;
        }
    }
    fn starts_value(&mut self) -> bool {
        self.skip();
        let first = self.rest.chars().next();
        first.is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '(' | 'π' | 'e')) || self.rest.starts_with("Ans") || NAMES.iter().any(|n| self.rest.starts_with(n))
    }
    fn signed(&mut self) -> Result<(f64, bool), &'static str> {
        let mut minus = false;
        while self.take("−") {
            minus = !minus;
        }
        let (v, percent) = self.power()?;
        // −2² — это −4.
        Ok((if minus { -v } else { v }, percent))
    }
    fn power(&mut self) -> Result<(f64, bool), &'static str> {
        let (base, percent) = self.postfix()?;
        if self.take("^") {
            // Показатели читаются справа налево, поэтому каждый — новое вложение.
            self.deep += 1;
            if self.deep > DEEPEST {
                return Err(tr("Слишком много скобок", "Too many brackets"));
            }
            let up = self.signed()?.0;
            self.deep -= 1;
            return Ok((finite(base.powf(up))?, false));
        }
        Ok((base, percent))
    }
    fn postfix(&mut self) -> Result<(f64, bool), &'static str> {
        let (mut v, mut percent) = (self.value()?, false);
        loop {
            if self.take("!") {
                if v < 0.0 || v.fract() != 0.0 {
                    return Err(undefined());
                }
                v = finite((2..=v.min(200.0) as u32).fold(1.0, |a, i| a * f64::from(i)))?;
                percent = false;
            } else if self.take("%") {
                (v, percent) = (v / 100.0, true);
            } else {
                return Ok((v, percent));
            }
        }
    }
    fn value(&mut self) -> Result<f64, &'static str> {
        self.skip();
        if self.take("(") {
            let v = self.sum()?;
            return if self.take(")") || self.rest.is_empty() { Ok(v) } else { Err(broken()) };
        }
        if self.take("π") {
            return Ok(std::f64::consts::PI);
        }
        if self.take("Ans") {
            return Ok(self.ans);
        }
        if let Some(name) = NAMES.iter().find(|n| self.rest.starts_with(**n)) {
            self.rest = &self.rest[name.len()..];
            if !self.take("(") {
                return Err(broken());
            }
            let x = self.sum()?;
            if !self.take(")") && !self.rest.is_empty() {
                return Err(broken());
            }
            return self.call(name, x);
        }
        if self.take("e") {
            return Ok(std::f64::consts::E);
        }
        self.number()
    }
    fn number(&mut self) -> Result<f64, &'static str> {
        let text = self.rest;
        let digits = |from: usize| text[from..].bytes().take_while(u8::is_ascii_digit).count();
        let mut end = digits(0);
        if text[end..].starts_with('.') {
            end += 1 + digits(end + 1);
        }
        let mut number = text[..end].to_string();
        // Порядок бывает только у ответа: `1.5e20`, `2e−7`. Иначе «2e» — это два числа Эйлера.
        if let Some(power) = text[end..].strip_prefix('e').filter(|_| end > 0) {
            let minus = if power.starts_with('−') { '−'.len_utf8() } else { 0 };
            let from = end + 1 + minus;
            let count = digits(from);
            if count > 0 {
                number.push_str(if minus > 0 { "e-" } else { "e" });
                number.push_str(&text[from..from + count]);
                end = from + count;
            }
        }
        let v = number.parse().map_err(|_| broken())?;
        self.rest = &text[end..];
        // «1.2.3» — опечатка, а не 1.2 × 0.3.
        if self.rest.starts_with('.') { Err(broken()) } else { Ok(v) }
    }
    fn call(&self, name: &str, x: f64) -> Result<f64, &'static str> {
        let turn = if self.radians { x } else { x.to_radians() };
        let back = |v: f64| if self.radians { v } else { v.to_degrees() };
        // Синус 180° — ровно ноль, а не 1e−16.
        let clean = |v: f64| if v.abs() < 1e-15 { 0.0 } else { v };
        finite(match name {
            "sin" => clean(turn.sin()),
            "cos" => clean(turn.cos()),
            "tan" if clean(turn.cos()) == 0.0 => return Err(undefined()),
            "tan" => clean(turn.tan()),
            "asin" => back(x.asin()),
            "acos" => back(x.acos()),
            "atan" => back(x.atan()),
            "sinh" => x.sinh(),
            "cosh" => x.cosh(),
            "tanh" => x.tanh(),
            "ln" | "lg" | "log₂" if x <= 0.0 => return Err(undefined()),
            "ln" => x.ln(),
            "lg" => x.log10(),
            "log₂" => x.log2(),
            "abs" => x.abs(),
            "³√" => x.cbrt(),
            _ => x.sqrt(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deg(text: &str) -> String {
        eval(text, false, 7.0).map_or_else(|e| format!("! {e}"), show)
    }

    #[test]
    fn expressions_are_counted_as_on_paper() {
        for (text, want) in [
            ("2+2×2", "6"),
            ("(2+2)×2", "8"),
            ("−2^2", "−4"),
            ("2^3^2", "512"),
            ("2^−1", "0.5"),
            ("0.1+0.2", "0.3"),
            ("10÷4", "2.5"),
            ("1÷3", "0.333333333333"),
            ("5−−3", "8"),
            ("200+10%", "220"),
            ("200−10%", "180"),
            ("200×10%", "20"),
            ("5!", "120"),
            ("3!!", "720"),
            ("17 mod 5", "2"),
            ("−1 mod 5", "4"),
            ("sin(30)", "0.5"),
            ("sin(180)", "0"),
            ("cos(60", "0.5"),
            ("atan(1)", "45"),
            ("√(2)^2", "2"),
            ("³√(27)", "3"),
            ("lg(1000)", "3"),
            ("log₂(1024)", "10"),
            ("ln(e)", "1"),
            ("2π", "6.28318530718"),
            ("3(4+5)", "27"),
            ("2√(9)", "6"),
            ("Ans+1", "8"),
            ("2e", "5.43656365692"),
            ("1.5e20×2", "3e20"),
            ("2e−7×5", "0.000001"),
            ("2^40", "1099511627776"),
            ("999999999999+1", "1000000000000"),
            ("0.000001", "0.000001"),
            ("1÷3000000000", "3.33333333333e−10"),
        ] {
            assert_eq!(deg(text), want, "{text}");
        }
        assert_eq!(show(eval("sin(π÷2)", true, 0.0).unwrap()), "1");
        for bad in ["", "2+", "1÷0", "5 mod 0", "tan(90)", "√(−1)", "ln(0)", "(−1)!", "2.5!", "200!", ")", "sin", ".", "10^999", "asin(2)", "1..2", "1.2.3"] {
            assert!(eval(bad, false, 0.0).is_err(), "{bad}");
        }
        // Глубокая вложенность даёт ошибку, а не переполняет стек.
        assert!(eval(&"(".repeat(5000), false, 0.0).is_err() && eval(&"2^".repeat(5000), false, 0.0).is_err());
    }

    #[test]
    fn keys_build_and_continue_the_expression() {
        let mut c = Calc::default();
        let mut put = |c: &mut Calc, all: &[&'static str]| all.iter().for_each(|p| c.press(Press::Put(p)));
        put(&mut c, &["2", "5", "5", "+", "sin("]);
        assert_eq!((c.text().as_str(), c.result()), ("255+sin(", Ok(String::new())));
        c.press(Press::Equals);
        assert!(c.result().is_err());
        c.press(Press::Back);
        c.press(Press::Back);
        assert_eq!((c.text().as_str(), c.result(), c.hex().as_deref()), ("255", Ok("255".into()), Some("0xFF")));
        // Знак продолжает ответ, цифра начинает заново.
        put(&mut c, &["×", "2"]);
        c.press(Press::Equals);
        assert_eq!(c.text(), "510");
        put(&mut c, &["−", "1", "0"]);
        c.press(Press::Equals);
        assert_eq!(c.text(), "500");
        put(&mut c, &["7", "+", "Ans"]);
        assert_eq!((c.text().as_str(), c.result()), ("7+Ans", Ok("507".into())));
        c.press(Press::Clear);
        put(&mut c, &["1", "÷", "8", "0", "0", "0", "0", "0", "0", "0", "0"]);
        c.press(Press::Equals);
        put(&mut c, &["×", "2"]);
        assert_eq!((c.text().as_str(), c.result()), ("1.25e−9×2", Ok("2.5e−9".into())));
    }
}

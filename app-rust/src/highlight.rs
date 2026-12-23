//! Подсветка командной строки Bash (Catppuccin Mocha). Разбирает синтаксис
//! ровно настолько, насколько нужно для цветов: незаконченный ввод не ошибка.

const COMMAND: u32 = 0xa6e3a1;
const UNKNOWN: u32 = 0xf38ba8;
const KEYWORD: u32 = 0xcba6f7;
const OPERATOR: u32 = 0xcba6f7;
const REDIRECT: u32 = 0x94e2d5;
const VARIABLE: u32 = 0x89dceb;
const STRING: u32 = 0xf9e2af;
const ESCAPE: u32 = 0xf5c2e7;
const OPTION: u32 = 0xfab387;
const PATH: u32 = 0x89b4fa;
const COMMENT: u32 = 0x7f849c;

/// Глубже этого вложенные `$(…)` не разбираются: вставка из скобок не должна исчерпать стек.
const MAX_DEPTH: u8 = 32;

/// После них следующим словом идёт ещё одна команда.
const RUNNERS: &[&str] = &["builtin", "command", "env", "exec", "nice", "nohup", "sudo", "time", "xargs"];

/// Цвет для каждого символа строки; `None` оставляет обычный.
pub(crate) fn highlight(line: &str, known: &dyn Fn(&str) -> bool) -> Vec<Option<u32>> {
    let text: Vec<char> = line.chars().collect();
    let out = vec![None; text.len()];
    let mut lexer = Lexer::new(text, out, known);
    lexer.list(None);
    lexer.out
}

/// Слова недописанной команды в конце строки; последнее ещё набирается.
/// `None`, если строка кончается не словом или его раскроет только Bash.
pub(crate) fn unfinished(line: &str) -> Option<Vec<String>> {
    let text: Vec<char> = line.chars().collect();
    let out = vec![None; text.len()];
    let mut lexer = Lexer::new(text, out, &|_| true);
    lexer.list(None);
    lexer.unfinished.flatten()
}

#[derive(Clone, Copy, PartialEq)]
enum Want {
    Command,
    /// Команда после `env`, `command` и подобных.
    Runner,
    Args,
    /// Имя после `for`, `case`, `select`, `function`.
    Name,
    /// Шаблон ветки `case`.
    Pattern,
}

struct Word {
    start: usize,
    /// Символы вне кавычек и подстановок: их цвет зависит от роли слова.
    plain: Vec<usize>,
    /// Текст без кавычек; `None`, если его узнает только Bash.
    literal: Option<String>,
}

struct Lexer<'a> {
    text: Vec<char>,
    out: Vec<Option<u32>>,
    at: usize,
    depth: u8,
    backtick: bool,
    heredocs: Vec<(String, bool)>,
    known: &'a dyn Fn(&str) -> bool,
    /// Слова текущей команды.
    command: Vec<String>,
    /// Команда, на слове которой кончилась строка. Самая вложенная заканчивается первой.
    unfinished: Option<Option<Vec<String>>>,
}

fn is_name(text: &str) -> bool {
    !text.starts_with(|c: char| c.is_ascii_digit())
        && !text.is_empty()
        && text.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Длина `NAME=`, `NAME+=` или `NAME[i]=` в начале слова.
fn assignment(raw: &str) -> Option<usize> {
    let left = raw[..raw.find('=')?].trim_end_matches('+');
    let name = left.split_once('[').map_or(left, |(name, index)| if index.ends_with(']') { name } else { "" });
    is_name(name).then(|| raw[..=raw.find('=').unwrap()].chars().count())
}

impl<'a> Lexer<'a> {
    fn new(text: Vec<char>, out: Vec<Option<u32>>, known: &'a dyn Fn(&str) -> bool) -> Self {
        Self {
            text,
            out,
            at: 0,
            depth: 0,
            backtick: false,
            heredocs: Vec::new(),
            known,
            command: Vec::new(),
            unfinished: None,
        }
    }

    /// Запоминает слово команды для подсказок.
    fn remember(&mut self, word: &Word, raw: &str) {
        self.command.push(word.literal.clone().unwrap_or_default());
        if self.at == self.text.len() && self.unfinished.is_none() {
            let plain = word.literal.as_deref() == Some(raw);
            self.unfinished = Some(plain.then(|| self.command.clone()));
        }
    }

    fn peek(&self) -> Option<char> {
        self.text.get(self.at).copied()
    }

    fn next_is(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(i, c)| self.text.get(self.at + i) == Some(&c))
    }

    fn paint(&mut self, count: usize, color: u32) {
        let end = (self.at + count).min(self.text.len());
        self.out[self.at..end].fill(Some(color));
        self.at = end;
    }

    fn blanks(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.at += 1;
        }
    }

    /// Разбирает вложенную часть; при слишком большой глубине оставляет остаток без цвета.
    fn nested(&mut self, f: impl FnOnce(&mut Self)) {
        if self.depth == MAX_DEPTH {
            self.at = self.text.len();
            return;
        }
        self.depth += 1;
        let outer = std::mem::take(&mut self.command);
        f(self);
        self.command = outer;
        self.depth -= 1;
    }

    /// Список команд до `end` (сам `end` не съедается) или до конца строки.
    fn list(&mut self, end: Option<char>) {
        let mut want = Want::Command;
        let mut cases = 0usize;
        let mut in_case = false;
        while let Some(c) = self.peek() {
            if end == Some(c) && want != Want::Pattern {
                return;
            }
            let from = self.at;
            match c {
                '\n' => {
                    self.at += 1;
                    self.heredoc_bodies();
                    if want != Want::Pattern {
                        want = Want::Command;
                    }
                }
                c if c.is_whitespace() => self.at += 1,
                '#' => {
                    let len = self.text[self.at..].iter().take_while(|&&c| c != '\n').count();
                    self.paint(len, COMMENT);
                }
                '&' if self.next_is("&>") => {
                    self.paint(1, REDIRECT);
                    self.redirect();
                }
                ';' | '|' | '&' => {
                    let op = [";;&", ";;", ";&", "||", "|&", "&&"].into_iter().find(|op| self.next_is(op));
                    self.paint(op.map_or(1, str::len), OPERATOR);
                    want = match op {
                        Some(";;&" | ";;" | ";&") if cases > 0 => Want::Pattern,
                        None if c == '|' && want == Want::Pattern => want,
                        _ => Want::Command,
                    };
                }
                '<' | '>' => self.redirect(),
                '(' if want == Want::Command && self.next_is("((") => {
                    self.arithmetic();
                    want = Want::Args;
                }
                '(' => {
                    self.paint(1, OPERATOR);
                    if want != Want::Pattern {
                        self.nested(|l| l.list(Some(')')));
                        self.close(')');
                        want = Want::Args;
                    }
                }
                ')' => {
                    self.paint(1, OPERATOR);
                    want = Want::Command;
                }
                _ => want = self.role(want, &mut cases, &mut in_case),
            }
            if self.at == from {
                self.at += 1;
            }
        }
    }

    fn close(&mut self, c: char) {
        if self.peek() == Some(c) {
            self.paint(1, OPERATOR);
        }
    }

    /// Читает слово и красит его по месту в команде. Возвращает, чего ждать дальше.
    fn role(&mut self, want: Want, cases: &mut usize, in_case: &mut bool) -> Want {
        // Номер дескриптора перед перенаправлением: `2>&1`.
        let digits = self.text[self.at..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && matches!(self.text.get(self.at + digits), Some('<' | '>')) {
            self.paint(digits, REDIRECT);
            self.redirect();
            return want;
        }
        let word = self.word();
        let raw: String = self.text[word.start..self.at].iter().collect();
        match want {
            Want::Command | Want::Runner => {
                if let Some(len) = assignment(&raw) {
                    self.fill(&word, len, VARIABLE);
                    if raw.ends_with('=') && self.peek() == Some('(') {
                        self.array();
                    }
                    return want;
                }
                if want == Want::Runner && raw.starts_with('-') {
                    self.argument(&word, &raw);
                    return Want::Args;
                }
                if want == Want::Command {
                    let next = match raw.as_str() {
                        "if" | "then" | "elif" | "else" | "while" | "until" | "do" | "!" | "time" | "{" | "coproc" => {
                            Some(Want::Command)
                        }
                        "for" | "select" | "case" | "function" => {
                            *in_case = raw == "case";
                            Some(Want::Name)
                        }
                        "fi" | "done" | "}" => Some(Want::Args),
                        "esac" => {
                            *cases = cases.saturating_sub(1);
                            Some(Want::Args)
                        }
                        "[[" => {
                            self.fill(&word, usize::MAX, KEYWORD);
                            self.test();
                            return Want::Args;
                        }
                        _ => None,
                    };
                    if let Some(next) = next {
                        self.fill(&word, usize::MAX, KEYWORD);
                        return next;
                    }
                    if self.next_is("()") {
                        self.fill(&word, usize::MAX, COMMAND);
                        self.paint(2, OPERATOR);
                        return Want::Command;
                    }
                }
                self.command.clear();
                self.remember(&word, &raw);
                // Путь, шаблон и подстановку проверить нельзя: их раскроет Bash.
                let bad = word
                    .literal
                    .as_deref()
                    .is_some_and(|name| !name.contains(['/', '~', '*', '?', '[', '{']) && !(self.known)(name));
                self.fill(&word, usize::MAX, if bad { UNKNOWN } else { COMMAND });
                if RUNNERS.contains(&raw.as_str()) { Want::Runner } else { Want::Args }
            }
            Want::Name => match raw.as_str() {
                "in" => {
                    self.fill(&word, usize::MAX, KEYWORD);
                    if std::mem::take(in_case) {
                        *cases += 1;
                        Want::Pattern
                    } else {
                        Want::Args
                    }
                }
                "do" | "{" => {
                    self.fill(&word, usize::MAX, KEYWORD);
                    Want::Command
                }
                _ => {
                    if self.next_is("()") {
                        self.paint(2, OPERATOR);
                    }
                    Want::Name
                }
            },
            Want::Pattern if raw == "esac" => {
                self.fill(&word, usize::MAX, KEYWORD);
                *cases = cases.saturating_sub(1);
                Want::Args
            }
            Want::Pattern => want,
            Want::Args => {
                self.remember(&word, &raw);
                self.argument(&word, &raw);
                want
            }
        }
    }

    /// Красит символы слова вне кавычек среди первых `len`.
    fn fill(&mut self, word: &Word, len: usize, color: u32) {
        let end = word.start.saturating_add(len);
        for &i in word.plain.iter().take_while(|&&i| i < end) {
            self.out[i] = Some(color);
        }
    }

    fn argument(&mut self, word: &Word, raw: &str) {
        if raw.len() > 1 && raw.starts_with(['-', '+']) {
            let name = raw.chars().take_while(|&c| c != '=').count();
            self.fill(word, name, OPTION);
        } else if raw.starts_with('~') || raw.contains('/') {
            self.fill(word, usize::MAX, PATH);
        }
    }

    fn word(&mut self) -> Word {
        let mut word = Word { start: self.at, plain: Vec::new(), literal: Some(String::new()) };
        while let Some(c) = self.peek() {
            let from = self.at;
            match c {
                '\\' => {
                    if let (Some(text), Some(&next)) = (&mut word.literal, self.text.get(self.at + 1)) {
                        text.push(next);
                    }
                    self.paint(2, ESCAPE);
                }
                '\'' => {
                    let len = self.text[self.at + 1..].iter().take_while(|&&c| c != '\'').count();
                    if let Some(text) = &mut word.literal {
                        text.extend(&self.text[from + 1..from + 1 + len]);
                    }
                    self.paint(len + 2, STRING);
                }
                '"' => {
                    if self.double_quoted() {
                        word.literal = None;
                    } else if let Some(text) = &mut word.literal {
                        text.extend(self.text[from + 1..self.at].iter().filter(|&&c| c != '"' && c != '\\'));
                    }
                }
                '$' => {
                    if !self.dollar(false) {
                        word.plain.push(self.at);
                        self.at += 1;
                    }
                    word.literal = None;
                }
                '`' if !self.backtick => {
                    self.backquoted();
                    word.literal = None;
                }
                // Расширенный шаблон `@(a|b)`.
                '(' if self.at > word.start && "?*+@!".contains(self.text[self.at - 1]) => {
                    let mut open = 0usize;
                    while let Some(c) = self.peek() {
                        open = if c == '(' { open + 1 } else { open - usize::from(c == ')') };
                        word.plain.push(self.at);
                        self.at += 1;
                        if open == 0 {
                            break;
                        }
                    }
                    word.literal = None;
                }
                '`' | ';' | '|' | '&' | '<' | '>' | '(' | ')' => break,
                c if c.is_whitespace() => break,
                c => {
                    if let Some(text) = &mut word.literal {
                        text.push(c);
                    }
                    word.plain.push(self.at);
                    self.at += 1;
                }
            }
        }
        word
    }

    /// `"…"`; возвращает, есть ли внутри подстановки.
    fn double_quoted(&mut self) -> bool {
        let mut dynamic = false;
        self.paint(1, STRING);
        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    self.paint(1, STRING);
                    break;
                }
                '\\' => self.paint(2, ESCAPE),
                '$' => {
                    dynamic = true;
                    if !self.dollar(true) {
                        self.paint(1, STRING);
                    }
                }
                '`' if !self.backtick => {
                    dynamic = true;
                    self.backquoted();
                }
                _ => self.paint(1, STRING),
            }
        }
        dynamic
    }

    fn backquoted(&mut self) {
        self.paint(1, OPERATOR);
        self.backtick = true;
        self.nested(|l| l.list(Some('`')));
        self.backtick = false;
        self.close('`');
    }

    /// Подстановка после `$`. `false`: это просто знак доллара, позиция не изменилась.
    fn dollar(&mut self, quoted: bool) -> bool {
        match self.text.get(self.at + 1) {
            Some('(') if self.next_is("$((") => {
                self.paint(1, OPERATOR);
                self.arithmetic();
            }
            Some('(') => {
                self.paint(2, OPERATOR);
                self.nested(|l| l.list(Some(')')));
                self.close(')');
            }
            Some('{') => {
                self.paint(2, VARIABLE);
                self.nested(|l| {
                    while let Some(c) = l.peek() {
                        match c {
                            '}' => {
                                l.paint(1, VARIABLE);
                                break;
                            }
                            '\\' => l.paint(2, ESCAPE),
                            '"' => {
                                l.double_quoted();
                            }
                            '$' if l.dollar(quoted) => {}
                            _ => l.paint(1, VARIABLE),
                        }
                    }
                });
            }
            Some('\'') if !quoted => {
                self.paint(2, STRING);
                while let Some(c) = self.peek() {
                    if c == '\\' {
                        self.paint(2, ESCAPE);
                        continue;
                    }
                    self.paint(1, STRING);
                    if c == '\'' {
                        break;
                    }
                }
            }
            Some('"') if !quoted => {
                self.paint(1, STRING);
                self.double_quoted();
            }
            Some(&c) if c == '_' || c.is_ascii_alphabetic() => {
                let name = self.text[self.at + 1..].iter();
                let len = name.take_while(|&&c| c == '_' || c.is_ascii_alphanumeric()).count();
                self.paint(1 + len, VARIABLE);
            }
            Some(&c) if c.is_ascii_digit() || "?$!#*@-".contains(c) => self.paint(2, VARIABLE),
            _ => return false,
        }
        true
    }

    /// `((…))`, стоя на первой скобке.
    fn arithmetic(&mut self) {
        self.paint(2, OPERATOR);
        self.nested(|l| {
            let mut open = 0usize;
            while let Some(c) = l.peek() {
                match c {
                    ')' if open == 0 => {
                        l.paint(if l.next_is("))") { 2 } else { 1 }, OPERATOR);
                        break;
                    }
                    '$' if l.dollar(false) => continue,
                    '(' => open += 1,
                    ')' => open -= 1,
                    _ => {}
                }
                l.at += 1;
            }
        });
    }

    /// Элементы `name=( … )`.
    fn array(&mut self) {
        self.paint(1, OPERATOR);
        while let Some(c) = self.peek() {
            if c == ')' {
                self.paint(1, OPERATOR);
                break;
            }
            let word = self.word();
            if self.at == word.start {
                self.at += 1;
                continue;
            }
            let raw: String = self.text[word.start..self.at].iter().collect();
            self.argument(&word, &raw);
        }
    }

    /// Условие до `]]`.
    fn test(&mut self) {
        while let Some(c) = self.peek() {
            match c {
                c if c.is_whitespace() => self.at += 1,
                '(' | ')' | '<' | '>' | '|' | '&' | '!' => self.paint(1, OPERATOR),
                ';' => break,
                _ => {
                    let word = self.word();
                    if self.at == word.start {
                        self.at += 1;
                        continue;
                    }
                    let raw: String = self.text[word.start..self.at].iter().collect();
                    if raw == "]]" {
                        self.fill(&word, usize::MAX, KEYWORD);
                        break;
                    }
                    self.argument(&word, &raw);
                }
            }
        }
    }

    /// `<`, `>` и всё, что с них начинается, вместе с целью.
    fn redirect(&mut self) {
        if self.next_is("<(") || self.next_is(">(") {
            self.paint(2, OPERATOR);
            self.nested(|l| l.list(Some(')')));
            self.close(')');
            return;
        }
        let forms = ["<<<", "<<-", "<<", "<&", "<>", ">>", ">&", ">|", "<", ">"];
        let form = forms.into_iter().find(|form| self.next_is(form)).unwrap_or("");
        self.paint(form.len(), REDIRECT);
        if form.ends_with('&') {
            let target = self.text[self.at..].iter().take_while(|c| c.is_ascii_digit() || **c == '-').count();
            if target > 0 {
                self.paint(target, REDIRECT);
                return;
            }
        }
        self.blanks();
        let word = self.word();
        if matches!(form, "<<" | "<<-") {
            let raw: String = self.text[word.start..self.at].iter().collect();
            self.fill(&word, usize::MAX, STRING);
            if !raw.is_empty() {
                self.heredocs.push((word.literal.unwrap_or(raw), form == "<<-"));
            }
        } else if form != "<<<" {
            self.fill(&word, usize::MAX, PATH);
        }
    }

    /// Тексты `<<EOF`, которые начинаются после перевода строки.
    fn heredoc_bodies(&mut self) {
        for (end, tabs) in std::mem::take(&mut self.heredocs) {
            while self.at < self.text.len() {
                let len = self.text[self.at..].iter().take_while(|&&c| c != '\n').count();
                let line: String = self.text[self.at..self.at + len].iter().collect();
                self.paint(len, STRING);
                self.at = (self.at + 1).min(self.text.len());
                if (if tabs { line.trim_start_matches('\t') } else { &line }) == end {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Буква на символ: C команда, x неизвестная, k слово или оператор, r перенаправление,
    /// v переменная, s строка, e экранирование, o опция, p путь, c комментарий.
    fn map(line: &str) -> String {
        let known = |name: &str| "ls grep make tee echo cat find rm wc true env foo git".split(' ').any(|k| k == name);
        let letter = |color| match color {
            None => '.',
            Some(COMMAND) => 'C',
            Some(UNKNOWN) => 'x',
            Some(KEYWORD) => 'k',
            Some(REDIRECT) => 'r',
            Some(VARIABLE) => 'v',
            Some(STRING) => 's',
            Some(ESCAPE) => 'e',
            Some(OPTION) => 'o',
            Some(PATH) => 'p',
            Some(COMMENT) => 'c',
            Some(_) => '?',
        };
        highlight(line, &known).into_iter().map(letter).collect()
    }

    #[test]
    fn colours_bash_syntax() {
        let mut wrong = String::new();
        for (line, want) in [
            ("ls -la \"test\" | grep a", "CC.ooo.ssssss.k.CCCC.."),
            ("lss -l", "xxx.oo"),
            ("make 2>&1 | tee log", "CCCC.rrrr.k.CCC...."),
            ("make &>out all", "CCCC.rrppp...."),
            ("FOO=1 make all", "vvvv..CCCC...."),
            ("a=(x -y) ls", "vvk..ook.CC"),
            ("if true; then ls; fi", "kk.CCCCk.kkkk.CCk.kk"),
            ("for i in a b; do rm $i; done", "kkk...kk....k.kk.CC.vvk.kkkk"),
            ("case $x in a|b) ls;; esac", "kkkk.vv.kk..k.k.CCkk.kkkk"),
            ("echo \"a\\\"b\" c -x", "CCCC.sseess...oo"),
            ("echo it\\'s ok -x", "CCCC...ee.....oo"),
            ("echo $HOME # note -x", "CCCC.vvvvv.ccccccccc"),
            ("echo a#b", "CCCC...."),
            ("x=$(ls -l | wc)", "vvkkCC.oo.k.CCk"),
            ("echo \"n $(ls \"q\") ${a:-$b}\"", "CCCC.ssskkCC.sssksvvvvvvvvs"),
            ("echo `ls -l` b", "CCCC.kCC.ook.."),
            ("cat a >> ~/b", "CCC...rr.ppp"),
            ("cat <(ls)", "CCC.kkCCk"),
            ("find . -name '*.rs' -exec rm {} \\;", "CCCC...ooooo.ssssss.ooooo.......ee"),
            ("[[ -f /a && $x ]] && ls", "kk.oo.pp.kk.vv.kk.kk.CC"),
            ("((i+1)); ls", "kk...kkk.CC"),
            ("echo $((1+(2)))a", "CCCC.kkk.....kk."),
            ("foo() { ls; }", "CCCkk.k.CCk.k"),
            ("env A=1 lss", "CCC.vv..xxx"),
            ("./run.sh; $CMD x; ~/a", "CCCCCCCCk.vvvv..k.CCC"),
            ("git --dir=/a", "CCC.ooooo..."),
            ("cat <<EOF\nls\nEOF\nls", "CCC.rrsss.ss.sss.CC"),
            ("echo 'a\nb' c", "CCCC.sssss.."),
        ] {
            let got = map(line);
            if got != want {
                wrong.push_str(&format!("\n{line}\n{got} вышло\n{want} ожидалось"));
            }
        }
        assert!(wrong.is_empty(), "{wrong}");
    }

    #[test]
    fn unfinished_input_never_hangs_or_panics() {
        let pieces = [
            "\"", "'", "`", "$", "$(", "${", "$((", "((", "(", ")", "}", "{", "[[", "]]", "\\", "<<", "<(", "&>", "a=(", "@(", ";;", "|",
            "\n", " ", "case x in", "esac", "#", "2>", "я", "a", "$'", "=",
        ];
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    for line in [format!("{a}{b}{c}"), format!("{a} {b} {c}")] {
                        assert_eq!(highlight(&line, &|_| true).len(), line.chars().count());
                    }
                }
            }
            highlight(&a.repeat(5000), &|_| true);
        }
    }
}

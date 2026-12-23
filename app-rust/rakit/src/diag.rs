//! Сообщения разбора: файл, строка, столбец и текст.
use std::fmt;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: Arc<str>,
    pub pos: Pos,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.severity {
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        write!(f, "{kind}: {}:{}:{}: {}", self.file, self.pos.line, self.pos.col, self.message)
    }
}

/// Собирает сообщения одного файла.
pub struct Log<'a> {
    pub file: Arc<str>,
    pub out: &'a mut Vec<Diagnostic>,
}

impl Log<'_> {
    pub fn warn(&mut self, pos: Pos, message: impl Into<String>) {
        self.push(Severity::Warning, pos, message.into());
    }
    pub fn error(&mut self, pos: Pos, message: impl Into<String>) {
        self.push(Severity::Error, pos, message.into());
    }
    fn push(&mut self, severity: Severity, pos: Pos, message: String) {
        self.out.push(Diagnostic { severity, file: self.file.clone(), pos, message });
    }
}

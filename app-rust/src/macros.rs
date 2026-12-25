//! Общий с MacroStore файл. Храним исходные шаги, раскрываем цепочки только при запуске.
use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};

type Extra = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Book {
    #[serde(rename = "macros")]
    pub items: Vec<Button>,
    #[serde(default = "snippets")]
    pub snippets: Vec<Snippet>,
    #[serde(flatten)]
    extra: Extra,
    #[serde(skip)]
    source: Option<Arc<str>>,
}

/// Как кнопка запускает макрос.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Once,
    /// Повторяется, пока держат палец.
    Hold,
    /// Повторяется до следующего касания.
    Loop,
}
impl Mode {
    fn is_once(&self) -> bool {
        *self == Mode::Once
    }
    /// Незнакомое значение не должно мешать прочесть весь файл.
    fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(d)?.as_str() {
            Some("hold") => Mode::Hold,
            Some("loop") => Mode::Loop,
            _ => Mode::Once,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Button {
    #[serde(default = "new_id")]
    pub id: String,
    #[serde(rename = "label")]
    pub name: String,
    #[serde(default = "once")]
    pub repeat: u32,
    #[serde(default, deserialize_with = "Mode::read", skip_serializing_if = "Mode::is_once")]
    pub mode: Mode,
    pub steps: Vec<Value>,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
    #[serde(default = "yes")]
    pub enter: bool,
    #[serde(flatten)]
    extra: Extra,
}

fn once() -> u32 {
    1
}
fn yes() -> bool {
    true
}
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!(
        "rust-{}-{}",
        crate::now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
impl Button {
    pub fn new() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            repeat: 1,
            mode: Mode::Once,
            steps: vec![],
            extra: Extra::new(),
        }
    }
}
impl Snippet {
    pub fn new(name: String, text: String, enter: bool) -> Self {
        Self {
            name,
            text,
            enter,
            extra: Extra::new(),
        }
    }
}
fn snippets() -> Vec<Snippet> {
    [
        (tr("Список файлов", "List files"), "ls -la"),
        (tr("В домашнюю папку", "Go to home folder"), "cd ~"),
        (tr("Очистить экран", "Clear the screen"), "clear"),
        (tr("Обновить пакеты", "Update packages"), "pkg update && pkg upgrade -y"),
        ("git status", "git status"),
        ("git pull", "git pull"),
        (tr("Место на диске", "Disk space"), "df -h"),
        (tr("Память", "Memory"), "free -h"),
        (tr("Мои IP-адреса", "My IP addresses"), "ip -brief addr"),
        (tr("Проверка сети", "Check the network"), "ping -c 3 1.1.1.1"),
    ]
    .into_iter()
    .map(|(n, t)| Snippet::new(n.into(), t.into(), true))
    .collect()
}
impl Default for Book {
    fn default() -> Self {
        let items = ["C", "D", "Z", "L", "ESC", "TAB"]
            .into_iter()
            .map(|k| {
                let mut b = Button::new();
                b.id = format!("preset-{k}");
                if k.len() == 1 {
                    b.name = format!("Ctrl+{k}");
                    b.steps.push(json!({"t":"combo","mods":"CTRL","k":k}));
                } else {
                    b.name = if k == "ESC" { "Esc" } else { "Tab" }.into();
                    b.steps.push(json!({"t":"key","k":k,"a":"tap"}));
                }
                b
            })
            .collect();
        Self {
            items,
            snippets: snippets(),
            source: None,
            extra: Extra::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacroStep {
    Text(String),
    Key(String),
    DelayMs(u64),
    Clipboard,
    /// Дождаться, пока оболочка снова примет команду.
    Prompt,
}

fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Book {
    /// Кнопки для окон программ. Пока файла нет, в нём обычные сочетания.
    pub fn load_windows(path: &Path) -> io::Result<Self> {
        if read(path)?.is_some() {
            return Self::load(path);
        }
        let key = |name: &str, mods: &str, key: &str| {
            let mut button = Button::new();
            button.name = name.into();
            button.steps = vec![json!({"t": "key", "k": key, "mods": mods})];
            button
        };
        let mut phone = Button::new();
        phone.name = tr("Буфер телефона", "Phone clipboard").into();
        phone.steps = vec![json!({"t": "clip"})];
        Ok(Self {
            items: vec![
                key(tr("Копировать", "Copy"), "CTRL", "C"),
                key(tr("Вставить", "Paste"), "CTRL", "V"),
                key(tr("Вырезать", "Cut"), "CTRL", "X"),
                key(tr("Выделить всё", "Select all"), "CTRL", "A"),
                key(tr("Отменить", "Undo"), "CTRL", "Z"),
                key(tr("Повторить", "Redo"), "CTRL+SHIFT", "Z"),
                key(tr("Сохранить", "Save"), "CTRL", "S"),
                key(tr("Найти", "Find"), "CTRL", "F"),
                phone,
                key(tr("Выйти", "Quit"), "CTRL", "Q"),
            ],
            ..Self::default()
        })
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let Some(raw) = read(path)? else {
            return Ok(Self::default());
        };
        let mut book: Self = serde_json::from_str(&raw)?;
        book.source = Some(raw.into());
        Ok(book)
    }
    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        let body = serde_json::to_string_pretty(self)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", new_id()));
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = (|| {
            output.write_all(body.as_bytes())?;
            output.sync_all()?;
            if read(path)?.as_deref() != self.source.as_deref() {
                return Err(io::Error::other(
                    tr("Файл изменился. Откройте редактор заново.", "The file has changed. Open the editor again."),
                ));
            }
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result?;
        self.source = Some(body.into());
        Ok(())
    }

    pub fn play(&self, index: usize, mut emit: impl FnMut(MacroStep) -> bool) -> bool {
        self.visit(index, &mut Vec::new(), &mut emit)
    }

    fn visit(&self, index: usize, stack: &mut Vec<usize>, emit: &mut impl FnMut(MacroStep) -> bool) -> bool {
        let Some(button) = self.items.get(index) else {
            return false;
        };
        if stack.len() > DEPTH || stack.contains(&index) {
            return false;
        }
        stack.push(index);
        let mut held = Vec::new();
        let done = (0..button.repeat.clamp(1, MAX_REPEAT)).all(|_| self.run(&button.steps, 0, &mut held, stack, emit));
        stack.pop();
        done
    }

    fn run<'a>(
        &'a self, steps: &'a [Value], depth: usize, held: &mut Vec<&'a str>, stack: &mut Vec<usize>,
        emit: &mut impl FnMut(MacroStep) -> bool,
    ) -> bool {
        for step in steps {
            let key = step["k"].as_str().unwrap_or("");
            let ms = step["ms"].as_u64().unwrap_or(100).min(MAX_DELAY);
            let kind = step["t"].as_str().unwrap_or("key");
            let ok = match kind {
                "text" => emit(MacroStep::Text(step["s"].as_str().unwrap_or_default().into())),
                "clip" => emit(MacroStep::Clipboard),
                "prompt" => emit(MacroStep::Prompt),
                "delay" => emit(MacroStep::DelayMs(ms)),
                "macro" => self.called(step).is_some_and(|i| self.visit(i, stack, emit)),
                "repeat" => {
                    depth < DEPTH && (0..count(step)).all(|_| self.run(inner(step), depth + 1, held, stack, emit))
                }
                "key" | "combo" | "hold" => {
                    let action = step["a"].as_str().unwrap_or("tap");
                    if action == "up" {
                        held.retain(|&m| m != key);
                        continue;
                    }
                    if matches!(key, "CTRL" | "ALT" | "SHIFT") {
                        if action == "down" && !held.contains(&key) {
                            held.push(key);
                        }
                    } else if !matches!(key, "SUPER" | "PRTSC" | "MENU" | "") {
                        let mut mods = held.clone();
                        mods.extend(step["mods"].as_str().unwrap_or("").split('+').filter(|s| !s.is_empty()));
                        mods.push(key);
                        if !emit(MacroStep::Key(mods.join("+"))) {
                            return false;
                        }
                    }
                    kind != "hold" || emit(MacroStep::DelayMs(ms))
                }
                _ => false,
            };
            if !ok {
                return false;
            }
        }
        true
    }

    fn called(&self, step: &Value) -> Option<usize> {
        self.items.iter().position(|b| step["s"] == b.id)
    }

    /// Кнопка, которая запускает эту, если такая есть.
    pub fn caller(&self, id: &str) -> Option<&Button> {
        fn calls(steps: &[Value], id: &str) -> bool {
            steps.iter().any(|s| (s["t"] == "macro" && s["s"] == id) || calls(inner(s), id))
        }
        self.items.iter().find(|b| b.id != id && calls(&b.steps, id))
    }

    // Check the graph before the first byte reaches the PTY, even for externally edited files.
    pub fn validate(&self, index: usize) -> Result<(), String> {
        const LIMIT: usize = 100_000;
        fn all(book: &Book, steps: &[Value], depth: usize, stack: &mut Vec<usize>) -> Result<usize, String> {
            if depth > DEPTH {
                return Err(tr("Слишком много повторов друг в друге", "Too many repeats inside each other").into());
            }
            let mut size = 0usize;
            for s in steps {
                size += match s["t"].as_str() {
                    Some("macro") => check(book, book.called(s).ok_or(tr("Макрос из блока «Выполнить» удалён", "The macro in a “Run” block was deleted"))?, stack)?,
                    Some("repeat") if inner(s).is_empty() => return Err(tr("В блоке «Повторить» пусто", "A “Repeat” block is empty").into()),
                    Some("repeat") => all(book, inner(s), depth + 1, stack)? * count(s) as usize,
                    _ => 1,
                };
                if size > LIMIT {
                    return Err(tr("Больше 100 000 шагов за один запуск", "More than 100,000 steps in one run").into());
                }
            }
            Ok(size)
        }
        fn check(book: &Book, i: usize, stack: &mut Vec<usize>) -> Result<usize, String> {
            let b = book.items.get(i).ok_or(tr("Нет такой кнопки", "No such button"))?;
            if stack.contains(&i) {
                return Err(tr("Макрос запускает сам себя", "The macro runs itself").into());
            }
            if stack.len() > DEPTH {
                return Err(tr("Слишком длинная цепочка макросов", "The chain of macros is too long").into());
            }
            if b.steps.is_empty() {
                return Err(if stack.is_empty() { tr("Добавьте хотя бы один блок", "Add at least one block") } else { tr("Один из запускаемых макросов пуст", "One of the macros it runs is empty") }.into());
            }
            stack.push(i);
            let size = all(book, &b.steps, 0, stack)? * b.repeat.clamp(1, MAX_REPEAT) as usize;
            stack.pop();
            if size > LIMIT {
                return Err(tr("Больше 100 000 шагов за один запуск", "More than 100,000 steps in one run").into());
            }
            Ok(size)
        }
        check(self, index, &mut vec![]).map(|_| ())
    }
}

const DEPTH: usize = 8;
pub const MAX_REPEAT: u32 = 99;
pub const MAX_DELAY: u64 = 60_000;

/// Сколько раз повторить блоки внутри `repeat`.
pub fn count(step: &Value) -> u32 {
    step["n"].as_u64().unwrap_or(1).clamp(1, MAX_REPEAT.into()) as u32
}
/// Блоки внутри `repeat`.
pub fn inner(step: &Value) -> &[Value] {
    step["steps"].as_array().map_or(&[], Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn macro_store_keeps_chains_snippets_and_unknown_fields_and_detects_conflicts() {
        let path = std::env::temp_dir().join(new_id());
        let raw = json!({"version":2,"macros":[
            {"id":"1","label":"один","color":"red","steps":[{"t":"text","s":"я\n🙂\r"}]},
            {"id":"2","label":"два","steps":[{"t":"macro","s":"1","k":"один"}]}],
            "snippets":[{"name":"шаблон","text":"echo","enter":false,"tag":2}]});
        fs::write(&path, raw.to_string()).unwrap();
        let mut b = Book::load(&path).unwrap();
        let mut stale = b.clone();
        b.items.swap(0, 1);
        b.items[1].name = "новое".into();
        b.save(&path).unwrap();
        assert!(stale.save(&path).is_err());
        let result: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(result["version"], 2);
        assert_eq!(result["snippets"], raw["snippets"]);
        assert_eq!(result["macros"][1]["color"], "red");
        assert_eq!(result["macros"][0]["steps"], raw["macros"][1]["steps"]);
        let book = Book::load(&path).unwrap();
        assert!(book.play(0, |s| s == MacroStep::Text("я\n🙂\r".into())));
        fs::write(&path, "{").unwrap();
        assert!(Book::load(&path).is_err());
        assert!(b.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn macro_chains_reject_cycles_and_unbounded_expansion() {
        let mut b = Book::default();
        b.items[0].steps = vec![json!({"t":"macro","s":b.items[1].id})];
        b.items[1].steps = vec![json!({"t":"macro","s":b.items[0].id})];
        assert!(b.validate(0).is_err());
        b.items[1].steps = vec![json!({"t":"macro","s":b.items[2].id})];
        for item in &mut b.items {
            item.repeat = 99;
        }
        assert!(b.validate(0).is_err());
        b.items[0].repeat = 1;
        assert!(b.validate(0).is_ok());
    }

    #[test]
    fn repeats_nest_and_unknown_modes_do_not_break_the_file() {
        let raw = json!({"macros":[
            {"label":"a","mode":"loop","steps":[
                {"t":"repeat","n":2,"steps":[{"t":"text","s":"x"},{"t":"repeat","n":3,"steps":[{"t":"key","k":"ENTER"}]}]},
                {"t":"prompt"}]},
            {"label":"b","mode":"новый","steps":[{"t":"repeat","n":2,"steps":[]}]}]});
        let b: Book = serde_json::from_value(raw).unwrap();
        assert_eq!((b.items[0].mode, b.items[1].mode), (Mode::Loop, Mode::Once));
        let mut out = String::new();
        assert!(b.validate(0).is_ok() && b.validate(1).is_err());
        assert!(b.play(0, |s| {
            out += match s { MacroStep::Text(_) => "x", MacroStep::Key(_) => "-", MacroStep::Prompt => ".", _ => "?" };
            true
        }));
        assert_eq!(out, "x---x---.");
        let mut deep = json!({"t":"clip"});
        for _ in 0..12 {
            deep = json!({"t":"repeat","n":99,"steps":[deep]});
        }
        let mut b = Book::default();
        b.items[0].steps = vec![deep];
        assert!(b.validate(0).is_err());
        assert!(!b.play(0, |_| panic!("шаг глубже предела")));
    }
}

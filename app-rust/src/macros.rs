//! Общий с MacroStore файл. Храним исходные шаги, раскрываем цепочки только при запуске.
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Button {
    #[serde(default = "new_id")]
    pub id: String,
    #[serde(rename = "label")]
    pub name: String,
    #[serde(default = "once")]
    pub repeat: u32,
    pub steps: Vec<Value>,
    #[serde(flatten)]
    extra: Extra,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub fn step(&self) -> Value {
        json!({"t":"text","s":format!("{}{}",self.text,if self.enter {"\r"} else {""})})
    }
}
fn snippets() -> Vec<Snippet> {
    [
        ("Список файлов", "ls -la"),
        ("В домашнюю папку", "cd ~"),
        ("Очистить экран", "clear"),
        ("Обновить пакеты", "pkg update && pkg upgrade -y"),
        ("git status", "git status"),
        ("git pull", "git pull"),
        ("Место на диске", "df -h"),
        ("Память", "free -h"),
        ("Мои IP-адреса", "ip -brief addr"),
        ("Проверка сети", "ping -c 3 1.1.1.1"),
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
        phone.name = "Буфер телефона".into();
        phone.steps = vec![json!({"t": "clip"})];
        Ok(Self {
            items: vec![
                key("Копировать", "CTRL", "C"),
                key("Вставить", "CTRL", "V"),
                key("Вырезать", "CTRL", "X"),
                key("Выделить всё", "CTRL", "A"),
                key("Отменить", "CTRL", "Z"),
                key("Повторить", "CTRL+SHIFT", "Z"),
                key("Сохранить", "CTRL", "S"),
                key("Найти", "CTRL", "F"),
                phone,
                key("Выйти", "CTRL", "Q"),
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
                    "Файл изменился. Откройте редактор заново.",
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

    fn visit(
        &self,
        index: usize,
        stack: &mut Vec<usize>,
        emit: &mut impl FnMut(MacroStep) -> bool,
    ) -> bool {
        let Some(button) = self.items.get(index) else {
            return false;
        };
        if stack.len() > 8 || stack.contains(&index) {
            return false;
        }
        stack.push(index);
        let mut held = Vec::<&str>::new();
        for _ in 0..button.repeat.clamp(1, 99) {
            for step in &button.steps {
                let key = step["k"].as_str().unwrap_or("");
                let ms = step["ms"].as_u64().unwrap_or(100).min(60_000);
                let kind = step["t"].as_str().unwrap_or("key");
                let ok = match kind {
                    "text" => emit(MacroStep::Text(
                        step["s"].as_str().unwrap_or_default().into(),
                    )),
                    "clip" => emit(MacroStep::Clipboard),
                    "delay" => emit(MacroStep::DelayMs(ms)),
                    "macro" => self
                        .items
                        .iter()
                        .position(|b| step["s"] == b.id)
                        .is_some_and(|i| self.visit(i, stack, emit)),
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
                            mods.extend(
                                step["mods"]
                                    .as_str()
                                    .unwrap_or("")
                                    .split('+')
                                    .filter(|s| !s.is_empty()),
                            );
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
        }
        stack.pop();
        true
    }
}

impl Book {
    // Check the graph before the first byte reaches the PTY, even for externally edited files.
    pub fn validate(&self, index: usize) -> Result<(), String> {
        fn check(book: &Book, i: usize, stack: &mut Vec<usize>) -> Result<usize, String> {
            let b = book.items.get(i).ok_or("Нет такой кнопки")?;
            if stack.contains(&i) {
                return Err("Макрос вызывает сам себя через цепочку".into());
            }
            if stack.len() > 8 {
                return Err("Слишком длинная цепочка".into());
            }
            if b.steps.is_empty() {
                return Err("В цепочке есть пустая кнопка".into());
            }
            stack.push(i);
            let mut size = 0;
            for s in &b.steps {
                size += if s["t"] == "macro" {
                    let j = book
                        .items
                        .iter()
                        .position(|b| s["s"] == b.id)
                        .ok_or("Кнопка в цепочке не найдена")?;
                    check(book, j, stack)?
                } else {
                    1
                };
                if size > 100_000 {
                    break;
                }
            }
            stack.pop();
            size *= b.repeat.clamp(1, 99) as usize;
            if size > 100_000 {
                return Err("Больше 100 000 шагов за один запуск".into());
            }
            Ok(size)
        }
        check(self, index, &mut vec![]).map(|_| ())
    }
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
}

//! Перевод описаний сборок и коммитов через MyMemory: ключ не нужен, 5000 знаков в день с одного адреса.
//! Наружу уходит открытый текст из `changelog.json` после выбора языка и то, что набрали в переводчике
//! клавиатуры (`talk`) и подтвердили Enter. Набранное на диск не пишется.
use crate::i18n::tr;
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

const API: &str = "https://api.mymemory.translated.net/get";
/// Больше сервис за один запрос не берёт, байт.
pub const MOST: usize = 500;
const ANSWER_LIMIT: u64 = 256 * 1024;
/// Столько строк помним на телефоне.
const KEEP: usize = 600;

/// Код для сервиса и название на самом языке.
pub const LANGS: [(&str, &str); 12] = [
    ("ru", "Русский"),
    ("en", "English"),
    ("uk", "Українська"),
    ("be", "Беларуская"),
    ("kk", "Қазақша"),
    ("uz", "O‘zbekcha"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("pl", "Polski"),
    ("tr", "Türkçe"),
    ("zh-CN", "中文"),
];

#[derive(Default)]
struct Book {
    /// Язык → исходная строка → перевод.
    lines: BTreeMap<String, BTreeMap<String, String>>,
    busy: bool,
    error: String,
    /// Растёт с каждым изменением, по нему страница узнаёт о новом переводе.
    version: u64,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn book() -> MutexGuard<'static, Option<Book>> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

fn file() -> std::path::PathBuf {
    crate::update::folder().join("translations.json")
}

fn with<T>(f: impl FnOnce(&mut Book) -> T) -> T {
    f(book().get_or_insert_with(|| {
        let saved = if cfg!(test) { None } else { std::fs::read(file()).ok() };
        Book { lines: saved.and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default(), ..Book::default() }
    }))
}

/// Версия книги переводов, идёт ли перевод и что ему помешало.
pub fn state() -> (u64, bool, String) {
    with(|b| (b.version, b.busy, b.error.clone()))
}

/// Язык выбран заново: прошлая ошибка больше не мешает.
pub fn retry() {
    with(|b| {
        b.error.clear();
        b.version += 1;
    });
}

fn source(text: &str) -> &'static str {
    if text.chars().any(|c| ('\u{400}'..'\u{530}').contains(&c)) { "ru" } else { "en" }
}

/// Перевод строки, если он уже есть или не нужен.
pub fn get(lang: &str, text: &str) -> Option<String> {
    if source(text) == lang || text.len() > MOST {
        return Some(text.to_string());
    }
    with(|b| b.lines.get(lang).and_then(|l| l.get(text)).cloned())
}

/// Берёт в работу первую строку без перевода. `None` — переводить нечего, уже переводится или была ошибка.
pub fn take<'a>(lang: &str, mut texts: impl Iterator<Item = &'a str>) -> Option<String> {
    if with(|b| b.busy || !b.error.is_empty()) {
        return None;
    }
    let text = texts.find(|t| get(lang, t).is_none())?.to_string();
    with(|b| {
        b.busy = true;
        b.version += 1;
    });
    Some(text)
}

/// Переводит взятую строку, ждёт ответа сервиса.
pub fn work(lang: &str, text: &str) {
    let answer = ask(source(text), lang, text);
    let saved = with(|b| {
        b.busy = false;
        b.version += 1;
        match answer {
            Ok(done) => {
                if b.lines.values().map(BTreeMap::len).sum::<usize>() >= KEEP {
                    b.lines.clear();
                }
                b.lines.entry(lang.to_string()).or_default().insert(text.to_string(), done);
                serde_json::to_vec(&b.lines).ok()
            }
            Err(e) => {
                b.error = e;
                None
            }
        }
    });
    if let Some(raw) = saved.filter(|_| !cfg!(test)) {
        let file = file();
        let folder = file.parent().unwrap_or(&file);
        if std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&file, raw)).is_err() {
            log::warn!("переводы не сохранены");
        }
    }
}

/// Переводит одну фразу и нигде её не запоминает.
pub fn phrase(from: &str, to: &str, text: &str) -> Result<String, String> {
    ask(from, to, text)
}

#[cfg(not(test))]
fn ask(from: &str, lang: &str, text: &str) -> Result<String, String> {
    match crate::update::download_text(&address(from, lang, text), ANSWER_LIMIT) {
        Ok(raw) => read(&raw),
        Err(e) if e.contains("429") => Err(spent()),
        Err(e) => Err(e),
    }
}
/// В проверках сети нет.
#[cfg(test)]
fn ask(_: &str, lang: &str, text: &str) -> Result<String, String> {
    match lang {
        "fr" => Err(spent()),
        "zh-CN" => Ok(format!("终端上方的小部件 {text}")),
        _ => Ok(format!("[{lang}] {text}")),
    }
}

fn address(from: &str, lang: &str, text: &str) -> String {
    let mut query = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            query.push(b as char);
        } else {
            query.push_str(&format!("%{b:02X}"));
        }
    }
    format!("{API}?q={query}&langpair={from}%7C{lang}")
}

fn spent() -> String {
    tr("Переводчик на сегодня исчерпан: 5000 знаков в день", "The translator is used up for today: 5000 characters a day").into()
}

fn read(raw: &[u8]) -> Result<String, String> {
    let bad = || tr("Переводчик ответил непонятно", "The translator gave an unclear answer").to_string();
    let answer: serde_json::Value = serde_json::from_slice(raw).map_err(|_| bad())?;
    // Код приходит то числом, то строкой.
    let code = answer["responseStatus"].to_string();
    let text = answer["responseData"]["translatedText"].as_str().unwrap_or_default().trim();
    if code.contains("429") || answer["quotaFinished"] == true || text.starts_with("MYMEMORY WARNING") {
        return Err(spent());
    }
    if !code.contains("200") || text.is_empty() {
        return Err(bad());
    }
    let plain = [("&quot;", "\""), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")];
    Ok(plain.iter().fold(text.to_string(), |t, (from, to)| t.replace(from, to)))
}

#[cfg(test)]
mod tests {
    use super::{address, read};

    #[test]
    fn answers_are_understood() {
        let ok = r#"{"responseData":{"translatedText":"Папка &quot;/dev/shm&quot; &amp;amp;"},"quotaFinished":false,"responseStatus":200}"#;
        assert_eq!(read(ok.as_bytes()).unwrap(), "Папка \"/dev/shm\" &amp;");
        for bad in [
            r#"{"responseData":{"translatedText":"'ZZ' IS AN INVALID TARGET LANGUAGE"},"quotaFinished":null,"responseStatus":"403"}"#,
            r#"{"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"},"responseStatus":429}"#,
            r#"{"responseData":{"translatedText":""},"responseStatus":200}"#,
            "<html>",
        ] {
            assert!(read(bad.as_bytes()).is_err(), "{bad}");
        }
        assert_eq!(address("en", "uk", "a b&c=/dev"), "https://api.mymemory.translated.net/get?q=a%20b%26c%3D%2Fdev&langpair=en%7Cuk");
        assert!(address("ru", "en", "Шим").ends_with("?q=%D0%A8%D0%B8%D0%BC&langpair=ru%7Cen"));
    }
}

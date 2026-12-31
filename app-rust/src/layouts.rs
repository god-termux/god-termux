//! Языки своей клавиатуры. Русский и английский встроены, остальные скачиваются по одному из HeliBoard
//! (https://github.com/HeliBorg/HeliBoard, GPL-3.0) и лежат в `~/.termux/keyboard`. В приложении только список.
use crate::{lock, paths::paths, Shared};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

/// Версия закреплена: чужая правка не должна поменять клавиши у нас.
const FROM: &str = "https://raw.githubusercontent.com/HeliBorg/HeliBoard/106386356f0ff5b13ab6617bca4d1cea4d9513e6/app/src/main/assets/";
const LIMIT: u64 = 64 * 1024;
/// Клавиши из нескольких знаков (узбекская oʻ) хранятся в `long`, а в рядах стоит номер отсюда.
const LONG: u32 = 0xE000;

/// Самые ходовые языки, а не всё, что есть в HeliBoard. Письмо справа налево сюда нельзя: терминал
/// покажет его задом наперёд, а для армянского, грузинского и индийских не загружены шрифты.
pub struct Item {
    pub code: &'static str,
    pub name: &'static str,
    pub ru: &'static str,
    pub en: &'static str,
    /// Файл раскладки, `+` в конце — с дополнительными буквами из `texts`.
    file: &'static str,
    /// Файл вариантов по долгому нажатию.
    texts: &'static str,
}

macro_rules! items {
    ($($code:literal $name:literal $ru:literal $en:literal $file:literal $texts:literal;)*) => {
        pub const ITEMS: &[Item] = &[$(Item { code: $code, name: $name, ru: $ru, en: $en, file: $file, texts: $texts }),*];
    };
}
items! {
    "az" "Azərbaycanca" "азербайджанский" "Azerbaijani" "qwerty.txt" "az";
    "be" "Беларуская" "белорусский" "Belarusian" "belarusian.txt" "be";
    "vi" "Tiếng Việt" "вьетнамский" "Vietnamese" "qwerty.txt" "vi";
    "id" "Indonesia" "индонезийский" "Indonesian" "qwerty.txt" "";
    "es" "Español" "испанский" "Spanish" "qwerty.txt+" "es";
    "it" "Italiano" "итальянский" "Italian" "qwerty.txt" "it";
    "kk" "Қазақша" "казахский" "Kazakh" "russian.txt" "kk";
    "ky" "Кыргызча" "киргизский" "Kyrgyz" "russian.txt" "ky";
    "de" "Deutsch" "немецкий" "German" "qwertz.txt" "de";
    "pl" "Polski" "польский" "Polish" "qwerty.txt" "pl";
    "pt" "Português" "португальский" "Portuguese" "qwerty.txt" "pt";
    "tr" "Türkçe" "турецкий" "Turkish" "turkish.txt" "tr";
    "uz" "Oʻzbek" "узбекский" "Uzbek" "uzbek.json" "uz";
    "uk" "Українська" "украинский" "Ukrainian" "ukrainian.txt" "uk";
    "fr" "Français" "французский" "French" "azerty.json" "fr";
    "cs" "Čeština" "чешский" "Czech" "qwertz.txt" "cs";
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub code: String,
    pub name: String,
    /// Подпись клавиши, которая возвращает от символов к буквам.
    pub alpha: String,
    pub rows: Vec<Vec<char>>,
    more: Vec<(char, Vec<char>)>,
    shift: Vec<(char, char)>,
    long: Vec<String>,
}

fn built(code: &str, name: &str, alpha: &str, rows: [&str; 3]) -> Rc<Layout> {
    let rows = rows.map(|r| r.chars().collect()).into();
    Rc::new(Layout { code: code.into(), name: name.into(), alpha: alpha.into(), rows, ..Default::default() })
}
pub fn russian() -> Rc<Layout> {
    built("ru", "Русский", "АБВ", ["йцукенгшщзх", "фывапролджэ", "ячсмитьбю"])
}
pub fn english() -> Rc<Layout> {
    built("en", "English", "ABC", ["qwertyuiop", "asdfghjkl", "zxcvbnm"])
}

impl Layout {
    pub fn upper(&self, c: char) -> char {
        if let Some((_, up)) = self.shift.iter().find(|(low, _)| *low == c) {
            return *up;
        }
        // Заглавная ß — это две буквы, на клавише она остаётся собой.
        let mut up = c.to_uppercase();
        if up.len() == 1 { up.next().unwrap_or(c) } else { c }
    }
    /// Что набирает и что показывает клавиша.
    pub fn say(&self, c: char, shift: bool) -> String {
        match self.long.get((c as usize).wrapping_sub(LONG as usize)) {
            Some(text) if shift => text.to_uppercase(),
            Some(text) => text.clone(),
            None => (if shift { self.upper(c) } else { c }).into(),
        }
    }
    /// Варианты по долгому нажатию. `None` — язык встроенный или знак общий для всех.
    pub fn more(&self, c: char) -> Option<&[char]> {
        let own = self.more.iter().find(|m| m.0 == c).map(|m| &m.1[..]);
        own.or(if c.is_alphabetic() && !matches!(&self.code[..], "ru" | "en") { Some(&[]) } else { None })
    }
    /// Есть ли у букв вторая половина. Без неё Shift не нужен.
    pub fn cased(&self) -> bool {
        self.rows.iter().flatten().any(|c| self.upper(*c) != *c)
    }
    /// Ctrl+С — это Ctrl+C: сочетания берут латинскую букву с того же места.
    pub fn latin(&self, c: char) -> char {
        if c.is_ascii() {
            return c;
        }
        let plain = ["1234567890-=", "qwertyuiop[]", "asdfghjkl;'", "zxcvbnm,."];
        let found = self.rows.iter().rev().zip(plain.iter().rev()).find_map(|(row, plain)| plain.chars().nth(row.iter().position(|k| *k == c)?));
        found.unwrap_or(c)
    }

    fn put(&mut self, label: &str) -> Option<char> {
        // Перед `|` рисунок, после — сам знак. С `!` начинаются указания самой HeliBoard.
        let label = label.split_once('|').filter(|(a, b)| !a.is_empty() && !b.is_empty()).map_or(label, |(_, out)| out);
        let label = label.strip_prefix('\\').filter(|rest| !rest.is_empty()).unwrap_or(label);
        let label = label.strip_prefix('◌').unwrap_or(label);
        // Набранное уходит в оболочку: управляющих знаков в раскладке быть не должно.
        if label.is_empty() || label.len() > 32 || label.starts_with("$$$") || (label.starts_with('!') && label.len() > 1) || label.chars().any(char::is_control) {
            return None;
        }
        let mut chars = label.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return Some(c);
        }
        let i = self.long.iter().position(|l| l == label).unwrap_or_else(|| {
            self.long.push(label.into());
            self.long.len() - 1
        });
        char::from_u32(LONG + i as u32).filter(|_| i < 1000)
    }
    fn add_more<'a>(&mut self, key: char, labels: impl IntoIterator<Item = &'a str>) {
        for label in labels {
            // `%` отделяет частые варианты от редких.
            let Some(c) = Some(label).filter(|l| *l != "%").and_then(|l| self.put(l)) else { continue };
            let i = self.more.iter().position(|m| m.0 == key).unwrap_or_else(|| {
                self.more.push((key, vec![]));
                self.more.len() - 1
            });
            let list = &mut self.more[i].1;
            if c != key && !list.contains(&c) && list.len() < 15 {
                list.push(c);
            }
        }
    }

    fn parse(item: &Item, keys: &str, texts: &str) -> Option<Self> {
        let mut l = Layout { code: item.code.into(), name: item.name.into(), alpha: "ABC".into(), ..Default::default() };
        if item.file.contains(".json") {
            for row in serde_json::from_str::<Value>(keys).ok()?.as_array()? {
                let mut line = vec![];
                for key in row.as_array()? {
                    let (plain, shifted) = (pick(key, false), pick(key, true));
                    let Some(c) = text(plain).and_then(|t| l.put(t)) else { continue };
                    if let Some(up) = text(shifted).and_then(|t| l.put(t)).filter(|up| *up != c) {
                        l.shift.push((c, up));
                    }
                    let popup = &plain["popup"];
                    let list = popup["relevant"].as_array().into_iter().flatten();
                    l.add_more(c, std::iter::once(&popup["main"]).chain(list).filter_map(|v| text(pick(v, false))));
                    line.push(c);
                }
                l.rows.push(line);
            }
        } else {
            let mut line = vec![];
            for text in keys.lines().map(str::trim).chain([""]) {
                let mut words = text.split_whitespace();
                match words.next() {
                    Some(key) => {
                        let Some(c) = l.put(key) else { continue };
                        l.add_more(c, words);
                        line.push(c);
                    }
                    None if !line.is_empty() => l.rows.push(std::mem::take(&mut line)),
                    None => {}
                }
            }
        }
        let mut part = "";
        for text in texts.lines().map(str::trim) {
            if text.starts_with('[') && text.ends_with(']') && text.len() > 2 {
                part = text;
                continue;
            }
            let mut words = text.split_whitespace();
            let Some(first) = words.next() else { continue };
            match part {
                "[popup_keys]" if first != "punctuation" => {
                    if let Some(c) = l.put(first) {
                        l.add_more(c, words);
                    }
                }
                // «2: ñ» — буква в конец второго ряда.
                "[extra_keys]" if item.file.ends_with('+') => {
                    let row = first.trim_end_matches(':').parse::<usize>().ok()?.checked_sub(1)?;
                    if let Some(c) = words.next().and_then(|w| l.put(w)) {
                        l.add_more(c, words);
                        l.rows.get_mut(row)?.push(c);
                    }
                }
                "[labels]" if first == "alphabet:" => l.alpha = words.next()?.chars().take(6).collect(),
                _ => {}
            }
        }
        if matches!(item.code, "tr" | "az") {
            l.shift.push(('i', 'İ'));
        }
        l.good().then_some(l)
    }
    fn good(&self) -> bool {
        matches!(self.rows.len(), 3 | 4) && self.rows.iter().all(|r| (4..=14).contains(&r.len()))
    }
}

fn text(v: &Value) -> Option<&str> {
    v["label"].as_str()
}
/// Клавиша, которая зависит от Shift или от вида поля.
fn pick(mut v: &Value, shift: bool) -> &Value {
    for _ in 0..4 {
        if !v["$"].as_str().is_some_and(|s| s.ends_with("_selector")) {
            break;
        }
        let names: &[&str] = if shift { &["shiftedManual", "manualOrLocked", "shifted", "default"] } else { &["unshifted", "default"] };
        v = names.iter().map(|n| &v[*n]).find(|v| !v.is_null()).unwrap_or(&Value::Null);
    }
    v
}

#[cfg(not(test))]
fn dir() -> PathBuf {
    std::path::Path::new(&paths().config).join("keyboard")
}
/// Настоящие языки пользователя тесты не трогают.
#[cfg(test)]
pub fn dir() -> PathBuf {
    _ = paths;
    std::env::temp_dir().join(format!("god-keyboard-{}-{:?}", std::process::id(), std::thread::current().id()))
}

/// Встроенные языки и скачанные.
pub fn all() -> Vec<Rc<Layout>> {
    let mut found: Vec<Layout> = fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice::<Layout>(&fs::read(e.path()).ok()?).ok())
        .filter(Layout::good)
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    [russian(), english()].into_iter().chain(found.into_iter().map(Rc::new)).collect()
}
/// Язык, на котором печатали в прошлый раз.
pub fn last() -> Option<String> {
    fs::read_to_string(dir().join("last")).ok()
}
pub fn remember(code: &str) {
    _ = fs::create_dir_all(dir()).and_then(|()| fs::write(dir().join("last"), code));
}

static CHANGED: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<State> = Mutex::new(State { busy: vec![], error: String::new() });
#[derive(Clone)]
pub struct State {
    /// Скачиваются сейчас.
    pub busy: Vec<&'static str>,
    pub error: String,
}
pub fn state() -> State {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
fn change(f: impl FnOnce(&mut State)) {
    f(&mut STATE.lock().unwrap_or_else(|e| e.into_inner()));
}
/// Набор языков поменялся с прошлого раза.
pub fn changed() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}
pub fn have(code: &str) -> bool {
    dir().join(format!("{code}.json")).is_file()
}

fn load(item: &Item, get: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<Layout, String> {
    let read = |path: String| String::from_utf8(get(&path)?).map_err(|e| e.to_string());
    let keys = read(format!("layouts/main/{}", item.file.trim_end_matches('+')))?;
    let texts = if item.texts.is_empty() { String::new() } else { read(format!("locale_key_texts/{}.txt", item.texts))? };
    Layout::parse(item, &keys, &texts).ok_or_else(|| crate::i18n::tr("раскладка не читается", "the layout cannot be read").into())
}
fn save(l: &Layout) -> Result<(), String> {
    let (tmp, file) = (dir().join(format!("{}.tmp", l.code)), dir().join(format!("{}.json", l.code)));
    let raw = serde_json::to_vec(l).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir()).and_then(|()| fs::write(&tmp, raw)).and_then(|()| fs::rename(&tmp, file)).map_err(|e| e.to_string())
}

pub fn download(core: &Shared, code: &str) {
    let Some(item) = ITEMS.iter().find(|i| i.code == code) else { return };
    if state().busy.contains(&item.code) {
        return;
    }
    change(|s| (s.busy.push(item.code), s.error.clear()).1);
    let core = core.clone();
    std::thread::spawn(move || {
        let done = load(item, |path| crate::update::download_text(&format!("{FROM}{path}"), LIMIT)).and_then(|l| save(&l));
        change(|s| {
            s.busy.retain(|c| *c != item.code);
            if let Err(e) = done {
                s.error = format!("{}: {e}", item.name);
            }
        });
        CHANGED.store(true, Ordering::Relaxed);
        lock(&core).repaint();
    });
}
pub fn remove(code: &str) {
    if ITEMS.iter().any(|i| i.code == code) {
        _ = fs::remove_file(dir().join(format!("{code}.json")));
        CHANGED.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
pub fn put_for_test(code: &str, keys: &str, texts: &str) {
    let item = ITEMS.iter().find(|i| i.code == code).unwrap();
    save(&Layout::parse(item, keys, texts).unwrap()).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(code: &str) -> &'static Item {
        ITEMS.iter().find(|i| i.code == code).unwrap()
    }

    #[test]
    fn layouts_of_heliboard_are_understood() {
        let qwerty = "q\nw\ne\nr\n\na\ns\nd\nf\n\nz\nx\nc\nv\n";
        let es = Layout::parse(item("es"), qwerty, "[popup_keys]\ne é\ny ý\npunctuation !autoColumnOrder!9 \\, ?\n\n[extra_keys]\n2: ñ\n").unwrap();
        assert_eq!(es.rows[1], ['a', 's', 'd', 'f', 'ñ']);
        assert_eq!((es.more('e'), es.more('q'), es.more('/')), (Some(&['é'][..]), Some(&[][..]), None));
        assert_eq!((es.latin('ñ'), es.say('ñ', true)), ('g', "Ñ".into()));
        let tr = Layout::parse(item("tr"), qwerty, "").unwrap();
        assert_eq!((tr.upper('i'), tr.upper('ß')), ('İ', 'ß'));

        let key = |c: &str| format!(r#"{{"label":"{c}"}}"#);
        let row = |first: &str| format!("[{first},{},{},{}]", key("a"), key("b"), key("c"));
        let pair = r#"{"$":"shift_state_selector","manualOrLocked":{"label":"ჭ"},"default":{"label":"წ","popup":{"main":{"label":"1"},"relevant":[{"label":"!fixed"},{"label":"\u001b[A"}]}}}"#;
        let json = format!("[{},{},{}]", row(pair), row(&key("oʻ")), row(&key("m")));
        let l = Layout::parse(item("uz"), &json, "[labels]\nalphabet: АБВ").unwrap();
        // Управляющие знаки и указания HeliBoard отбрасываются.
        assert_eq!((l.upper('წ'), l.more('წ'), &l.alpha[..]), ('ჭ', Some(&['1'][..]), "АБВ"));
        assert_eq!((l.say(l.rows[1][0], false), l.say(l.rows[1][0], true)), ("oʻ".into(), "Oʻ".into()));
        assert!(Layout::parse(item("es"), "q\nw\n", "").is_none());
        let back: Layout = serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        assert_eq!(russian().latin('с'), 'c');
    }

    /// Все языки списка из скачанной копии: `HELI=…/assets`. Без неё нечего проверять.
    #[test]
    fn every_language_in_the_list_is_readable() {
        let Ok(from) = std::env::var("HELI") else { return };
        for item in ITEMS {
            let l = load(item, |path| fs::read(format!("{from}/{path}")).map_err(|e| format!("{path}: {e}"))).unwrap_or_else(|e| panic!("{}: {e}", item.code));
            let size = serde_json::to_vec(&l).unwrap().len();
            println!("{} {:?} shift {} long {:?} {size} Б", item.code, l.rows.iter().map(|r| r.iter().map(|c| l.say(*c, false)).collect::<Vec<_>>().join("")).collect::<Vec<_>>(), l.cased(), l.long);
        }
    }
}

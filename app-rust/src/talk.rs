//! Переводчик своей клавиатуры: набранное идёт в его строку, а не в терминал.
//! Наружу текст уходит только по Enter, см. `translate`.
use crate::{
    draft_field::{DraftCommand, COPY, CUT, SELECT_ALL},
    i18n::tr,
    lock, translate, Shared,
};

/// Откуда и докуда выделено, в байтах. Курсор на втором месте, оно бывает левее первого.
pub type Sel = (usize, usize);

#[derive(Clone, Debug, Default)]
pub struct Talk {
    pub text: String,
    pub sel: Sel,
    /// Выбирают язык.
    pub picking: bool,
    pub state: State,
    /// Номер последнего запроса: ответ на прежний текст не нужен.
    asked: u64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Typing,
    Busy,
    Done(String),
    Failed(String),
}

/// С какого языка на какой. Исходный берётся от раскладки, если буквы в тексте с ней не спорят.
pub fn pair(text: &str, layout: &str, to: &str) -> (String, String) {
    let cyrillic = |c: char| ('\u{400}'..'\u{530}').contains(&c);
    let own = matches!(layout, "ru" | "uk" | "be" | "kk" | "ky");
    let from = match text.chars().find(|c| c.is_alphabetic()) {
        Some(c) if cyrillic(c) && !own => "ru",
        Some(c) if !cyrillic(c) && own => "en",
        _ => layout,
    };
    // Русский текст на русский не переводят: пара переворачивается.
    let to = if from != to { to } else if from == "en" { "ru" } else { "en" };
    (from.into(), to.into())
}

impl Talk {
    /// Открывает строку, `text` — то, что было выделено в терминале.
    pub fn open(&mut self, text: &str) {
        if !text.trim().is_empty() {
            (self.text, self.sel) = (String::new(), (0, 0));
            self.insert(text.trim());
        }
    }
    fn insert(&mut self, text: &str) {
        put(&mut self.text, &mut self.sel, text, translate::MOST);
        self.changed();
    }
    /// Прежний перевод к новому тексту не относится.
    pub fn changed(&mut self) {
        self.asked += 1;
        (self.state, self.picking) = (State::Typing, false);
    }
}

/// Вставляет набранное вместо выделенного или стирает. `true`, если строка изменилась.
pub fn put(line: &mut String, sel: &mut Sel, text: &str, most: usize) -> bool {
    let (from, to) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let erase = text == "\u{7f}";
    let from = if erase && from == to { from - line[..from].chars().next_back().map_or(0, char::len_utf8) } else { from };
    if text.is_empty() || (erase && from == to) {
        return false;
    }
    line.replace_range(from..to, "");
    let mut at = from;
    for c in text.chars().filter(|_| !erase).map(|c| if c.is_control() { ' ' } else { c }) {
        if line.len() + c.len_utf8() > most {
            break;
        }
        line.insert(at, c);
        at += c.len_utf8();
    }
    *sel = (at, at);
    true
}
/// Касание строки или пункт её меню. `paste` — содержимое буфера для вставки. Возвращает, открыто ли меню, `was` — было ли.
pub fn apply(line: &mut String, sel: &mut Sel, command: DraftCommand, most: usize, was: bool, paste: Option<String>) -> bool {
    match command {
        // Ещё одно касание по курсору открывает меню, как у полей Android.
        DraftCommand::Tap(at) => {
            let same = *sel == (at, at);
            *sel = (at, at);
            same && !was
        }
        DraftCommand::Caret(at) => {
            *sel = (at, at);
            false
        }
        DraftCommand::Select(from, to) => {
            *sel = (from, to);
            true
        }
        DraftCommand::Menu(SELECT_ALL) => {
            *sel = (0, line.len());
            !line.is_empty()
        }
        DraftCommand::Menu(item) => {
            let marked = sel.0.min(sel.1)..sel.0.max(sel.1);
            if matches!(item, CUT | COPY) && !marked.is_empty() {
                crate::android::set_clipboard(&line[marked]);
            }
            match item {
                CUT => _ = sel.0 != sel.1 && put(line, sel, "\u{7f}", most),
                COPY => sel.0 = sel.1,
                _ => _ = put(line, sel, &paste.unwrap_or_default(), most),
            }
            false
        }
    }
}

/// Двигает курсор строки, с `extend` тянет за ним выделение. `false` — такая клавиша строке не нужна.
pub fn walk(line: &mut String, sel: &mut Sel, name: &str, extend: bool) -> bool {
    let (from, to) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let marked = from != to && !extend;
    let next = line[sel.1..].chars().next().map_or(0, char::len_utf8);
    let at = match name {
        "LEFT" if marked => from,
        "RIGHT" if marked => to,
        "LEFT" => sel.1 - line[..sel.1].chars().next_back().map_or(0, char::len_utf8),
        "RIGHT" => sel.1 + next,
        "HOME" => 0,
        "END" => line.len(),
        "DEL" => {
            line.replace_range(from..if from == to { to + next } else { to }, "");
            *sel = (from, from);
            return true;
        }
        _ => return false,
    };
    *sel = (if extend { sel.0 } else { at }, at);
    true
}

/// Enter в строке: первый раз переводит, второй вставляет перевод в терминал.
pub fn enter(core: &Shared, layout: &str) {
    let (text, from, to, asked) = {
        let mut c = lock(core);
        if let State::Done(_) = c.talk.state {
            drop(c);
            return insert(core);
        }
        let text = c.talk.text.trim().to_string();
        if text.is_empty() || c.talk.state == State::Busy {
            return;
        }
        let (from, to) = pair(&text, layout, &c.ui.translate_to);
        c.talk.asked += 1;
        (c.talk.state, c.talk.picking) = (State::Busy, false);
        c.repaint();
        (text, from, to, c.talk.asked)
    };
    let core = core.clone();
    std::thread::spawn(move || {
        let answer = translate::phrase(&from, &to, &text);
        let mut c = lock(&core);
        if c.talk.asked == asked {
            c.talk.state = answer.map_or_else(State::Failed, State::Done);
            c.repaint();
        }
    });
}

/// Вставляет перевод в терминал и очищает строку. Команду это не запускает.
pub fn insert(core: &Shared) {
    let mut c = lock(core);
    let State::Done(text) = std::mem::take(&mut c.talk.state) else { return };
    (c.talk.text, c.talk.sel) = (String::new(), (0, 0));
    paste(&mut c, &text);
}
/// Чужой текст приходит из сети: управляющих знаков в оболочке от него быть не должно.
pub fn paste(c: &mut crate::Core, text: &str) {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if let Some(s) = c.sessions.active_mut() {
        s.paste_text(&text);
    }
    c.repaint();
}

pub fn hint() -> &'static str {
    tr("Текст для перевода", "Text to translate")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn direction_follows_the_text() {
        let pair = |text, layout, to| {
            let (a, b) = pair(text, layout, to);
            format!("{a}>{b}")
        };
        assert_eq!(pair("привет", "ru", "en"), "ru>en");
        assert_eq!(pair("hello", "en", "en"), "en>ru");
        assert_eq!(pair("hello", "ru", "de"), "en>de");
        assert_eq!(pair("привет", "en", "en"), "ru>en");
        assert_eq!(pair("привіт", "uk", "ru"), "uk>ru");
        assert_eq!(pair("123", "de", "de"), "de>en");
    }

    #[::core::prelude::v1::test]
    fn line_is_edited_at_the_caret() {
        let (mut line, mut sel) = (String::new(), (0, 0));
        let most = translate::MOST;
        put(&mut line, &mut sel, "прет", most);
        for _ in 0..2 {
            walk(&mut line, &mut sel, "LEFT", false);
        }
        put(&mut line, &mut sel, "ив", most);
        assert_eq!(line, "привет");
        put(&mut line, &mut sel, "\u{7f}", most);
        walk(&mut line, &mut sel, "DEL", false);
        assert_eq!((line.as_str(), &line[..sel.1]), ("прит", "при"));
        walk(&mut line, &mut sel, "END", false);
        walk(&mut line, &mut sel, "RIGHT", false);
        put(&mut line, &mut sel, "\n!", most);
        assert_eq!(line, "прит !");
        // Shift со стрелкой выделяет в обе стороны, набранное встаёт вместо выделенного.
        for _ in 0..2 {
            walk(&mut line, &mut sel, "LEFT", true);
        }
        assert_eq!(&line[sel.1..sel.0], " !");
        assert!(!put(&mut line, &mut sel, "", most) && sel.0 != sel.1, "пустая вставка ничего не стирает");
        put(&mut line, &mut sel, "ы", most);
        assert_eq!((line.as_str(), sel), ("приты", (10, 10)));
        sel = (2, 6);
        walk(&mut line, &mut sel, "LEFT", false);
        assert_eq!(sel, (2, 2), "стрелка снимает выделение к его краю");
        sel = (6, 2);
        put(&mut line, &mut sel, "\u{7f}", most);
        assert_eq!((line.as_str(), sel), ("пты", (2, 2)));
        walk(&mut line, &mut sel, "HOME", false);
        assert!(!put(&mut line, &mut sel, "\u{7f}", most) && !walk(&mut line, &mut sel, "UP", false));
        // Длиннее одного запроса строка не бывает, и буква пополам не режется.
        put(&mut line, &mut sel, &"я".repeat(400), most);
        assert!(line.len() <= most && line.chars().filter(|c| *c == 'я').count() > 200);
    }
}

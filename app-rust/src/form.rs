//! Поля самого приложения: поиск и код на страницах, имя сеанса, имя и текст макроса, поле страницы пользователя.
//! Своя клавиатура и настоящие клавиши правят их здесь, а не в терминале под ними.
use crate::{
    draft_field::{DraftCommand, COPY, CUT, PASTE, SELECT_ALL},
    pages::PageKind,
    rakit_page,
    talk::{self, Sel},
    Core, Route,
};

/// Текст поля, выделение в байтах и открыто ли меню правки.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub text: String,
    pub sel: Sel,
    pub menu: bool,
}

impl Line {
    pub fn new(text: String) -> Self {
        let end = text.len();
        Self { text, sel: (end, end), menu: false }
    }
    /// Набранное на клавиатуре. С `lines` перевод строки остаётся в тексте.
    pub fn type_text(&mut self, text: &str, lines: bool) {
        self.menu = false;
        for c in text.chars() {
            match c {
                '\u{7f}' | '\u{8}' => _ = talk::put(&mut self.text, &mut self.sel, "\u{7f}", usize::MAX),
                '\n' | '\r' if !lines => {}
                c => self.insert(c.encode_utf8(&mut [0; 4]), lines),
            }
        }
    }
    fn insert(&mut self, text: &str, lines: bool) {
        if !lines {
            _ = talk::put(&mut self.text, &mut self.sel, text, usize::MAX);
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let (from, to) = (self.sel.0.min(self.sel.1), self.sel.0.max(self.sel.1));
        self.text.replace_range(from..to, &text);
        self.sel = (from + text.len(), from + text.len());
    }
    pub fn walk(&mut self, name: &str, extend: bool) {
        self.menu = false;
        talk::walk(&mut self.text, &mut self.sel, name, extend);
    }
    pub fn edit(&mut self, command: DraftCommand, lines: bool) {
        if command == DraftCommand::Menu(PASTE) {
            self.insert(&crate::android::get_clipboard(), lines);
            self.menu = false;
        } else {
            self.menu = talk::apply(&mut self.text, &mut self.sel, command, usize::MAX, self.menu, None);
        }
    }
}

impl Core {
    /// Печатают в поле приложения, а не в терминал.
    pub fn in_form(&self) -> bool {
        match self.route {
            Route::Field => self.pages.field_focused,
            Route::Rename => true,
            Route::Macro => self.editor.as_ref().is_some_and(|e| e.typing()),
            Route::Terminal | Route::TextInput => false,
        }
    }
    fn on_user_page(&self) -> bool {
        self.pages.kind == Some(PageKind::Rakit)
    }
    /// Есть ли в поле выделенное и есть ли в нём текст. Страница пользователя решает сама.
    pub fn form_state(&self) -> (bool, bool) {
        let state = |text: &str, sel: Sel| (sel.0 != sel.1, !text.is_empty());
        match self.route {
            Route::Field if self.on_user_page() => (true, true),
            Route::Rename => state(&self.rename.text, self.rename.sel),
            Route::Macro => self.editor.as_ref().map_or((false, false), |e| e.marked()),
            _ => state(&self.pages.field, self.pages.field_sel),
        }
    }
    /// Набранное. Enter заканчивает ввод, а в тексте макроса начинает строку.
    pub fn form_type(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let enter = text.contains(['\n', '\r']);
        match self.route {
            Route::Field if self.on_user_page() => rakit_page::text(text),
            Route::Field if self.pages.field_focused => {
                self.pages.type_text(text);
                self.form_done |= enter;
            }
            Route::Rename => {
                self.rename.type_text(text, false);
                self.form_done |= enter;
            }
            Route::Macro => {
                let lines = self.editor.as_mut().and_then(|e| e.line(|line, lines| {
                    line.type_text(text, lines);
                    lines
                }));
                self.form_done |= enter && lines == Some(false);
            }
            _ => {}
        }
        self.repaint();
    }
    /// Стрелки, Home, End и Delete. Их же шлёт Gboard, когда ведут по пробелу.
    pub fn form_walk(&mut self, name: &str, extend: bool) {
        match self.route {
            Route::Field if self.on_user_page() => {
                let code = match name {
                    "LEFT" => 21,
                    "RIGHT" => 22,
                    "HOME" => 122,
                    "END" => 123,
                    "DEL" => 112,
                    _ => return,
                };
                rakit_page::hardware_key(code, 0, false, extend);
            }
            Route::Field if self.pages.field_focused => self.pages.walk(name, extend),
            Route::Rename => self.rename.walk(name, extend),
            Route::Macro => _ = self.editor.as_mut().and_then(|e| e.line(|line, _| line.walk(name, extend))),
            _ => {}
        }
        self.repaint();
    }
    /// Касание поля или пункт его меню.
    pub fn form_edit(&mut self, command: DraftCommand) {
        match self.route {
            Route::Field if self.on_user_page() => {
                let letter = match command {
                    DraftCommand::Menu(SELECT_ALL) => 'a',
                    DraftCommand::Menu(COPY) => 'c',
                    DraftCommand::Menu(CUT) => 'x',
                    DraftCommand::Menu(PASTE) => 'v',
                    _ => return,
                };
                rakit_page::hardware_key(0, letter as i32, true, false);
            }
            Route::Field => self.pages.edit(command),
            Route::Rename => self.rename.edit(command, false),
            Route::Macro => _ = self.editor.as_mut().and_then(|e| e.line(|line, lines| line.edit(command, lines))),
            _ => {}
        }
        self.repaint();
    }
    /// Ctrl+A, C, X и V: правка без меню.
    pub fn form_shortcut(&mut self, item: i32) {
        self.form_edit(DraftCommand::Menu(item));
        self.close_menus();
    }
    pub fn close_menus(&mut self) {
        self.pages.field_menu = false;
        self.rename.menu = false;
        if let Some(e) = &mut self.editor {
            e.menu = false;
        }
    }
}

#[test]
fn lines_stay_only_where_they_are_allowed() {
    let mut one = Line::new("имя".into());
    one.type_text("а\nб", false);
    one.walk("HOME", false);
    one.type_text("<", false);
    assert_eq!((one.text.as_str(), one.sel), ("<имяаб", (1, 1)));
    let mut many = Line::new("ls".into());
    many.type_text("\npwd", true);
    many.walk("LEFT", true);
    many.type_text("D\u{7f}", true);
    assert_eq!((many.text.as_str(), many.sel), ("ls\npw", (5, 5)));
    crate::android::set_clipboard("a\r\nb");
    many.edit(DraftCommand::Menu(PASTE), true);
    one.edit(DraftCommand::Menu(SELECT_ALL), false);
    one.edit(DraftCommand::Menu(PASTE), false);
    assert_eq!((many.text.as_str(), one.text.as_str()), ("ls\npwa\nb", "a  b"));
}

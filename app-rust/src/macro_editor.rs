//! GPUI editor. All changes stay in a private copy until explicit save.
use crate::{
    jni_bridge, lock,
    macro_player::{self, Trigger},
    macros::{self, Book, Button, Snippet},
    theme::ThemePalette,
    ui_chrome::{CommandSink, UiCommand},
    Root,
};
use gpui::{div, prelude::*, px, AnyElement, FontWeight, Hsla, Pixels};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::atomic::{AtomicI32, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Name,
    Repeat,
    Text(bool),
    Delay,
    Hold,
    SnippetName,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    List,
    Button,
    Delete,
    Steps,
    Keys,
    Chain,
    Snippets,
    Input(Field),
    Error,
}
#[derive(Clone, Copy, Debug)]
pub enum Action {
    New,
    List,
    Open(usize),
    Back,
    Save,
    Preview,
    Stop,
    Copy,
    Move(bool),
    Delete,
    ConfirmDelete,
    Step(usize),
    MoveStep(usize, bool),
    Remove(usize),
    Keys,
    Key(&'static str),
    KeyMode(&'static str),
    Mod(&'static str),
    Clip,
    Chain,
    Call(usize),
    Snippets,
    Use(usize),
    Forget(usize),
    Field(Field),
    Apply,
    Clear,
    Focus,
    SaveSnippet,
}
use Action as A;

pub struct Editor {
    book: Book,
    /// Правим кнопки окон, а не терминала.
    windows: bool,
    page: Page,
    index: usize,
    slot: usize,
    token: i32,
    value: String,
    snippet: Option<(String, bool)>,
    key_mode: &'static str,
    key: String,
    mods: Vec<&'static str>,
    error: String,
}
enum Effect {
    Stay,
    Close,
    Save,
    Preview,
}

impl Editor {
    fn new(book: Book) -> Self {
        Self {
            book,
            windows: false,
            page: Page::List,
            index: 0,
            slot: 0,
            token: 0,
            value: String::new(),
            snippet: None,
            key_mode: "tap",
            key: String::new(),
            mods: vec![],
            error: String::new(),
        }
    }
    pub fn input(&mut self, token: i32, text: String) {
        if matches!(self.page, Page::Input(_)) && self.token == token {
            self.value = text;
        }
    }
    fn field(&mut self, field: Field, value: String) {
        static TOKEN: AtomicI32 = AtomicI32::new(3);
        self.token = TOKEN.fetch_add(1, Ordering::Relaxed);
        self.page = Page::Input(field);
        self.value = value;
    }
    fn button(&self) -> &Button {
        &self.book.items[self.index]
    }
    fn step(&self) -> &Value {
        self.button().steps.get(self.slot).unwrap_or(&Value::Null)
    }
    fn put(&mut self, step: Value) {
        let steps = &mut self.book.items[self.index].steps;
        if let Some(old) = steps.get_mut(self.slot) {
            *old = step;
        } else {
            steps.push(step);
        }
        self.page = Page::Button;
    }
    fn key_step(&mut self, ms: Option<u32>) {
        let key = &self.key;
        let step = if let Some(ms) = ms {
            json!({"t":"hold","k":key,"ms":ms})
        } else if !self.mods.is_empty() {
            json!({"t":"combo","k":key,"mods":self.mods.join("+")})
        } else {
            json!({"t":"key","k":key,"a":self.key_mode})
        };
        self.put(step);
    }
    fn apply(&mut self) -> Result<(), String> {
        let Page::Input(field) = self.page else {
            return Ok(());
        };
        let num = |lo, hi| {
            self.value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (lo..=hi).contains(n))
                .ok_or_else(|| format!("Введите число от {lo} до {hi}"))
        };
        match field {
            Field::Name => {
                let name = self.value.trim();
                if name.is_empty() {
                    return Err("Введите название".into());
                }
                self.book.items[self.index].name = name.into();
                self.page = Page::Button;
            }
            Field::Repeat => {
                self.book.items[self.index].repeat = num(1, 99)?;
                self.page = Page::Button;
            }
            Field::Text(enter) => {
                if self.value.is_empty() {
                    return Err("Введите текст".into());
                }
                self.put(json!({"t":"text","s":format!("{}{}",self.value,if enter{"\r"}else{""})}));
            }
            Field::Delay => self.put(json!({"t":"delay","ms":num(0,60000)?})),
            Field::Hold => self.key_step(Some(num(0, 60000)?)),
            Field::SnippetName => {
                let (text, enter) = self.snippet.take().unwrap();
                let name = self.value.trim();
                let s = Snippet::new(
                    if name.is_empty() {
                        text.chars().take(24).collect()
                    } else {
                        name.into()
                    },
                    text,
                    enter,
                );
                self.put(s.step());
                self.book.snippets.push(s);
            }
        }
        Ok(())
    }
    fn update(&mut self, action: Action) -> Result<Effect, String> {
        self.error.clear();
        match action {
            A::List => self.page = Page::List,
            A::New => {
                self.index = self.book.items.len();
                self.book.items.push(Button::new());
                self.page = Page::Button;
            }
            A::Open(i) => {
                self.index = i;
                self.page = Page::Button;
            }
            A::Back => {
                self.page = match self.page {
                    Page::List | Page::Button | Page::Error => return Ok(Effect::Close),
                    Page::Steps | Page::Delete | Page::Input(Field::Name | Field::Repeat) => {
                        Page::Button
                    }
                    Page::Input(Field::SnippetName) => {
                        let (s, enter) = self.snippet.take().unwrap();
                        self.field(Field::Text(enter), s);
                        self.page
                    }
                    Page::Input(Field::Hold) => Page::Keys,
                    _ => Page::Steps,
                }
            }
            A::Copy => {
                if self.button().steps.is_empty() || self.button().name.trim().is_empty() {
                    return Err("Сначала добавьте название и шаги".into());
                }
                let mut b = self.button().clone();
                b.id = macros::new_id();
                b.name.push_str(" (копия)");
                self.index += 1;
                self.book.items.insert(self.index, b);
            }
            A::Move(up) => {
                let j = neighbor(self.index, up, self.book.items.len());
                self.book.items.swap(self.index, j);
                self.index = j;
            }
            A::Delete => self.page = Page::Delete,
            A::ConfirmDelete => {
                if self.book.items.iter().any(|b| {
                    b.id != self.button().id
                        && b.steps
                            .iter()
                            .any(|s| s["t"] == "macro" && s["s"] == self.button().id)
                }) {
                    return Err("Эта кнопка используется в цепочке. Сначала уберите ссылку.".into());
                }
                return Ok(Effect::Save);
            }
            A::Preview | A::Save => {
                let button = &mut self.book.items[self.index];
                if button.steps.is_empty() {
                    return Err("Добавьте хотя бы один шаг".into());
                }
                if button.name.is_empty() {
                    button.name = "Кнопка".into();
                }
                self.book.validate(self.index)?;
                return Ok(if matches!(action, A::Save) {
                    Effect::Save
                } else {
                    Effect::Preview
                });
            }
            A::Step(i) => {
                self.slot = i;
                self.page = Page::Steps;
            }
            A::MoveStep(i, up) => {
                let steps = &mut self.book.items[self.index].steps;
                let j = neighbor(i, up, steps.len());
                steps.swap(i, j);
            }
            A::Remove(i) => {
                self.book.items[self.index].steps.remove(i);
            }
            A::Field(f) => {
                let s = self.step();
                let text = match f {
                    Field::Name => self.button().name.clone(),
                    Field::Repeat => self.button().repeat.to_string(),
                    Field::Text(_) => {
                        if s["t"] == "text" {
                            let v = s["s"].as_str().unwrap_or("");
                            v.strip_suffix('\r').unwrap_or(v).into()
                        } else {
                            String::new()
                        }
                    }
                    Field::Delay | Field::Hold => s["ms"]
                        .as_u64()
                        .unwrap_or(if f == Field::Delay { 500 } else { 1000 })
                        .to_string(),
                    Field::SnippetName => String::new(),
                };
                self.field(f, text);
            }
            A::Keys => {
                self.key_mode = match (self.step()["t"].as_str(), self.step()["a"].as_str()) {
                    (Some("hold"), _) => "hold",
                    (_, Some("down")) => "down",
                    (_, Some("up")) => "up",
                    _ => "tap",
                };
                let mods = self.step()["mods"].as_str().unwrap_or("");
                self.mods = ["CTRL", "ALT", "SHIFT"]
                    .into_iter()
                    .filter(|m| mods.split('+').any(|s| s == *m))
                    .collect();
                self.page = Page::Keys;
            }
            A::Mod(m) => {
                self.key_mode = "tap";
                if self.mods.contains(&m) {
                    self.mods.retain(|&v| v != m);
                } else {
                    self.mods.push(m);
                }
            }
            A::KeyMode(mode) => {
                self.key_mode = mode;
                self.mods.clear();
            }
            A::Key(k) => {
                self.key = k.into();
                if self.key_mode == "hold" {
                    return self.update(A::Field(Field::Hold));
                }
                self.key_step(None);
            }
            A::Clip => self.put(json!({"t":"clip"})),
            A::Chain => self.page = Page::Chain,
            A::Call(i) => {
                let b = &self.book.items[i];
                self.put(json!({"t":"macro","k":b.name,"s":b.id}));
            }
            A::Snippets => self.page = Page::Snippets,
            A::Use(i) => self.put(self.book.snippets[i].step()),
            A::Forget(i) => {
                self.book.snippets.remove(i);
            }
            A::SaveSnippet => {
                let Page::Input(Field::Text(enter)) = self.page else {
                    return Ok(Effect::Stay);
                };
                if self.value.is_empty() {
                    return Err("Введите текст".into());
                }
                self.snippet = Some((std::mem::take(&mut self.value), enter));
                self.field(Field::SnippetName, String::new());
            }
            A::Focus | A::Stop => (),
            A::Clear => self.field(
                match self.page {
                    Page::Input(f) => f,
                    _ => return Ok(Effect::Stay),
                },
                String::new(),
            ),
            A::Apply => self.apply()?,
        }
        Ok(Effect::Stay)
    }
}
fn neighbor(i: usize, up: bool, n: usize) -> usize {
    if up {
        i.saturating_sub(1)
    } else {
        (i + 1).min(n - 1)
    }
}

impl Root {
    pub(super) fn edit_macros(&mut self, action: Action) {
        if matches!(action, A::Stop) {
            lock(&self.core).player.stop();
            return;
        }
        let (previous, windows) = {
            let mut c = lock(&self.core);
            let previous = c.editor.take();
            // Окно может закрыться, пока открыт редактор.
            let windows = previous.as_ref().map_or(c.active_window().is_some(), |e| e.windows);
            (previous, windows)
        };
        let file = if windows { "god-window-macros.json" } else { "god-macros.json" };
        let path = Path::new(crate::paths::paths().config.as_str()).join(file);
        let mut editor = if let Some(e) = previous {
            e
        } else {
            if !matches!(action, A::New | A::List) {
                return;
            }
            lock(&self.core).player.stop();
            match if windows { Book::load_windows(&path) } else { Book::load(&path) } {
                Ok(book) => {
                    lock(&self.core).set_macros(windows, book.clone());
                    Editor { windows, ..Editor::new(book) }
                }
                Err(e) => {
                    let mut ed = Editor::new(Book::default());
                    ed.page = Page::Error;
                    ed.error = format!("Не удалось открыть {file}. {e}");
                    lock(&self.core).editor = Some(ed);
                    return;
                }
            }
        };
        let old_token = matches!(editor.page, Page::Input(_)).then_some(editor.token);
        let mut close = false;
        let mut preview = None;
        if editor.page == Page::Error {
            close = true;
        } else {
            match editor.update(action) {
                Ok(Effect::Save) => {
                    let mut saved = editor.book.clone();
                    if matches!(action, A::ConfirmDelete) {
                        saved.items.remove(editor.index);
                    }
                    match saved.save(&path) {
                        Ok(()) => {
                            let mut c = lock(&self.core);
                            c.player.stop();
                            c.set_macros(windows, saved);
                            close = true;
                        }
                        Err(e) => editor.error = format!("Не удалось сохранить. {e}"),
                    }
                }
                Ok(Effect::Close) => {
                    lock(&self.core).player.stop();
                    close = true;
                }
                Ok(Effect::Preview) => preview = Some((editor.index, editor.book.clone())),
                Ok(Effect::Stay) => (),
                Err(e) => editor.error = e,
            }
        }
        let new_token = matches!(editor.page, Page::Input(_)).then_some(editor.token);
        let multiline = matches!(editor.page, Page::Input(Field::Text(_)));
        let value = editor.value.clone();
        if !close {
            lock(&self.core).editor = Some(editor);
        }
        if matches!(action, A::Focus) {
            self.set_keyboard(true);
        }
        if old_token != new_token {
            if let Some(token) = new_token {
                jni_bridge::set_editor(Some(&value), token, multiline);
                self.set_keyboard(true);
            } else {
                self.set_keyboard(false);
                jni_bridge::set_draft(None);
            }
        }
        if let Some((index, book)) = preview {
            lock(&self.core).player.stop();
            macro_player::start(&self.core, index, Trigger::Once, Some(book.into()));
        }
    }
}

fn describe(book: &Book, s: &Value) -> String {
    let key = s["k"].as_str().unwrap_or("");
    let ms = s["ms"].as_u64().unwrap_or(100);
    match s["t"].as_str() {
        Some("text") => {
            let text = s["s"].as_str().unwrap_or("");
            let (label, t) = if let Some(t) = text.strip_suffix('\r') {
                ("Команда", t)
            } else {
                ("Текст", text)
            };
            format!("{label} · {}", t.replace(['\n', '\r'], " ↵ "))
        }
        Some("macro") => format!(
            "Запуск · {}",
            book.items
                .iter()
                .find(|b| s["s"] == b.id)
                .map_or(key, |b| &b.name)
        ),
        Some("clip") => "Буфер обмена".into(),
        Some("delay") => format!("Пауза · {ms} мс"),
        Some("hold") => format!("{key} · держать {ms} мс"),
        Some("combo") => format!("{}+{key}", s["mods"].as_str().unwrap_or("")),
        _ => format!(
            "{}{}",
            match s["a"].as_str() {
                Some("down") => "Зажать ",
                Some("up") => "Отпустить ",
                _ => "",
            },
            key
        ),
    }
}

impl Editor {
    pub fn render(
        &self,
        t: &ThemePalette,
        top: Pixels,
        bottom: Pixels,
        playing: bool,
        sink: CommandSink,
    ) -> AnyElement {
        let counter = std::cell::Cell::new(0usize);
        let btn = |label: String, cmd: A, bg: Hsla, fg: Hsla| {
            let id = counter.get();
            counter.set(id + 1);
            let send = sink.clone();
            div()
                .id(("macro-action", id))
                .h(px(40.))
                .min_w(px(36.))
                .px(px(10.))
                .rounded(px(11.))
                .bg(bg)
                .text_color(fg)
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .flex()
                .items_center()
                .justify_center()
                .active(|s| s.opacity(0.65))
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    send(UiCommand::EditMacros(cmd), w, cx);
                })
                .child(div().truncate().child(label))
        };
        let basic = |label: &str, cmd| btn(label.into(), cmd, t.surface2, t.text);
        let primary = |label: &str, cmd| btn(label.into(), cmd, t.accent, t.on_accent);
        let danger = |label: &str, cmd| btn(label.into(), cmd, t.surface2, t.danger);
        let toggle = |label: &str, cmd, selected| {
            if selected {
                primary(label, cmd)
            } else {
                basic(label, cmd)
            }
        };
        let row = || {
            div()
                .w_full()
                .flex()
                .flex_shrink_0()
                .gap(px(5.))
                .items_center()
        };
        let hint = |s: &str| {
            div()
                .text_color(t.text2)
                .text_size(px(13.))
                .child(s.to_owned())
        };
        let mut body = div()
            .id(("macro-scroll", self.page_id()))
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(6.));
        let mut footer = row();
        let mut title = if self.windows { "Макросы окон" } else { "Макросы" };
        let mut back = "Назад";
        match self.page {
            Page::Error => back = "Закрыть",
            Page::List => {
                back = "Закрыть";
                body=body.child(hint("Выберите кнопку для правки. Удержание повторяет макрос, двойное касание включает цикл. Ещё одно касание останавливает его."));
                for (i, b) in self.book.items.iter().enumerate() {
                    body = body.child(
                        basic(
                            &format!("{}   {}   ×{}", i + 1, b.name, b.repeat),
                            A::Open(i),
                        )
                        .flex_shrink_0(),
                    );
                }
                footer = footer.child(primary("+ Новая кнопка", A::New).flex_1());
            }
            Page::Button => {
                let b = self.button();
                title = "Кнопка";
                back = "Отмена";
                body = body
                    .child(
                        row()
                            .child(
                                basic(
                                    if b.name.is_empty() {
                                        "Название…"
                                    } else {
                                        &b.name
                                    },
                                    A::Field(Field::Name),
                                )
                                .flex_1(),
                            )
                            .child(basic(
                                &format!("Повтор ×{}", b.repeat),
                                A::Field(Field::Repeat),
                            )),
                    )
                    .child(
                        row()
                            .child(
                                hint(&format!(
                                    "Позиция {} из {}",
                                    self.index + 1,
                                    self.book.items.len()
                                ))
                                .flex_1(),
                            )
                            .child(basic("↑", A::Move(true)))
                            .child(basic("↓", A::Move(false))),
                    )
                    .child(hint("Шаги · нажмите на шаг, чтобы изменить"));
                for (i, s) in b.steps.iter().enumerate() {
                    body = body.child(
                        row()
                            .child(
                                basic(
                                    &format!("{}. {}", i + 1, describe(&self.book, s)),
                                    A::Step(i),
                                )
                                .flex_1(),
                            )
                            .child(basic("↑", A::MoveStep(i, true)))
                            .child(basic("↓", A::MoveStep(i, false)))
                            .child(danger("×", A::Remove(i))),
                    );
                }
                body = body
                    .child(basic("+ Добавить шаг", A::Step(b.steps.len())).flex_shrink_0())
                    .child(
                        row()
                            .child(basic("Дублировать", A::Copy).flex_1())
                            .child(danger("Удалить", A::Delete).flex_1()),
                    );
                footer = footer
                    .child(
                        if playing {
                            danger("Стоп", A::Stop)
                        } else {
                            basic("Запустить", A::Preview)
                        }
                        .flex_1(),
                    )
                    .child(primary("Сохранить", A::Save).flex_1());
            }
            Page::Delete => {
                title = "Удалить кнопку?";
                body = body.child(self.button().name.clone());
                footer = footer.child(danger("Удалить и сохранить", A::ConfirmDelete).flex_1());
            }
            Page::Steps => {
                title = "Выберите шаг";
                if !self.step().is_null() {
                    body = body.child(hint(&describe(&self.book, self.step())));
                }
                for (label, a) in [
                    ("Клавиша, сочетание или удержание", A::Keys),
                    ("Команда с Enter", A::Field(Field::Text(true))),
                    ("Текст", A::Field(Field::Text(false))),
                    ("Пауза в миллисекундах", A::Field(Field::Delay)),
                    ("Готовый текст", A::Snippets),
                    ("Вставить из буфера", A::Clip),
                    ("Запустить другой макрос", A::Chain),
                ] {
                    body = body.child(basic(label, a).flex_shrink_0());
                }
            }
            Page::Keys => {
                title = "Клавиша";
                body = body.child(hint("Действие"));
                let mut modes = row().flex_wrap();
                for (n, k) in [
                    ("Нажать", "tap"),
                    ("Зажать", "down"),
                    ("Отпустить", "up"),
                    ("На время", "hold"),
                ] {
                    modes = modes.child(toggle(n, A::KeyMode(k), self.key_mode == k));
                }
                let mut mods = row();
                for k in ["CTRL", "ALT", "SHIFT"] {
                    mods = mods.child(toggle(k, A::Mod(k), self.mods.contains(&k)).flex_1());
                }
                body = body
                    .child(modes)
                    .child(hint("Модификаторы для сочетания"))
                    .child(mods)
                    .child(hint("Выберите клавишу"));
                let mut keys = row().flex_wrap();
                for k in [
                    "ESC",
                    "TAB",
                    "ENTER",
                    "SPACE",
                    "BACKSPACE",
                    "DELETE",
                    "INSERT",
                    "UP",
                    "DOWN",
                    "LEFT",
                    "RIGHT",
                    "HOME",
                    "END",
                    "PGUP",
                    "PGDN",
                    "CTRL",
                    "ALT",
                    "SHIFT",
                    "F1",
                    "F2",
                    "F3",
                    "F4",
                    "F5",
                    "F6",
                    "F7",
                    "F8",
                    "F9",
                    "F10",
                    "F11",
                    "F12",
                    "A",
                    "B",
                    "C",
                    "D",
                    "E",
                    "F",
                    "G",
                    "H",
                    "I",
                    "J",
                    "K",
                    "L",
                    "M",
                    "N",
                    "O",
                    "P",
                    "Q",
                    "R",
                    "S",
                    "T",
                    "U",
                    "V",
                    "W",
                    "X",
                    "Y",
                    "Z",
                    "1",
                    "2",
                    "3",
                    "4",
                    "5",
                    "6",
                    "7",
                    "8",
                    "9",
                    "0",
                ] {
                    keys = keys.child(basic(k, A::Key(k)).flex_shrink_0());
                }
                body = body.child(keys);
            }
            Page::Chain => {
                title = "Другой макрос";
                if self.book.items.len() < 2 {
                    body = body.child(hint("Других кнопок пока нет"));
                }
                for (i, b) in self.book.items.iter().enumerate() {
                    if i != self.index {
                        body = body.child(basic(&b.name, A::Call(i)).flex_shrink_0());
                    }
                }
            }
            Page::Snippets => {
                title = "Готовый текст";
                body = body.child(hint(
                    "Для нового шаблона выберите «Текст» или «Команда» и нажмите «В шаблоны».",
                ));
                for (i, s) in self.book.snippets.iter().enumerate() {
                    body = body.child(
                        row()
                            .child(basic(&format!("{} · {}", s.name, s.text), A::Use(i)).flex_1())
                            .child(danger("×", A::Forget(i))),
                    );
                }
            }
            Page::Input(f) => {
                title = match f {
                    Field::Text(true) => "Команда с Enter",
                    Field::Text(false) => "Текст",
                    Field::Delay => "Пауза, мс",
                    Field::Hold => "Удержание, мс",
                    Field::Name => "Название",
                    Field::Repeat => "Повторы от 1 до 99",
                    Field::SnippetName => "Имя шаблона",
                };
                let value = if self.value.is_empty() {
                    "Введите значение…".to_owned()
                } else {
                    format!("{}│", self.value)
                };
                let send = sink.clone();
                body = body.child(
                    div()
                        .id("macro-field")
                        .rounded(px(12.))
                        .min_h(px(54.))
                        .flex_shrink_0()
                        .p(px(12.))
                        .bg(t.surface2)
                        .border_1()
                        .border_color(t.accent)
                        .text_size(px(16.))
                        .child(value)
                        .on_click(move |_, w, cx| send(UiCommand::EditMacros(A::Focus), w, cx)),
                );
                footer = footer.child(basic("Стереть", A::Clear));
                if matches!(f, Field::Text(_)) {
                    footer = footer.child(basic("В шаблоны", A::SaveSnippet));
                }
                footer = footer.child(primary("Готово", A::Apply).flex_1());
            }
        }
        div()
            .size_full()
            .bg(t.bg)
            .text_color(t.text)
            .pt(top)
            .pb(bottom)
            .child(
                div()
                    .size_full()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        row().child(basic(back, A::Back)).child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .child(title),
                        ),
                    )
                    .child(body)
                    .when(!self.error.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(13.))
                                .text_color(t.danger)
                                .child(self.error.clone()),
                        )
                    })
                    .child(footer),
            )
            .into_any_element()
    }
    fn page_id(&self) -> usize {
        match self.page {
            Page::List => 1,
            Page::Button => 2,
            Page::Steps => 3,
            Page::Keys => 4,
            Page::Chain => 5,
            Page::Snippets => 6,
            Page::Input(_) => 7,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_macros_commands_templates_and_steps() {
        let mut e = Editor::new(Book::default());
        e.update(A::New).unwrap();
        e.update(A::Field(Field::Name)).unwrap();
        e.input(e.token, "Пример".into());
        e.update(A::Apply).unwrap();
        e.update(A::Step(0)).unwrap();
        e.update(A::Field(Field::Text(true))).unwrap();
        e.input(e.token - 1, "не то поле".into());
        assert!(e.value.is_empty());
        e.input(e.token, "echo привет".into());
        e.update(A::SaveSnippet).unwrap();
        e.input(e.token, "шаблон".into());
        e.update(A::Apply).unwrap();
        assert_eq!(e.button().steps[0]["s"], "echo привет\r");
        assert_eq!(e.book.snippets.last().unwrap().name, "шаблон");
        e.update(A::Step(1)).unwrap();
        e.update(A::Keys).unwrap();
        e.update(A::Mod("CTRL")).unwrap();
        e.update(A::Key("C")).unwrap();
        e.update(A::MoveStep(1, true)).unwrap();
        assert_eq!(e.button().steps[0]["mods"], "CTRL");
        e.update(A::Remove(0)).unwrap();
        e.update(A::Field(Field::Repeat)).unwrap();
        e.input(e.token, "100".into());
        assert!(e.update(A::Apply).is_err());
        e.input(e.token, "5".into());
        e.update(A::Apply).unwrap();
        let old = e.button().id.clone();
        e.update(A::Copy).unwrap();
        e.update(A::Move(true)).unwrap();
        assert_ne!(e.button().id, old);
        assert_eq!(e.button().repeat, 5);
        assert!(matches!(e.update(A::Save), Ok(Effect::Save)));
        assert!(matches!(e.update(A::ConfirmDelete), Ok(Effect::Save)));
    }
}
